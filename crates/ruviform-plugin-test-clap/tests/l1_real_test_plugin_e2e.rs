//! Real-test-plugin L1 end-to-end tests — this crate's own
//! `test_gain` CLAP cdylib served out-of-process by
//! `ruviform-plugin-test-clap-l1-runner` (Issue #630 L1 slice; oracle
//! `f0fccbd03243:docs/test-specs/issue-630-l1-runner.md`). Structural mirror of the
//! adapter's `tests/l1_real_adapter_e2e.rs`.
//!
//! Every test is `#[ignore]`-gated: they require the fixture cdylib
//! and the `l1-runner`-feature runner binary, which only
//! `mise run test-l1-real-plugin` builds deterministically before
//! selecting `--ignored`. The file-level `#![cfg(feature = "l1-runner")]`
//! keeps the file empty — and `env!("CARGO_BIN_EXE_*")` undefined —
//! without the feature, so `cargo test` default runs never see these
//! tests. Missing artifacts are `assert!` failures, never silent
//! skips.

#![cfg(feature = "l1-runner")]

mod note_dialect_contract;

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_media_core::{
    MediaDuration, MediaRange, MediaTime, MidiChannel, MidiController, MidiEvent, MidiGroup,
    MidiKind, MusicalTimeInfo, NoteKey, TimeBase, TransportStatus,
};
use ruviform_plugin_core::{
    Event, EventKind, EventList, FailureCause, GuiSize, HostError, HostInput, HostOutput,
    LifecycleState, ParamEvent, ParamFlags, ParamId, ParamInfoOwned, ParamQuantization, ParamValue,
    ParameterEnumerationStatus, ParentLease, PluginDescriptor, ProcessConfig, ProcessResult,
    TransportInfo, wire,
};
use ruviform_plugin_host::{
    ChildExit, DiagnosticQuery, HostCommand, HostNotification, HostReply, OutOfProcessSpec,
    PluginHandle, PluginHost, SpawnPhase,
};

/// This crate's cdylib file name —
/// `{DLL_PREFIX}ruviform_plugin_test_clap{DLL_SUFFIX}`. Local to the
/// test crate: the adapter's `fixture_lib_name()` is compile-time
/// fixed to the adapter fixture.
fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// The descriptor the child synthesizes from a real
/// `clap_plugin_factory` scan — the `OutOfProcessSpec` oracle must
/// field-match it (`id`/`name`/`vendor`/`version`/`features`,
/// order-preserving — `Descriptor::matches`, wire.rs). The parent
/// pins the fixture's known values as a const while the child
/// computes them from the actual binary — the handshake is two
/// independent sources agreeing, not the same scan on both sides
/// (`plugin.rs` `TestGainClapPlugin::get_descriptor`; `version` is the
/// fixture's declared `"0.0.0"`).
const EXPECTED: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-gain",
    name: "test_gain",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["audio-effect", "stereo"],
};

/// The `test_instrument` descriptor pin — same handshake rule as
/// [`EXPECTED`]: the parent pins the fixture's declared values while
/// the child synthesizes them from the real `clap_entry` scan
/// (`instrument.rs` `TestInstrumentClapPlugin::get_descriptor`).
const INSTRUMENT_EXPECTED: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-instrument",
    name: "test_instrument",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["instrument", "synthesizer", "stereo"],
};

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
/// `[0.0, 2.0]` (non-identity), so `ParamValue::new(0.25)` reaches the
/// plugin as a `0.5` gain multiplier — the CLAP side of the spec's
/// per-standard coefficient pin.
const EXPECTED_GAIN: f32 = 0.5;

/// The runner executable — same package, so `CARGO_BIN_EXE_*` names
/// it directly (defined only under `--features l1-runner`, which this
/// file's `#![cfg]` guarantees). A missing binary is an `assert!`
/// failure, never a silent skip.
fn runner_program() -> OsString {
    let path = PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-clap-l1-runner"));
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
    PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-clap-l1-runner"))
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
         `cargo build --features l1-runner`",
        path.display()
    );
}

fn config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap()
}

/// Bit-exact sample comparison — the shm path round-trips `f32` bit
/// patterns through `to_bits`/`from_bits` and the fixture gain (×0.5)
/// is exactly representable, so defined values compare equal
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
/// cannot show — rf#841 Residual). On the terminal failure the
/// retained record and the child's captured stderr are printed in
/// full — the Issue #207 diagnosis aid. Bound exhaustion is an
/// honest failure — the flake is never absorbed silently.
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
                // A pre-mint failure carries a retained diagnostics
                // record — print it so CI logs show the frozen
                // phase/cause/stderr at the failure point (Issue
                // #207 diagnosis aid; dumped only when this attempt
                // is terminal).
                if !signature || attempt == SPAWN_TIMEOUT_RETRIES {
                    match &query {
                        DiagnosticQuery::Found(record) => {
                            eprintln!("diagnostics record: {record:#?}");
                            eprintln!(
                                "child stderr (lossy): {}",
                                String::from_utf8_lossy(&record.stderr.bytes)
                            );
                        }
                        other => eprintln!("diagnostics query result: {other:?}"),
                    }
                }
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

/// One stereo block through `PluginHost::process` — the fixture
/// declares a single stereo port/bus pair, so both `HostInput` and
/// `HostOutput` carry two channels. The output channel list is
/// reborrowed locally (the `l1_proxy_e2e` `out_list` precedent —
/// `PlanarBufferViewMut` needs a fresh `&'a mut [&'a mut [f32]]`).
/// Returns the `ProcessResult` plus the leg's per-call counter
/// deltas so callers can classify the delivered block as matched
/// (`passthrough == 0`) or substituted (`passthrough > 0`).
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

/// One stereo block through `PluginHost::process` carrying a
/// transport snapshot — the instrument oracle's entry point. The
/// instrument ignores its input, so the input channels are silence.
fn host_block_transport(
    host: &mut PluginHost,
    handle: PluginHandle,
    out_left: &mut [f32],
    out_right: &mut [f32],
    events: EventList<'_>,
    transport: Option<TransportInfo>,
) -> (Result<ProcessResult, HostError>, LegDeltas) {
    let in_left = [0.0_f32; FRAMES];
    let in_right = [0.0_f32; FRAMES];
    let input = [&in_left[..], &in_right[..]];
    let input_view = PlanarBufferView::new(&input[..]).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut out_list = [&mut *out_left, &mut *out_right];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
    let mut outputs = [HostOutput(&mut output_view)];
    let counters = |h: &PluginHost| {
        h.audio_counters(handle)
            .map_or((0, 0), |c| (c.passthrough_submits, c.dropped_submits))
    };
    let before = counters(host);
    let result = host.process(handle, &inputs, &mut outputs, events, transport);
    let after = counters(host);
    (
        result,
        LegDeltas {
            passthrough: after.0 - before.0,
            dropped: after.1 - before.1,
        },
    )
}

/// Per-call L1 leg counter deltas observed around one `process` —
/// the delivered-block oracle's provenance record (shared by the
/// instrument and non-instrument `host_block*` helpers).
/// `passthrough_submits` increments when the leg substitutes
/// hold-last/silence output instead of a matched child block;
/// `dropped_submits` increments when this call's input block (audio
/// plus queued events) never reached the child at all — later
/// matched outputs then reflect a child state the test's event
/// script did not produce.
#[derive(Clone, Copy, Debug, Default)]
struct LegDeltas {
    /// `passthrough_submits` delta: `> 0` ⇒ substituted output.
    passthrough: u64,
    /// `dropped_submits` delta: `> 0` ⇒ this call's submit dropped.
    dropped: u64,
}

/// `lookahead_blocks` of the instrument route — `OutOfProcessSpec::
/// new` keeps the `SpawnSpec` default of 2, so a matched block
/// delivered at call `c` is the child's rendering of source block
/// `c - L1_LOOKAHEAD`.
const L1_LOOKAHEAD: u64 = 2;

/// rf#1132 note-lifecycle budget。12-call run は warmup 後 10 件の
/// opportunity `2..12` を測る。allowed deficit 6 は旧 `delivered >= 4` と
/// 同じ bound だが、判定は ad hoc な delivered 数ではなく budget coverage で述べる。
const NOTE_LIFECYCLE_MEASUREMENT_START: u32 = 2;
const NOTE_LIFECYCLE_MEASUREMENT_END: u32 = 12;
const NOTE_LIFECYCLE_ALLOWED_DEFICIT: u32 = 6;

/// Arrived blocks required after a landed note-off before a matched
/// tail block is assertable as exact silence. The fixture's release
/// is 2400 frames ≈ 4.7 blocks of [`FRAMES`]; once the note-off's own
/// block has rendered, four more arrived blocks complete it and a
/// fifth guarantees the whole block is silent — 6 keeps margin.
const RELEASE_ARRIVED_BLOCKS: u64 = 6;

/// Cap on note-off resends — each resend is one extra call carrying
/// the event; if none lands within the window the release oracle
/// reports an honest failure instead of looping forever.
const NOTE_OFF_RESEND_CALLS: u32 = 8;

/// Note-on retriggers in the attach note-off oracle. Blocks 0..=9
/// cover the note-off resend window, so every block whose output can
/// establish the attack carries the same frame-0 retrigger. This
/// keeps the setup valid when the L1 leg discards an accepted
/// block's late output: the child may have advanced silently, but
/// the next landed block retriggered the voice.
const NOTE_ON_RETRIGGER_CALLS: u32 = NOTE_OFF_RESEND_CALLS + 2;

/// Calls per transport phase in `transport_clicks` — 4 phases of
/// [`TRANSPORT_PHASE_CALLS`] calls each.
const TRANSPORT_PHASE_CALLS: u32 = 12;

/// Blocks the child actually rendered strictly inside `(a, b]` —
/// `drops[i]` is call `i`'s `dropped_submits` delta, so the span minus
/// its drops is the arrived-block count.
fn arrived_between(drops: &[u64], a: u64, b: u64) -> u64 {
    let lo = usize::try_from(a + 1).expect("call index fits usize");
    let hi = usize::try_from(b).expect("call index fits usize");
    (b - a) - drops[lo..=hi].iter().sum::<u64>()
}

/// Neutral MIDI event constructor for the instrument oracle —
/// channel-agnostic fixture, channel `0`, group `ZERO`.
fn midi_event(offset: u32, kind: MidiKind) -> Event {
    Event::new(
        offset,
        EventKind::Midi(MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind,
        }),
    )
}

fn note_on(offset: u32, key: u8, velocity: u32) -> Event {
    midi_event(
        offset,
        MidiKind::NoteOn {
            key: NoteKey::new(key).unwrap(),
            velocity,
        },
    )
}

fn note_off(offset: u32, key: u8) -> Event {
    midi_event(
        offset,
        MidiKind::NoteOff {
            key: NoteKey::new(key).unwrap(),
            velocity: 0,
        },
    )
}

fn cc(offset: u32, controller: u8, value: u32) -> Event {
    midi_event(
        offset,
        MidiKind::ControlChange {
            controller: MidiController::new(controller).unwrap(),
            value,
        },
    )
}

/// Playing transport at 120 BPM / ppqn 960 — a beat is 24 000 frames
/// at 48 kHz (25 frames per tick). `position_ticks` places the next
/// `ppqn` boundary `delta` ticks ahead → click frame `25 * delta`.
fn playing_transport(position_ticks: i64) -> TransportInfo {
    TransportInfo::new(
        TransportStatus::Playing,
        MediaTime::new(0, TimeBase::sample_rate(48_000).unwrap()),
    )
    .with_musical(MusicalTimeInfo {
        position_ticks,
        bar_start_tick: 0,
        bpm_milli: 120_000,
        ppqn: 960,
        sig_num: 4,
        sig_den: 4,
    })
}

/// Spawns the real child for `descriptor` and drives one instance
/// to `Processing` — the instrument tests' shared setup.
fn instrument_host() -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(INSTRUMENT_EXPECTED, runner_program()))
        .unwrap();
    let HostReply::Scanned(descriptors) = host.execute(HostCommand::Scan).unwrap() else {
        panic!("unexpected reply");
    };
    assert_eq!(descriptors, vec![INSTRUMENT_EXPECTED]);
    let handle = instantiate(&mut host, INSTRUMENT_EXPECTED.id);
    drive_to_processing(&mut host, handle);
    (host, handle)
}

#[test]
#[ignore = "requires test_gain and the L1 runner built by mise run test-l1-real-plugin"]
fn test_gain_static_snapshot() {
    assert_fixture_present();
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(EXPECTED, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, EXPECTED.id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let query = || HostCommand::GetParameterSnapshot { handle };
    let refresh = || HostCommand::ReenumerateParameters { handle };
    // The static `params()` surface cannot carry a quantization rule —
    // `ParamInfo` has no field for it, so the `ParamInfoOwned::from`
    // fallback reports `None` there while the authoritative
    // post-attach snapshot carries the ABI-reported rule (`IS_ENUM` →
    // `Enumerated`, no stepped/enum flag → `Continuous`).
    let expected_discovery = [
        ParamInfoOwned {
            id: ParamId(0),
            name: "Gain".into(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 2.0,
            default_value: 1.0,
            flags: ParamFlags::AUTOMATABLE,
            quantization: None,
        },
        ParamInfoOwned {
            id: ParamId(1),
            name: "ReadOnlyMeter".into(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 1.0,
            flags: ParamFlags::READONLY.union(ParamFlags::STEPPED),
            quantization: None,
        },
    ];
    let expected_snapshot = [
        ParamInfoOwned {
            id: ParamId(0),
            name: "Gain".into(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 2.0,
            default_value: 1.0,
            flags: ParamFlags::AUTOMATABLE,
            quantization: Some(ParamQuantization::Continuous),
        },
        ParamInfoOwned {
            id: ParamId(1),
            name: "ReadOnlyMeter".into(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 1.0,
            flags: ParamFlags::READONLY.union(ParamFlags::STEPPED),
            quantization: Some(ParamQuantization::Enumerated),
        },
    ];
    let discovery: Vec<_> = enumerate_test_gain_params()
        .iter()
        .map(ParamInfoOwned::from)
        .collect();
    assert_eq!(discovery, expected_discovery);
    for (command, revision) in [(query(), 1), (query(), 1), (refresh(), 2)] {
        let HostReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        } = host.execute(command).unwrap()
        else {
            panic!("expected current test_gain snapshot");
        };
        assert_eq!(snapshot.generation().get(), 1);
        assert_eq!(snapshot.enumeration_revision(), revision);
        assert_eq!(snapshot.params(), expected_snapshot);
    }
    let published = host.execute(query()).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    assert_eq!(host.execute(refresh()), Err(HostError::PluginFailed));
    assert_eq!(host.execute(query()).unwrap(), published);
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    let refreshed = host.execute(refresh()).unwrap();
    let HostReply::ParameterSnapshot {
        status: ParameterEnumerationStatus::Current(snapshot),
    } = &refreshed
    else {
        panic!("expected current test_gain snapshot");
    };
    assert_eq!(snapshot.generation().get(), 1);
    assert_eq!(snapshot.enumeration_revision(), 3);
    assert_eq!(snapshot.params(), expected_snapshot);
    assert_eq!(host.execute(query()).unwrap(), refreshed);
    host.execute(HostCommand::Destroy { handle }).unwrap();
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

/// Exercise the real child ABI loss snapshot after independently
/// observing one concrete block completion (no warmup/pass-through
/// output is mistaken for delivery).
#[test]
#[ignore = "requires the real ABI fixture and its L1 runner; run the test-l1-real-plugin lane"]
fn real_test_plugin_l1_event_loss_snapshot() {
    assert_fixture_present();
    let desc = EXPECTED;
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(desc, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, desc.id);
    drive_to_processing(&mut host, handle);
    assert_eq!(
        host.event_loss_stats(handle)
            .unwrap()
            .unwrap()
            .input_skipped,
        0
    );

    let valid = Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(0.25).unwrap(),
        }),
    );
    let foreign = Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(999),
            value: ParamValue::new(0.75).unwrap(),
        }),
    );
    let input = [0.5_f32; FRAMES];
    let mut left = [0.0; FRAMES];
    let mut right = [0.0; FRAMES];
    let mixed = [valid, foreign].repeat(20);
    for (events, expected_loss) in [(&[valid; 20][..], 0), (&mixed[..], 20)] {
        let counters = host.audio_counters(handle).unwrap();
        let list = EventList::new(events, FRAMES_U32).unwrap();
        let (result, deltas) = host_block(
            &mut host,
            handle,
            &[&input, &input],
            &mut left,
            &mut right,
            list,
        );
        assert_eq!(
            result.unwrap().status,
            ruviform_plugin_core::ProcessStatus::Continue
        );
        assert_eq!(deltas.dropped, 0);
        let until = Instant::now() + NOTIFY_TIMEOUT;
        loop {
            let after = host.audio_counters(handle).unwrap();
            if after.completed_blocks > counters.completed_blocks {
                assert_eq!(after.completed_blocks, counters.completed_blocks + 1);
                assert_eq!(
                    after.results_failed_observed,
                    counters.results_failed_observed
                );
                break;
            }
            assert!(
                Instant::now() < until,
                "no independent real child completion"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let stats = host.event_loss_stats(handle).unwrap().unwrap();
        assert_eq!(stats.input_skipped, expected_loss);
        assert_eq!(host.event_loss_stats(handle).unwrap(), Some(stats));
    }
    let before = host.audio_counters(handle).unwrap();
    let oversized = vec![valid; wire::WIRE_MAX_EVENTS as usize + 1];
    let (result, _) = host_block(
        &mut host,
        handle,
        &[&input, &input],
        &mut left,
        &mut right,
        EventList::new(&oversized, FRAMES_U32).unwrap(),
    );
    assert_eq!(result, Err(HostError::InvalidValue));
    assert_eq!(
        host.audio_counters(handle).unwrap().submitted_blocks,
        before.submitted_blocks
    );
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// The full L1 series over a real test-fixture `.clap` binary:
/// `Scan` → `Instantiate` (spawn + handshake — the child-synthesized
/// descriptor field-matches the parent's pin) → `Initialize` →
/// `Activate` → `StartProcessing` → N stereo blocks through shm
/// with a `ParamValue` event → `SaveState`/`RestoreState` defined
/// `Err(Unsupported)` wire replies + `OpenGui`/`CloseGui` defined
/// refusals under the negotiated GUI mechanism gate →
/// `StopProcessing` → `Deactivate` → `Destroy` → clean child exit.
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_full_series() {
    assert_fixture_present();

    let mut host = PluginHost::new();
    // `spec.args` stays empty and `lookahead_blocks`/`command_timeout`
    // keep their `OutOfProcessSpec::new` defaults (2 blocks / 10 s) —
    // wire v2's `run` takes no argv at all (plugin id/shm key ride the
    // `CreateInstance` payload; any argument is a usage reject).
    host.register_out_of_process(OutOfProcessSpec::new(EXPECTED, runner_program()))
        .unwrap();

    let HostReply::Scanned(descriptors) = host.execute(HostCommand::Scan).unwrap() else {
        panic!("unexpected reply");
    };
    // `Scan` is parent-side — it replays the composite's registered
    // descriptor surface, so this assert pins the registration, not
    // the child's scan. The field-equality proof against the child's
    // real `clap_plugin_factory` scan rides `Instantiate`'s
    // handshake (`Descriptor::matches` against the spawned child's
    // `Scanned` wire reply) — the spawn below is where the two
    // independent sources actually have to agree.
    assert_eq!(descriptors, vec![EXPECTED]);

    let handle = instantiate(&mut host, EXPECTED.id);
    drive_to_processing(&mut host, handle);
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    // The defined L1 latency: lookahead_blocks (2) × activated
    // max_frames (512) — the pipeline depth the delivered-block check
    // below relies on.
    assert_eq!(host.latency_frames(handle), Some(1024));

    // `ParamValue` 0.25 → plain 0.5 gain (the fixture's non-identity
    // `[0.0, 2.0]` plain domain). Delivered blocks are exactly
    // `0.5 ×` an earlier input (the lookahead pipeline); underruns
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
    // audits. A real spawned fixture may pace slower than the
    // in-repo stub worker — 8 of 30 still proves sustained
    // delivery, not a one-off block.
    assert!(
        delivered >= 8,
        "the L1 pipeline barely delivered — {delivered} matched calls, {substituted} substituted ({dropped_calls} dropped)"
    );

    // `SaveState`/`RestoreState` ride the wire and come back as
    // defined `Err(Unsupported)` replies — the bridge never calls
    // the standard's state verbs (the fixture declares no state
    // extension; no fake round-trip is claimed).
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

/// Issue #895: `dropped_submits` permanently attributes every drop
/// to its cause. An unpaced burst provably sheds submits on the
/// slot-busy arm (the #767 finding's persistent form), the two
/// cause counters sum back to the aggregate, and `chan_full` stays
/// at its defensive zero — a full submit channel implies every
/// slot busy while the channel capacity equals `depth`, so the
/// alternation gate intercepts first.
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_dropped_submits_attributes_causes() {
    assert_fixture_present();
    let (mut host, handle) = instrument_host();

    // Unpaced back-to-back calls: `depth = L1_LOOKAHEAD + 1 = 3`
    // slots fill with the first three submits, and no child
    // round-trip can complete inside the microsecond-scale burst —
    // every later call drops on the slot-busy arm.
    let in_left = [0.5_f32; FRAMES];
    let in_right = [0.5_f32; FRAMES];
    let input = [&in_left[..], &in_right[..]];
    let empty = EventList::empty(FRAMES_U32);
    for call in 0..24_u32 {
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        let (result, _deltas) = host_block(
            &mut host,
            handle,
            &input,
            &mut out_left,
            &mut out_right,
            empty,
        );
        assert_eq!(result, Ok(ProcessResult::CONTINUE), "call {call}");
    }

    let counters = host.audio_counters(handle).unwrap();
    assert!(
        counters.dropped_submits > 0,
        "the unpaced burst must shed submits — {counters:?}"
    );
    assert_eq!(
        counters.dropped_submits,
        counters.dropped_submits_slot_busy + counters.dropped_submits_chan_full,
        "the aggregate is exactly its two cause counters — {counters:?}"
    );
    // Every observed drop attributes to slot-busy — the #767
    // 60-run finding as a permanent pin; `chan_full` is the
    // defensive arm that must stay zero.
    assert_eq!(
        counters.dropped_submits_slot_busy, counters.dropped_submits,
        "every observed drop attributes to slot-busy — {counters:?}"
    );
    assert_eq!(counters.dropped_submits_chan_full, 0);
    assert_eq!(counters.results_dropped, 0);
    assert_eq!(counters.results_failed_observed, 0);

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// `kill_child` on the real-test-plugin child drives the documented
/// crash path unchanged: `Failed` convergence, exactly one
/// `InstanceFailed` notification, defined `Err(Failed)` rejections
/// and pass-through silence afterwards, no automatic restart, then
/// `Destroy` frees the slot.
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_kill_reports_failed_once() {
    assert_fixture_present();

    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(EXPECTED, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, EXPECTED.id);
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
        Ok(HostReply::Scanned(vec![EXPECTED]))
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
#[ignore = "requires the `l1-runner`-feature build for the spec descriptor pin — `mise run test-l1-real-plugin` selects this test"]
fn real_test_plugin_l1_missing_runner_is_spawn_failed() {
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        EXPECTED,
        OsString::from("ruviform-plugin-test-clap-l1-runner-definitely-missing"),
    ))
    .unwrap();

    assert!(matches!(
        host.execute(HostCommand::Instantiate {
            plugin_id: EXPECTED.id.to_owned(),
        }),
        Err(HostError::SpawnFailed {
            cause: FailureCause::Spawn,
            ..
        })
    ));
    // The route itself stays registered — only the spawn failed.
    assert_eq!(
        host.execute(HostCommand::Scan),
        Ok(HostReply::Scanned(vec![EXPECTED]))
    );
    assert!(host.try_recv_notification().is_none());
}

// ---------------------------------------------------------------------------
// test_instrument — real-ABI MIDI/transport oracle
// ---------------------------------------------------------------------------

/// `test_instrument` note lifecycle through the real ABI: a retriggered
/// note-on every block makes every delivered block bit-identical —
/// frame 0 is the triangle's `-1` extreme at full velocity/gain/volume,
/// both channels carry the same mono sample, and the output is
/// deterministic across calls (the L1 lookahead only delays delivery).
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_instrument_note_lifecycle() {
    assert_fixture_present();
    let (mut host, handle) = instrument_host();

    let events = [note_on(0, 69, u32::MAX)];
    let list = EventList::new(&events, FRAMES_U32).unwrap();
    let mut reference: Option<Vec<f32>> = None;
    let mut delivered = 0_u32;
    let mut submit_dropped = 0_u32;
    let mut missing = 0_u32;
    for call in 0..NOTE_LIFECYCLE_MEASUREMENT_END {
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) =
            host_block_transport(&mut host, handle, &mut out_left, &mut out_right, list, None);
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        // Substituted output replays an older `last_output` block —
        // defined, but not this call's child rendering, so the
        // content asserts and the delivered count apply to matched
        // blocks only (`passthrough_submits` delta == 0).
        if call < NOTE_LIFECYCLE_MEASUREMENT_START {
            assert!(
                deltas.passthrough > 0,
                "call {call}: warmup must be defined substitution, not delivery evidence"
            );
            continue;
        }
        if deltas.passthrough > 0 {
            if deltas.dropped > 0 {
                submit_dropped += 1;
            } else {
                missing += 1;
            }
            continue;
        }
        delivered += 1;
        // Frame 0: phase 0 → triangle −1 → −1 × vel 1 × gain 1 × vol 1.
        assert_eq!(
            out_left[0].to_bits(),
            (-1.0_f32).to_bits(),
            "call {call}: matched block must retrigger at frame 0 \
             (passthrough={} dropped={})",
            deltas.passthrough,
            deltas.dropped
        );
        // Dual mono — every output channel identical.
        assert_eq!(out_left, out_right);
        match &reference {
            None => reference = Some(out_left.clone()),
            Some(expected) => {
                assert_eq!(
                    &out_left, expected,
                    "call {call}: delivered blocks must be deterministic"
                );
            }
        }
    }
    let deficits = submit_dropped + missing;
    let opportunities = NOTE_LIFECYCLE_MEASUREMENT_END - NOTE_LIFECYCLE_MEASUREMENT_START;
    assert_eq!(
        delivered + deficits,
        opportunities,
        "every post-warmup opportunity must be classified exactly once"
    );
    let attribution = if missing > NOTE_LIFECYCLE_ALLOWED_DEFICIT {
        "starvation"
    } else if submit_dropped > 0 && missing == 0 {
        "backpressure"
    } else if missing > 0 && submit_dropped == 0 {
        "late discard"
    } else if missing > 0 || submit_dropped > 0 {
        "mixed"
    } else {
        "none"
    };
    assert!(
        deficits <= NOTE_LIFECYCLE_ALLOWED_DEFICIT,
        "delivery budget exceeded — window {NOTE_LIFECYCLE_MEASUREMENT_START}..\
             {NOTE_LIFECYCLE_MEASUREMENT_END}, delivered {delivered}/{opportunities}, \
             deficits {deficits}/{NOTE_LIFECYCLE_ALLOWED_DEFICIT} \
             (submit_dropped={submit_dropped}, missing={missing}, attribution={attribution})"
    );

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// `test_instrument` release oracle: note-ons for the first calls,
/// then the note-off — resent until one submit lands — then empty
/// blocks. The fixed 2400-frame release decays linearly to exact
/// silence. Substituted blocks (`passthrough_submits` delta > 0)
/// replay an older `last_output` and are defined but not assertable;
/// a matched block (`delta == 0`) is the child's rendering of source
/// call `call - L1_LOOKAHEAD` — `next_block` consumes a seq per
/// process call even when the submit drops, so seq space is call
/// space. A dropped submit loses its events with it, so a lone
/// note-off could silently never arrive and leave the voice
/// sustaining: the note-off is therefore resent — law-abiding, every
/// `NoteOff` re-arms the same release — until `dropped_submits`
/// reports a landing, bounded by `NOTE_OFF_RESEND_CALLS`; if none
/// lands the tail oracle fails honestly instead of looping.
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_instrument_note_off_releases_to_silence() {
    assert_fixture_present();
    let (mut host, handle) = instrument_host();

    let on = [note_on(0, 69, u32::MAX)];
    let on_list = EventList::new(&on, FRAMES_U32).unwrap();
    let off = [note_off(0, 69)];
    let off_list = EventList::new(&off, FRAMES_U32).unwrap();
    let empty = EventList::empty(FRAMES_U32);
    // 8 sounding blocks, then the note-off resend window (calls 8
    // through 8 + NOTE_OFF_RESEND_CALLS - 1), then empty blocks.
    // `drops[call]` records that call's `dropped_submits` delta so the
    // tail oracle can measure release progress in *arrived* blocks —
    // dropped submits stretch the release over more call seqs.
    let mut sounding = 0_u32;
    let mut tail_verified = 0_u32;
    let mut drops = [0_u64; 44];
    let mut off_pending = true;
    let mut off_landed: Option<u64> = None;
    for call in 0..44_u32 {
        let list = if call < 8 {
            on_list
        } else if off_pending && call < 8 + NOTE_OFF_RESEND_CALLS {
            off_list
        } else {
            empty
        };
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) =
            host_block_transport(&mut host, handle, &mut out_left, &mut out_right, list, None);
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        drops[call as usize] = deltas.dropped;
        if off_pending && (8..8 + NOTE_OFF_RESEND_CALLS).contains(&call) && deltas.dropped == 0 {
            off_landed = Some(u64::from(call));
            off_pending = false;
        }
        // Calls 4..=8: every deliverable block is a retrigger — a
        // matched source is a note-on call, and a substituted replay
        // can only echo an earlier on-phase `last_output` — so any
        // non-zero block here must retrigger at frame 0.
        if (4..=8).contains(&call) && !out_left.iter().all(|&s| s == 0.0) {
            assert_eq!(
                out_left[0].to_bits(),
                (-1.0_f32).to_bits(),
                "call {call}: sounding block must retrigger at frame 0                  (passthrough={} dropped={})",
                deltas.passthrough,
                deltas.dropped
            );
            sounding += 1;
        }
        // Substituted output replays `last_output` — defined, but a
        // stale block crossing the release boundary, so no content
        // assert applies below.
        if deltas.passthrough > 0 {
            continue;
        }
        // Calls 36..=43, matched only: source call is 34..=41 — many
        // blocks past the note-off. The release is complete only in
        // rendered space: the note-off must have landed and enough
        // submits after it must have arrived for the 2400-frame
        // release to finish, so the tail asserts matched blocks with
        // `arrived_between >= RELEASE_ARRIVED_BLOCKS`.
        if (36..=43).contains(&call) {
            let Some(landed) = off_landed else {
                continue;
            };
            let Some(source) = u64::from(call).checked_sub(L1_LOOKAHEAD) else {
                continue;
            };
            if source <= landed {
                continue;
            }
            if arrived_between(&drops, landed, source) < RELEASE_ARRIVED_BLOCKS {
                continue; // release still decaying in rendered space
            }
            let bad = out_left
                .iter()
                .position(|&s| s != 0.0)
                .unwrap_or(usize::MAX);
            assert!(
                bad == usize::MAX && out_right.iter().all(|&s| s == 0.0),
                "call {call}: release tail must be exact silence,                  first nonzero at {bad}: {:?}                  (dropped={} off_landed={landed} arrived={})",
                &out_left[bad.min(FRAMES - 1)..(bad + 4).min(FRAMES)],
                deltas.dropped,
                arrived_between(&drops, landed, source)
            );
            tail_verified += 1;
        }
    }
    assert!(sounding >= 2, "the note never sounded through the ABI");
    assert!(
        tail_verified >= 2,
        "release tail never verified — note-off landed at {off_landed:?}"
    );
    // A Failed child emits defined silence that classifies as
    // "matched" (`passthrough_submits` never moves on the early
    // return), so the release-tail oracle needs the same explicit
    // liveness proof the attach-path twins carry. The settle sleep
    // covers the driver's ~200µs exit-poll convergence.
    thread::sleep(Duration::from_millis(5));
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing),
        "the plugin instance must still be Processing — a Failed \
         child emits defined silence indistinguishable from \
         matched output"
    );

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// `test_instrument` controller oracle: CC7 = 0 silences voices; CC7 =
/// max restores full level. The note-on offset gates the voice start —
/// frames before the offset are silent, the offset frame itself
/// sounds (block-boundary law through the real ABI).
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_instrument_cc_and_offset_gating() {
    assert_fixture_present();
    let (mut host, handle) = instrument_host();

    // Phase 1: note-on at offset 100 + CC7 volume 0 → silence.
    let muted = [cc(0, 7, 0), note_on(100, 69, u32::MAX)];
    let muted_list = EventList::new(&muted, FRAMES_U32).unwrap();
    // Phase 2: same note-on, CC7 max → offset gating visible.
    let full = [cc(0, 7, u32::MAX), note_on(100, 69, u32::MAX)];
    let full_list = EventList::new(&full, FRAMES_U32).unwrap();

    // Phase 1 (calls 0..8): note-on at offset 100 + CC7 volume 0 →
    // silence. Phase 2 (calls 8..22): same note-on, CC7 max → offset
    // gating visible. Every call resends the full event set, so a
    // dropped submit only delays convergence — matched blocks
    // (`passthrough_submits` delta == 0) render source call
    // `call - L1_LOOKAHEAD` exactly, so every matched block's phase
    // is known: muted sources must be silent, full sources must
    // retrigger at offset 100. Substituted blocks replay
    // `last_output` and are skipped for content asserts. The run is
    // extended past the old 16-call window so the `verified` gate
    // keeps a comfortable matched-sample count under substitution.
    let mut verified = 0_u32;
    let mut reference: Option<Vec<f32>> = None;
    for call in 0..22_u32 {
        let list = if call < 8 { muted_list } else { full_list };
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) =
            host_block_transport(&mut host, handle, &mut out_left, &mut out_right, list, None);
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        // Substituted output replays `last_output` — defined, but not
        // this call's child rendering, so no content assert applies.
        if deltas.passthrough > 0 {
            continue;
        }
        let Some(source) = u64::from(call).checked_sub(L1_LOOKAHEAD) else {
            continue;
        };
        if source < 8 {
            // Muted-phase source: every landed block up to it carried
            // CC7 = 0, so the child state at render time is muted —
            // the block must be exact silence (`-0.0` satisfies
            // `== 0.0`; any real signal fails).
            assert!(
                out_left.iter().all(|&s| s == 0.0) && out_right.iter().all(|&s| s == 0.0),
                "call {call} source {source}: CC7=0 must silence \
                 (dropped={})",
                deltas.dropped
            );
            continue;
        }
        // Full-phase source: the block itself carries CC7 max + the
        // offset-100 note-on, so the child state at render time is
        // unambiguous regardless of earlier drops. The voice is
        // stateful: retriggered at offset 100 every block, it
        // sustains into the next block's frames 0..100 — so the
        // oracle pins the retrigger frame itself (`-1` extreme)
        // and bit-identical post-offset segments across matched
        // blocks (frames 100..511 restart from phase 0 each block).
        assert_eq!(
            out_left[100].to_bits(),
            (-1.0_f32).to_bits(),
            "call {call} source {source}: offset frame sounds \
             (dropped={})",
            deltas.dropped
        );
        assert_eq!(out_left, out_right);
        match &reference {
            None => reference = Some(out_left[100..].to_vec()),
            Some(expected) => assert_eq!(
                &out_left[100..],
                expected.as_slice(),
                "call {call}: post-offset segment must be deterministic"
            ),
        }
        verified += 1;
    }
    assert!(verified >= 2, "the full-volume phase never delivered");

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// `test_instrument` transport oracle: a playing snapshot with
/// musical timing clicks at the `ppqn` boundary inside the block —
/// `position_ticks = 956` puts the next boundary 4 ticks ahead →
/// frame `4 × 25 = 100`, impulse `0.5`. Stopped transport is silent;
/// a seek (position jump) moves the click; an active loop range does
/// not disturb the per-block derivation (the fixture holds no loop
/// state — chase/loop ride the delivered snapshot).
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_instrument_transport_clicks() {
    assert_fixture_present();
    let (mut host, handle) = instrument_host();

    let empty = EventList::empty(FRAMES_U32);
    // pos 956 → boundary at tick 960 → delta 4 ticks → frame 100.
    let click_at_100 = playing_transport(956);
    // pos 940 → delta 20 ticks → frame 500.
    let click_at_500 = playing_transport(940);
    // pos 950 → delta 10 ticks → frame 250 — deliberately distinct
    // from the other phases' click frames so a stale pass-through
    // replay of an earlier click block cannot satisfy this phase.
    let looped = playing_transport(950).with_loop_range(MediaRange::new(
        MediaTime::new(0, TimeBase::sample_rate(48_000).unwrap()),
        MediaDuration::new(48_000, TimeBase::sample_rate(48_000).unwrap()),
    ));
    let stopped = TransportInfo::new(
        TransportStatus::Stopped,
        MediaTime::new(0, TimeBase::sample_rate(48_000).unwrap()),
    )
    .with_musical(MusicalTimeInfo {
        position_ticks: 956,
        bar_start_tick: 0,
        bpm_milli: 120_000,
        ppqn: 960,
        sig_num: 4,
        sig_den: 4,
    });

    // Phases of 12 calls each: stopped → click@100 → seek click@500 →
    // looped click@250. A matched block (`passthrough_submits` delta
    // == 0) is the child's rendering of source call
    // `call - L1_LOOKAHEAD` exactly, so every matched block's source
    // phase is known — each phase asserts on the source's own click
    // (or silence for the stopped phase) with no transition windows.
    // Substituted blocks replay `last_output` — under load an
    // arbitrarily old block, including a previous phase's click — so
    // they carry no content assert. The transport snapshot rides its
    // submit, so a matched block's source phase is exact; every call
    // resends the snapshot, so dropped submits only delay
    // convergence. The run is extended past the old 32-call window so
    // the `verified` gate keeps a comfortable matched-sample count
    // under substitution.
    let phase_transports = [stopped, click_at_100, click_at_500, looped];
    let click_frames = [100_usize, 500, 250]; // source phases 1..=3
    let mut verified = [0_u32; 4];
    for call in 0..4 * TRANSPORT_PHASE_CALLS {
        let transport = Some(phase_transports[(call / TRANSPORT_PHASE_CALLS) as usize]);
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) = host_block_transport(
            &mut host,
            handle,
            &mut out_left,
            &mut out_right,
            empty,
            transport,
        );
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        // Substituted output replays `last_output` — defined, but not
        // this call's child rendering, so no content assert applies.
        if deltas.passthrough > 0 {
            continue;
        }
        let Some(source) = u64::from(call).checked_sub(L1_LOOKAHEAD) else {
            continue;
        };
        let source_phase = usize::try_from(source / u64::from(TRANSPORT_PHASE_CALLS))
            .expect("phase index fits usize");
        let all_zero = out_left.iter().all(|&s| s == 0.0) && out_right.iter().all(|&s| s == 0.0);
        if source_phase == 0 {
            // Stopped-transport source: no voice was ever triggered,
            // so the matched block must be exact silence.
            assert!(
                all_zero,
                "call {call} source {source}: stopped transport must be silent \
                 (dropped={})",
                deltas.dropped
            );
            continue;
        }
        let frame = click_frames[source_phase - 1];
        // A matched playing-transport block always carries its click —
        // an all-zero block here is a child-side defect, not an
        // underrun, and fails honestly.
        assert_eq!(
            out_left[frame].to_bits(),
            0.5_f32.to_bits(),
            "call {call} source {source}: click impulse at frame {frame} \
             (dropped={})",
            deltas.dropped
        );
        assert!(
            out_left
                .iter()
                .enumerate()
                .all(|(i, &s)| i == frame || s == 0.0),
            "call {call} source {source}: click block must be silent outside frame {frame}"
        );
        assert_eq!(out_left, out_right);
        verified[source_phase] += 1;
    }
    assert!(
        verified[1..].iter().all(|&n| n >= 2),
        "click phases barely delivered — {verified:?}"
    );

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

// ---------------------------------------------------------------------------
// attach() runtime-integration leg — the Issue #628 deferred slice owned
// by Issue #630: the audio-test runtime's scripted MIDI backend
// (`MidiFeed` → `MockPort` → production `MidiInput`) drives the
// production `InputTx::pump` → node `InputStage` → `PluginNode` →
// `GraphRuntime` → L1 endpoint path into the real fixture ABI. This is
// the first leg that combines an out-of-process plugin, the bridge
// `attach()` input surface and the typed graph runtime — in-process
// real plugins cannot attach (`create_sendable` is `None` for the
// `!Send` bridge instances, so `prepare_endpoint` only succeeds on the
// L1 route).
// ---------------------------------------------------------------------------

mod attach_integration {
    use super::{
        FRAMES, FRAMES_U32, L1_LOOKAHEAD, LegDeltas, NOTE_OFF_RESEND_CALLS,
        NOTE_ON_RETRIGGER_CALLS, RELEASE_ARRIVED_BLOCKS, arrived_between, assert_fixture_present,
        config, instrument_host,
    };
    use ruviform_audio::typed::{
        Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphRuntime, RtRuntime,
    };
    use ruviform_audio_core::midi_input::mock::{MockBackend, MockPort};
    use ruviform_audio_core::midi_input::{
        MidiInput, MidiInputInfo, MidiInputPort, MidiPortCapabilities, MidiPortOrigin,
    };
    use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
    use ruviform_audio_plugin_bridge::{
        AttachConfig, InputConfig, InputTx, NodeReport, PluginNodeControl, PluginNodeFactory,
        ScheduledControlGroup, attach,
    };
    use ruviform_audio_test::backend::MidiFeed;
    use ruviform_audio_test::midi::{MidiCue, MidiScenario};
    use ruviform_graph::{
        Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity,
        NodeDef, NodeKind, PortDef, PortFormat, PortId, PortRef, Validator,
    };
    use std::fmt::Write as _;
    use std::sync::Arc;

    use ruviform_media_core::{
        AppliedReceipt, ApplyStatus, BeatPosition, ClockAnchor, ClockDomainId, ClockEpochId,
        DeliveryPolicy, EngineFrame, MediaDuration, MediaRange, MediaTime, MidiChannel,
        MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue, NoteKey, PlanGeneration, Ppqn,
        ScheduleBudget, ScheduleCorrelationToken, TempoEvent, TempoMapBuilder, TempoMapRevision,
        TimeBase, TimestampProvenance, TransportCommand, TransportPlanBuilder,
    };
    use ruviform_plugin_core::LifecycleState;
    use ruviform_plugin_core::{BusDescriptor, BusDirection, BusRole, EventKind};
    use ruviform_plugin_host::{EndpointBounds, PluginHandle, PluginHost};
    use ruviform_rt::RtContext;

    /// The fixture declares one stereo main port pair (audio in +
    /// audio out) — the consumer-declared bus table `attach` maps
    /// onto typed graph ports (L1 reports `BusReport::Unavailable`,
    /// so the declared table is the only checked surface).
    const BUSES: [BusDescriptor; 2] = [
        BusDescriptor {
            direction: BusDirection::Input,
            layout: ChannelLayout::Stereo,
            name: "In",
            role: BusRole::Main,
            enabled: true,
        },
        BusDescriptor {
            direction: BusDirection::Output,
            layout: ChannelLayout::Stereo,
            name: "Out",
            role: BusRole::Main,
            enabled: true,
        },
    ];

    /// The scripted backend's stamp domain — arbitrary but fixed; the
    /// published anchor maps it onto engine frame 0.
    const MIDI_DOMAIN: ClockDomainId = ClockDomainId::new(7);

    /// One attach leg block — equals the activated `max_frames`, so
    /// each `rt.process` is exactly one physical plugin call.
    const BLOCK: usize = FRAMES;

    fn frame_base() -> TimeBase {
        TimeBase::sample_rate(48_000).unwrap()
    }

    fn fmt() -> AudioFormat {
        AudioFormat {
            sample_rate: SampleRate::new(48_000).unwrap(),
            layout: ChannelLayout::Stereo,
            sample_format: SampleFormat::F32,
        }
    }

    fn port(direction: Direction, format: PortFormat) -> PortDef {
        PortDef {
            direction,
            role: ruviform_graph::PortRole::Main,
            format,
            multiplicity: Multiplicity::unbounded(0),
            capabilities: Vec::new(),
            availability: Availability::Always,
            activation: Activation::Enabled,
        }
    }

    /// `attach` config: the fixture's activated `ProcessConfig`
    /// (48 kHz, 1..=512 frames), stereo bounds covering both buses,
    /// and the opt-in live-MIDI input leg.
    fn attach_config() -> AttachConfig {
        AttachConfig {
            buses: BUSES.to_vec(),
            port_format: fmt(),
            bounds: EndpointBounds {
                max_frames: FRAMES_U32,
                channels: 2,
            },
            process_config: config(),
            frame_base: frame_base(),
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::default(),
            input: Some(InputConfig::new(64)),
        }
    }

    /// Identity anchor: stamp 0 in `frame_base` ticks on `MIDI_DOMAIN`
    /// == engine frame 0 of epoch 0 — the epoch `attach` mints the
    /// node's scheduler with. Cue positions are already frame ticks,
    /// so `map_stamp_to_frame` reduces to identity and the expected
    /// PCM offsets are computed independently of the mapping.
    fn anchor() -> ClockAnchor {
        ClockAnchor {
            domain: MIDI_DOMAIN,
            stamp_ticks: 0,
            stamp_base: frame_base(),
            frame: EngineFrame::new(ClockEpochId::new(0), 0),
            calibration: TimestampProvenance::Carried,
        }
    }

    /// The attached rig: L1-hosted `test_instrument` inside a
    /// Source → plugin → Sink typed graph, plus the non-RT halves the
    /// driver pumps per block.
    struct AttachRig {
        host: PluginHost,
        handle: PluginHandle,
        _runtime: GraphRuntime,
        rt: RtRuntime,
        control: PluginNodeControl,
        input_tx: InputTx,
        src_out: PortId,
        sink_in: PortId,
    }

    /// Spawns the real child, drives `test_instrument` to `Processing`,
    /// `attach`es it with the MIDI input leg, and compiles the graph.
    fn build_rig() -> AttachRig {
        assert_fixture_present();
        let (host, handle) = instrument_host();
        build_attached_rig(host, handle, &attach_config())
    }

    fn build_attached_rig(
        mut host: PluginHost,
        handle: PluginHandle,
        cfg: &AttachConfig,
    ) -> AttachRig {
        let attached = attach(&mut host, handle, cfg).expect("attach");
        // Real-time PCM is not an offline-render attestation.
        assert_eq!(
            attached.node.offline_support(),
            ruviform_audio::typed::OfflineRenderSupport::Unknown
        );
        let input_tx = attached.input_tx.expect("input leg enabled");

        let mut b = GraphBuilder::new();
        let (src, sp) = b.add_node(&NodeDef {
            kind: NodeKind::Source,
            ports: vec![port(Direction::Output, PortFormat::Audio(fmt()))],
        });
        let (proc, pp) = b.add_node(&NodeDef {
            kind: NodeKind::Processor,
            ports: attached.ports.clone(),
        });
        let (sink, kp) = b.add_node(&NodeDef {
            kind: NodeKind::Sink,
            ports: vec![port(Direction::Input, PortFormat::Audio(fmt()))],
        });
        for (from_node, from_port, to_node, to_port) in
            [(src, sp[0], proc, pp[0]), (proc, pp[1], sink, kp[0])]
        {
            b.connect(&ConnDef {
                from: PortRef {
                    node: from_node,
                    port: from_port,
                },
                to: PortRef {
                    node: to_node,
                    port: to_port,
                },
                delay: EdgeDelay::Zero,
                channel_map: None,
            });
        }
        let g = Validator::validate(&b.build()).expect("graph validates");

        let compiler_config = CompilerConfig {
            max_frames: usize::try_from(cfg.bounds.max_frames).unwrap(),
            alignment: DEFAULT_ALIGNMENT,
            max_slots: 64,
            max_channels: 8,
            max_delay_lines: 16,
            max_delay_frames: 4096,
            max_processors: 16,
        };
        let mut factory = PluginNodeFactory::new();
        factory.insert(proc, attached.node);
        let (mut runtime, rt) = GraphRuntime::new(&compiler_config, 8, 8);
        let compiled = Compiler::new(compiler_config)
            .compile(
                &g,
                &mut factory,
                runtime.registry(),
                runtime.allocator(),
                runtime.generation() + 1,
            )
            .expect("compiles");
        runtime.publish(compiled).expect("publish");
        AttachRig {
            host,
            handle,
            _runtime: runtime,
            rt,
            control: attached.control,
            input_tx,
            src_out: sp[0],
            sink_in: kp[0],
        }
    }

    /// Scripted MIDI leg: `MidiScenario` cues → `MidiFeed` →
    /// `MockPort` subscription opened through the production
    /// `MidiPort`/`MidiInput` traits — the same surface
    /// `pipeline_midi.rs` exercises, here feeding `InputTx::pump`
    /// instead of the leg's own `InputStage`.
    struct MidiDriver {
        port: MockPort,
        input: Box<dyn MidiInput>,
        feed: MidiFeed,
    }

    impl MidiDriver {
        fn open(cues: Vec<MidiCue>) -> Self {
            let mut backend = MockBackend::new();
            let port = backend.add_port(MidiInputInfo::new(
                "attach-midi-0".to_owned(),
                "Attach MIDI".to_owned(),
                MidiPortOrigin::Internal,
                MidiPortCapabilities::stamped(false, MIDI_DOMAIN),
            ));
            let input = port.open().expect("mock port open");
            let scenario = MidiScenario::new(frame_base(), cues);
            let feed = MidiFeed::new(&scenario, MIDI_DOMAIN);
            Self { port, input, feed }
        }
    }

    fn note_on(key: u8) -> MidiEvent {
        MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(key).unwrap(),
                velocity: MidiValue::from_u7(127),
            },
        }
    }

    fn note_off(key: u8) -> MidiEvent {
        MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOff {
                key: NoteKey::new(key).unwrap(),
                velocity: 0,
            },
        }
    }

    fn cc(controller: u8, value: u8) -> MidiEvent {
        MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::ControlChange {
                controller: MidiController::new(controller).unwrap(),
                value: MidiValue::from_u7(value),
            },
        }
    }

    fn cue(ticks: i64, seq: u64, event: MidiEvent) -> MidiCue {
        MidiCue {
            position: MediaTime::new(ticks, frame_base()),
            source_sequence: seq,
            event,
        }
    }

    /// Zero input into the graph's source port (the instrument
    /// ignores it — the bus exists because the fixture declares a
    /// stereo pair).
    /// Zero input for one variable-length block. The transport oracle
    /// uses 480 frames so 150 BPM / PPQN 480 advances by an exact
    /// integer tick count at every block-start snapshot.
    fn feed_source_frames(rt: &mut RtRuntime, port: PortId, frames: usize) {
        let zeros = vec![0.0f32; frames];
        let mut slot = rt.input_writer(port, frames).expect("input bound");
        for ch in 0..2 {
            let plane = slot.data.channel_mut(ch).expect("channel");
            plane[..frames].copy_from_slice(&zeros);
        }
    }

    /// Drains the sink's input boundary slot — `frames_valid`
    /// samples per channel, exactly what this callback delivered.
    fn drain_sink(rt: &mut RtRuntime, port: PortId) -> Vec<Vec<f32>> {
        let view = rt.output_reader(port).expect("output bound");
        let frames = view.frames_valid as usize;
        (0..usize::from(view.channels))
            .map(|ch| view.data.channel(ch).expect("channel")[..frames].to_vec())
            .collect()
    }

    /// One leg block: feed cues due inside `[cursor, cursor+BLOCK)`
    /// into the port, pump the production `InputTx` into the node's
    /// handoff channel, drive the graph, drain the sink PCM.
    ///
    /// The L1 data plane is asynchronous — `rt.process` submits a
    /// block and drains whatever results have landed (the defined
    /// `lookahead_blocks` latency plus child scheduling). The e2e
    /// precedent paces each call ~5 ms so the out-of-process child
    /// keeps up; back-to-back calls overflow the slot depth and every
    /// submit drops to pass-through silence. The first calls get a
    /// wider window: the child's first `process` round-trip can
    /// exceed the lookahead span, and a result observed after its
    /// `expected` seq is *discarded* as stale — losing call 0's
    /// output entirely rather than merely delaying it.
    fn pump_block(
        rig: &mut AttachRig,
        midi: &mut MidiDriver,
        block_index: u64,
    ) -> (Vec<Vec<f32>>, LegDeltas) {
        pump_block_frames(rig, midi, block_index, BLOCK)
    }

    /// Variable-length variant of [`pump_block`]. `frames` stays within
    /// the activated `1..=512` contract; the L1 wire block capacity is
    /// unchanged and only the valid-frame count differs.
    fn pump_block_frames(
        rig: &mut AttachRig,
        midi: &mut MidiDriver,
        block_index: u64,
        frames: usize,
    ) -> (Vec<Vec<f32>>, LegDeltas) {
        let upto = (block_index + 1) * frames as u64 - 1;
        midi.feed.pump_into_port(&midi.port, upto);
        rig.input_tx.pump(&mut *midi.input).expect("input pump");
        feed_source_frames(&mut rig.rt, rig.src_out, frames);
        let pace_ms = if block_index < 4 { 25 } else { 5 };
        std::thread::sleep(std::time::Duration::from_millis(pace_ms));
        let counters = |h: &PluginHost| {
            h.audio_counters(rig.handle)
                .map_or((0, 0), |c| (c.passthrough_submits, c.dropped_submits))
        };
        let before = counters(&rig.host);
        rig.rt.process(frames, &RtContext::mint()).expect("process");
        let after = counters(&rig.host);
        (
            drain_sink(&mut rig.rt, rig.sink_in),
            LegDeltas {
                passthrough: after.0 - before.0,
                dropped: after.1 - before.1,
            },
        )
    }

    /// A failed child converges the endpoint to defined silence that
    /// the `passthrough_submits` oracle reads as "matched" — the
    /// lifecycle state is the attach leg's only honest liveness
    /// proof, asserted after every run.
    fn assert_liveness(rig: &AttachRig) {
        assert_eq!(
            rig.host.lifecycle_state(rig.handle),
            Some(LifecycleState::Processing),
            "the plugin instance must still be Processing — a Failed \
             child emits defined silence indistinguishable from \
             matched output"
        );
    }

    fn is_silent(block: &[Vec<f32>]) -> bool {
        block.iter().all(|ch| ch.iter().all(|&s| s == 0.0))
    }

    /// A `NoteOn` stamped at frame 100 reaches the fixture at call
    /// offset 100 — the voice's frame 0 (`-1.0` at full velocity)
    /// lands at PCM sample 100 of the delivered block, with exact
    /// silence before it. This pins the whole chain: scenario stamp →
    /// `MidiFeed`/`MockPort` → `InputTx` → node `InputStage` anchor
    /// mapping → `PluginNode` event merge → L1 wire record → CLAP
    /// `clap_event_input` → fixture voice start → sink PCM.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_midi_note_on_lands_at_stamped_frame_offset() {
        assert_fixture_present();
        let mut rig = build_rig();
        rig.control
            .set_clock_anchor(Some(anchor()))
            .expect("anchor");
        let mut midi = MidiDriver::open(vec![cue(100, 0, note_on(69))]);

        let mut drained: Vec<Vec<Vec<f32>>> = Vec::new();
        let mut deltas = Vec::new();
        for i in 0..10_u64 {
            let (block, d) = pump_block(&mut rig, &mut midi, i);
            drained.push(block);
            deltas.push(d);
        }

        // The stamped attack is the oracle: the first sounding
        // delivered block must carry 100 silent frames then the
        // voice's frame-0 `-1.0` — a whole-block-early or -late
        // delivery, an offset-0 stamp, or a pass-through replay of
        // unrelated audio cannot produce that shape. The L1
        // lookahead only delays which drained index carries it.
        let sounding = drained
            .iter()
            .position(|b| !is_silent(b))
            .expect("the note must sound through the attach path");
        for (i, block) in drained[..sounding].iter().enumerate() {
            assert!(
                is_silent(block),
                "block {i} must be silent before first delivery"
            );
        }
        let block = &drained[sounding];
        let left = &block[0];
        let right = &block[1];
        assert!(
            left[..100].iter().all(|&s| s == 0.0),
            "voice must not start before the stamped offset — first samples: {:?}",
            &left[..left.len().min(104)]
        );
        assert_eq!(
            left[100].to_bits(),
            (-1.0_f32).to_bits(),
            "voice frame 0 = triangle -1 at full velocity/gain/volume"
        );
        assert_eq!(left, right, "dual mono");
        // The voice keeps sounding — sustained *matched* delivery,
        // not a one-off block or a `last_output` replay chain.
        let sustained = (sounding..drained.len())
            .filter(|&i| !is_silent(&drained[i]) && deltas[i].passthrough == 0)
            .count();
        assert!(
            sustained >= 2,
            "sustained matched delivery expected after the first sounding block"
        );

        // The input leg really carried the event: one stamp mapped,
        // one emitted into a delivered block list, nothing late,
        // rejected, anchor-missed, or capacity/backend-dropped.
        let input = rig.control.snapshot().input;
        assert_eq!(input.mapped, 1, "the note-on stamp must map");
        assert_eq!(input.delivered, 1, "the note-on must reach a block");
        assert_liveness(&rig);
        assert_eq!(input.late, 0);
        assert_eq!(input.rejected, 0);
        assert_eq!(input.anchor_rejected, 0);
        assert_eq!(input.dropped_capacity, 0);
        assert_eq!(input.dropped_backend, 0);
    }

    /// `NoteOff` traverses the same attach leg. A dropped L1 submit
    /// loses the block's staged events with it, so a single note-off
    /// cue could silently never reach the child and leave the voice
    /// sustaining — the fixture law re-arms the same 2400-frame
    /// release on every `NoteOff`, so the cue is resent once per
    /// block over `NOTE_OFF_RESEND_CALLS` blocks (bounded: the last
    /// *landed* resend starts the final release, and the tail oracle
    /// fails honestly if none lands). Substituted blocks
    /// (`passthrough_submits` delta > 0) replay `last_output` and are
    /// skipped; matched blocks render source call
    /// `block_index - L1_LOOKAHEAD` and the tail asserts only once
    /// enough submits after the landed note-off have arrived for the
    /// release to complete in rendered space.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_midi_note_off_releases_to_silence() {
        assert_fixture_present();
        let mut rig = build_rig();
        rig.control
            .set_clock_anchor(Some(anchor()))
            .expect("anchor");
        // Retrigger note-on at every block start through the note-off
        // window. A single note-on is not a valid onset oracle here: an
        // accepted but undelivered first render still advances the voice,
        // so the first later matched block can start mid-wave under the
        // defined L1 pass-through contract. The note-off cues stay after
        // the retrigger inside blocks 2..=9, so the final landed note-off
        // still starts the final release. Events land or drop with their
        // whole block submit, so no later retrigger can arrive without
        // that same block's note-off.
        let mut cues = Vec::new();
        for j in 0..NOTE_ON_RETRIGGER_CALLS {
            cues.push(cue(512 * i64::from(j), u64::from(j), note_on(69)));
        }
        for k in 0..NOTE_OFF_RESEND_CALLS {
            cues.push(cue(
                1500 + 512 * i64::from(k),
                u64::from(NOTE_ON_RETRIGGER_CALLS) + u64::from(k),
                note_off(69),
            ));
        }
        let mut midi = MidiDriver::open(cues);

        // 26 blocks: the resend window ends at block 9, the last
        // landed resend's release completes ~6 arrived blocks later,
        // and the tail keeps a wide matched-silence margin past the
        // 2-block L1 lookahead even with dropped submits stretching
        // the release in call space.
        let mut drained: Vec<Vec<Vec<f32>>> = Vec::new();
        let mut deltas = Vec::new();
        for i in 0..26_u64 {
            let (block, d) = pump_block(&mut rig, &mut midi, i);
            drained.push(block);
            deltas.push(d);
        }

        let sounding = drained
            .iter()
            .position(|b| !is_silent(b))
            .expect("the note must sound through the attach path");
        let first = &drained[sounding];
        // A frame-0 attack is observable only when the first sounding
        // block is a matched render from the retrigger window. If every
        // earlier output was stale-discarded, defined output loss means
        // there is no attack frame to observe; do not misread that as
        // event displacement. Exact one-shot offset mapping remains
        // pinned by `attach_midi_note_on_lands_at_stamped_frame_offset`.
        let attack_source = u64::try_from(sounding)
            .expect("block index fits u64")
            .checked_sub(L1_LOOKAHEAD);
        if deltas[sounding].passthrough == 0
            && attack_source.is_some_and(|source| source < u64::from(NOTE_ON_RETRIGGER_CALLS))
        {
            assert_eq!(
                first[0][0].to_bits(),
                (-1.0_f32).to_bits(),
                "note-on at offset 0 → voice frame 0 at sample 0"
            );
        }
        assert_eq!(first[0], first[1], "dual mono");

        // The last landed note-off resend — cue k rides block 2 + k,
        // and its events arrived iff that block's submit did not
        // drop. No landing in the whole window is an honest failure:
        // the release oracle below then verifies nothing.
        let drops: Vec<u64> = deltas.iter().map(|d| d.dropped).collect();
        let pts: Vec<u64> = deltas.iter().map(|d| d.passthrough).collect();
        let off_landed = (2..=9_u64)
            .rev()
            .find(|&j| drops[usize::try_from(j).expect("block index fits usize")] == 0)
            .expect("at least one note-off resend must land");

        // Every matched block whose source call is past the landed
        // note-off AND far enough in arrived-block space that the
        // 2400-frame release has completed must be exact silence.
        let mut tail_verified = 0_u32;
        for (idx, block) in drained.iter().enumerate() {
            let i = u64::try_from(idx).expect("block index fits u64");
            if pts[idx] > 0 {
                continue; // substituted `last_output` replay
            }
            let Some(source) = i.checked_sub(L1_LOOKAHEAD) else {
                continue;
            };
            if source <= off_landed {
                continue; // renders at/before the note-off — may sound
            }
            if arrived_between(&drops, off_landed, source) < RELEASE_ARRIVED_BLOCKS {
                continue; // release still decaying in rendered space
            }
            assert!(
                is_silent(block),
                "block {i} (source {source}) must be exact silence                  after the release completed — first samples: {:?}",
                &block[0][..block[0].len().min(8)]
            );
            tail_verified += 1;
        }
        assert!(
            tail_verified >= 2,
            "release tail never verified — last landed note-off block {off_landed}"
        );

        // Every scripted event traversed the leg cleanly — the
        // silence tail is a released voice, not an input path that
        // never delivered. `delivered` counts node-side block-list
        // emission; the L1 drop oracle above covers the last hop.
        let input = rig.control.snapshot().input;
        let expected_events = u64::from(NOTE_ON_RETRIGGER_CALLS) + u64::from(NOTE_OFF_RESEND_CALLS);
        assert_eq!(input.mapped, expected_events);
        assert_eq!(
            input.delivered, expected_events,
            "note-on retriggers + every note-off resend must reach blocks"
        );
        assert_liveness(&rig);
        assert_eq!(input.late, 0);
        assert_eq!(input.rejected, 0);
        assert_eq!(input.dropped_capacity, 0);
    }

    /// `CC7` rides the same leg: volume 0 silences an otherwise
    /// sounding voice — the controller event reaches the fixture
    /// through `InputTx` → `InputStage` → wire → `clap_event_input`.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_midi_cc7_mute_reaches_fixture() {
        assert_fixture_present();
        let mut rig = build_rig();
        rig.control
            .set_clock_anchor(Some(anchor()))
            .expect("anchor");
        // CC7 = 0 at frame 0 then note-on at frame 100 — the voice
        // must stay silent for the whole run.
        let mut midi = MidiDriver::open(vec![cue(0, 0, cc(7, 0)), cue(100, 1, note_on(69))]);

        for i in 0..10_u64 {
            let (block, _deltas) = pump_block(&mut rig, &mut midi, i);
            assert!(
                is_silent(&block),
                "block {i}: CC7=0 must silence the voice — got {:?}",
                &block[0][..block[0].len().min(8)]
            );
        }

        // Silence alone cannot distinguish "CC7 muted the voice" from
        // "nothing ever arrived" — the stage counters prove both
        // events were mapped and emitted into delivered block lists.
        let input = rig.control.snapshot().input;
        assert_eq!(input.mapped, 2, "CC + note-on must map");
        assert_eq!(input.delivered, 2, "both events must reach blocks");
        assert_liveness(&rig);
        assert_eq!(input.late, 0);
        assert_eq!(input.rejected, 0);
        assert_eq!(input.dropped_capacity, 0);
    }

    /// Frames in one production-graph transport block. At 150 BPM,
    /// 48 kHz and host PPQN 480 one host tick is exactly 40 frames, so
    /// a 480-frame block advances by exactly 12 host ticks (24 ticks
    /// after the ABI projection to PPQN 960). This keeps every scripted
    /// block-start position exactly representable instead of testing
    /// adapter rounding.
    const TRANSPORT_BLOCK: usize = 480;

    /// Independent implementation of the rf#630 fixture click law:
    /// `ceil((boundary_tick - position_ticks) * sample_rate * 60000 /
    /// (bpm_milli * ppqn))` for every PPQN boundary whose frame is
    /// inside the block. A position exactly on a boundary clicks at
    /// frame 0. This deliberately does not call fixture or adapter code.
    fn independent_click_frames(
        position_ticks: i64,
        bpm_milli: u32,
        ppqn: u16,
        frames: usize,
        sample_rate: u32,
    ) -> Vec<usize> {
        let ppqn = i128::from(ppqn);
        let pos = i128::from(position_ticks);
        let mut boundary = pos.div_euclid(ppqn) * ppqn;
        if boundary < pos {
            boundary += ppqn;
        }
        let den = i128::from(bpm_milli) * ppqn;
        let mut out = Vec::new();
        if den <= 0 {
            return out;
        }
        loop {
            let delta = boundary - pos;
            let num = delta * i128::from(sample_rate) * 60_000;
            let frame = (num + den - 1) / den;
            if frame < 0 || frame >= i128::try_from(frames).unwrap() {
                break;
            }
            out.push(usize::try_from(frame).unwrap());
            boundary += ppqn;
        }
        out
    }

    fn tempo_map_150bpm() -> Arc<ruviform_media_core::TempoMap> {
        let mut b = TempoMapBuilder::new();
        b.add_tempo_event(TempoEvent::at(BeatPosition::from_int(0), 150_000));
        Arc::new(b.build().unwrap())
    }

    fn install_transport_plan(
        rig: &mut AttachRig,
        generation: u64,
        with_tempo_map: bool,
        with_ppqn: bool,
    ) {
        let mut builder =
            TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(generation));
        if with_tempo_map && with_ppqn {
            builder = builder.with_musical_transport(
                tempo_map_150bpm(),
                TempoMapRevision::new(1),
                Ppqn::new(480).unwrap(),
            );
        } else if with_tempo_map {
            builder = builder.with_tempo_map(tempo_map_150bpm(), TempoMapRevision::new(1));
        } else if with_ppqn {
            builder = builder.with_musical_ppqn(Ppqn::new(480).unwrap());
        }
        rig.control
            .install_plan(Arc::new(builder.build()), 0)
            .expect("install transport plan");
    }

    /// Media position whose ABI-projected PPQN-960 position is `tick`
    /// at 150 BPM/48 kHz. One projected tick is exactly 20 frames; the
    /// scripted ticks are even, hence also exact host PPQN-480 ticks.
    fn seek_projected_tick(rig: &mut AttachRig, tick: i64) {
        rig.control
            .request(
                TransportCommand::Seek(MediaTime::new(tick * 20, frame_base())),
                0,
            )
            .expect("seek");
    }

    /// rf#1040 production graph-node oracle: the L1 `test_instrument`
    /// is driven only through `attach()` → `PluginNode` → typed graph,
    /// never through a caller-supplied `TransportInfo`. The plan-owned
    /// musical source must therefore be what reaches the real ABI. The
    /// host plan uses PPQN 480; both ABI adapters reproject the wire
    /// position to the fixture-visible PPQN 960, so the click oracle is
    /// evaluated at PPQN 960 (the ABI projection contract) while the
    /// non-960 host handoff itself is pinned by the typed-graph oracle.
    #[test]
    #[expect(clippy::too_many_lines)]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_transport_clicks_follow_production_plan_musical_handoff() {
        const PHASE: u64 = 8;
        const MISSING_PPQN: u64 = 0;
        const MISSING_MAP: u64 = PHASE;
        const CLICK_954: u64 = 2 * PHASE;
        const PAUSED: u64 = 3 * PHASE;
        const STOPPED: u64 = 4 * PHASE;
        const CLICK_958: u64 = 5 * PHASE;
        const LOOP_START: u64 = 6 * PHASE;
        const TOTAL: u64 = LOOP_START + 2 * PHASE;

        assert_fixture_present();
        let mut rig = build_rig();
        let mut midi = MidiDriver::open(Vec::new());

        // Phase layout in source-block space. Phases are redundant so
        // asynchronous L1 substitution cannot turn a missing child
        // block into a false pass; substituted blocks are never used
        // as evidence.
        install_transport_plan(&mut rig, 1, true, false);
        rig.control
            .request(TransportCommand::Play, 0)
            .expect("play");

        let click_at_954 = independent_click_frames(954, 150_000, 960, TRANSPORT_BLOCK, 48_000);
        let click_at_958 = independent_click_frames(958, 150_000, 960, TRANSPORT_BLOCK, 48_000);
        assert_eq!(click_at_954, vec![120]);
        assert_eq!(click_at_958, vec![40]);

        let mut drained = Vec::new();
        let mut deltas = Vec::new();
        for block in 0..TOTAL {
            match block {
                MISSING_MAP => install_transport_plan(&mut rig, 2, false, true),
                CLICK_954 => install_transport_plan(&mut rig, 3, true, true),
                PAUSED => rig
                    .control
                    .request(TransportCommand::Pause, 0)
                    .expect("pause"),
                STOPPED => rig
                    .control
                    .request(TransportCommand::Stop, 0)
                    .expect("stop"),
                CLICK_958 => rig
                    .control
                    .request(TransportCommand::Play, 0)
                    .expect("resume play"),
                LOOP_START => {
                    let loop_start = MediaTime::new(930 * 20, frame_base());
                    rig.control
                        .request(
                            TransportCommand::SetLoop(MediaRange::new(
                                loop_start,
                                MediaDuration::new(960, frame_base()),
                            )),
                            0,
                        )
                        .expect("set loop");
                    seek_projected_tick(&mut rig, 930);
                }
                _ => {}
            }
            if (CLICK_954..PAUSED).contains(&block) {
                seek_projected_tick(&mut rig, 954);
            }
            if (CLICK_958..LOOP_START).contains(&block) {
                seek_projected_tick(&mut rig, 958);
            }
            let (block_pcm, d) = pump_block_frames(&mut rig, &mut midi, block, TRANSPORT_BLOCK);
            drained.push(block_pcm);
            deltas.push(d);
        }

        let mut click_verified = [0_u32; 3];
        let mut silent_verified = [0_u32; 5];
        for (idx, pcm) in drained.iter().enumerate() {
            if deltas[idx].passthrough > 0 {
                continue; // hold-last/substituted output is not fresh evidence
            }
            let Some(source) = u64::try_from(idx)
                .expect("block index fits u64")
                .checked_sub(L1_LOOKAHEAD)
            else {
                continue;
            };
            let (expected_click, click_slot, silent_slot) = match source {
                s if (MISSING_PPQN..MISSING_MAP).contains(&s) => (None, None, Some(0)),
                s if (MISSING_MAP..CLICK_954).contains(&s) => (None, None, Some(1)),
                s if (CLICK_954..PAUSED).contains(&s) => (Some(click_at_954[0]), Some(0), None),
                s if (PAUSED..STOPPED).contains(&s) => (None, None, Some(2)),
                s if (STOPPED..CLICK_958).contains(&s) => (None, None, Some(3)),
                s if (CLICK_958..LOOP_START).contains(&s) => (Some(click_at_958[0]), Some(1), None),
                s if (LOOP_START..TOTAL).contains(&s) => {
                    // 480 frames = 24 projected ticks. The two-block
                    // loop visits projected ticks 930 and 954; only the
                    // latter is close enough to the next beat boundary
                    // to click inside this block. Every block recomputes
                    // from its own snapshot rather than carrying time
                    // remaining from the previous block.
                    let lap_position = 930 + 24 * i64::try_from((s - LOOP_START) % 2).unwrap();
                    let clicks = independent_click_frames(
                        lap_position,
                        150_000,
                        960,
                        TRANSPORT_BLOCK,
                        48_000,
                    );
                    if let Some(&frame) = clicks.first() {
                        (Some(frame), Some(2), None)
                    } else {
                        (None, None, Some(4))
                    }
                }
                _ => continue,
            };

            let left = &pcm[0];
            let right = &pcm[1];
            assert_eq!(left.len(), TRANSPORT_BLOCK, "valid frames for block {idx}");
            if let Some(frame) = expected_click {
                assert_eq!(
                    left[frame].to_bits(),
                    0.5_f32.to_bits(),
                    "source {source}: click impulse at independently computed frame {frame}"
                );
                assert!(
                    left.iter()
                        .enumerate()
                        .all(|(i, &sample)| i == frame || sample == 0.0),
                    "source {source}: click block must be silent outside frame {frame}"
                );
                assert_eq!(
                    left, right,
                    "source {source}: stereo click must be identical"
                );
                click_verified[click_slot.unwrap()] += 1;
            } else {
                assert!(
                    is_silent(pcm),
                    "source {source}: playing without complete musical data or non-playing transport must not click — first samples {:?}",
                    &left[..left.len().min(8)]
                );
                silent_verified[silent_slot.unwrap()] += 1;
            }
        }

        assert!(
            click_verified.iter().all(|&n| n >= 2),
            "fresh matched click evidence missing — click {click_verified:?}, deltas {deltas:?}"
        );
        assert!(
            silent_verified[..4].iter().all(|&n| n >= 2) && silent_verified[4] >= 1,
            "fresh matched negative-control evidence missing — silent {silent_verified:?}, deltas {deltas:?}"
        );
        assert_liveness(&rig);
    }
    #[derive(Copy, Clone)]
    struct FrameOracleCase {
        name: &'static str,
        window: u32,
        split: u32,
    }

    #[derive(Copy, Clone)]
    struct DynamicFrameOracleRun {
        case: FrameOracleCase,
        seek_frame: i64,
        expected_click_offset: usize,
        callback_count: u64,
        project_ppqn: u16,
    }

    const FRAME_ORACLE_CASES: [FrameOracleCase; 7] = [
        FrameOracleCase {
            name: "W128/B100",
            window: 128,
            split: 100,
        },
        FrameOracleCase {
            name: "W128/B1",
            window: 128,
            split: 1,
        },
        FrameOracleCase {
            name: "W128/B127",
            window: 128,
            split: 127,
        },
        FrameOracleCase {
            name: "W100/B1",
            window: 100,
            split: 1,
        },
        FrameOracleCase {
            name: "W100/B99",
            window: 100,
            split: 99,
        },
        FrameOracleCase {
            name: "W256/B1",
            window: 256,
            split: 1,
        },
        FrameOracleCase {
            name: "W256/B255",
            window: 256,
            split: 255,
        },
    ];

    const RF1220_PPQN480_ORACLE_RUNS: [DynamicFrameOracleRun; 3] = [
        DynamicFrameOracleRun {
            case: FRAME_ORACLE_CASES[0],
            seek_frame: 15_360,
            expected_click_offset: 0,
            callback_count: DYNAMIC_CALLBACK_COUNT,
            project_ppqn: 480,
        },
        DynamicFrameOracleRun {
            case: FRAME_ORACLE_CASES[3],
            seek_frame: 15_359,
            expected_click_offset: 1,
            callback_count: DYNAMIC_CALLBACK_COUNT,
            project_ppqn: 480,
        },
        DynamicFrameOracleRun {
            case: FRAME_ORACLE_CASES[4],
            seek_frame: 15_360,
            expected_click_offset: 0,
            callback_count: DYNAMIC_CALLBACK_COUNT + 1,
            project_ppqn: 480,
        },
    ];

    const fn ppqn960_oracle_run(case: FrameOracleCase) -> DynamicFrameOracleRun {
        DynamicFrameOracleRun {
            case,
            seek_frame: DYNAMIC_SEEK_MEDIA_FRAME,
            expected_click_offset: 0,
            callback_count: DYNAMIC_CALLBACK_COUNT,
            project_ppqn: DYNAMIC_PPQN,
        }
    }

    struct FrameIndexedRig {
        base: AttachRig,
        surface_ok: bool,
        fixed_latency_frames: u32,
        lookahead_blocks: u32,
    }

    fn frame_indexed_host(window: u32) -> (PluginHost, PluginHandle) {
        let expected = super::INSTRUMENT_EXPECTED;
        fixture_host(window, 1, expected)
    }

    fn gain_backend() -> ruviform_audio_plugin_bridge::Backend {
        ruviform_audio_plugin_bridge::Backend::Clap
    }

    fn gain_descriptor() -> ruviform_plugin_core::PluginDescriptor {
        super::EXPECTED
    }

    fn dynamic_descriptor() -> ruviform_plugin_core::PluginDescriptor {
        ruviform_plugin_core::PluginDescriptor {
            id: "org.ruviform-test.clap-test-dynamic-params",
            name: "test_dynamic_params",
            vendor: "Ruviform Test",
            version: "0.0.0",
            features: &["audio-effect", "stereo"],
        }
    }

    include!("../../ruviform-audio-plugin-bridge/tests/support/real_chunk_pcm.rs");

    fn fixture_host(
        window: u32,
        min: u32,
        expected: ruviform_plugin_core::PluginDescriptor,
    ) -> (PluginHost, PluginHandle) {
        let mut host = PluginHost::new();
        host.register_out_of_process(ruviform_plugin_host::OutOfProcessSpec::new(
            expected,
            super::runner_program(),
        ))
        .unwrap();
        let handle = super::instantiate(&mut host, expected.id);
        host.execute(ruviform_plugin_host::HostCommand::Initialize { handle })
            .unwrap();
        host.execute(ruviform_plugin_host::HostCommand::Activate {
            handle,
            config: ruviform_plugin_core::ProcessConfig::new(
                SampleRate::new(48_000).unwrap(),
                min,
                window,
            )
            .unwrap(),
        })
        .unwrap();
        host.execute(ruviform_plugin_host::HostCommand::StartProcessing { handle })
            .unwrap();
        (host, handle)
    }

    fn frame_indexed_attach_config(window: u32) -> AttachConfig {
        AttachConfig {
            buses: BUSES.to_vec(),
            port_format: fmt(),
            bounds: EndpointBounds {
                max_frames: window,
                channels: 2,
            },
            process_config: ruviform_plugin_core::ProcessConfig::new(
                SampleRate::new(48_000).unwrap(),
                1,
                window,
            )
            .unwrap(),
            frame_base: frame_base(),
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::default(),
            input: Some(InputConfig::new(64)),
        }
    }

    fn build_frame_indexed_rig(window: u32) -> FrameIndexedRig {
        assert_fixture_present();
        let (mut host, handle) = frame_indexed_host(window);
        let cfg = frame_indexed_attach_config(window);
        let attached = ruviform_audio_plugin_bridge::attach_with_options(
            &mut host,
            handle,
            &cfg,
            ruviform_audio_plugin_bridge::AttachOptions::frame_indexed_pcm_v1(),
        )
        .expect("frame-indexed attach");
        let surface = &attached.frame_indexed_pcm;
        let budget = surface.budget();
        let surface_ok = surface.pcm_delivery_contract()
            == ruviform_plugin_core::L1PcmDeliveryContract::FrameIndexedPcmV1
            && budget.is_some_and(|b| {
                b.max_frames() == window
                    && b.fixed_latency_frames() == 2 * window
                    && b.ring_frame_capacity() == 3 * window
            });
        let fixed_latency_frames = budget.map_or(
            0,
            ruviform_plugin_core::FrameIndexedPcmBudget::fixed_latency_frames,
        );
        let lookahead_blocks = fixed_latency_frames / window;

        let mut b = GraphBuilder::new();
        let (src, sp) = b.add_node(&NodeDef {
            kind: NodeKind::Source,
            ports: vec![port(Direction::Output, PortFormat::Audio(fmt()))],
        });
        let (proc, pp) = b.add_node(&NodeDef {
            kind: NodeKind::Processor,
            ports: attached.ports.clone(),
        });
        let (sink, kp) = b.add_node(&NodeDef {
            kind: NodeKind::Sink,
            ports: vec![port(Direction::Input, PortFormat::Audio(fmt()))],
        });
        for (from_node, from_port, to_node, to_port) in
            [(src, sp[0], proc, pp[0]), (proc, pp[1], sink, kp[0])]
        {
            b.connect(&ConnDef {
                from: PortRef {
                    node: from_node,
                    port: from_port,
                },
                to: PortRef {
                    node: to_node,
                    port: to_port,
                },
                delay: EdgeDelay::Zero,
                channel_map: None,
            });
        }
        let g = Validator::validate(&b.build()).expect("graph validates");
        let compiler_config = CompilerConfig {
            max_frames: window as usize,
            alignment: DEFAULT_ALIGNMENT,
            max_slots: 64,
            max_channels: 8,
            max_delay_lines: 16,
            max_delay_frames: 4096,
            max_processors: 16,
        };
        let mut factory = PluginNodeFactory::new();
        factory.insert(proc, attached.node);
        let (mut runtime, rt) = GraphRuntime::new(&compiler_config, 8, 8);
        let compiled = Compiler::new(compiler_config)
            .compile(
                &g,
                &mut factory,
                runtime.registry(),
                runtime.allocator(),
                runtime.generation() + 1,
            )
            .expect("compiles");
        runtime.publish(compiled).expect("publish");
        FrameIndexedRig {
            base: AttachRig {
                host,
                handle,
                _runtime: runtime,
                rt,
                control: attached.control,
                input_tx: attached.input_tx.expect("input leg enabled"),
                src_out: sp[0],
                sink_in: kp[0],
            },
            surface_ok,
            fixed_latency_frames,
            lookahead_blocks,
        }
    }

    fn install_frame_indexed_transport_plan_with_ppqn(rig: &mut AttachRig, ppqn: u16) {
        let mut tempo = TempoMapBuilder::new();
        tempo.add_tempo_event(TempoEvent::at(BeatPosition::from_int(0), 3_000_000));
        let builder = TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(1))
            .with_musical_transport(
                Arc::new(tempo.build().unwrap()),
                TempoMapRevision::new(1),
                Ppqn::new(ppqn).unwrap(),
            );
        rig.control
            .install_plan(Arc::new(builder.build()), 0)
            .expect("install frame-indexed transport plan");
    }

    fn install_frame_indexed_transport_plan(rig: &mut AttachRig) {
        install_frame_indexed_transport_plan_with_ppqn(rig, 960);
    }

    fn provenance_name(provenance: ruviform_plugin_host::ProcessOutcomeProvenance) -> &'static str {
        use ruviform_plugin_host::{
            ProcessOutcomeProvenance, ProcessOutcomeSubstitution, ProcessOutcomeUnobservability,
        };
        match provenance {
            ProcessOutcomeProvenance::Observed => "observed",
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup) => {
                "substituted_latency_warmup"
            }
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped) => {
                "substituted_submit_dropped"
            }
            ProcessOutcomeProvenance::Substituted(
                ProcessOutcomeSubstitution::FailedConvergence,
            ) => "substituted_failed_convergence",
            ProcessOutcomeProvenance::Substituted(
                ProcessOutcomeSubstitution::InvalidActivation,
            ) => "substituted_invalid_activation",
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing) => {
                "unobservable_missing"
            }
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Rejected) => {
                "unobservable_rejected"
            }
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch) => {
                "unobservable_mismatch"
            }
            _ => "unknown_nonobserved",
        }
    }

    fn oracle_fail(
        failures: &mut Vec<String>,
        kind: &mut Option<&'static str>,
        new_kind: &'static str,
        detail: String,
    ) {
        if kind.is_none() {
            *kind = Some(new_kind);
        }
        failures.push(detail);
    }

    fn json_escape(value: &str) -> String {
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    }

    fn sha256_file(path: &std::path::Path) -> String {
        std::fs::read(path).map_or_else(
            |_| "unreadable".to_owned(),
            |bytes| ruviform_plugin_core::sha256_hex(&bytes),
        )
    }

    fn git_rev(args: &[&str]) -> String {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "unknown".to_owned())
    }

    #[derive(Clone, Debug)]
    struct PhysicalRow {
        ordinal: u64,
        start: u64,
        frames: u32,
        provenance: &'static str,
    }

    struct FrameOracleOutcome {
        verdict: &'static str,
        failure_kind: Option<&'static str>,
        failure_detail: String,
        physical_rows: Vec<PhysicalRow>,
        independent_click_frame: u64,
        expected_click_output_frame: u64,
        observed_click_frame: Option<u64>,
        click_positions: Vec<u64>,
        click_match: bool,
        warmup_exclusions: u64,
        fixed_latency_frames: u32,
        lookahead_blocks: u32,
        measurement_passthrough_delta: u64,
        measurement_dropped_delta: u64,
        measurement_dropped_slot_busy_delta: u64,
        measurement_dropped_chan_full_delta: u64,
        measurement_results_failed_delta: u64,
        measurement_results_dropped_delta: u64,
        outcome_overflows: u64,
        outcome_overflows_before: u64,
        outcome_overflows_after: u64,
        outcome_loss_while_draining: u64,
        report_overflows: u64,
        report_overflows_before: u64,
        report_overflows_after: u64,
        report_loss_while_draining: u64,
        endpoint_errors: u64,
        receipt_status: String,
        split_proof: bool,
        surface_ok: bool,
    }

    #[expect(clippy::too_many_lines)]
    fn run_frame_indexed_case(
        case: FrameOracleCase,
        positive_control_pass: bool,
    ) -> FrameOracleOutcome {
        let mut failures = Vec::<String>::new();
        let mut failure_kind = None::<&'static str>;
        let window = case.window;
        let split = case.split;
        let mut rig = build_frame_indexed_rig(window);
        if !rig.surface_ok {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "opt_in_surface",
                "frame-indexed contract/budget surface does not match the case geometry".to_owned(),
            );
        }
        install_frame_indexed_transport_plan(&mut rig.base);
        rig.base
            .control
            .request(TransportCommand::Stop, 0)
            .expect("initial stop");

        let lengths = [
            split,
            window - split,
            split,
            window - split,
            split,
            window - split,
        ];
        let mut stream_start = 0_u64;
        let mut left_stream = Vec::<f32>::new();
        let mut right_stream = Vec::<f32>::new();
        let mut physical_rows = Vec::<PhysicalRow>::new();
        let mut outcome_overflows = 0_u64;
        let mut outcome_overflows_before = 0_u64;
        let mut outcome_overflows_after = 0_u64;
        let mut outcome_loss_while_draining = 0_u64;
        let mut outcome_bracket_started = false;
        let mut report_overflows = 0_u64;
        let mut report_overflows_before = 0_u64;
        let mut report_overflows_after = 0_u64;
        let mut report_loss_while_draining = 0_u64;
        let mut report_bracket_started = false;
        let mut measurement_before = rig
            .base
            .host
            .audio_counters(rig.base.handle)
            .expect("audio counters");
        for (ordinal, &frames_u32) in lengths.iter().enumerate() {
            let frames = frames_u32 as usize;
            match ordinal {
                1 => {
                    rig.base
                        .control
                        .request(
                            TransportCommand::Seek(MediaTime::new(960 * 16, frame_base())),
                            0,
                        )
                        .expect("seek click boundary");
                    rig.base
                        .control
                        .request(TransportCommand::Play, 0)
                        .expect("play click boundary");
                }
                2 => rig
                    .base
                    .control
                    .request(TransportCommand::Stop, 0)
                    .expect("stop after click"),
                4 => {
                    measurement_before = rig
                        .base
                        .host
                        .audio_counters(rig.base.handle)
                        .expect("audio counters");
                }
                _ => {}
            }
            feed_source_frames(&mut rig.base.rt, rig.base.src_out, frames);
            std::thread::sleep(std::time::Duration::from_millis(25));
            rig.base
                .rt
                .process(frames, &RtContext::mint())
                .expect("process");
            let drained = drain_sink(&mut rig.base.rt, rig.base.sink_in);
            if drained.len() == 2 && drained[0].len() == frames && drained[1].len() == frames {
                left_stream.extend_from_slice(&drained[0]);
                right_stream.extend_from_slice(&drained[1]);
            } else {
                oracle_fail(
                    &mut failures,
                    &mut failure_kind,
                    "sink_shape",
                    format!("call {ordinal}: sink shape does not match physical frames {frames}"),
                );
            }

            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
            loop {
                let batch = rig.base.control.drain_process_outcomes_with_loss();
                if !outcome_bracket_started {
                    outcome_overflows_before = batch.outcome_overflows_before;
                    outcome_bracket_started = true;
                }
                outcome_overflows_after = batch.outcome_overflows_after;
                outcome_loss_while_draining += batch.loss_while_draining();
                outcome_overflows = outcome_overflows.max(batch.outcome_overflows_after);
                if batch.loss_while_draining() != 0 {
                    oracle_fail(
                        &mut failures,
                        &mut failure_kind,
                        "outcome_loss",
                        format!("call {ordinal}: outcome loss while draining"),
                    );
                }
                for outcome in batch.outcomes {
                    physical_rows.push(PhysicalRow {
                        ordinal: ordinal as u64,
                        start: outcome.start,
                        frames: outcome.frames,
                        provenance: provenance_name(outcome.provenance),
                    });
                }
                if physical_rows.iter().any(|row| row.start == stream_start)
                    || std::time::Instant::now() >= deadline
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let reports = rig.base.control.drain_reports_with_loss();
            if !report_bracket_started {
                report_overflows_before = reports.report_overflows_before;
                report_bracket_started = true;
            }
            report_overflows_after = reports.report_overflows_after;
            report_loss_while_draining += reports.loss_while_draining();
            report_overflows = report_overflows.max(reports.report_overflows_after);
            stream_start += u64::from(frames_u32);
        }

        let measurement_after = rig
            .base
            .host
            .audio_counters(rig.base.handle)
            .expect("audio counters");
        let measurement_passthrough_delta = measurement_after
            .passthrough_submits
            .saturating_sub(measurement_before.passthrough_submits);
        let measurement_dropped_delta = measurement_after
            .dropped_submits
            .saturating_sub(measurement_before.dropped_submits);
        let measurement_dropped_slot_busy_delta = measurement_after
            .dropped_submits_slot_busy
            .saturating_sub(measurement_before.dropped_submits_slot_busy);
        let measurement_dropped_chan_full_delta = measurement_after
            .dropped_submits_chan_full
            .saturating_sub(measurement_before.dropped_submits_chan_full);
        let measurement_results_failed_delta = measurement_after
            .results_failed_observed
            .saturating_sub(measurement_before.results_failed_observed);
        let measurement_results_dropped_delta = measurement_after
            .results_dropped
            .saturating_sub(measurement_before.results_dropped);
        let endpoint_errors = rig.base.control.snapshot().endpoint_errors;

        if physical_rows.len() != lengths.len() {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "outcome_count",
                format!(
                    "expected 6 process outcome rows, got {}",
                    physical_rows.len()
                ),
            );
        }
        let mut expected_start = 0_u64;
        for (ordinal, row) in physical_rows.iter().enumerate() {
            if row.start != expected_start || row.frames != lengths[ordinal] {
                oracle_fail(
                    &mut failures,
                    &mut failure_kind,
                    "physical_geometry",
                    format!(
                        "row {ordinal}: expected start {expected_start}/frames {}, got start {}/frames {}",
                        lengths[ordinal], row.start, row.frames
                    ),
                );
            }
            expected_start += u64::from(lengths[ordinal]);
        }
        let warmup_exclusions = physical_rows
            .iter()
            .filter(|row| row.provenance == "substituted_latency_warmup")
            .count() as u64;
        let split_rows = physical_rows.get(4..6).unwrap_or(&[]);
        let split_proof = split_rows.len() == 2
            && split_rows[0].frames == split
            && split_rows[1].frames == window - split
            && split_rows[0].start == u64::from(2 * window)
            && split_rows[1].start == u64::from(2 * window + split)
            && split_rows.iter().all(|row| row.provenance == "observed");
        if !split_proof {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "split_proof",
                format!("measurement rows are not observed chained split rows: {split_rows:?}"),
            );
        }

        let target_call_frames = usize::try_from(lengths[1]).expect("small split");
        let click_offsets =
            independent_click_frames(960 * 16, 3_000_000, 960, target_call_frames, 48_000);
        if click_offsets != [0] {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "independent_click_law",
                format!("independent click offsets must be [0], got {click_offsets:?}"),
            );
        }
        let independent_click_frame =
            u64::from(split) + u64::try_from(click_offsets[0]).expect("click offset");
        let expected_click_output_frame =
            independent_click_frame + u64::from(rig.fixed_latency_frames);
        let mut click_positions = Vec::<u64>::new();
        for index in usize::try_from(u64::from(rig.fixed_latency_frames)).expect("small latency")
            ..left_stream.len()
        {
            if index < right_stream.len()
                && left_stream[index].to_bits() == 0.5_f32.to_bits()
                && right_stream[index].to_bits() == 0.5_f32.to_bits()
            {
                click_positions.push(index as u64);
            }
        }
        let observed_click_frame = click_positions.first().copied();
        let click_match =
            observed_click_frame == Some(expected_click_output_frame) && click_positions.len() == 1;
        if !click_match {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "click_mismatch",
                format!(
                    "expected click output frame {expected_click_output_frame}, observed {observed_click_frame:?}, all {click_positions:?}"
                ),
            );
        }
        if measurement_passthrough_delta != 0
            || measurement_dropped_delta != 0
            || measurement_results_failed_delta != 0
            || measurement_results_dropped_delta != 0
        {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "fallback_counter",
                format!(
                    "measurement deltas: passthrough {measurement_passthrough_delta}, dropped {measurement_dropped_delta}, result_failed {measurement_results_failed_delta}, result_dropped {measurement_results_dropped_delta}"
                ),
            );
        }
        if outcome_overflows != 0 || report_overflows != 0 || endpoint_errors != 0 {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "loss_or_endpoint_error",
                format!(
                    "outcome overflows {outcome_overflows}, report overflows {report_overflows}, endpoint errors {endpoint_errors}"
                ),
            );
        }
        if rig.base.host.lifecycle_state(rig.base.handle) != Some(LifecycleState::Processing) {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "lifecycle",
                format!(
                    "instance is not Processing: {:?}",
                    rig.base.host.lifecycle_state(rig.base.handle)
                ),
            );
        }

        let surface_ok = rig.surface_ok;
        let fixed_latency_frames = rig.fixed_latency_frames;
        let lookahead_blocks = rig.lookahead_blocks;
        let token = rig.base.control.endpoint_detach_token();
        let base = rig.base;
        let AttachRig {
            mut host,
            handle: _,
            _runtime: runtime,
            rt,
            control,
            input_tx,
            src_out: _,
            sink_in: _,
        } = base;
        drop(input_tx);
        drop(control);
        drop(rt);
        drop(runtime);
        let receipt_status = token.map_or_else(
            || "missing_token".to_owned(),
            |token| format!("{:?}", host.endpoint_detach_receipt(token).status),
        );
        if receipt_status != "Success" {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "receipt_loss",
                format!("endpoint detach receipt status is {receipt_status}"),
            );
        }

        let raw_pass = failures.is_empty();
        let verdict = if raw_pass && positive_control_pass {
            "pass"
        } else if case.name != "W128/B100" && !positive_control_pass {
            "invalid"
        } else {
            "fail"
        };
        FrameOracleOutcome {
            verdict,
            failure_kind,
            failure_detail: failures.join("; "),
            physical_rows,
            independent_click_frame,
            expected_click_output_frame,
            observed_click_frame,
            click_positions,
            click_match,
            warmup_exclusions,
            fixed_latency_frames,
            lookahead_blocks,
            measurement_passthrough_delta,
            measurement_dropped_delta,
            measurement_dropped_slot_busy_delta,
            measurement_dropped_chan_full_delta,
            measurement_results_failed_delta,
            measurement_results_dropped_delta,
            outcome_overflows,
            outcome_overflows_before,
            outcome_overflows_after,
            outcome_loss_while_draining,
            report_overflows,
            report_overflows_before,
            report_overflows_after,
            report_loss_while_draining,
            endpoint_errors,
            receipt_status,
            split_proof,
            surface_ok,
        }
    }

    fn frame_oracle_row_json(outcome: &FrameOracleOutcome, case: FrameOracleCase) -> String {
        let fixture = super::fixture_path();
        let runner = std::path::PathBuf::from(super::runner_program());
        let physical = outcome
            .physical_rows
            .iter()
            .map(|row| {
                format!(
                    "{{\"ordinal\":{},\"start\":{},\"frames\":{},\"provenance\":\"{}\"}}",
                    row.ordinal, row.start, row.frames, row.provenance
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let clicks = outcome
            .click_positions
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let observed = outcome
            .observed_click_frame
            .map_or_else(|| "null".to_owned(), |frame| frame.to_string());
        let failure_kind = outcome.failure_kind.map_or_else(
            || "null".to_owned(),
            |kind| format!("\"{}\"", json_escape(kind)),
        );
        let mut json = String::new();
        json.push_str("{\"schema\":\"rf1206.real-abi-row.v1\"");
        let _ = write!(
            json,
            ",\"abi\":\"clap\",\"case\":\"{}\",\"base_sha\":\"{}\",\"head_sha\":\"{}\",\"adapter_revision\":\"{}\"",
            case.name,
            json_escape(&git_rev(&["merge-base", "HEAD", "origin/main"])),
            json_escape(&git_rev(&["rev-parse", "HEAD"])),
            ruviform_plugin_clap::host::ADAPTER_REVISION,
        );
        let _ = write!(
            json,
            ",\"fixture_cdylib_path\":\"{}\",\"fixture_cdylib_sha256\":\"{}\",\"runner_path\":\"{}\",\"runner_sha256\":\"{}\"",
            json_escape(&fixture.display().to_string()),
            sha256_file(&fixture),
            json_escape(&runner.display().to_string()),
            sha256_file(&runner),
        );
        let _ = write!(
            json,
            ",\"activation_geometry\":{{\"sample_rate\":48000,\"min_frames\":1,\"max_frames\":{},\"channels\":2}},\"endpoint_geometry\":{{\"max_frames\":{},\"channels\":2}},\"compiler_geometry\":{{\"max_frames\":{}}}",
            case.window, case.window, case.window
        );
        let _ = write!(
            json,
            ",\"lookahead_blocks\":{},\"fixed_latency_frames\":{},\"window_frames\":{},\"split_frames\":{},\"opt_in_surface\":{}",
            outcome.lookahead_blocks,
            outcome.fixed_latency_frames,
            case.window,
            case.split,
            outcome.surface_ok,
        );
        let _ = write!(
            json,
            ",\"physical_calls\":[{}],\"independent_click_frame\":{},\"expected_click_output_frame\":{},\"observed_click_frame\":{},\"click_positions\":[{}],\"click_match\":{},\"warmup_exclusions\":{}",
            physical,
            outcome.independent_click_frame,
            outcome.expected_click_output_frame,
            observed,
            clicks,
            outcome.click_match,
            outcome.warmup_exclusions,
        );
        let _ = write!(
            json,
            ",\"counters\":{{\"measurement_passthrough_delta\":{},\"measurement_dropped_delta\":{},\"measurement_dropped_slot_busy_delta\":{},\"measurement_dropped_chan_full_delta\":{},\"measurement_results_failed_delta\":{},\"measurement_results_dropped_delta\":{},\"outcome_overflows\":{},\"outcome_overflows_before\":{},\"outcome_overflows_after\":{},\"outcome_loss_while_draining\":{},\"report_overflows\":{},\"report_overflows_before\":{},\"report_overflows_after\":{},\"report_loss_while_draining\":{},\"endpoint_errors\":{}}}",
            outcome.measurement_passthrough_delta,
            outcome.measurement_dropped_delta,
            outcome.measurement_dropped_slot_busy_delta,
            outcome.measurement_dropped_chan_full_delta,
            outcome.measurement_results_failed_delta,
            outcome.measurement_results_dropped_delta,
            outcome.outcome_overflows,
            outcome.outcome_overflows_before,
            outcome.outcome_overflows_after,
            outcome.outcome_loss_while_draining,
            outcome.report_overflows,
            outcome.report_overflows_before,
            outcome.report_overflows_after,
            outcome.report_loss_while_draining,
            outcome.endpoint_errors,
        );
        let _ = write!(
            json,
            ",\"receipt_status\":\"{}\",\"split_proof\":{},\"verdict\":\"{}\",\"failure_kind\":{},\"failure_detail\":\"{}\"}}",
            json_escape(&outcome.receipt_status),
            outcome.split_proof,
            outcome.verdict,
            failure_kind,
            json_escape(&outcome.failure_detail),
        );
        json
    }

    fn assert_frame_oracle_row_schema(json: &str) {
        for key in [
            "schema",
            "abi",
            "case",
            "base_sha",
            "head_sha",
            "adapter_revision",
            "fixture_cdylib_path",
            "fixture_cdylib_sha256",
            "runner_path",
            "runner_sha256",
            "activation_geometry",
            "endpoint_geometry",
            "compiler_geometry",
            "lookahead_blocks",
            "fixed_latency_frames",
            "window_frames",
            "split_frames",
            "opt_in_surface",
            "physical_calls",
            "independent_click_frame",
            "expected_click_output_frame",
            "observed_click_frame",
            "click_positions",
            "click_match",
            "warmup_exclusions",
            "counters",
            "outcome_overflows_before",
            "outcome_overflows_after",
            "outcome_loss_while_draining",
            "report_overflows_before",
            "report_overflows_after",
            "report_loss_while_draining",
            "receipt_status",
            "split_proof",
            "verdict",
            "failure_kind",
            "failure_detail",
        ] {
            assert!(
                json.contains(&format!("\"{key}\":")),
                "rf1206 row is missing required key {key}: {json}"
            );
        }
    }

    /// rf#1206 impl-s5 production real ABI oracle. Rows are emitted
    /// before the aggregate assertion so failure remains machine-readable.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_frame_indexed_real_abi_tiny_edge_oracle_matrix() {
        let mut outcomes = Vec::new();
        let control_case = FRAME_ORACLE_CASES[0];
        let control = run_frame_indexed_case(control_case, true);
        let positive_control_pass = control.verdict == "pass";
        let control_json = frame_oracle_row_json(&control, control_case);
        assert_frame_oracle_row_schema(&control_json);
        println!("RF1206_REAL_ABI_ROW_JSON={control_json}");
        outcomes.push((control_case, control));
        for &case in &FRAME_ORACLE_CASES[1..] {
            let outcome = run_frame_indexed_case(case, positive_control_pass);
            let row_json = frame_oracle_row_json(&outcome, case);
            assert_frame_oracle_row_schema(&row_json);
            println!("RF1206_REAL_ABI_ROW_JSON={row_json}");
            outcomes.push((case, outcome));
        }
        let failures = outcomes
            .iter()
            .filter(|(_, outcome)| outcome.verdict != "pass")
            .map(|(case, outcome)| {
                format!(
                    "{}:{}:{}",
                    case.name, outcome.verdict, outcome.failure_detail
                )
            })
            .collect::<Vec<_>>();
        assert!(
            failures.is_empty(),
            "frame-indexed real ABI oracle failures: {failures:?}"
        );
    }

    const DYNAMIC_MEASUREMENT_CALLBACK_INDEX: u64 = 2;
    const DYNAMIC_CALLBACK_COUNT: u64 = 5;
    const DYNAMIC_TOKEN_STOP: u64 = 9_101;
    const DYNAMIC_TOKEN_SEEK: u64 = 9_102;
    const DYNAMIC_TOKEN_PLAY: u64 = 9_103;
    const DYNAMIC_SEEK_MEDIA_FRAME: i64 = 960 * 16;
    const DYNAMIC_TEMPO_BPM_MILLI: u32 = 3_000_000;
    const DYNAMIC_PPQN: u16 = 960;
    const DYNAMIC_LOOKAHEAD_BLOCKS: u32 = 2;

    struct DynamicGroupProof {
        group_enqueued: bool,
        group_accepted: bool,
        atomic_receipt_proof: bool,
    }

    struct DynamicPhysicalProof {
        split_proof: bool,
        outer_return_proof: bool,
        click_match: bool,
    }

    struct DynamicSensitivityProof {
        plus_one_match: bool,
        minus_one_match: bool,
    }

    struct DynamicOracleOutcome {
        verdict: &'static str,
        failure_kind: Option<&'static str>,
        failure_detail: String,
        first_false_layer: &'static str,
        first_false_confidence: &'static str,
        group_proof: DynamicGroupProof,
        group_enqueue_error: Option<String>,
        group_rejections: Vec<String>,
        receipt_rows: Vec<AppliedReceipt>,
        physical_rows: Vec<PhysicalRow>,
        physical_proof: DynamicPhysicalProof,
        independent_click_source_frame: u64,
        expected_click_output_frame: u64,
        observed_click_frame: Option<u64>,
        click_positions: Vec<u64>,
        sensitivity_proof: DynamicSensitivityProof,
        sensitivity_verdict: &'static str,
        warmup_exclusions: u64,
        warmup_range_start: Option<u64>,
        warmup_range_end: Option<u64>,
        fixed_latency_frames: u32,
        lookahead_blocks: u32,
        measurement_before: ruviform_plugin_host::AudioCounterSnapshot,
        measurement_after: ruviform_plugin_host::AudioCounterSnapshot,
        measurement_passthrough_delta: u64,
        measurement_dropped_delta: u64,
        measurement_dropped_slot_busy_delta: u64,
        measurement_dropped_chan_full_delta: u64,
        measurement_results_failed_delta: u64,
        measurement_results_dropped_delta: u64,
        outcome_overflows_before: u64,
        outcome_overflows_after: u64,
        outcome_loss_while_draining: u64,
        report_overflows_before: u64,
        report_overflows_after: u64,
        report_loss_while_draining: u64,
        endpoint_errors: u64,
        critical_reports: Vec<String>,
        detach_receipt_status: String,
        surface_ok: bool,
    }

    fn dynamic_click_expectation_match(positions: &[u64], expected: u64) -> bool {
        positions.len() == 1 && positions.first().copied() == Some(expected)
    }

    fn dynamic_first_false_layer(kind: Option<&'static str>) -> (&'static str, &'static str) {
        match kind {
            Some("group_acceptance" | "atomic_receipt") => {
                ("scheduled transport position delivery", "high")
            }
            Some("physical_geometry" | "split_proof" | "outer_return") => {
                ("bridge multi-span call conversion", "high")
            }
            Some("fallback_counter" | "outcome_loss" | "report_loss" | "critical_report") => {
                ("fallback/provenance confusion", "medium")
            }
            Some("opt_in_surface") => ("host frame-indexed copy/placement", "medium"),
            Some(_) => ("unknown", "low"),
            None => ("none", "high"),
        }
    }

    #[expect(clippy::too_many_lines)]
    fn run_dynamic_frame_indexed_case(
        run: DynamicFrameOracleRun,
        positive_control_pass: bool,
    ) -> DynamicOracleOutcome {
        let mut failures = Vec::<String>::new();
        let mut failure_kind = None::<&'static str>;
        let case = run.case;
        let project_ppqn = run.project_ppqn;
        let window = case.window;
        let boundary = case.split;
        let outer_frames = usize::try_from(window).expect("small window");
        let measurement_start = DYNAMIC_MEASUREMENT_CALLBACK_INDEX * u64::from(window);
        let apply_frame = measurement_start + u64::from(boundary);
        let apply_at = EngineFrame::new(ClockEpochId::new(0), apply_frame);
        let mut rig = build_frame_indexed_rig(window);
        if !rig.surface_ok {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "opt_in_surface",
                "frame-indexed contract/budget surface does not match case geometry".to_owned(),
            );
        }
        install_frame_indexed_transport_plan_with_ppqn(&mut rig.base, project_ppqn);

        let mut group = ScheduledControlGroup::new();
        let mut group_enqueue_error = None::<String>;
        for (command, token) in [
            (TransportCommand::Stop, DYNAMIC_TOKEN_STOP),
            (
                TransportCommand::Seek(MediaTime::new(run.seek_frame, frame_base())),
                DYNAMIC_TOKEN_SEEK,
            ),
            (TransportCommand::Play, DYNAMIC_TOKEN_PLAY),
        ] {
            if let Err(error) =
                group.push_transport(command, apply_at, ScheduleCorrelationToken::new(token))
            {
                group_enqueue_error = Some(format!("push_transport: {error:?}"));
            }
        }
        let mut group_enqueued = false;
        if group_enqueue_error.is_none() {
            match rig.base.control.schedule_control_group(group) {
                Ok(()) => group_enqueued = true,
                Err(error) => {
                    group_enqueue_error = Some(format!("schedule_control_group: {error:?}"));
                }
            }
        }
        if !group_enqueued {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "group_acceptance",
                format!("atomic group did not enqueue: {group_enqueue_error:?}"),
            );
        }

        let mut left_stream = Vec::<f32>::new();
        let mut right_stream = Vec::<f32>::new();
        let mut physical_rows = Vec::<PhysicalRow>::new();
        let mut receipt_rows = Vec::<AppliedReceipt>::new();
        let mut critical_reports = Vec::<String>::new();
        let mut group_accepted = false;
        let mut group_rejections = Vec::<String>::new();
        let mut outcome_overflows_before = 0_u64;
        let mut outcome_overflows_after = 0_u64;
        let mut outcome_loss_while_draining = 0_u64;
        let mut outcome_bracket_started = false;
        let mut report_overflows_before = 0_u64;
        let mut report_overflows_after = 0_u64;
        let mut report_loss_while_draining = 0_u64;
        let mut report_bracket_started = false;
        let mut measurement_before = rig
            .base
            .host
            .audio_counters(rig.base.handle)
            .expect("audio counters");

        for outer in 0..run.callback_count {
            if outer == DYNAMIC_MEASUREMENT_CALLBACK_INDEX {
                measurement_before = rig
                    .base
                    .host
                    .audio_counters(rig.base.handle)
                    .expect("audio counters");
            }
            feed_source_frames(&mut rig.base.rt, rig.base.src_out, outer_frames);
            std::thread::sleep(std::time::Duration::from_millis(25));
            if let Err(error) = rig.base.rt.process(outer_frames, &RtContext::mint()) {
                oracle_fail(
                    &mut failures,
                    &mut failure_kind,
                    "process_error",
                    format!("outer callback {outer}: process failed: {error:?}"),
                );
            }
            let drained = drain_sink(&mut rig.base.rt, rig.base.sink_in);
            if drained.len() == 2
                && drained[0].len() == outer_frames
                && drained[1].len() == outer_frames
            {
                left_stream.extend_from_slice(&drained[0]);
                right_stream.extend_from_slice(&drained[1]);
            } else {
                oracle_fail(
                    &mut failures,
                    &mut failure_kind,
                    "sink_shape",
                    format!("outer callback {outer}: sink shape is not fixed outer W"),
                );
            }

            let expected_rows = if outer == DYNAMIC_MEASUREMENT_CALLBACK_INDEX {
                2
            } else {
                1
            };
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
            loop {
                let batch = rig.base.control.drain_process_outcomes_with_loss();
                if !outcome_bracket_started {
                    outcome_overflows_before = batch.outcome_overflows_before;
                    outcome_bracket_started = true;
                }
                outcome_overflows_after = batch.outcome_overflows_after;
                outcome_loss_while_draining += batch.loss_while_draining();
                for outcome in batch.outcomes {
                    physical_rows.push(PhysicalRow {
                        ordinal: outer,
                        start: outcome.start,
                        frames: outcome.frames,
                        provenance: provenance_name(outcome.provenance),
                    });
                }
                let seen = physical_rows
                    .iter()
                    .filter(|row| row.ordinal == outer)
                    .count();
                if seen >= expected_rows || std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }

            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(100);
            loop {
                let reports = rig.base.control.drain_reports_with_loss();
                if !report_bracket_started {
                    report_overflows_before = reports.report_overflows_before;
                    report_bracket_started = true;
                }
                report_overflows_after = reports.report_overflows_after;
                report_loss_while_draining += reports.loss_while_draining();
                for report in reports.reports {
                    match report {
                        NodeReport::Receipt(receipt) => {
                            if let Some(correlation) = receipt.correlation
                                && [DYNAMIC_TOKEN_STOP, DYNAMIC_TOKEN_SEEK, DYNAMIC_TOKEN_PLAY]
                                    .contains(&correlation.get())
                            {
                                receipt_rows.push(receipt);
                            }
                        }
                        NodeReport::ScheduledControlAccepted { .. } => group_accepted = true,
                        NodeReport::ScheduledControlRejected {
                            item,
                            kind,
                            correlation,
                            apply_at,
                            ..
                        } => group_rejections.push(format!(
                            "item {item} token {} kind {kind:?} apply_at {}:{}",
                            correlation.get(),
                            apply_at.epoch().get(),
                            apply_at.frame()
                        )),
                        other => critical_reports.push(format!("{other:?}")),
                    }
                }
                let requested = receipt_rows
                    .iter()
                    .filter(|receipt| receipt.status == ApplyStatus::Requested)
                    .count();
                let pending = receipt_rows
                    .iter()
                    .filter(|receipt| receipt.status == ApplyStatus::Pending)
                    .count();
                let applied = receipt_rows
                    .iter()
                    .filter(|receipt| receipt.status == ApplyStatus::Applied)
                    .count();
                let enough = if outer == 0 {
                    group_accepted && requested == 3 && pending == 3
                } else if outer == DYNAMIC_MEASUREMENT_CALLBACK_INDEX {
                    applied == 3
                } else {
                    true
                };
                if enough || std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }

        let measurement_after = rig
            .base
            .host
            .audio_counters(rig.base.handle)
            .expect("audio counters");
        let measurement_passthrough_delta = measurement_after
            .passthrough_submits
            .saturating_sub(measurement_before.passthrough_submits);
        let measurement_dropped_delta = measurement_after
            .dropped_submits
            .saturating_sub(measurement_before.dropped_submits);
        let measurement_dropped_slot_busy_delta = measurement_after
            .dropped_submits_slot_busy
            .saturating_sub(measurement_before.dropped_submits_slot_busy);
        let measurement_dropped_chan_full_delta = measurement_after
            .dropped_submits_chan_full
            .saturating_sub(measurement_before.dropped_submits_chan_full);
        let measurement_results_failed_delta = measurement_after
            .results_failed_observed
            .saturating_sub(measurement_before.results_failed_observed);
        let measurement_results_dropped_delta = measurement_after
            .results_dropped
            .saturating_sub(measurement_before.results_dropped);
        let endpoint_errors = rig.base.control.snapshot().endpoint_errors;

        if !group_enqueued || !group_accepted || !group_rejections.is_empty() {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "group_acceptance",
                format!(
                    "group enqueued {group_enqueued}, accepted {group_accepted}, rejections {group_rejections:?}, enqueue error {group_enqueue_error:?}"
                ),
            );
        }
        let expected_tokens = [DYNAMIC_TOKEN_STOP, DYNAMIC_TOKEN_SEEK, DYNAMIC_TOKEN_PLAY];
        let mut atomic_receipt_proof = true;
        for status in [
            ApplyStatus::Requested,
            ApplyStatus::Pending,
            ApplyStatus::Applied,
        ] {
            let tokens = receipt_rows
                .iter()
                .filter(|receipt| receipt.status == status)
                .filter_map(|receipt| receipt.correlation)
                .map(ScheduleCorrelationToken::get)
                .collect::<Vec<_>>();
            if tokens != expected_tokens {
                atomic_receipt_proof = false;
            }
        }
        for receipt in &receipt_rows {
            if receipt.requested_frame.frame() != apply_frame
                || receipt.requested_frame.epoch().get() != 0
                || (receipt.status == ApplyStatus::Applied
                    && receipt.applied_frame.map(EngineFrame::frame) != Some(apply_frame))
            {
                atomic_receipt_proof = false;
            }
        }
        if !atomic_receipt_proof {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "atomic_receipt",
                format!(
                    "receipt rows do not prove same-frame FIFO Stop/Seek/Play at {apply_frame}: {receipt_rows:?}"
                ),
            );
        }

        let mut expected_geometry: Vec<(u64, u64, u32)> = vec![
            (0_u64, 0_u64, window),
            (1, u64::from(window), window),
            (2, measurement_start, boundary),
            (
                2,
                measurement_start + u64::from(boundary),
                window - boundary,
            ),
        ];
        for outer in 3..run.callback_count {
            expected_geometry.push((outer, outer * u64::from(window), window));
        }
        if physical_rows.len() != expected_geometry.len() {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "outcome_count",
                format!(
                    "expected {} process outcome rows, got {}",
                    expected_geometry.len(),
                    physical_rows.len()
                ),
            );
        }
        for (index, ((expected_callback, expected_start, expected_frames), row)) in
            expected_geometry
                .iter()
                .zip(physical_rows.iter())
                .enumerate()
        {
            if row.ordinal != *expected_callback
                || row.start != *expected_start
                || row.frames != *expected_frames
            {
                oracle_fail(
                    &mut failures,
                    &mut failure_kind,
                    "physical_geometry",
                    format!(
                        "row {index}: expected callback {expected_callback}/start {expected_start}/frames {expected_frames}, got callback {}/start {}/frames {}",
                        row.ordinal, row.start, row.frames
                    ),
                );
            }
        }
        let measurement_rows = physical_rows.get(2..4).unwrap_or(&[]);
        let split_proof = measurement_rows.len() == 2
            && measurement_rows[0].frames == boundary
            && measurement_rows[1].frames == window - boundary
            && measurement_rows[0].start == measurement_start
            && measurement_rows[1].start == apply_frame
            && measurement_rows
                .iter()
                .all(|row| row.provenance == "observed");
        if !split_proof {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "split_proof",
                format!(
                    "measurement rows are not observed chained exact B/W-B rows: {measurement_rows:?}"
                ),
            );
        }
        let post_rows = physical_rows.get(4..).unwrap_or(&[]);
        let outer_return_proof = post_rows.len() == expected_geometry.len().saturating_sub(4)
            && post_rows
                .iter()
                .all(|row| row.frames == window && row.provenance == "observed");
        if !outer_return_proof {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "outer_return",
                format!(
                    "post-measurement callbacks do not return to observed fixed W rows: {post_rows:?}"
                ),
            );
        }

        let warmup_rows = physical_rows
            .iter()
            .filter(|row| row.provenance == "substituted_latency_warmup")
            .collect::<Vec<_>>();
        let warmup_exclusions = warmup_rows.len() as u64;
        let warmup_range_start = warmup_rows.iter().map(|row| row.start).min();
        let warmup_range_end = warmup_rows
            .iter()
            .map(|row| row.start + u64::from(row.frames))
            .max();

        let click_offsets = independent_click_frames(
            run.seek_frame,
            DYNAMIC_TEMPO_BPM_MILLI,
            DYNAMIC_PPQN,
            usize::try_from(window - boundary).expect("small remainder"),
            48_000,
        );
        if click_offsets != [run.expected_click_offset] {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "independent_click_law",
                format!(
                    "independent click offsets must be [{}], got {click_offsets:?}",
                    run.expected_click_offset
                ),
            );
        }
        let independent_click_source_frame =
            apply_frame + u64::try_from(click_offsets[0]).expect("click offset");
        let independent_fixed_latency_frames = DYNAMIC_LOOKAHEAD_BLOCKS * window;
        let expected_click_output_frame =
            independent_click_source_frame + u64::from(independent_fixed_latency_frames);
        let mut click_positions = Vec::<u64>::new();
        for index in usize::try_from(u64::from(independent_fixed_latency_frames))
            .expect("small latency")..left_stream.len()
        {
            if index < right_stream.len()
                && left_stream[index].to_bits() == 0.5_f32.to_bits()
                && right_stream[index].to_bits() == 0.5_f32.to_bits()
            {
                click_positions.push(index as u64);
            }
        }
        let observed_click_frame = click_positions.first().copied();
        let click_match =
            dynamic_click_expectation_match(&click_positions, expected_click_output_frame);
        let sensitivity_plus_one_match = dynamic_click_expectation_match(
            &click_positions,
            expected_click_output_frame.saturating_add(1),
        );
        let sensitivity_minus_one_match = expected_click_output_frame > 0
            && dynamic_click_expectation_match(&click_positions, expected_click_output_frame - 1);
        let sensitivity_pass =
            click_match && !sensitivity_plus_one_match && !sensitivity_minus_one_match;
        if !click_match {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "click_mismatch",
                format!(
                    "expected click output frame {expected_click_output_frame}, observed {observed_click_frame:?}, all {click_positions:?}"
                ),
            );
        }
        if run.callback_count > DYNAMIC_CALLBACK_COUNT
            && click_positions.contains(&(expected_click_output_frame + 1))
        {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "immediate_continuation_duplicate",
                format!(
                    "immediate interior continuation duplicated the click at output frame {}",
                    expected_click_output_frame + 1
                ),
            );
        }
        if case.name == "W128/B100" && !sensitivity_pass {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "sensitivity",
                format!(
                    "positive-control sensitivity failed: correct {click_match}, plus-one {sensitivity_plus_one_match}, minus-one {sensitivity_minus_one_match}"
                ),
            );
        }

        if measurement_passthrough_delta != 0
            || measurement_dropped_delta != 0
            || measurement_results_failed_delta != 0
            || measurement_results_dropped_delta != 0
        {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "fallback_counter",
                format!(
                    "measurement deltas: passthrough {measurement_passthrough_delta}, dropped {measurement_dropped_delta}, result_failed {measurement_results_failed_delta}, result_dropped {measurement_results_dropped_delta}"
                ),
            );
        }
        if outcome_loss_while_draining != 0 || outcome_overflows_after != 0 {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "outcome_loss",
                format!(
                    "outcome loss while draining {outcome_loss_while_draining}, cumulative {outcome_overflows_after}"
                ),
            );
        }
        if report_loss_while_draining != 0 || report_overflows_after != 0 {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "report_loss",
                format!(
                    "report loss while draining {report_loss_while_draining}, cumulative {report_overflows_after}"
                ),
            );
        }
        if endpoint_errors != 0 || !critical_reports.is_empty() {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "critical_report",
                format!("endpoint errors {endpoint_errors}, critical reports {critical_reports:?}"),
            );
        }
        if rig.base.host.lifecycle_state(rig.base.handle) != Some(LifecycleState::Processing) {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "lifecycle",
                format!(
                    "instance is not Processing: {:?}",
                    rig.base.host.lifecycle_state(rig.base.handle)
                ),
            );
        }

        let surface_ok = rig.surface_ok;
        let fixed_latency_frames = rig.fixed_latency_frames;
        let lookahead_blocks = rig.lookahead_blocks;
        let token = rig.base.control.endpoint_detach_token();
        let base = rig.base;
        let AttachRig {
            mut host,
            handle: _,
            _runtime: runtime,
            rt,
            control,
            input_tx,
            src_out: _,
            sink_in: _,
        } = base;
        drop(input_tx);
        drop(control);
        drop(rt);
        drop(runtime);
        let detach_receipt_status = token.map_or_else(
            || "missing_token".to_owned(),
            |token| format!("{:?}", host.endpoint_detach_receipt(token).status),
        );
        if detach_receipt_status != "Success" {
            oracle_fail(
                &mut failures,
                &mut failure_kind,
                "receipt_loss",
                format!("endpoint detach receipt status is {detach_receipt_status}"),
            );
        }

        let raw_pass = failures.is_empty();
        let verdict = if raw_pass && positive_control_pass {
            "pass"
        } else if case.name != "W128/B100" && !positive_control_pass {
            "invalid"
        } else {
            "fail"
        };
        let (first_false_layer, first_false_confidence) = dynamic_first_false_layer(failure_kind);
        DynamicOracleOutcome {
            verdict,
            failure_kind,
            failure_detail: failures.join("; "),
            first_false_layer,
            first_false_confidence,
            group_proof: DynamicGroupProof {
                group_enqueued,
                group_accepted,
                atomic_receipt_proof,
            },
            group_enqueue_error,
            group_rejections,
            receipt_rows,
            physical_rows,
            physical_proof: DynamicPhysicalProof {
                split_proof,
                outer_return_proof,
                click_match,
            },
            independent_click_source_frame,
            expected_click_output_frame,
            observed_click_frame,
            click_positions,
            sensitivity_proof: DynamicSensitivityProof {
                plus_one_match: sensitivity_plus_one_match,
                minus_one_match: sensitivity_minus_one_match,
            },
            sensitivity_verdict: if sensitivity_pass { "pass" } else { "fail" },
            warmup_exclusions,
            warmup_range_start,
            warmup_range_end,
            fixed_latency_frames,
            lookahead_blocks,
            measurement_before,
            measurement_after,
            measurement_passthrough_delta,
            measurement_dropped_delta,
            measurement_dropped_slot_busy_delta,
            measurement_dropped_chan_full_delta,
            measurement_results_failed_delta,
            measurement_results_dropped_delta,
            outcome_overflows_before,
            outcome_overflows_after,
            outcome_loss_while_draining,
            report_overflows_before,
            report_overflows_after,
            report_loss_while_draining,
            endpoint_errors,
            critical_reports,
            detach_receipt_status,
            surface_ok,
        }
    }

    fn dynamic_counter_json(snapshot: &ruviform_plugin_host::AudioCounterSnapshot) -> String {
        format!(
            "{{\"passthrough_submits\":{},\"dropped_submits\":{},\"dropped_submits_slot_busy\":{},\"dropped_submits_chan_full\":{},\"results_failed_observed\":{},\"results_dropped\":{}}}",
            snapshot.passthrough_submits,
            snapshot.dropped_submits,
            snapshot.dropped_submits_slot_busy,
            snapshot.dropped_submits_chan_full,
            snapshot.results_failed_observed,
            snapshot.results_dropped
        )
    }

    fn json_opt_u64(value: Option<u64>) -> String {
        value.map_or_else(|| "null".to_owned(), |value| value.to_string())
    }

    fn receipt_status_name(status: ApplyStatus) -> &'static str {
        match status {
            ApplyStatus::Requested => "requested",
            ApplyStatus::Pending => "pending",
            ApplyStatus::Applied => "applied",
            ApplyStatus::Rejected => "rejected",
            _ => "unknown",
        }
    }

    fn dynamic_receipts_json(receipts: &[AppliedReceipt]) -> String {
        receipts
            .iter()
            .map(|receipt| {
                format!(
                    "{{\"correlation\":{},\"status\":\"{}\",\"requested_frame\":{},\"applied_frame\":{},\"epoch\":{},\"reject_reason\":{},\"degradation\":{}}}",
                    receipt.correlation.map_or(0, ScheduleCorrelationToken::get),
                    receipt_status_name(receipt.status),
                    receipt.requested_frame.frame(),
                    json_opt_u64(receipt.applied_frame.map(EngineFrame::frame)),
                    receipt.requested_frame.epoch().get(),
                    receipt.reason.map_or_else(|| "null".to_owned(), |reason| format!("\"{reason:?}\"")),
                    receipt.degradation.map_or_else(|| "null".to_owned(), |degradation| format!("\"{degradation:?}\"")),
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    #[expect(clippy::too_many_lines)]
    fn dynamic_oracle_row_json(
        outcome: &DynamicOracleOutcome,
        run: DynamicFrameOracleRun,
    ) -> String {
        let case = run.case;
        let physical = outcome
            .physical_rows
            .iter()
            .enumerate()
            .map(|(ordinal, row)| {
                format!(
                    "{{\"ordinal\":{},\"callback\":{},\"start\":{},\"frames\":{},\"provenance\":\"{}\"}}",
                    ordinal, row.ordinal, row.start, row.frames, row.provenance
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let fixture = super::fixture_path();
        let runner = std::path::PathBuf::from(super::runner_program());
        let apply_frame =
            DYNAMIC_MEASUREMENT_CALLBACK_INDEX * u64::from(case.window) + u64::from(case.split);
        let measurement_start = DYNAMIC_MEASUREMENT_CALLBACK_INDEX * u64::from(case.window);
        let rejections = outcome
            .group_rejections
            .iter()
            .map(|value| format!("\"{}\"", json_escape(value)))
            .collect::<Vec<_>>()
            .join(",");
        let critical = outcome
            .critical_reports
            .iter()
            .map(|value| format!("\"{}\"", json_escape(value)))
            .collect::<Vec<_>>()
            .join(",");
        let clicks = outcome
            .click_positions
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let failure_kind = outcome.failure_kind.map_or_else(
            || "null".to_owned(),
            |kind| format!("\"{}\"", json_escape(kind)),
        );
        let enqueue_error = outcome.group_enqueue_error.as_ref().map_or_else(
            || "null".to_owned(),
            |value| format!("\"{}\"", json_escape(value)),
        );
        format!(
            "{{\"schema\":\"rf1217.dynamic-transport-row.v1\",\"abi\":\"clap\",\"case\":\"{}\",\"base_sha\":\"{}\",\"measurement_head_sha\":\"{}\",\"measurement_head_tree_sha\":\"{}\",\"adapter_revision\":\"{}\",\"fixture_cdylib_path\":\"{}\",\"fixture_cdylib_sha256\":\"{}\",\"runner_path\":\"{}\",\"runner_sha256\":\"{}\",\"activation_geometry\":{{\"sample_rate\":48000,\"min_frames\":1,\"max_frames\":{},\"channels\":2}},\"endpoint_geometry\":{{\"max_frames\":{},\"channels\":2}},\"compiler_geometry\":{{\"max_frames\":{}}},\"outer_callback_geometry\":{{\"frames\":{},\"callback_count\":{},\"measurement_callback_index\":{},\"measurement_start\":{}}},\"lookahead_blocks\":{},\"fixed_latency_frames\":{},\"window_frames\":{},\"interior_boundary_frames\":{},\"absolute_apply_frame\":{},\"absolute_apply_epoch\":0,\"seek_target\":{{\"media_frame\":{},\"tempo_bpm_milli\":{},\"ppqn\":{},\"projected_position_ticks\":{}}},\"command_order\":[\"stop\",\"seek\",\"play\"],\"correlation_tokens\":{{\"stop\":{},\"seek\":{},\"play\":{}}},\"group\":{{\"enqueued\":{},\"enqueue_error\":{},\"accepted\":{},\"rejections\":[{}]}},\"atomic_receipt_proof\":{},\"receipt_rows\":[{}],\"physical_rows\":[{}],\"split_proof\":{},\"outer_return_proof\":{},\"warmup_exclusions\":{{\"count\":{},\"range_start\":{},\"range_end\":{}}},\"independent_click\":{{\"source_frame\":{},\"output_frame\":{},\"fixed_latency_frames\":{},\"tempo_bpm_milli\":{},\"ppqn\":{},\"sample_rate\":48000}},\"observed_click_frame\":{},\"click_positions\":[{}],\"click_match\":{},\"sensitivity\":{{\"plus_one_match\":{},\"minus_one_match\":{},\"plus_one_verdict\":\"{}\",\"minus_one_verdict\":\"{}\",\"verdict\":\"{}\",\"scope\":\"{}\"}},\"counters\":{{\"before\":{},\"after\":{},\"delta\":{{\"measurement_passthrough\":{},\"measurement_dropped\":{},\"measurement_dropped_slot_busy\":{},\"measurement_dropped_chan_full\":{},\"measurement_results_failed\":{},\"measurement_results_dropped\":{}}}}},\"loss\":{{\"outcome_overflows_before\":{},\"outcome_overflows_after\":{},\"outcome_loss_while_draining\":{},\"report_overflows_before\":{},\"report_overflows_after\":{},\"report_loss_while_draining\":{}}},\"endpoint_errors\":{},\"critical_reports\":[{}],\"detach_receipt_status\":\"{}\",\"opt_in_surface\":{},\"verdict\":\"{}\",\"failure_kind\":{},\"failure_detail\":\"{}\",\"first_false_layer\":\"{}\",\"first_false_confidence\":\"{}\"}}",
            case.name,
            json_escape(&git_rev(&["merge-base", "HEAD", "origin/main"])),
            json_escape(&git_rev(&["rev-parse", "HEAD"])),
            json_escape(&git_rev(&["rev-parse", "HEAD^{tree}"])),
            ruviform_plugin_clap::host::ADAPTER_REVISION,
            json_escape(&fixture.display().to_string()),
            sha256_file(&fixture),
            json_escape(&runner.display().to_string()),
            sha256_file(&runner),
            case.window,
            case.window,
            case.window,
            case.window,
            run.callback_count,
            DYNAMIC_MEASUREMENT_CALLBACK_INDEX,
            measurement_start,
            outcome.lookahead_blocks,
            outcome.fixed_latency_frames,
            case.window,
            case.split,
            apply_frame,
            run.seek_frame,
            DYNAMIC_TEMPO_BPM_MILLI,
            DYNAMIC_PPQN,
            run.seek_frame,
            DYNAMIC_TOKEN_STOP,
            DYNAMIC_TOKEN_SEEK,
            DYNAMIC_TOKEN_PLAY,
            outcome.group_proof.group_enqueued,
            enqueue_error,
            outcome.group_proof.group_accepted,
            rejections,
            outcome.group_proof.atomic_receipt_proof,
            dynamic_receipts_json(&outcome.receipt_rows),
            physical,
            outcome.physical_proof.split_proof,
            outcome.physical_proof.outer_return_proof,
            outcome.warmup_exclusions,
            json_opt_u64(outcome.warmup_range_start),
            json_opt_u64(outcome.warmup_range_end),
            outcome.independent_click_source_frame,
            outcome.expected_click_output_frame,
            DYNAMIC_LOOKAHEAD_BLOCKS * case.window,
            DYNAMIC_TEMPO_BPM_MILLI,
            DYNAMIC_PPQN,
            json_opt_u64(outcome.observed_click_frame),
            clicks,
            outcome.physical_proof.click_match,
            outcome.sensitivity_proof.plus_one_match,
            outcome.sensitivity_proof.minus_one_match,
            if outcome.sensitivity_proof.plus_one_match {
                "pass"
            } else {
                "fail"
            },
            if outcome.sensitivity_proof.minus_one_match {
                "pass"
            } else {
                "fail"
            },
            outcome.sensitivity_verdict,
            if case.name == "W128/B100" {
                "positive_control"
            } else {
                "inherited_positive_control"
            },
            dynamic_counter_json(&outcome.measurement_before),
            dynamic_counter_json(&outcome.measurement_after),
            outcome.measurement_passthrough_delta,
            outcome.measurement_dropped_delta,
            outcome.measurement_dropped_slot_busy_delta,
            outcome.measurement_dropped_chan_full_delta,
            outcome.measurement_results_failed_delta,
            outcome.measurement_results_dropped_delta,
            outcome.outcome_overflows_before,
            outcome.outcome_overflows_after,
            outcome.outcome_loss_while_draining,
            outcome.report_overflows_before,
            outcome.report_overflows_after,
            outcome.report_loss_while_draining,
            outcome.endpoint_errors,
            critical,
            json_escape(&outcome.detach_receipt_status),
            outcome.surface_ok,
            outcome.verdict,
            failure_kind,
            json_escape(&outcome.failure_detail),
            json_escape(outcome.first_false_layer),
            json_escape(outcome.first_false_confidence),
        )
    }

    fn assert_dynamic_oracle_row_schema(json: &str) {
        for key in [
            "schema",
            "abi",
            "case",
            "base_sha",
            "measurement_head_sha",
            "measurement_head_tree_sha",
            "adapter_revision",
            "fixture_cdylib_path",
            "fixture_cdylib_sha256",
            "runner_path",
            "runner_sha256",
            "activation_geometry",
            "endpoint_geometry",
            "compiler_geometry",
            "outer_callback_geometry",
            "lookahead_blocks",
            "fixed_latency_frames",
            "window_frames",
            "interior_boundary_frames",
            "absolute_apply_frame",
            "absolute_apply_epoch",
            "seek_target",
            "command_order",
            "correlation_tokens",
            "group",
            "atomic_receipt_proof",
            "receipt_rows",
            "physical_rows",
            "split_proof",
            "outer_return_proof",
            "warmup_exclusions",
            "independent_click",
            "observed_click_frame",
            "click_positions",
            "click_match",
            "sensitivity",
            "counters",
            "loss",
            "endpoint_errors",
            "critical_reports",
            "detach_receipt_status",
            "opt_in_surface",
            "verdict",
            "failure_kind",
            "failure_detail",
            "first_false_layer",
            "first_false_confidence",
        ] {
            assert!(
                json.contains(&format!("\"{key}\":")),
                "rf1217 dynamic row is missing required key {key}: {json}"
            );
        }
    }

    fn dynamic_summary_json(
        outcomes: &[(DynamicFrameOracleRun, DynamicOracleOutcome)],
        reproduction_verdict: &str,
        first_false_layer: &str,
        first_false_confidence: &str,
    ) -> String {
        let rows = outcomes
            .iter()
            .map(|(run, outcome)| {
                format!(
                    "{{\"case\":\"{}\",\"verdict\":\"{}\",\"failure_kind\":{},\"click_match\":{},\"first_false_layer\":\"{}\"}}",
                    run.case.name,
                    outcome.verdict,
                    outcome.failure_kind.map_or_else(
                        || "null".to_owned(),
                        |kind| format!("\"{}\"", json_escape(kind)),
                    ),
                    outcome.physical_proof.click_match,
                    json_escape(outcome.first_false_layer),
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        format!(
            "{{\"schema\":\"rf1217.dynamic-transport-summary.v1\",\"abi\":\"clap\",\"reproduction_verdict\":\"{}\",\"first_false_layer\":\"{}\",\"first_false_confidence\":\"{}\",\"rows\":[{}]}}",
            json_escape(reproduction_verdict),
            json_escape(first_false_layer),
            json_escape(first_false_confidence),
            rows
        )
    }

    /// rf#1217 dynamic interior scheduled transport reproduction oracle.
    /// This test gates oracle completeness/non-vacuity. Per-case product
    /// Pass/Fail/Invalid verdicts remain machine-readable evidence, so a
    /// reproduced tiny-edge defect is disclosed rather than converted into a
    /// canonical-lane regression gate before the later fix slice.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_frame_indexed_dynamic_interior_transport_oracle_matrix() {
        let mut outcomes = Vec::new();
        let control_run = ppqn960_oracle_run(FRAME_ORACLE_CASES[0]);
        let control = run_dynamic_frame_indexed_case(control_run, true);
        let positive_control_pass =
            control.verdict == "pass" && control.sensitivity_verdict == "pass";
        let control_json = dynamic_oracle_row_json(&control, control_run);
        assert_dynamic_oracle_row_schema(&control_json);
        println!("RF1217_DYNAMIC_TRANSPORT_ROW_JSON={control_json}");
        outcomes.push((control_run, control));
        for &case in &FRAME_ORACLE_CASES[1..] {
            let run = ppqn960_oracle_run(case);
            let outcome = run_dynamic_frame_indexed_case(run, positive_control_pass);
            let row_json = dynamic_oracle_row_json(&outcome, run);
            assert_dynamic_oracle_row_schema(&row_json);
            println!("RF1217_DYNAMIC_TRANSPORT_ROW_JSON={row_json}");
            outcomes.push((run, outcome));
        }

        let reproduction_verdict = if !positive_control_pass {
            "inconclusive"
        } else if outcomes.iter().any(|(run, outcome)| {
            run.case.name != "W128/B100"
                && !outcome.physical_proof.click_match
                && outcome.measurement_passthrough_delta == 0
                && outcome.measurement_dropped_delta == 0
                && outcome.measurement_results_failed_delta == 0
                && outcome.measurement_results_dropped_delta == 0
                && outcome.outcome_overflows_after == 0
                && outcome.report_overflows_after == 0
                && outcome.endpoint_errors == 0
        }) {
            "upstream_reproduced"
        } else if outcomes
            .iter()
            .filter(|(run, _)| run.case.name != "W128/B100")
            .all(|(_, outcome)| outcome.verdict == "pass")
        {
            "upstream_not_reproduced"
        } else {
            "inconclusive"
        };
        let first_false = outcomes
            .iter()
            .find(|(_, outcome)| outcome.verdict == "fail")
            .map_or(("none", "high"), |(_, outcome)| {
                (outcome.first_false_layer, outcome.first_false_confidence)
            });
        let summary = dynamic_summary_json(
            &outcomes,
            reproduction_verdict,
            first_false.0,
            first_false.1,
        );
        println!("RF1217_DYNAMIC_TRANSPORT_SUMMARY_JSON={summary}");
        assert!(
            positive_control_pass,
            "rf1217 dynamic oracle positive control or sensitivity is invalid; tiny-edge rows are not usable evidence"
        );
        assert_eq!(
            outcomes.len(),
            FRAME_ORACLE_CASES.len(),
            "rf1217 dynamic oracle did not emit the complete ABI-local matrix"
        );
    }

    /// rf#1220 real-ABI PPQN conversion oracle: project PPQN 480 must
    /// preserve half-frame phase through the adapter-visible PPQN 960
    /// continuous musical position. The W100/B1 row seeks one frame before
    /// a beat, so exact transport clicks at 402 while legacy nearest-even
    /// rewinds it to 401. The W100/B99 row runs one extra callback so
    /// legacy immediate-continuation duplication at 500 is observable;
    /// W128/B100 remains the positive-control and ±1-frame sensitivity gate.
    #[test]
    #[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
    fn attach_frame_indexed_ppqn480_conversion_tiny_interior_oracle() {
        let mut outcomes = Vec::new();
        let control_run = RF1220_PPQN480_ORACLE_RUNS[0];
        let control = run_dynamic_frame_indexed_case(control_run, true);
        let positive_control_pass =
            control.verdict == "pass" && control.sensitivity_verdict == "pass";
        let control_json = dynamic_oracle_row_json(&control, control_run);
        assert_dynamic_oracle_row_schema(&control_json);
        println!("RF1220_PPQN_TRANSPORT_ROW_JSON={control_json}");
        outcomes.push((control_run, control));
        for &run in &RF1220_PPQN480_ORACLE_RUNS[1..] {
            let outcome = run_dynamic_frame_indexed_case(run, positive_control_pass);
            let row_json = dynamic_oracle_row_json(&outcome, run);
            assert_dynamic_oracle_row_schema(&row_json);
            println!("RF1220_PPQN_TRANSPORT_ROW_JSON={row_json}");
            outcomes.push((run, outcome));
        }
        assert!(
            positive_control_pass,
            "rf1220 PPQN conversion oracle positive control or ±1-frame sensitivity is invalid"
        );
        let failures = outcomes
            .iter()
            .filter(|(run, outcome)| {
                run.case.name != "W128/B100"
                    && (outcome.verdict != "pass" || outcome.sensitivity_verdict != "pass")
            })
            .map(|(run, outcome)| {
                format!(
                    "{}:{}:{}",
                    run.case.name, outcome.verdict, outcome.failure_detail
                )
            })
            .collect::<Vec<_>>();
        assert!(
            failures.is_empty(),
            "rf1220 PPQN480→960 tiny interior split rows are not frame-exact: {failures:?}"
        );
    }
}

/// rf#1089 — the read-only contract over the real out-of-process L1
/// path. The typed reject is decided on `ParamInfo` enumerated from
/// the real fixture binary through the production ABI; the rejected
/// write never enters plan/dispatch/ledger; the writable positive
/// control is the only write that reaches PCM through the spawned
/// child; and even a rogue direct event for the read-only id rides
/// the wire without ever perturbing the gain law — the fixture does
/// not consume it, so the read-only value is invariant at its
/// default.
///
/// Production ABI enumeration of the real binary (in-process probe):
/// the L1 wire carries no parameter-metadata query verb — the audio
/// L1 metadata/current-value query API is an explicit rf#1089
/// non-goal — so the typed-reject decision is taken on the same
/// binary's production enumeration here, while the write path under
/// test is the real out-of-process host route.
fn enumerate_test_gain_params() -> Vec<ruviform_plugin_core::ParamInfo> {
    use ruviform_plugin_clap::host::ClapLibrary;
    use ruviform_plugin_core::PluginFactory;

    let library = ClapLibrary::load(fixture_path()).expect("fixture dlopen succeeds");
    let probe = library.factories()[0].create();
    let params: Vec<_> = probe.params().to_vec();
    assert_eq!(
        params.len(),
        2,
        "test_gain exposes writable gain plus the read-only capability"
    );
    let readonly = params[1];
    assert_eq!(readonly.id, ParamId(1));
    assert_eq!(readonly.name, "ReadOnlyMeter");
    assert!(readonly.flags.contains(ParamFlags::READONLY));
    params
}

/// rf#1089 — binding/plan/ledger oracle over the real enumeration:
/// the rejected read-only write never enters the transport plan, the
/// accepted writable write is the only ledgered dispatch. Returns the
/// pinned bindings for the post-session invariance check.
fn build_l1_write_oracle(
    params: &[ruviform_plugin_core::ParamInfo],
) -> (
    ruviform_audio_plugin_bridge::ParamTargetTable,
    ruviform_audio_plugin_bridge::TargetId,
    ruviform_audio_plugin_bridge::TargetId,
    ruviform_audio_plugin_bridge::ParamBinding,
    ruviform_audio_plugin_bridge::ParamBinding,
) {
    use std::sync::Arc;

    use ruviform_audio_plugin_bridge::{
        DispatchStage, ParamDispatchLedger, ParamTargetTable, TargetId, TargetResolution,
    };
    use ruviform_graph::{GraphBuilder, NodeDef, NodeKind};
    use ruviform_media_core::{MediaTime, PlanGeneration, TransportPlanBuilder};
    use ruviform_plugin_core::{ParamWriteMeans, ParamWriteRejection, check_param_write_for};

    let mut graph = GraphBuilder::new();
    let (node, _) = graph.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: Vec::new(),
    });
    let mut table = ParamTargetTable::new();
    let gain_target = TargetId(1);
    let readonly_target = TargetId(2);
    let gain_binding = table.bind(gain_target, node, ParamId(0), params).unwrap();
    let readonly_binding = table
        .bind(readonly_target, node, ParamId(1), params)
        .unwrap();

    let base = TimeBase::sample_rate(48_000).unwrap();
    let mut plan_builder = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1));
    let TargetResolution::Resolved(readonly_now) = table.resolve(readonly_target) else {
        panic!("readonly target is bound");
    };
    assert_eq!(
        check_param_write_for(params, readonly_now.param, ParamWriteMeans::TimedEvent),
        Err(ParamWriteRejection::ReadOnly),
    );
    let TargetResolution::Resolved(gain_now) = table.resolve(gain_target) else {
        panic!("gain target is bound");
    };
    plan_builder
        .event(
            MediaTime::new(0, base),
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: gain_now.param,
                value: ParamValue::new(0.75).unwrap(),
            }),
        )
        .unwrap();
    let plan = Arc::new(plan_builder.build());
    let mut ledger = ParamDispatchLedger::new();
    assert_eq!(ledger.record_plan(&plan, &table, node), 1);
    assert!(ledger.query(readonly_target).is_none());
    assert!(matches!(
        ledger.query(gain_target).expect("gain ledgered").stage,
        DispatchStage::Scheduled
    ));
    (
        table,
        gain_target,
        readonly_target,
        gain_binding,
        readonly_binding,
    )
}

/// rf#1089 — the out-of-process write path oracle: constant input
/// `0.5/-0.25`, every call carries the accepted gain write
/// (normalized 0.75 → plain 1.5 — resent structurally like the
/// full-series oracle, so a dropped submit re-lands it) plus a rogue
/// direct event for the read-only id. Matched blocks must be
/// bit-exact either unity pass-through (pre-delivery) or ×1.5
/// (post-delivery); once a ×1.5 block is observed no later matched
/// block may regress — the rogue read-only event never perturbs the
/// gain law, and were it misdelivered to the gain target (normalized
/// 0.0 → plain 0.0) the output would collapse to silence.
fn drive_l1_readonly_session(host: &mut PluginHost, handle: PluginHandle) {
    let events = [
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.75).unwrap(),
            }),
        ),
        Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(1),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ),
    ];
    let event_list = EventList::new(&events, FRAMES_U32).unwrap();
    let left_in = vec![0.5_f32; FRAMES];
    let right_in = vec![-0.25_f32; FRAMES];
    let input = [&left_in[..], &right_in[..]];
    let mut delivered = 0_u32;
    let mut seen_scaled = false;
    for call in 0..32_u32 {
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        thread::sleep(Duration::from_millis(5));
        let (result, deltas) = host_block(
            &mut *host,
            handle,
            &input,
            &mut out_left,
            &mut out_right,
            event_list,
        );
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        if call < 2 || deltas.passthrough > 0 {
            continue;
        }
        delivered += 1;
        let unity = out_left.iter().all(|&s| sample_eq(s, 0.5))
            && out_right.iter().all(|&s| sample_eq(s, -0.25));
        let scaled = out_left.iter().all(|&s| sample_eq(s, 0.75))
            && out_right.iter().all(|&s| sample_eq(s, -0.375));
        assert!(
            unity || scaled,
            "call {call}: matched block must follow the gain law exactly              (unity pre-delivery or ×1.5 post-delivery): {}",
            out_left[0]
        );
        if scaled {
            seen_scaled = true;
        } else {
            assert!(
                !seen_scaled,
                "call {call}: a matched block regressed to unity after ×1.5 delivery —                  the rogue read-only write must never perturb the gain law"
            );
        }
    }
    assert!(
        delivered >= 8,
        "the L1 pipeline barely delivered — {delivered} matched calls"
    );
    assert!(
        seen_scaled,
        "the writable positive control never reached PCM through the L1 path"
    );
}

/// rf#1089 — the read-only contract over the real out-of-process L1
/// path: typed reject on the real enumeration, plan/ledger negative
/// matrix, writable positive control through the spawned child,
/// rogue-event invariance, and post-session generation/enumeration
/// stability.
#[test]
#[ignore = "requires the workspace-built test-fixture cdylib and the `l1-runner`-feature L1 runner — `mise run test-l1-real-plugin` builds both and selects this test"]
fn real_test_plugin_l1_readonly_typed_reject_and_positive_control() {
    use ruviform_plugin_core::{ParamWriteMeans, ParamWriteRejection, check_param_write_for};

    assert_fixture_present();

    let params = enumerate_test_gain_params();

    // Typed-reject matrix on the real enumeration.
    for means in [ParamWriteMeans::TimedEvent, ParamWriteMeans::BlockBoundary] {
        assert_eq!(
            check_param_write_for(&params, ParamId(1), means),
            Err(ParamWriteRejection::ReadOnly),
            "{means:?} on the read-only parameter must typed-reject"
        );
    }
    assert_eq!(
        check_param_write_for(&params, ParamId(0), ParamWriteMeans::TimedEvent),
        Ok(()),
    );

    let (table, gain_target, readonly_target, gain_binding, readonly_binding) =
        build_l1_write_oracle(&params);

    // The real out-of-process host path: spawn, drive to Processing,
    // run the write-path oracle.
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(EXPECTED, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, EXPECTED.id);

    drive_to_processing(&mut host, handle);
    drive_l1_readonly_session(&mut host, handle);

    // Post-session invariance: pinned generations still resolve and a
    // fresh production enumeration of the same binary is identical —
    // write rejection advanced neither the binding generation nor the
    // parameter/descriptor identity.
    assert_eq!(
        table.resolve_pin(gain_target, gain_binding.generation),
        Some(gain_binding),
    );
    assert_eq!(
        table.resolve_pin(readonly_target, readonly_binding.generation),
        Some(readonly_binding),
    );
    let after = enumerate_test_gain_params();
    for (before, after) in params.iter().zip(after.iter()) {
        assert_eq!(before.id, after.id);
        assert_eq!(before.flags, after.flags);
        assert_eq!(before.name, after.name);
    }

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
#[ignore = "requires the workspace-built test_stateful cdylib and l1-runner"]
fn owner_callback_runs_while_idle_processing_and_stopped() {
    use ruviform_plugin_core::DirtyNotice;
    // Isolate the opt-in fixture probe from concurrent tests. The runner
    // inherits this flag only from the dedicated test process, not its parent.
    const FLAG: &str = "RUVIFORM_RF1379_PROBE";
    if std::env::var_os(FLAG).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "owner_callback_runs_while_idle_processing_and_stopped",
                "--ignored",
                "--nocapture",
            ])
            .env(FLAG, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert_fixture_present();
    let descriptor = PluginDescriptor {
        id: "org.ruviform-test.clap-test-stateful",
        name: "test_stateful",
        ..EXPECTED
    };
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(descriptor, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host, descriptor.id);
    let receipt = |host: &mut PluginHost| {
        let mut notices = Vec::new();
        host.drain_dirty_notices(handle, &mut notices).unwrap();
        assert_eq!(notices, [DirtyNotice::StateDirty]);
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    assert_eq!(host.service_control(handle), Err(HostError::Unsupported));
    // The first callback queues a second one. Only the second emits a
    // receipt and only if it is running on the plugin's init thread.
    thread::sleep(Duration::from_millis(200));
    receipt(&mut host);
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    for _ in 0..32 {
        host_block_transport(
            &mut host,
            handle,
            &mut [0.0; FRAMES],
            &mut [0.0; FRAMES],
            EventList::empty(FRAMES_U32),
            None,
        )
        .0
        .unwrap();
        thread::sleep(Duration::from_millis(4));
    }
    thread::sleep(Duration::from_millis(100));
    receipt(&mut host);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    thread::sleep(Duration::from_millis(150));
    receipt(&mut host);
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Activated)
    );
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.service_control(handle), Err(HostError::InvalidHandle));
}

fn in_midi2_probe_process() -> bool {
    const FLAG: &str = "RUVIFORM_RF1332_PROBE";
    if std::env::var_os(FLAG).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "real_midi2_raw_delivery_and_reverse_note_attribute",
                "--ignored",
                "--nocapture",
            ])
            .env(FLAG, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return false;
    }
    true
}

#[test]
#[ignore = "requires the test_instrument cdylib and l1-runner"]
fn real_midi2_raw_delivery_and_reverse_note_attribute() {
    use ruviform_media_core::{MidiValue, NoteExpressionKind, NoteExpressionValue};
    if !in_midi2_probe_process() {
        return;
    }
    let make = |time, group, kind| {
        Event::new(
            time,
            EventKind::Midi(MidiEvent {
                group: MidiGroup::new(group).unwrap(),
                channel: MidiChannel::new(2).unwrap(),
                kind,
            }),
        )
    };
    let key = NoteKey::new(60).unwrap();
    let attribute = |t| {
        make(
            t,
            3,
            MidiKind::NoteAttribute {
                key,
                attribute_type: 3,
                data: 0x1234,
            },
        )
    };
    let events = [
        cc(2, 7, MidiValue::from_u7(63)),
        attribute(7),
        make(
            7,
            3,
            MidiKind::NoteOn {
                key,
                velocity: MidiValue::from_u16(0x8000),
            },
        ),
        make(8, 3, MidiKind::PerNotePitchBend { key, value: 1 }),
        cc(9, 7, 0x1234_5678),
        attribute(10), // must not bind to the release two frames later
        make(
            11,
            3,
            MidiKind::NoteExpression {
                key,
                note_id: None,
                kind: NoteExpressionKind::Vibrato,
                value: NoteExpressionValue::new(0.5).unwrap(),
            },
        ),
        make(12, 3, MidiKind::NoteOff { key, velocity: 0 }),
        attribute(16), // orphan must not leave this block
    ];
    assert_fixture_present();
    let (mut host, handle) = instrument_host();
    let mut reports = Vec::new();
    for _ in 0..2 {
        let (result, deltas) = host_block_transport(
            &mut host,
            handle,
            &mut [0.0; FRAMES],
            &mut [0.0; FRAMES],
            EventList::new(&events, FRAMES_U32).unwrap(),
            None,
        );
        result.unwrap();
        assert_eq!(deltas.dropped, 0);
        thread::sleep(Duration::from_millis(40));
    }
    let until = Instant::now() + Duration::from_secs(2);
    while reports.len() < 4 && Instant::now() < until {
        host.drain_output_reports(handle, &mut reports).unwrap();
        thread::sleep(Duration::from_millis(5));
    }
    let received_key = NoteKey::new(62).unwrap();
    let pair = [
        make(
            19,
            5,
            MidiKind::NoteAttribute {
                key: received_key,
                attribute_type: 3,
                data: 0x5678,
            },
        ),
        make(
            19,
            5,
            MidiKind::NoteOn {
                key: received_key,
                velocity: MidiValue::from_u16(0x4000),
            },
        ),
    ];
    assert_eq!(reports, [pair[0], pair[1], pair[0], pair[1]]);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// Exercise the same real ABI cases through the existing v21
/// child, including its report drain and cumulative event loss.
#[test]
#[ignore = "requires the test_instrument cdylib and l1-runner"]
fn real_clap_note_dialect_v21_l1() {
    let Some(probe) =
        note_dialect_contract::in_probe_process("real_clap_note_dialect_v21_l1", true)
    else {
        return;
    };
    assert_fixture_present();
    let (mut host, handle) = instrument_host();
    note_dialect_contract::check(&probe, |events| {
        let before = host.audio_counters(handle).unwrap().completed_blocks;
        let (result, deltas) = host_block_transport(
            &mut host,
            handle,
            &mut [0.0; FRAMES],
            &mut [0.0; FRAMES],
            EventList::new(events, FRAMES_U32).unwrap(),
            None,
        );
        assert_ne!(
            result.unwrap().status,
            ruviform_plugin_core::ProcessStatus::Error
        );
        assert_eq!(deltas.dropped, 0);
        let until = Instant::now() + Duration::from_secs(2);
        while host.audio_counters(handle).unwrap().completed_blocks == before {
            assert!(Instant::now() < until, "real ABI block did not complete");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            host.audio_counters(handle).unwrap().completed_blocks,
            before + 1
        );
        let mut reports = Vec::new();
        host.drain_output_reports(handle, &mut reports).unwrap();
        (reports, host.event_loss_stats(handle).unwrap().unwrap())
    });
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// Two actual CLAP process blocks without an intervening report drain.
/// The later block has smaller relative offsets, so globally sorting
/// the backlog would reverse the two correctly decoded event groups.
#[test]
#[ignore = "requires the test_instrument cdylib and l1-runner"]
fn real_clap_l1_reports_preserve_backlog_block_order() {
    use ruviform_media_core::MidiValue;
    const FLAG: &str = "RUVIFORM_RF1986_REPORT_ORDER";
    if std::env::var_os(FLAG).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "real_clap_l1_reports_preserve_backlog_block_order",
                "--ignored",
                "--nocapture",
            ])
            .env(FLAG, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    assert_fixture_present();
    let (mut host, handle) = instrument_host();
    for marker in [61, 62] {
        let before = host.audio_counters(handle).unwrap().completed_blocks;
        let events = [cc(2, 7, MidiValue::from_u7(marker))];
        let (result, deltas) = host_block_transport(
            &mut host,
            handle,
            &mut [0.0; FRAMES],
            &mut [0.0; FRAMES],
            EventList::new(&events, FRAMES_U32).unwrap(),
            None,
        );
        result.unwrap();
        assert_eq!(deltas.dropped, 0);
        // No extra audio submits or report drains: await this exact
        // correlated child completion before issuing the next block.
        let until = Instant::now() + Duration::from_secs(2);
        while host.audio_counters(handle).unwrap().completed_blocks == before {
            assert!(Instant::now() < until, "real ABI block did not complete");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            host.audio_counters(handle).unwrap().completed_blocks,
            before + 1
        );
    }
    let mut expected = Vec::new();
    for (offset, key) in [(20, 62), (20, 63), (4, 64), (4, 65)] {
        let key = NoteKey::new(key).unwrap();
        let event = |kind| {
            Event::new(
                offset,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::new(5).unwrap(),
                    channel: MidiChannel::new(2).unwrap(),
                    kind,
                }),
            )
        };
        expected.push(event(MidiKind::NoteAttribute {
            key,
            attribute_type: 3,
            data: 0x5678,
        }));
        expected.push(event(MidiKind::NoteOn {
            key,
            velocity: MidiValue::from_u16(0x4000),
        }));
    }
    let mut reports = Vec::new();
    host.drain_output_reports(handle, &mut reports).unwrap();
    assert_eq!(reports, expected);
    let stats = host.event_loss_stats(handle).unwrap().unwrap();
    assert_eq!(stats.input_skipped, 0);
    assert_eq!(stats.output_skipped, 0);
    assert_eq!(stats.output_refused, 0);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

/// Bind state to the actual editor, not `test_stateful` or a loopback codec.
#[cfg(feature = "c5-fixture")]
#[test]
#[ignore = "requires the c5-fixture cdylib and its dedicated L1 runner"]
fn c5_editor_state_live_l1() {
    const DEFAULT: &[u8] = b"RCE1\x00\x00\x00\x00\xff\xff\xff\xff";
    const DISTINCT: &[u8] = b"RCE1\x10\x32\x54\x76\xef\xcd\xab\x89";
    const EDITOR: PluginDescriptor = PluginDescriptor {
        id: "org.ruviform-test.clap-test-editor",
        name: "test_editor",
        ..EXPECTED
    };
    assert_fixture_present();
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(EDITOR, runner_program()))
        .unwrap();
    let first = instantiate(&mut host, EDITOR.id);
    let second = instantiate(&mut host, EDITOR.id);
    for handle in [first, second] {
        drive_to_processing(&mut host, handle);
    }
    let snapshot =
        |host: &mut PluginHost, handle| match host.execute(HostCommand::SaveState { handle }) {
            Ok(HostReply::State { bytes }) => bytes,
            other => panic!("missing CLAP editor state: {other:?}"),
        };
    let initial = snapshot(&mut host, first);
    assert_eq!(initial, DEFAULT);
    let restore = |bytes| HostCommand::RestoreState {
        handle: first,
        bytes,
    };
    assert_eq!(host.execute(restore(DISTINCT.to_vec())), Ok(HostReply::Ok));
    assert_eq!(snapshot(&mut host, first), DISTINCT);
    assert_eq!(snapshot(&mut host, second), DEFAULT);
    // The same GUI-capable instance now holds the nonzero bookmark. Count
    // only real child results, not warmup or stale passthrough blocks.
    let left = [0.125_f32; FRAMES];
    let right = [-0.25_f32; FRAMES];
    let mut matched = 0;
    for _ in 0..16 {
        thread::sleep(Duration::from_millis(10));
        let mut l = [0.0; FRAMES];
        let mut r = [0.0; FRAMES];
        let (result, deltas) = host_block(
            &mut host,
            first,
            &[&left, &right],
            &mut l,
            &mut r,
            EventList::empty(FRAMES_U32),
        );
        assert_eq!(result, Ok(ProcessResult::CONTINUE));
        if deltas.passthrough == 0 && deltas.dropped == 0 {
            assert!(l.iter().all(|&s| sample_eq(s, left[0])));
            assert!(r.iter().all(|&s| sample_eq(s, right[0])));
            matched += 1;
        }
    }
    assert!(host.audio_counters(first).is_some());
    assert!(matched >= 8, "only {matched} genuine CLAP editor blocks");
    assert_eq!(snapshot(&mut host, first), DISTINCT);
    let mut bad_version = initial.clone();
    bad_version[3] = b'2';
    let mut bad_complement = initial.clone();
    bad_complement[11] ^= 1;
    for bad in [
        Vec::new(),
        initial[..11].to_vec(),
        [DEFAULT, &[0]].concat(),
        bad_version,
        bad_complement,
    ] {
        assert_eq!(host.execute(restore(bad)), Err(HostError::PluginFailed));
        assert_eq!(snapshot(&mut host, first), DISTINCT);
    }
    assert_eq!(host.execute(restore(initial)), Ok(HostReply::Ok));
    assert_eq!(snapshot(&mut host, first), DEFAULT);
    for handle in [first, second] {
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}

/// Builds the out-of-process host for the GUI-capable `test_editor`
/// fixture with Dedicated isolation: descriptor registration, fixture
/// presence assertion, and host construction in one place so the pair
/// lane bodies stay within the line budget.
#[cfg(feature = "c5-fixture")]
fn dedicated_editor_host(id: &'static str) -> PluginHost {
    let mut spec = OutOfProcessSpec::new(
        PluginDescriptor {
            id,
            name: "test_editor",
            ..EXPECTED
        },
        runner_program(),
    );
    spec.isolation = ruviform_plugin_host::OutOfProcessIsolation::Dedicated;
    assert_fixture_present();
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    host
}

/// ABI/IPC control for the Windows-only pair lane. No GUI is opened, and
/// these short host blocks are not WASAPI or device-continuity evidence.
#[cfg(feature = "c5-fixture")]
#[test]
#[ignore = "requires separately built c5-fixture and dedicated L1 runner"]
fn c5_editor_pair_exit_and_recreate_preserves_other() {
    const ID: &str = "org.ruviform-test.clap-test-editor";
    const INITIAL: &[u8] = b"RCE1\x00\x00\x00\x00\xff\xff\xff\xff";
    const MARKED: &[u8] = b"RCE1\x10\x32\x54\x76\xef\xcd\xab\x89";
    let mut host = dedicated_editor_host(ID);
    let first = instantiate(&mut host, ID);
    let sibling = instantiate(&mut host, ID);
    let snapshot = |h: &mut PluginHost, handle| match h.execute(HostCommand::SaveState { handle }) {
        Ok(HostReply::State { bytes }) => bytes,
        other => panic!("missing CLAP state {other:?}"),
    };
    for handle in [first, sibling] {
        drive_to_processing(&mut host, handle);
    }
    host.execute(HostCommand::RestoreState {
        handle: sibling,
        bytes: MARKED.to_vec(),
    })
    .unwrap();
    let pcm = |h: &mut PluginHost, handle, level: f32, events| {
        let left = [level; FRAMES];
        let right = [-level * 0.5; FRAMES];
        let mut ol = [0.0; FRAMES];
        let mut or = [0.0; FRAMES];
        let (status, d) = host_block(h, handle, &[&left, &right], &mut ol, &mut or, events);
        assert_eq!(status, Ok(ProcessResult::CONTINUE));
        if d.passthrough == 0 && d.dropped == 0 {
            assert!(ol.iter().all(|&sample| sample_eq(sample, left[0])));
            assert!(or.iter().all(|&sample| sample_eq(sample, right[0])));
            true
        } else {
            false
        }
    };
    let phase = |h: &mut PluginHost, a, level| {
        let mut matched = [0, 0];
        for _ in 0..20 {
            let events = EventList::empty(FRAMES_U32);
            matched[0] += u32::from(pcm(h, a, level, events));
            matched[1] += u32::from(pcm(h, sibling, -0.25, events));
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            matched.iter().all(|&n| n >= 8),
            "insufficient real blocks: {matched:?}"
        );
    };
    phase(&mut host, first, 0.5);
    let fault = [Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(2.42 / 9.0).unwrap(),
        }),
    )];
    let _ = pcm(
        &mut host,
        first,
        0.5,
        EventList::new(&fault, FRAMES_U32).unwrap(),
    );
    let limit = Instant::now() + NOTIFY_TIMEOUT;
    let mut survivors = 0;
    while host.lifecycle_state(first) != Some(LifecycleState::Failed) && Instant::now() < limit {
        survivors += u32::from(pcm(&mut host, sibling, -0.25, EventList::empty(FRAMES_U32)));
        thread::sleep(Duration::from_millis(15));
    }
    for _ in 0..8 {
        survivors += u32::from(pcm(&mut host, sibling, -0.25, EventList::empty(FRAMES_U32)));
        thread::sleep(Duration::from_millis(15));
    }
    assert!(survivors >= 4);
    assert_eq!(host.lifecycle_state(first), Some(LifecycleState::Failed));
    let (failed, exit) = wait_host_notification(&mut host);
    assert_eq!(failed, first);
    assert_eq!(exit.code, Some(42));
    assert_eq!(snapshot(&mut host, sibling), MARKED);
    host.execute(HostCommand::Destroy { handle: first })
        .unwrap();
    let replacement = instantiate(&mut host, ID);
    assert_ne!(first, replacement);
    assert_ne!(sibling, replacement);
    drive_to_processing(&mut host, replacement);
    assert_eq!(snapshot(&mut host, replacement), INITIAL);
    assert_eq!(
        host.execute(HostCommand::SaveState { handle: first }),
        Err(HostError::InvalidHandle)
    );
    phase(&mut host, replacement, -0.125);
    assert_eq!(snapshot(&mut host, sibling), MARKED);
    assert!(host.try_recv_notification().is_none());
    for handle in [replacement, sibling] {
        for cmd in [
            HostCommand::StopProcessing { handle },
            HostCommand::Deactivate { handle },
            HostCommand::Destroy { handle },
        ] {
            host.execute(cmd).unwrap();
        }
        assert_eq!(host.lifecycle_state(handle), None);
    }
}

#[cfg(all(windows, feature = "c5-fixture"))]
const OWNER_TEST_IS_CLAP: bool = true;

#[cfg(all(windows, feature = "c5-fixture"))]
fn owner_test_descriptor() -> PluginDescriptor {
    PluginDescriptor {
        id: "org.ruviform-test.clap-test-editor",
        name: "test_editor",
        ..EXPECTED
    }
}

#[cfg(all(windows, feature = "c5-fixture"))]
#[path = "../../../tools/plugin-fixtures/owner_sta_case.rs"]
mod owner_sta_case;
