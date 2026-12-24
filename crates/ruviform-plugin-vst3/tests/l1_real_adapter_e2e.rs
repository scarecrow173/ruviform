//! Real-adapter L1 end-to-end tests — the workspace-built VST3
//! fixture cdylib served out-of-process by
//! `ruviform-plugin-vst3-l1-runner` (Issue #114, task
//! `f0fccbd03243:docs/evidence/plugin-l1-evidence.md`; oracle
//! `f0fccbd03243:docs/test-specs/real-adapter-l1-e2e-tests.md`).
//!
//! Every test is `#[ignore]`-gated: they require the fixture cdylib
//! and the `host`-feature runner binary, which only
//! `mise run test-l1-real-plugin` builds deterministically before
//! selecting `--ignored`. The file-level `#![cfg(feature = "host")]`
//! keeps the file empty — and `env!("CARGO_BIN_EXE_*")` undefined —
//! without the feature, so `cargo test` default runs never see these
//! tests. Missing artifacts are `assert!` failures, never silent
//! skips.

#![cfg(feature = "host")]

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    Event, EventKind, EventList, FailureCause, GuiSize, HostError, HostInput, HostOutput,
    LifecycleState, ParamEvent, ParamId, ParamValue, ParentLease, PluginDescriptor, ProcessConfig,
    ProcessResult, wire,
};
use ruviform_plugin_host::{
    ChildExit, DiagnosticQuery, HostCommand, HostNotification, HostReply, OutOfProcessSpec,
    PluginHandle, PluginHost, SpawnPhase,
};
use ruviform_plugin_vst3::host::fixture_lib_name;

/// The descriptor id the child synthesizes from a real
/// `IPluginFactory` class scan — the component CID's raw 16 bytes as
/// lowercase hex (`tuid_hex`). Derived at test time from
/// `vst3::uid(...)` — the same vendored deterministic `const fn` the
/// fixture's `GainComponent::CID` is built with — independently of
/// the production `tuid_hex` so the hex mapping is verified, not
/// restated. `GainComponent::CID` itself is `pub(crate)` and
/// unreachable from `tests/`; the `uid(...)` call derives the equal
/// value. The `String` is leaked once for the descriptor's `'static`
/// bound — test-scoped, bounded.
fn expected_id() -> &'static str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let cid = vst3::uid(0x5A1B_2C3D, 0x4E5F_6A7B, 0x8C9D_0E1F, 0x2A3B_4C5D);
    let mut out = String::with_capacity(32);
    for &byte in &cid {
        // `TUID` elements are `c_char` — `i8` on this platform — so
        // reinterpret each as its unsigned bit pattern first.
        let byte = byte.cast_unsigned();
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    String::leak(out)
}

/// The descriptor the child synthesizes from the class scan — the
/// `OutOfProcessSpec` oracle must field-match it
/// (`id`/`name`/`vendor`/`version`/`features`, order-preserving —
/// `Descriptor::matches`, wire.rs). The parent pins the fixture's
/// known values while the child computes them from the actual
/// binary — the handshake is two independent sources agreeing, not
/// the same scan on both sides (`factory.rs` `getClassInfo2` —
/// `"Gain"`/`"Ruviform"`/`"0.0.0"`/`"Fx"` + `GainComponent::CID`).
/// `id` is runtime-derived, so the descriptor is built per call;
/// every field is interned-once (`expected_id` leaks once per call,
/// test-bounded).
fn expected_descriptor() -> PluginDescriptor {
    PluginDescriptor {
        id: expected_id(),
        name: "Gain",
        vendor: "Ruviform",
        version: "0.0.0",
        features: &["Fx"],
    }
}

/// How long tests poll for an asynchronous `Failed` notification —
/// crash convergence needs at most a driver poll plus scheduling;
/// 10 s is generous headroom for loaded CI hosts (the
/// `l1_proxy_e2e` precedent's bound).
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);

/// Block shape for every test — 512 max frames, so the defined L1
/// latency is `lookahead_blocks` (2) × 512 = 1024 frames.
const FRAMES: usize = 512;
const FRAMES_U32: u32 = 512;

/// The fixture's normalized→plain law: `GAIN_PARAM` is plain
/// `[0.0, 1.0]` — normalized and plain coincide — so
/// `ParamValue::new(0.25)` reaches the plugin as a `0.25` gain
/// multiplier (VST3 side of the spec's per-standard coefficient
/// pin).
const EXPECTED_GAIN: f32 = 0.25;

/// The runner executable — same package, so `CARGO_BIN_EXE_*` names
/// it directly (defined only under `--features host`, which this
/// file's `#![cfg]` guarantees). A missing binary is an `assert!`
/// failure, never a silent skip.
fn runner_program() -> OsString {
    let path = PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-vst3-l1-runner"));
    assert!(
        path.is_file(),
        "L1 runner missing at {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path.into_os_string()
}

/// The fixture cdylib the runner will dlopen — resolved the way the
/// runner resolves it with `RUVIFORM_L1_REAL_PLUGIN_DIR` unset: a
/// sibling of the runner executable (cargo uplifts both the bin and
/// the cdylib into `target/<profile>/`).
fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-vst3-l1-runner"))
        .parent()
        .expect("the runner lives under target/<profile>/")
        .join(fixture_lib_name())
}

/// Every test that spawns the real child asserts the fixture exists
/// first — a missing artifact is a failure, not a skip.
fn assert_fixture_present() {
    let path = fixture_path();
    assert!(
        path.is_file(),
        "fixture cdylib missing: {} — `mise run test-l1-real-plugin` builds it via \
         `cargo build --features host`",
        path.display()
    );
}

fn config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap()
}

/// Bit-exact sample comparison — the shm path round-trips `f32` bit
/// patterns through `to_bits`/`from_bits` and the fixture gain
/// (×0.25) is exactly representable, so defined values compare equal
/// bit-for-bit (no epsilon needed or wanted; `l1_proxy_e2e`
/// precedent).
fn sample_eq(actual: f32, expected: f32) -> bool {
    actual.to_bits() == expected.to_bits()
}

/// Bound on `Instantiate` retries after a pre-mint
/// `SpawnFailed{Timeout}` — the rf#841 C1 signature. The failure is
/// an environment deadline event (a stalled spawn-path wait), not a
/// contract verdict: `SpawnFailed` is pre-mint only, so a fresh
/// attempt is the defined recovery — the same "pre-contract
/// environment retry" shape as `ARM_RESEND_CALLS` (rf#766). The
/// bound keeps a persistent stall an honest failure instead of an
/// absorbed flake (`f0fccbd03243:docs/discovery/issue-841-spawn-deadline-flake.md`
/// Decision C — assertion/gate unchanged).
const SPAWN_TIMEOUT_RETRIES: u32 = 3;

/// `Instantiate` with a bounded retry on the rf#841 C1 signature —
/// `SpawnFailed{cause: Timeout}` proven pre-mint by its retained
/// diagnostics record. The signature check is explicit per Decision
/// C: the error's `cause` is `Timeout` AND the record is `Found`
/// with `cause == Some(Timeout)` AND `phase` is one of the
/// `spawn_timeout`-bounded waits' freeze phases — `{PreSpawn,
/// Spawn, DrainInit, Handshake, Live}`, every variant the enum
/// currently declares. `Live` is eligible here — and only inside
/// this signature — because `SpawnFailed` is definitionally
/// pre-mint (the variant exists only on the spawn/create paths, so
/// a post-mint command timeout can never produce it): the phase
/// tracks *child* lifecycle and goes `Live` the instant `Hello`
/// passes, so the `Scan`/`CreateInstance` waits — themselves
/// `spawn_timeout`-bounded mint-window waits — freeze `Live`
/// records on both a fresh child and a pooled re-mint. A
/// non-`Timeout` cause or an `Evicted`/`NotFound` query result is
/// signature-missed and fails at once — never retried. Every
/// `SpawnFailed` attempt is traced to the real stderr — bypassing
/// the harness's per-test capture so the trace lands in lane logs
/// even when a later attempt recovers the test — carrying the
/// attempt index plus the record's `diagnostics_id`/`phase`/`cause`
/// (the deadline-phase attribution the `SpawnFailed` payload alone
/// cannot show — rf#841 Residual). Bound exhaustion is an honest
/// failure — the flake is never absorbed silently.
fn instantiate(host: &mut PluginHost, plugin_id: &str) -> PluginHandle {
    for attempt in 0..=SPAWN_TIMEOUT_RETRIES {
        match host.execute(HostCommand::Instantiate {
            plugin_id: plugin_id.to_owned(),
        }) {
            Ok(HostReply::Instantiated { handle }) => return handle,
            Ok(other) => panic!("unexpected reply: {other:?}"),
            Err(HostError::SpawnFailed {
                cause,
                diagnostics_id,
            }) => {
                let query = host.diagnostics_query(diagnostics_id);
                let (phase, record_cause) = match &query {
                    DiagnosticQuery::Found(record) => (Some(record.phase), record.cause),
                    _ => (None, None),
                };
                let _ = writeln!(
                    std::io::stderr(),
                    "instantiate SpawnFailed trace: plugin={plugin_id} \
                     attempt={attempt} cause={cause:?} \
                     diagnostics_id={diagnostics_id} phase={phase:?} \
                     record_cause={record_cause:?}"
                );
                let signature = cause == FailureCause::Timeout
                    && matches!(
                        &query,
                        DiagnosticQuery::Found(record)
                            if matches!(
                                record.phase,
                                SpawnPhase::PreSpawn
                                    | SpawnPhase::Spawn
                                    | SpawnPhase::DrainInit
                                    | SpawnPhase::Handshake
                                    | SpawnPhase::Live
                            ) && record.cause == Some(FailureCause::Timeout)
                    );
                assert!(
                    signature,
                    "instantiate failed: SpawnFailed{{cause:{cause:?}, \
                     diagnostics_id:{diagnostics_id}}} is outside the \
                     pre-mint timeout signature (phase={phase:?} \
                     record_cause={record_cause:?}) — not retried"
                );
                assert!(
                    attempt < SPAWN_TIMEOUT_RETRIES,
                    "instantiate failed: the pre-mint \
                     SpawnFailed{{cause:Timeout}} signature persisted \
                     through the {SPAWN_TIMEOUT_RETRIES}-retry bound \
                     (phase={phase:?}) — an honest environment \
                     failure, not an absorbed flake"
                );
            }
            Err(error) => panic!("instantiate failed: {error:?}"),
        }
    }
    unreachable!("the loop exits only through `return` or `panic!`")
}

/// Per-call counter deltas recorded around one `process` — the
/// oracle's provenance record for the delivered block.
/// `passthrough_submits` increments when the leg substitutes
/// hold-last/silence output instead of a matched child block;
/// `dropped_submits` increments when this call's input block —
/// audio plus its queued events — never reached the child at all.
/// A dropped submit also substitutes output, so `passthrough > 0`
/// marks every non-matched block and `dropped` distinguishes event
/// loss. Delivery evidence must count matched blocks only: a
/// substituted block replays `last_output`, whose samples satisfy
/// the `assert_defined_channels` membership check without the
/// child having rendered anything new.
#[derive(Clone, Copy, Default)]
struct LegDeltas {
    /// `passthrough_submits` delta: `> 0` ⇒ substituted output.
    passthrough: u64,
    /// `dropped_submits` delta: `> 0` ⇒ this call's submit dropped.
    dropped: u64,
}

/// One stereo block through `PluginHost::process` — the fixture
/// declares a single stereo bus pair (`SpeakerArr::kStereo`), so
/// both `HostInput` and `HostOutput` carry two channels. The output
/// channel list is reborrowed locally (the `l1_proxy_e2e` `out_list`
/// precedent — `PlanarBufferViewMut` needs a fresh
/// `&'a mut [&'a mut [f32]]`). Returns the `ProcessResult` plus the
/// leg's per-call counter deltas so callers can classify the
/// delivered block as matched (`passthrough == 0`) or substituted
/// (`passthrough > 0`).
fn host_block(
    host: &mut PluginHost,
    handle: PluginHandle,
    input: &[&[f32]; 2],
    out_left: &mut [f32],
    out_right: &mut [f32],
    events: EventList<'_>,
) -> (Result<ProcessResult, HostError>, LegDeltas) {
    let counters = |h: &PluginHost| {
        h.audio_counters(handle)
            .map_or((0, 0), |c| (c.passthrough_submits, c.dropped_submits))
    };
    let before = counters(host);
    let input_view = PlanarBufferView::new(&input[..]).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut out_list = [&mut *out_left, &mut *out_right];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
    let mut outputs = [HostOutput(&mut output_view)];
    let result = host.process(handle, &inputs, &mut outputs, events, None);
    let after = counters(host);
    (
        result,
        LegDeltas {
            passthrough: after.0 - before.0,
            dropped: after.1 - before.1,
        },
    )
}

/// Drive one instance through `Processing`.
fn drive_to_processing(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
}

/// Delivered-block membership check — every output sample must be
/// `EXPECTED_GAIN` × an earlier input (channel sign applied). A
/// stale-slot replay is a defined underrun output, so exact
/// `call − lookahead_blocks` attribution is deliberately not
/// required — only defined values may ever appear. Callers apply
/// this to matched blocks only (`passthrough == 0`): a substituted
/// replay satisfies membership without fresh child work, which is
/// why it must be classified out before this check runs.
fn assert_defined_channels(call: u32, inputs: &[f32], out_left: &[f32], out_right: &[f32]) {
    for (channel, sign) in [(out_left, 1.0_f32), (out_right, -1.0_f32)] {
        assert!(
            channel.iter().all(|&s| inputs
                .iter()
                .any(|&v| sample_eq(s, EXPECTED_GAIN * sign * v))),
            "call {call}: undefined output sample {}",
            channel[0]
        );
    }
}

/// Polls the composite's `lifecycle_state` until `Failed`.
fn wait_host_failed(host: &PluginHost, handle: PluginHandle) {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    while host.lifecycle_state(handle) != Some(LifecycleState::Failed) {
        assert!(Instant::now() < deadline, "instance never reached Failed");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Polls `try_recv_notification` until the `InstanceFailed`
/// notification arrives or `NOTIFY_TIMEOUT` elapses.
fn wait_host_notification(host: &mut PluginHost) -> (PluginHandle, ChildExit) {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    loop {
        if let Some(HostNotification::InstanceFailed { handle, exit, .. }) =
            host.try_recv_notification()
        {
            return (handle, exit);
        }
        assert!(
            Instant::now() < deadline,
            "InstanceFailed notification never arrived"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

/// The `OpenGui`/`CloseGui` refusals a GUI-less fixture instance
/// gives under the negotiated GUI mechanism bits (wire v15 — the
/// legacy `OpenGui` command maps to `Floating` and needs bit0
/// `WIRE_CAPABILITY_GUI_FLOATING`; `CloseGui` is post-open family
/// satisfied by either GUI bit): a child that advertised neither —
/// every non-Windows runner today — is refused `Err(Unsupported)`
/// host-side before the wire; an advertising child carries the
/// verb over the wire, where `OpenGui` still returns
/// `Err(Unsupported)` (the fixture's `open_gui` hook declines — no
/// GUI surface) and `CloseGui` on a surfaceless instance answers
/// the defined `Err(InvalidValue)` (wire.rs `CloseGui` doc).
fn assert_gui_refusals(host: &mut PluginHost, handle: PluginHandle) {
    let gui_mechanism_advertised = host.negotiated_gui_capabilities(handle).is_ok_and(|mask| {
        mask & (wire::WIRE_CAPABILITY_GUI_FLOATING | wire::WIRE_CAPABILITY_GUI_DOCKED) != 0
    });
    assert_eq!(
        host.execute(HostCommand::OpenGui {
            handle,
            parent: ParentLease::new(0, 0),
            size: GuiSize {
                width: 0.0,
                height: 0.0
            },
        }),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        host.execute(HostCommand::CloseGui { handle }),
        Err(if gui_mechanism_advertised {
            HostError::InvalidValue
        } else {
            HostError::Unsupported
        })
    );
}

/// Queue real ABI reports and prove each block actually completed, not
/// merely that the host submitted a doorbell.
fn queue_real_adapter_reports(
    host: &mut PluginHost,
    handle: PluginHandle,
    blocks: u32,
) -> Vec<Event> {
    use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, MidiValue, NoteKey};

    assert!(blocks <= 9);
    let input = [0.5_f32; FRAMES];
    let mut left = [0.0; FRAMES];
    let mut right = [0.0; FRAMES];
    let mut expected_reports = Vec::new();
    for block in 0..blocks {
        let events: Vec<_> = (0..128)
            .map(|key| {
                Event::new(
                    8 - block,
                    EventKind::Midi(MidiEvent {
                        group: MidiGroup::ZERO,
                        channel: MidiChannel::new(0).unwrap(),
                        kind: MidiKind::NoteOn {
                            key: NoteKey::new(key).unwrap(),
                            velocity: MidiValue::from_u7(127),
                        },
                    }),
                )
            })
            .collect();
        expected_reports.extend_from_slice(&events);
        let before = host.audio_counters(handle).unwrap();
        let (result, deltas) = host_block(
            host,
            handle,
            &[&input, &input],
            &mut left,
            &mut right,
            EventList::new(&events, FRAMES_U32).unwrap(),
        );
        assert_eq!(
            result.unwrap().status,
            ruviform_plugin_core::ProcessStatus::Continue
        );
        assert_eq!(deltas.dropped, 0);
        let until = Instant::now() + NOTIFY_TIMEOUT;
        loop {
            let after = host.audio_counters(handle).unwrap();
            if after.completed_blocks > before.completed_blocks {
                assert_eq!(after.completed_blocks, before.completed_blocks + 1);
                assert_eq!(
                    after.results_failed_observed,
                    before.results_failed_observed
                );
                break;
            }
            assert!(
                Instant::now() < until,
                "no independent real VST3 completion"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    expected_reports
}

/// Real VST3 fixture through the L1 pipe with deliberately descending
/// block-relative offsets. The producer fills exactly 1024 reports,
/// then generates one additional 128-report block before draining.
#[test]
#[ignore = "requires the real adapter cdylib and L1 runner"]
fn real_adapter_l1_report_order_and_overflow() {
    assert_fixture_present();
    let expected = expected_descriptor();
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(expected, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, expected.id);
    drive_to_processing(&mut host, handle);
    let mut expected_reports = queue_real_adapter_reports(&mut host, handle, 9);
    expected_reports.truncate(1024);
    let stats = host.event_loss_stats(handle).unwrap().unwrap();
    assert_eq!(stats.input_skipped, 0);
    assert_eq!(stats.output_skipped, 128);
    assert_eq!(stats.output_refused, 0);
    let mut reports = Vec::new();
    host.drain_output_reports(handle, &mut reports).unwrap();
    assert_eq!(reports, expected_reports);
    host.drain_output_reports(handle, &mut reports).unwrap();
    assert_eq!(reports, expected_reports);
    assert_eq!(host.event_loss_stats(handle).unwrap(), Some(stats));
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// Real VST3 ABI → actual L1 child → wire → public `PluginHost`:
/// a full 1024-event reply requires a follow-up pull even if the
/// adapter's current bounded buffer is exhausted. Kill the real
/// child on that request; the valid prefix survives but the result
/// must not certify complete delivery.
#[test]
#[ignore = "requires the real adapter cdylib and L1 runner"]
fn real_adapter_l1_report_prefix_survives_second_drain_child_exit() {
    assert_fixture_present();
    let marker = std::env::temp_dir().join(format!(
        "ruviform-report-drain-crash-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&marker);
    assert!(!marker.exists());
    let descriptor = expected_descriptor();
    let mut spec = OutOfProcessSpec::new(descriptor, runner_program());
    spec.args = vec![
        OsString::from("--ruviform-test-crash-on-second-report-drain"),
        marker.as_os_str().to_owned(),
    ];
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    let handle = instantiate(&mut host, descriptor.id);
    drive_to_processing(&mut host, handle);
    let expected_reports = queue_real_adapter_reports(&mut host, handle, 8);
    assert_eq!(expected_reports.len(), 1024);
    let stats = host.event_loss_stats(handle).unwrap().unwrap();
    assert_eq!(stats.input_skipped, 0);
    assert_eq!(stats.output_skipped, 0);
    assert_eq!(stats.output_refused, 0);

    let sentinel = Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(999),
            value: ParamValue::new(0.125).unwrap(),
        }),
    );
    let mut reports = vec![sentinel];
    let mut expected = reports.clone();
    expected.extend_from_slice(&expected_reports);
    assert_eq!(
        host.drain_output_reports(handle, &mut reports),
        Err(HostError::Ipc)
    );
    assert_eq!(reports.len(), 1025);
    assert_eq!(reports, expected);
    wait_host_failed(&host, handle);
    assert_eq!(
        std::fs::read(&marker).unwrap(),
        b"second-drain-intercepted-real-child-reaped"
    );
    std::fs::remove_file(&marker).unwrap();
    let (notified, _) = wait_host_notification(&mut host);
    assert_eq!(notified, handle);
    assert_eq!(
        host.drain_output_reports(handle, &mut reports),
        Err(HostError::Failed)
    );
    assert_eq!(reports, expected);
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert!(host.try_recv_notification().is_none());
}

/// The full L1 series over a real `.vst3` binary:
/// `Scan` → `Instantiate` (spawn + handshake — the child-synthesized
/// descriptor field-matches the parent's pin) → `Initialize` →
/// `Activate` → `StartProcessing` → N stereo blocks through shm with
/// a `ParamValue` event → `SaveState`/`RestoreState` defined
/// `Err(Unsupported)` wire replies + `OpenGui`/`CloseGui` defined
/// refusals under the negotiated GUI mechanism gate →
/// `StopProcessing` → `Deactivate` → `Destroy` → clean child exit.
#[test]
#[ignore = "requires the workspace-built fixture cdylib and the `host`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_adapter_l1_full_series() {
    assert_fixture_present();

    // The `uid()` byte order is platform-dependent: Windows reverses
    // the first GUID fields; other platforms are big-endian. The
    // literal is a regression pin only — the real check is the
    // `vst3::uid(...)` byte derivation in `expected_id`.
    #[cfg(target_os = "windows")]
    assert_eq!(expected_id(), "3d2c1b5a5f4e7b6a8c9d0e1f2a3b4c5d");
    #[cfg(not(target_os = "windows"))]
    assert_eq!(expected_id(), "5a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d");

    let expected = expected_descriptor();
    let mut host = PluginHost::new();
    // `spec.args` stays empty and `lookahead_blocks`/`command_timeout`
    // keep their `OutOfProcessSpec::new` defaults (2 blocks / 10 s) —
    // wire v2's `run` takes no argv at all (plugin id/shm key ride the
    // `CreateInstance` payload; any argument is a usage reject).
    host.register_out_of_process(OutOfProcessSpec::new(expected, runner_program()))
        .unwrap();

    let HostReply::Scanned(descriptors) = host.execute(HostCommand::Scan).unwrap() else {
        panic!("unexpected reply");
    };
    // `Scan` is parent-side — it replays the composite's registered
    // descriptor surface, so this assert pins the registration, not
    // the child's scan. The field-equality proof against the child's
    // real `IPluginFactory` class scan rides `Instantiate`'s
    // handshake (`Descriptor::matches` against the spawned child's
    // `Scanned` wire reply) — the spawn below is where the two
    // independent sources actually have to agree.
    assert_eq!(descriptors, vec![expected]);

    let handle = instantiate(&mut host, expected.id);
    drive_to_processing(&mut host, handle);
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    // The defined L1 latency: lookahead_blocks (2) × activated
    // max_frames (512) — the pipeline depth the delivered-block check
    // below relies on.
    assert_eq!(host.latency_frames(handle), Some(1024));

    // `ParamValue` 0.25 → plain 0.25 gain (the fixture's normalized
    // and plain domains coincide). Delivered blocks are exactly
    // `0.25 ×` an earlier input (the lookahead pipeline); underruns
    // are defined pass-through (silence/last received) and every
    // call is `Ok(CONTINUE)`. The same `event_list` rides every
    // call, so a dropped submit re-lands the identical `ParamValue`
    // on the next call — resending is structural, no bounded-resend
    // window is needed (the fixture's gain law is a plain
    // overwrite, so resending one event is idempotent).
    let events = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.25).unwrap(),
        }),
    )];
    let event_list = EventList::new(&events, FRAMES_U32).unwrap();
    let mut inputs: Vec<f32> = Vec::new();
    let mut delivered = 0_u32;
    let mut substituted = 0_u32;
    let mut dropped_calls = 0_u32;
    for call in 0..32_u32 {
        let value = 0.2 + 0.01 * f32::from(u8::try_from(call % 16).unwrap() + 1);
        let left = vec![value; FRAMES];
        let right = vec![-value; FRAMES];
        let input = [&left[..], &right[..]];
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) = host_block(
            &mut host,
            handle,
            &input,
            &mut out_left,
            &mut out_right,
            event_list,
        );
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        if call < 2 {
            // `seq - lookahead` underflow — the first
            // `lookahead_blocks` (2) calls are defined silence, no
            // result could have completed yet (the `l1_proxy_e2e` /
            // `plugin_graph_e2e` precedent pin).
            assert!(out_left.iter().all(|&s| sample_eq(s, 0.0)));
            assert!(out_right.iter().all(|&s| sample_eq(s, 0.0)));
        } else if deltas.passthrough > 0 {
            // Substituted output — a dropped submit (`dropped > 0`)
            // or a result not yet landed replays `last_output`/
            // silence. Defined, but a stale replay satisfies
            // `assert_defined_channels`'s membership check without
            // fresh child work, so it is not delivery evidence.
            substituted += 1;
            if deltas.dropped > 0 {
                dropped_calls += 1;
            }
        } else {
            // Matched — the child's render of an earlier source call
            // reached this call. Underrun silence is already
            // classified as substituted, so an all-zero block here
            // is a child-side defect the membership check reports.
            assert_defined_channels(call, &inputs, &out_left, &out_right);
            delivered += 1;
        }
        inputs.push(value);
    }
    // The pipeline must actually deliver: the `l1_proxy_e2e` /
    // `plugin_graph_e2e` precedents pin `matched >= 16` of 30
    // eligible calls on exact `call−2` attribution. Only *matched*
    // calls count here (`passthrough == 0`) — a substituted replay
    // of `last_output` satisfies the membership check without fresh
    // child work, and counting it was the staleness gap Issue #768
    // audits. A real spawned adapter may pace slower than the
    // in-repo stub worker — 8 of 30 still proves sustained
    // delivery, not a one-off block.
    assert!(
        delivered >= 8,
        "the L1 pipeline barely delivered — {delivered} matched calls, {substituted} substituted ({dropped_calls} dropped)"
    );

    // `SaveState`/`RestoreState` ride the wire and come back as
    // defined `Err(Unsupported)` replies — the bridge never calls
    // the standard's state verbs (the fixture's `setState`/`getState`
    // stubs are no-ops; no fake round-trip is claimed).
    assert_eq!(
        host.execute(HostCommand::SaveState { handle }),
        Err(HostError::Unsupported)
    );
    assert_eq!(
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: vec![0xAA, 0xBB],
        }),
        Err(HostError::Unsupported)
    );
    // `OpenGui`/`CloseGui` follow the negotiated GUI mechanism
    // gate — the refusal vocabulary lives in `assert_gui_refusals`.
    assert_gui_refusals(&mut host, handle);

    // Clean teardown — the child exits 0 on the defined shutdown
    // path, so no `InstanceFailed` notification exists.
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.lifecycle_state(handle), None);
    assert!(host.try_recv_notification().is_none());
}

/// `kill_child` on the real-adapter child drives the documented
/// crash path unchanged: `Failed` convergence, exactly one
/// `InstanceFailed` notification, defined `Err(Failed)` rejections
/// and pass-through silence afterwards, no automatic restart, then
/// `Destroy` frees the slot.
#[test]
#[ignore = "requires the workspace-built fixture cdylib and the `host`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_adapter_l1_kill_reports_failed_once() {
    assert_fixture_present();

    let expected = expected_descriptor();
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(expected, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, expected.id);
    drive_to_processing(&mut host, handle);

    host.kill_child(handle).unwrap();
    wait_host_failed(&host, handle);

    let (notified, exit) = wait_host_notification(&mut host);
    assert_eq!(notified, handle);
    // A reaped status always carries something: Windows reports the
    // kill as an exit code, unix as a signal.
    assert!(
        exit.code.is_some() || exit.signal.is_some(),
        "notification carried no exit status"
    );
    // Exactly once — the queue is already drained.
    assert!(host.try_recv_notification().is_none());

    // Defined rejections on a `Failed` instance — and no automatic
    // restart: the state stays `Failed` and every command keeps
    // failing.
    assert_eq!(
        host.execute(HostCommand::Initialize { handle }),
        Err(HostError::Failed)
    );
    assert_eq!(
        host.execute(HostCommand::SaveState { handle }),
        Err(HostError::Failed)
    );
    assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));
    assert_eq!(
        host.execute(HostCommand::Scan),
        Ok(HostReply::Scanned(vec![expected]))
    );

    // `process` on the failed leg: `Ok(CONTINUE)` + silence — the
    // pass-through contract is unchanged.
    let in_left = [1.0_f32; FRAMES];
    let in_right = [-1.0_f32; FRAMES];
    let input = [&in_left[..], &in_right[..]];
    let mut out_left = [7.0_f32; FRAMES];
    let mut out_right = [7.0_f32; FRAMES];
    let (result, _deltas) = host_block(
        &mut host,
        handle,
        &input,
        &mut out_left,
        &mut out_right,
        EventList::empty(FRAMES_U32),
    );
    assert_eq!(result, Ok(ProcessResult::CONTINUE));
    assert!(out_left.iter().all(|&s| sample_eq(s, 0.0)));
    assert!(out_right.iter().all(|&s| sample_eq(s, 0.0)));

    // `Destroy` is the escape — `Ok`; the notification was exactly
    // once.
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.lifecycle_state(handle), None);
    assert!(host.try_recv_notification().is_none());
}

/// A `spec.program` that does not exist fails the spawn at
/// `Instantiate` with `SpawnFailed{cause: Spawn}` — the pre-Hello
/// path: no instance is minted, `Failed` is never reached, no
/// notification, no hang (the runner's missing-fixture `exit(1)`
/// converges the same way — both are pre-mint failures).
#[test]
#[ignore = "requires the `host`-feature build for the spec descriptor pin — `mise run test-l1-real-plugin` selects this test"]
fn real_adapter_l1_missing_runner_is_spawn_failed() {
    let expected = expected_descriptor();
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        expected,
        OsString::from("ruviform-plugin-vst3-l1-runner-definitely-missing"),
    ))
    .unwrap();

    assert!(matches!(
        host.execute(HostCommand::Instantiate {
            plugin_id: expected.id.to_owned(),
        }),
        Err(HostError::SpawnFailed {
            cause: FailureCause::Spawn,
            ..
        })
    ));
    // The route itself stays registered — only the spawn failed.
    assert_eq!(
        host.execute(HostCommand::Scan),
        Ok(HostReply::Scanned(vec![expected]))
    );
    assert!(host.try_recv_notification().is_none());
}
