//! `l1-test-worker` — the deterministic wire-conformant L1 child
//! fixture for `tests/l1_proxy_e2e.rs` (spawned via
//! `CARGO_BIN_EXE_l1-test-worker`; it stays inside this crate — no
//! cross-package bin resolution).
//!
//! It speaks the `ruviform-plugin-core` wire protocol exactly as a
//! real runner child does: `Hello` on startup, then a single-threaded
//! frame loop — `Command` → `Reply` (a registry keyed by the wire-v2
//! `instance` envelope — `Scan` is child-scoped,
//! `CreateInstance`/`DestroyInstance` mint and reclaim entries, and
//! every other verb resolves the handle, `InvalidHandle` on a miss —
//! with a `Lifecycle` state machine per entry deciding transition
//! legality, matching the child-side semantics of the design),
//! `Shutdown` → `exit(0)`, stdin EOF → `exit(0)`.
//!
//! ## argv
//!
//! | flag | effect |
//! | --- | --- |
//! | `--crash-after-msgs=N` | `process::exit` upon *receiving* the Nth parent→child message — before dispatch, so the Nth command's waiter stays pending and is woken by EOF/`try_wait` |
//! | `--crash-exit-code=C` | exit code used by `--crash-after-msgs` (default 3; `0` simulates a voluntary `exit(0)`, which is still a `Failed` violation) |
//! | `--hang-after-msgs=N` | after the Nth received message, keep reading but stop answering commands (`0` hangs even the handshake `Scan`); `Shutdown` is still honored so teardown stays deterministic |
//! | `--reject-blocks-after-msgs=N` | after the Nth parsed `BlockIn` doorbell (a doorbell-only counter — `Command`/`Shutdown` messages do not count), answer every later `BlockIn` with the flagged `Reply{seq, instance, Err(HostError::PluginFailed)}` — the real rejection shape — instead of processing |
//! | `--stop-reading-after-msgs=N` | after the Nth received message is fully answered, never read stdin again — a wedged child that stays alive but never drains the pipe, so a large parent frame blocks the proxy's `write_all`; only a kill ends it |
//! | `--leave-heir-after-msgs=N` | after the Nth received message is fully answered, spawn a copy of this binary with `--sleep-ms=15000` (inheriting stdio — the grandchild holds the parent's stdout pipe open) then `exit(0)`; EOF never reaches the proxy's reader thread. The count includes the `Scan`/`CreateInstance` handshake pair — an `N` inside the handshake exits within the host's mint window and races `SpawnFailed{ExitObserved}` (Issue #360); tests expecting a minted instance must use `N` beyond the handshake and send the triggering message after mint returns |
//! | `--spawn-heir` | spawn the same stdio-inheriting heir at startup then keep serving — a later external death (`kill`/crash knob) also leaves no stdout EOF, so the L1 driver's `try_wait` is the sole `Failed` convergence and `InstanceFailed` lands `Sent` atomically with the lifecycle mirror |
//! | `--sleep-ms=M` | sleep `M` ms then exit 0 — the heir mode used by `--leave-heir-after-msgs`/`--spawn-heir`; not meant to be spawned directly by tests |
//! | `--hello-version=V` | `Hello.version` override (default [`wire::WIRE_VERSION`]) for the version-mismatch handshake test |
//! | `--fail-stop-processing` | `StopProcessing` commits `Processing → Activated` then replies `Err(HostError::PluginFailed)` — the real runner's commit-then-advisory shape (a hook error arrives post-commit), exercising the host-side mirror fix |
//! | `--crash-on-save-state` | Exit immediately on a `SaveState` command (unadvertised capability negative control) |
//! | `--fail-restore` | `RestoreState` replies `Err(HostError::PluginFailed)` without committing — `state` keeps its previous blob (the conservative keep-the-checkpoint attempt failure); loses to `--state-unsupported` when both are set |
//! | `--state-unsupported` | `RestoreState` replies `Err(HostError::Unsupported)` without committing — a stateless plugin's declaration; evaluated before `--fail-restore` so both flags together deterministically answer `Err(Unsupported)` |
//! | `--fail-initialize` | `Initialize` replies `Err(HostError::PluginFailed)` without committing — the entry stays `Created` (the real runner's `InitFailed` destination), so `Destroy` stays legal |
//! | `--fail-start-processing` | `StartProcessing` replies `Err(HostError::PluginFailed)` without committing — the entry stays `Activated` (the real runner's rollback destination), so cleanup unwinds `Deactivate` → `Destroy` |
//! | `--stderr-bytes=N` | emit `N` stderr bytes at startup, before `Hello` — the drain's pre-handshake capture oracle |
//! | `--heir-stderr-bytes=N` / `--heir-stderr-delay-ms=M` | heir mode: emit `N` stderr bytes after `M` ms — forwarded into the heir's argv by the parent's `--leave-heir-after-msgs` spawn, exercising the drain's deadline flags |
//! | `--crash-on-second-report-drain` | exit before answering the second `DrainOutputReports` request, after the first reply's events were consumed and sent |
//! | `--reports-per-block=N` | queue `N` deterministic canonical `Event` reports per processed `BlockIn` (even indices `ParamValue`, odd `Midi`, content a pure function of a running index) — the wire-v4 `DrainOutputReports` fixture; `0` (default) queues nothing |
//! | `--block-service-ms=N` | spend `N` ms inside each accepted `BlockIn` before touching the shared-memory slots — a test-only controlled child-service-time knob for delivery-budget load fixtures; `0` (default) keeps the immediate transform |
//! | `--hang-blocks-after=N` | answer the first `N` `BlockIn` doorbells normally, then answer no later block doorbells while continuing to answer control commands — a test-only missing-completion knob that does not wedge lifecycle teardown |
//!
//! Wire v2 retired the `--ruviform-plugin-id`/`--ruviform-shm-key`
//! bootstrap flags — the `CreateInstance` payload now carries the
//! plugin id and the shm `os_id` (attached at registration, before
//! the entry is inserted). A `--ruviform-*` argument is a defined
//! usage rejection: stderr + `exit(2)`, no `Hello`.
//!
//! Message counting covers parent→child frames (`Command`, `BlockIn`,
//! `Shutdown`) — the handshake `Scan` the proxy sends counts as
//! message 1 and its `CreateInstance` as message 2 — except
//! `--reject-blocks-after-msgs`, which counts `BlockIn` doorbells
//! only.

use std::collections::HashMap;
use std::io::{self, Write};
use std::process::ExitCode;
use std::sync::atomic::{Ordering, fence};

use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};
use ruviform_plugin_core::wire::{self, shm};
use ruviform_plugin_core::{
    Event, EventKind, HostError, Lifecycle, LifecycleEvent, ParamEvent, ParamFlags, ParamId,
    ParamInfoOwned, ParamQuantization, ParamValue, ParameterGenerationTracker, ParameterScanResult,
    PluginDescriptor, PluginProvenance, PrepareError, ProcessResult, ProcessStatus,
    StateCaptureIssuer, StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance,
    stable_state_capture_boundary,
};
use shared_memory::{Shmem, ShmemConf};

/// The single built-in descriptor this worker reports for `Scan` and
/// validates nothing else against — the E2E's `SpawnSpec.descriptor`
/// must match it field-for-field.
const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

/// The fixed gain the data-plane path applies — `out = in * 0.5`,
/// so the E2E can tell real processed audio from silence and
/// pass-through copies.
const WORKER_GAIN: f32 = 0.5;

/// The `BlockDone` result marker for a degenerate block
/// (`frames == 0 || channels == 0`): a legitimately staged block
/// always carries real dims, so a zero-dim in-slot can only come
/// from a doorbell the proxy rang without staging — the
/// re-activation stale-submit case. Answering with an
/// unmistakable marker (instead of `CONTINUE`) lets the E2E
/// distinguish "the child actually processed this seq" from "the
/// seq was never doorbell'd".
const ZERO_DIM_RESULT: ProcessResult = ProcessResult::new(ProcessStatus::Sleep, 0xDEAD);

fn gui_surface_probe_enabled(flags: &Flags) -> bool {
    flags.dock_lease_probe || flags.gui_capable
}

fn probe_open_gui(
    mode: wire::OpenGuiMode,
    parent: ruviform_plugin_core::ParentLease,
) -> Result<wire::Reply, HostError> {
    // Two distinct controls: only the explicit test lease is a Dock
    // parent; standalone Floating carries neither a parent nor an epoch.
    let expected = match mode {
        wire::OpenGuiMode::Docked => (7, 42),
        wire::OpenGuiMode::Floating => (0, 0),
        _ => return Err(HostError::Unsupported),
    };
    if (parent.generation(), parent.payload()) != expected {
        return Err(HostError::InvalidValue);
    }
    Ok(wire::Reply::Opened {
        gui: ruviform_plugin_core::GuiHandle::new(1),
        // Per-editor Dock, Float, Resize. The ops must still intersect
        // the attach modes with the routes this host can actually open.
        capabilities: 0b111,
    })
}

/// Parsed CLI flags.
///
/// The injected-failure knobs are flat bools by design — argv is a
/// flat string list, so a nested state model would only shuffle the
/// same flags around; `struct_excessive_bools` is expected here.
#[expect(clippy::struct_excessive_bools)]
struct Flags {
    /// Die upon receiving message N (before dispatch).
    crash_after_msgs: Option<u64>,
    state_size: Option<usize>,
    restore_delay_ms: u64,
    /// Exit code used with `crash_after_msgs` (default 3).
    crash_exit_code: i32,
    /// Stop answering commands after message N.
    hang_after_msgs: Option<u64>,
    /// Whether to advertise GUI capability. This only makes the wire
    /// GUI marshal/pump path answerable; no real window is created.
    gui_capable: bool,
    /// Exercise the dock parent lease contract over IPC without an actual window.
    dock_lease_probe: bool,
    refuse_first_close: bool,
    first_open_error: Option<HostError>,
    first_resize_error: Option<HostError>,
    /// Independent UI-pump wedge: GUI verbs stop answering while
    /// command IPC and block dispatch continue normally.
    hang_gui: bool,
    /// Service time spent before answering a probe. The reply still
    /// arrives, separating slow/CPU delay from no response.
    probe_delay_ms: u64,
    /// Answer `BlockIn` doorbells with a flagged `Err` `Reply`
    /// after the Nth doorbell (doorbell-only counter).
    reject_blocks_after_msgs: Option<u64>,
    /// Never read stdin again after message N.
    stop_reading_after_msgs: Option<u64>,
    /// Spawn a stdio-inheriting heir then exit after message N.
    leave_heir_after_msgs: Option<u64>,
    /// Spawn the same stdio-inheriting heir at startup, then keep
    /// serving — the heir's held stdout means a later external
    /// death (`kill` or a crash knob) never reaches EOF on the
    /// parent's reader, so the L1 driver's `try_wait` owns the
    /// `Failed` convergence and every `InstanceFailed` lands `Sent`
    /// atomically with the lifecycle mirror (`Pending` is never
    /// observable from the test side).
    spawn_heir: bool,
    /// Heir mode: sleep this many ms then exit (`None` = normal serve).
    sleep_ms: Option<u64>,
    /// `Hello.version` override.
    hello_version: u16,
    /// `StopProcessing` commits the transition then replies
    /// `Err(PluginFailed)` — the real runner's advisory-error shape.
    fail_stop_processing: bool,
    /// `RestoreState` replies `Err(PluginFailed)` without committing
    /// — `self.state` keeps its previous blob.
    fail_restore: bool,
    /// Exit if the denied state-read hook is ever reached.
    crash_on_save_state: bool,
    /// `RestoreState` replies `Err(Unsupported)` without committing —
    /// a stateless plugin's declaration. Evaluated before
    /// `fail_restore` so both flags together deterministically answer
    /// `Err(Unsupported)`.
    state_unsupported: bool,
    /// `Initialize` replies `Err(PluginFailed)` without committing —
    /// the entry stays `Created` (the runner's `InitFailed`
    /// destination), so `Destroy` stays legal.
    fail_initialize: bool,
    /// `StartProcessing` replies `Err(PluginFailed)` without
    /// committing — the entry stays `Activated` (the runner's
    /// hook-failure rollback destination), so cleanup unwinds via
    /// `Deactivate`.
    fail_start_processing: bool,
    /// Emit this many stderr bytes immediately at startup — before
    /// `Hello` — so the host's drain captures pre-handshake output.
    stderr_bytes: Option<u64>,
    /// Heir mode: emit this many stderr bytes after
    /// `heir_stderr_delay_ms`. The parent's `--leave-heir-after-msgs`
    /// spawn forwards both `--heir-stderr-*` values into the heir's
    /// argv — the heir parses the same flag names.
    heir_stderr_bytes: Option<u64>,
    /// Heir mode: delay before `heir_stderr_bytes` is emitted.
    heir_stderr_delay_ms: Option<u64>,
    /// Deterministic reports queued per processed `BlockIn`
    /// (wire v4 fixture) — `0` queues nothing.
    reports_per_block: u64,
    /// Exit before replying to the second report-drain command.
    crash_on_second_report_drain: bool,
    /// accepted `BlockIn` 内で shared-memory transform 前に費やす
    /// controlled child service time。`0` なら従来どおり即時 transform する。
    block_service_ms: u64,
    /// 最初の N 件の block だけ応答し、後続 block には応答しない。
    /// control command と Shutdown は通常どおり応答する。
    hang_blocks_after: Option<u64>,
}

/// Writes `n` bytes to stderr in bounded chunks — the drain-capture
/// oracle for `--stderr-bytes`/`--heir-stderr-bytes`.
fn emit_stderr(mut n: u64) {
    use std::io::Write as _;
    let chunk = [b'!'; 4096];
    let mut stderr = io::stderr();
    while n > 0 {
        let take = usize::try_from(n).unwrap_or(usize::MAX).min(chunk.len());
        if stderr.write_all(&chunk[..take]).is_err() {
            return;
        }
        n -= take as u64;
    }
}

fn default_flags() -> Flags {
    Flags {
        crash_after_msgs: None,
        state_size: None,
        restore_delay_ms: 0,
        crash_exit_code: 3,
        hang_after_msgs: None,
        gui_capable: false,
        dock_lease_probe: false,
        refuse_first_close: false,
        first_open_error: None,
        first_resize_error: None,
        hang_gui: false,
        probe_delay_ms: 0,
        reject_blocks_after_msgs: None,
        stop_reading_after_msgs: None,
        leave_heir_after_msgs: None,
        spawn_heir: false,
        sleep_ms: None,
        hello_version: wire::WIRE_VERSION,
        fail_stop_processing: false,
        fail_restore: false,
        crash_on_save_state: false,
        state_unsupported: false,
        fail_initialize: false,
        fail_start_processing: false,
        stderr_bytes: None,
        heir_stderr_bytes: None,
        heir_stderr_delay_ms: None,
        reports_per_block: 0,
        crash_on_second_report_drain: false,
        block_service_ms: 0,
        hang_blocks_after: None,
    }
}

fn parse_flags() -> Flags {
    let mut flags = default_flags();
    for arg in std::env::args_os().skip(1) {
        let arg = arg.to_string_lossy();
        if arg.starts_with("--ruviform-") {
            // Wire v2: the retired bootstrap flags are a defined
            // usage rejection — a real runner answers the same way.
            eprintln!("l1-test-worker: unexpected argument `{arg}`");
            std::process::exit(2);
        }
        if let Some(value) = arg.strip_prefix("--crash-after-msgs=") {
            flags.crash_after_msgs = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--crash-exit-code=") {
            flags.crash_exit_code = value.parse().unwrap_or(3);
        } else if let Some(value) = arg.strip_prefix("--hang-after-msgs=") {
            flags.hang_after_msgs = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--reject-blocks-after-msgs=") {
            flags.reject_blocks_after_msgs = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--stop-reading-after-msgs=") {
            flags.stop_reading_after_msgs = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--leave-heir-after-msgs=") {
            flags.leave_heir_after_msgs = value.parse().ok();
        } else if arg == "--spawn-heir" {
            flags.spawn_heir = true;
        } else if arg == "--gui-capable" {
            flags.gui_capable = true;
        } else if arg == "--dock-lease-probe" {
            flags.dock_lease_probe = true;
        } else if arg == "--refuse-first-close" {
            flags.refuse_first_close = true;
        } else if arg == "--refuse-first-open" {
            flags.first_open_error = Some(HostError::PluginFailed);
        } else if arg == "--ambiguous-first-open" {
            flags.first_open_error = Some(HostError::Ipc);
        } else if arg == "--window-lost-first-resize" {
            flags.first_resize_error = Some(HostError::WindowLost);
        } else if arg == "--hang-gui" {
            flags.hang_gui = true;
        } else if let Some(value) = arg.strip_prefix("--probe-delay-ms=") {
            flags.probe_delay_ms = value.parse().unwrap_or(0);
        } else if let Some(value) = arg.strip_prefix("--sleep-ms=") {
            flags.sleep_ms = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--hello-version=") {
            flags.hello_version = value.parse().unwrap_or(wire::WIRE_VERSION);
        } else if arg == "--fail-stop-processing" {
            flags.fail_stop_processing = true;
        } else if arg == "--crash-on-save-state" {
            flags.crash_on_save_state = true;
        } else if arg == "--fail-restore" {
            flags.fail_restore = true;
        } else if let Some(value) = arg.strip_prefix("--restore-delay-ms=") {
            flags.restore_delay_ms = value.parse().unwrap_or(0);
        } else if let Some(value) = arg.strip_prefix("--state-size=") {
            flags.state_size = value.parse().ok();
        } else if arg == "--state-unsupported" {
            flags.state_unsupported = true;
        } else if arg == "--fail-initialize" {
            flags.fail_initialize = true;
        } else if arg == "--fail-start-processing" {
            flags.fail_start_processing = true;
        } else if let Some(value) = arg.strip_prefix("--stderr-bytes=") {
            flags.stderr_bytes = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--heir-stderr-bytes=") {
            flags.heir_stderr_bytes = value.parse().ok();
        } else if let Some(value) = arg.strip_prefix("--heir-stderr-delay-ms=") {
            flags.heir_stderr_delay_ms = value.parse().ok();
        } else if arg == "--crash-on-second-report-drain" {
            flags.crash_on_second_report_drain = true;
        } else if let Some(value) = arg.strip_prefix("--reports-per-block=") {
            flags.reports_per_block = value.parse().unwrap_or(0);
        } else if let Some(value) = arg.strip_prefix("--block-service-ms=") {
            flags.block_service_ms = value.parse().unwrap_or(0);
        } else if let Some(value) = arg.strip_prefix("--hang-blocks-after=") {
            flags.hang_blocks_after = value.parse().ok();
        }
    }
    flags
}

fn transition(lifecycle: &mut Lifecycle, event: LifecycleEvent) -> Result<(), HostError> {
    lifecycle
        .transition(event)
        .map(|_| ())
        .map_err(HostError::Lifecycle)
}

/// One registry slot — the whole per-instance state a `CreateInstance`
/// mints and a `DestroyInstance` reclaims: lifecycle legality, the
/// state-blob fixture, the data-plane segment and the activated
/// `max_frames` bound.
struct WorkerEntry {
    first_open_error: Option<HostError>,
    first_resize_error: Option<HostError>,
    close_refused: bool,
    /// The instance's `Created → …` legality state machine.
    lifecycle: Lifecycle,
    /// The `SaveState`/`RestoreState` blob (seeded with a marker so
    /// a round-trip is observable).
    state: Vec<u8>,
    /// The instance's shared-memory view — `CreateInstance`'s
    /// `shm_key` attached with its declared depths.
    segment: Segment,
    /// The activated `max_frames` bound — set on a successful
    /// `Activate`, cleared on `Deactivate` (the real runner's
    /// `activated_max_frames` enforcement).
    activated_max_frames: Option<u32>,
    /// Reports queued for the next `DrainOutputReports` — appended
    /// by every processed `BlockIn`, drained oldest-first at most
    /// `WIRE_MAX_EVENTS` per reply (wire v4).
    pending_reports: Vec<Event>,
    /// Reports one processed `BlockIn` queues — the
    /// `--reports-per-block` knob copied at `CreateInstance`.
    reports_per_block: u64,
    /// Running index feeding [`report_events`] — keeps the
    /// deterministic stream unique across blocks.
    next_report_index: u64,
    /// Host-side capture-token issuer for this child-side instance.
    capture_issuer: StateCaptureIssuer,
    /// Child-side registry for the wire-v13 parameter snapshot verbs.
    /// This fixture is static-only: initialize publishes its fixed table
    /// as generation 1 and explicit refresh answers `Unsupported`.
    parameter_tracker: ParameterGenerationTracker,
}

fn worker_parameter_rows() -> Vec<ParamInfoOwned> {
    vec![ParamInfoOwned {
        id: ParamId(0),
        name: "Gain".to_owned(),
        unit: String::new(),
        min_value: 0.0,
        max_value: 1.0,
        default_value: 0.5,
        flags: ParamFlags::AUTOMATABLE,
        quantization: Some(ParamQuantization::Continuous),
    }]
}

/// The deterministic report run one processed `BlockIn` queues:
/// `count` canonical `Event`s whose content is a pure function of
/// `base + i` — even indices are `ParamValue` (param id `index % 8`,
/// normalized value `(index % 100) / 100`), odd indices are `Midi`
/// `NoteOn` (key `60 + index % 12`, channel 0, velocity `index`),
/// `frame_offset` the within-run index. A single drain therefore
/// proves both `EventKind`s arrive in producer order and tests
/// predict the exact stream.
fn report_events(count: u64, base: u64) -> Vec<Event> {
    (0..count)
        .map(|i| {
            let index = base + i;
            let kind = if index.is_multiple_of(2) {
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(u32::try_from(index % 8).unwrap_or(0)),
                    value: ParamValue::new(
                        f64::from(u32::try_from(index % 100).unwrap_or(0)) / 100.0,
                    )
                    .unwrap_or(ParamValue::ONE),
                })
            } else {
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).expect("channel 0 is valid"),
                    kind: MidiKind::NoteOn {
                        key: NoteKey::new(u8::try_from(60 + index % 12).unwrap_or(60))
                            .expect("key <= 71 is valid"),
                        velocity: u32::try_from(index).unwrap_or(u32::MAX),
                    },
                })
            };
            Event::new(u32::try_from(i).unwrap_or(u32::MAX), kind)
        })
        .collect()
}

impl WorkerEntry {
    /// The child-side `Lifecycle` semantics of the design: transition
    /// legality is decided here, plugin-hook failures are reported as
    /// `HostError`s — mirroring what `InProcessHost` does in-process.
    /// Instance-scoped verbs only; the registry-level dispatch owns
    /// `Scan`/`CreateInstance`/`DestroyInstance`.
    ///
    /// `flags` carries the injection knobs the whole child answers
    /// to — a struct reference, not positional bools, so wiring a new
    /// knob cannot silently swap two flags.
    fn dispatch(&mut self, cmd: &wire::Command, flags: &Flags) -> Result<wire::Reply, HostError> {
        match cmd {
            wire::Command::Initialize => {
                self.capture_issuer.invalidate();
                if flags.fail_initialize {
                    // Legality before the injected hook failure — the
                    // real runner (`Runner::initialize`) validates the
                    // transition first, so an illegal `Initialize` is
                    // `Lifecycle`, not `PluginFailed`. The transition
                    // is never committed: the entry stays `Created`
                    // (the runner's `InitFailed` destination) and
                    // `Destroy` stays legal.
                    self.lifecycle
                        .state()
                        .transition(LifecycleEvent::Initialize)
                        .map_err(HostError::Lifecycle)?;
                    return Err(HostError::PluginFailed);
                }
                transition(&mut self.lifecycle, LifecycleEvent::Initialize).map(|()| {
                    let _ = self
                        .parameter_tracker
                        .apply_scan(ParameterScanResult::Complete(worker_parameter_rows()));
                    wire::Reply::Ok
                })
            }
            wire::Command::Activate { config } => {
                self.capture_issuer.invalidate();
                // Lifecycle legality before the config bound — the real
                // runner (`Runner::activate`) and L0 validate the
                // transition first, so the proxy tests observe production
                // ordering (an `Activate` from `Created` is `Lifecycle`,
                // not `Prepare`).
                self.lifecycle
                    .state()
                    .transition(LifecycleEvent::Activate)
                    .map_err(HostError::Lifecycle)?;
                if config.max_frames() > wire::WIRE_MAX_FRAMES {
                    // Defined rejection, same shape the proxy applies:
                    // reported failure destination stays `Initialized`.
                    let _ = self.lifecycle.transition(LifecycleEvent::ActivateFailed);
                    return Err(HostError::Prepare(PrepareError::UnsupportedConfig));
                }
                transition(&mut self.lifecycle, LifecycleEvent::Activate).map(|()| {
                    self.activated_max_frames = Some(config.max_frames());
                    wire::Reply::Ok
                })
            }
            wire::Command::StartProcessing => {
                self.capture_issuer.invalidate();
                if flags.fail_start_processing {
                    // Same non-commit shape as `--fail-initialize`:
                    // legality first, then the injected hook failure —
                    // the entry stays `Activated` (the real runner's
                    // `start_processing` rollback destination), so the
                    // unwind path starts at `Deactivate`.
                    self.lifecycle
                        .state()
                        .transition(LifecycleEvent::StartProcessing)
                        .map_err(HostError::Lifecycle)?;
                    return Err(HostError::PluginFailed);
                }
                transition(&mut self.lifecycle, LifecycleEvent::StartProcessing)
                    .map(|()| wire::Reply::Ok)
            }
            wire::Command::StopProcessing => {
                self.capture_issuer.invalidate();
                // Commit first, like the real runner
                // (`Runner::stop_processing` applies the transition
                // before the hook runs): `--fail-stop-processing` then
                // reports the advisory `Err` *after* the commit.
                transition(&mut self.lifecycle, LifecycleEvent::StopProcessing)?;
                if flags.fail_stop_processing {
                    Err(HostError::PluginFailed)
                } else {
                    Ok(wire::Reply::Ok)
                }
            }
            wire::Command::Deactivate => {
                self.capture_issuer.invalidate();
                transition(&mut self.lifecycle, LifecycleEvent::Deactivate).map(|()| {
                    self.activated_max_frames = None;
                    wire::Reply::Ok
                })
            }
            wire::Command::SaveState => {
                if flags.crash_on_save_state {
                    std::process::exit(42);
                }
                Ok(wire::Reply::State {
                    bytes: self.state.clone(),
                })
            }
            wire::Command::BeginStateCapture => self.begin_state_capture(flags),
            wire::Command::CaptureState { mode } => self.capture_state(*mode, flags),
            wire::Command::GetParameterSnapshot => Ok(wire::Reply::ParameterSnapshot {
                status: self.parameter_tracker.status().clone(),
            }),
            wire::Command::QueryProvenance => Ok(wire::Reply::Provenance {
                provenance: Box::new(PluginProvenance::unsupported()),
            }),
            wire::Command::QueryEventLoss => Ok(wire::Reply::EventLoss(None)),
            wire::Command::DrainOutputReports => {
                // Wire v4: answer at most `WIRE_MAX_EVENTS` oldest-
                // first — the remainder stays queued for the next
                // drain (the host loops until a short reply).
                // Lifecycle-ungated: the report buffer is plugin
                // state, matching the L0 drain.
                let take = self
                    .pending_reports
                    .len()
                    .min(usize::try_from(wire::WIRE_MAX_EVENTS).unwrap_or(usize::MAX));
                let events: Vec<Event> = self.pending_reports.drain(..take).collect();
                Ok(wire::Reply::Reports { events })
            }
            wire::Command::RestoreState { bytes } => self.restore_state(bytes, flags),
            wire::Command::OpenGui { mode, parent, .. } if gui_surface_probe_enabled(flags) => self
                .first_open_error
                .take()
                .map_or_else(|| probe_open_gui(*mode, *parent), Err),
            wire::Command::CloseGui if flags.refuse_first_close && !self.close_refused => {
                self.close_refused = true;
                Err(HostError::PluginFailed)
            }
            wire::Command::CloseGui if gui_surface_probe_enabled(flags) => Ok(wire::Reply::Ok),
            wire::Command::SetGuiSize { .. } if flags.dock_lease_probe => self.resize_reply(),
            wire::Command::SetGuiVisibility { .. } if flags.gui_capable => Ok(wire::Reply::Ok),
            // `ReenumerateParameters` joins the wildcard deliberately:
            // this fixture is static-only, so explicit refresh is
            // `Unsupported`. GUI and the video verbs are unsupported for
            // the same rejection shape — the proxy never forwards those
            // to an audio entry, so reaching them here means the proxy
            // violated the contract.
            _ => Err(HostError::Unsupported),
        }
    }

    fn resize_reply(&mut self) -> Result<wire::Reply, HostError> {
        self.first_resize_error
            .take()
            .map_or(Ok(wire::Reply::Ok), Err)
    }

    fn restore_state(&mut self, bytes: &[u8], flags: &Flags) -> Result<wire::Reply, HostError> {
        self.capture_issuer.invalidate();
        std::thread::sleep(std::time::Duration::from_millis(flags.restore_delay_ms));
        // A stateless declaration outranks the injected hook failure.
        // Neither failure commits the incoming state.
        if flags.state_unsupported {
            return Err(HostError::Unsupported);
        }
        if flags.fail_restore {
            return Err(HostError::PluginFailed);
        }
        self.state.clear();
        self.state.extend_from_slice(bytes);
        Ok(wire::Reply::Ok)
    }

    fn begin_state_capture(&mut self, flags: &Flags) -> Result<wire::Reply, HostError> {
        if flags.state_unsupported {
            return Err(HostError::Unsupported);
        }
        let context = self.capture_issuer.begin(self.lifecycle.state())?;
        Ok(wire::Reply::StateCaptureAgreement { context })
    }

    fn capture_state(
        &mut self,
        mode: StateCaptureMode,
        flags: &Flags,
    ) -> Result<wire::Reply, HostError> {
        if flags.state_unsupported {
            return Err(HostError::Unsupported);
        }
        let lifecycle = self.lifecycle.state();
        let (bytes, provenance) = match mode {
            StateCaptureMode::AdHoc => {
                let provenance = if stable_state_capture_boundary(lifecycle) {
                    StateCaptureProvenance::HostStableBoundary { lifecycle }
                } else {
                    StateCaptureProvenance::Unverified { lifecycle }
                };
                (self.state.clone(), provenance)
            }
            StateCaptureMode::Agreed { token } => {
                let context = self.capture_issuer.take_for_capture(token, lifecycle)?;
                (
                    self.state.clone(),
                    StateCaptureProvenance::VerifiedAgreement {
                        token: context.token(),
                        lifecycle,
                    },
                )
            }
            _ => return Err(HostError::Unsupported),
        };
        Ok(wire::Reply::CapturedState {
            outcome: StateCaptureOutcome { bytes, provenance },
        })
    }
}

/// The registry-level dispatch: `Scan` is child-scoped (the wire
/// decoder already required `WIRE_INSTANCE_NONE`),
/// `CreateInstance`/`DestroyInstance` mint and reclaim slots by the
/// envelope `instance`, and every other verb resolves the handle —
/// `InvalidHandle` on a miss, exactly like the real runner.
fn dispatch(
    instances: &mut HashMap<u32, WorkerEntry>,
    instance: u32,
    cmd: &wire::Command,
    flags: &Flags,
) -> Result<wire::Reply, HostError> {
    match cmd {
        wire::Command::Scan => Ok(wire::Reply::Scanned(vec![wire::Descriptor::from(
            WORKER_DESCRIPTOR,
        )])),
        wire::Command::CreateInstance {
            plugin_id,
            shm_key,
            in_depth,
            out_depth,
        } => {
            // The real runner's ordering: plugin selection → slot
            // budget → duplicate handle → attach → insert (a failed
            // step leaves the registry untouched).
            if *plugin_id != WORKER_DESCRIPTOR.id {
                return Err(HostError::UnknownPluginId);
            }
            if instances.len() >= usize::try_from(wire::WIRE_MAX_INSTANCES).unwrap_or(usize::MAX) {
                return Err(HostError::InstanceLimit);
            }
            if instances.contains_key(&instance) {
                // The host mints handles — a reuse while live is a
                // protocol violation, not a lifecycle error.
                return Err(HostError::Ipc);
            }
            let segment = Segment::attach(shm_key, *in_depth, *out_depth).ok_or(HostError::Ipc)?;
            instances.insert(
                instance,
                WorkerEntry {
                    first_open_error: flags.first_open_error,
                    first_resize_error: flags.first_resize_error,
                    close_refused: false,
                    lifecycle: Lifecycle::new(),
                    state: flags
                        .state_size
                        .map_or_else(|| vec![0x11, 0x22, 0x33, 0x44], |size| vec![0xAC; size]),
                    segment,
                    activated_max_frames: None,
                    pending_reports: Vec::new(),
                    reports_per_block: flags.reports_per_block,
                    next_report_index: 0,
                    capture_issuer: StateCaptureIssuer::new(),
                    parameter_tracker: ParameterGenerationTracker::new(),
                },
            );
            Ok(wire::Reply::Ok)
        }
        wire::Command::DestroyInstance => match instances.remove(&instance) {
            Some(_) => Ok(wire::Reply::Ok),
            None => Err(HostError::InvalidHandle),
        },
        _ => match instances.get_mut(&instance) {
            Some(entry) => entry.dispatch(cmd, flags),
            None => Err(HostError::InvalidHandle),
        },
    }
}

/// The worker's data-plane segment: a non-owning attach to the
/// `CreateInstance` `shm_key` object, header-validated exactly like
/// the real runner's `ruviform_plugin_export::shm::Segment` —
/// including the declared input/output depths the header must match.
/// Slot selection is the doorbell `seq % depth` under strict
/// alternation — no control state lives in the segment.
struct Segment {
    mem: Shmem,
    in_depth: u64,
    out_depth: u64,
    in_off: usize,
    out_off: usize,
}

impl Segment {
    /// Attaches to `key` and validates the fixed header plus the
    /// `CreateInstance`-declared depths — mirrors the runner's
    /// `attach` byte for byte. `None` on any failure: the
    /// `CreateInstance` replies `Err(Ipc)`, exactly like the real
    /// runner.
    fn attach(key: &str, declared_in_depth: u32, declared_out_depth: u32) -> Option<Self> {
        let mem = ShmemConf::new().os_id(key).open().ok()?;
        let bytes = bytes(&mem);
        if bytes.len() < shm::HEADER_LEN {
            return None;
        }
        if get_u32(bytes, shm::OFF_MAGIC) != shm::MAGIC
            || get_u32(bytes, shm::OFF_WIRE_VERSION) != u32::from(wire::WIRE_VERSION)
        {
            return None;
        }
        let in_depth = get_u32(bytes, shm::OFF_IN_DEPTH);
        let out_depth = get_u32(bytes, shm::OFF_OUT_DEPTH);
        if in_depth == 0 || out_depth == 0 {
            return None;
        }
        if in_depth != declared_in_depth || out_depth != declared_out_depth {
            return None;
        }
        if get_u32(bytes, shm::OFF_SLOT_BYTES) as usize != shm::SLOT_BYTES {
            return None;
        }
        let in_off = get_u32(bytes, shm::OFF_IN_OFF) as usize;
        if in_off != shm::IN_SLOTS_OFF {
            return None;
        }
        let out_off = get_u32(bytes, shm::OFF_OUT_OFF) as usize;
        if out_off != shm::out_slots_off(in_depth) {
            return None;
        }
        if bytes.len() < out_off + out_depth as usize * shm::SLOT_BYTES {
            return None;
        }
        Some(Self {
            mem,
            in_depth: u64::from(in_depth),
            out_depth: u64::from(out_depth),
            in_off,
            out_off,
        })
    }

    /// Reads the in-slot for doorbell `seq`, applies [`WORKER_GAIN`]
    /// and writes the out-slot — the child's whole data-plane step.
    /// `Err(())` is the runner's slot-parse failure (the caller
    /// answers `Reply{seq, Err(Ipc)}` instead of `BlockDone`).
    /// `activated_max_frames` mirrors the real runner's
    /// `Runner::activated_max_frames` enforcement: a block over the
    /// *activated* bound — not just over the wire max — is rejected.
    /// A degenerate (`frames == 0 || channels == 0`) block answers
    /// [`ZERO_DIM_RESULT`] instead of `CONTINUE` — see its doc.
    ///
    /// Every offset comes from [`wire::shm`] consts — the worker
    /// reproduces the layout contract, never a copy of it.
    fn process_block(
        &mut self,
        seq: u64,
        activated_max_frames: Option<u32>,
    ) -> Result<ProcessResult, ()> {
        let in_index = usize::try_from(seq % self.in_depth).map_err(|_| ())?;
        let in_start = self.in_off + in_index * shm::SLOT_BYTES;
        let out_index =
            usize::try_from(seq % self.out_depth).expect("out-slot index always fits usize");
        let out_start = self.out_off + out_index * shm::SLOT_BYTES;
        // The in-slot array precedes the out-slot array, so one
        // `split_at_mut` hands back a shared in-slot and an exclusive
        // out-slot without aliasing.
        let mem = bytes_mut(&mut self.mem);
        let (in_region, out_region) = mem.split_at_mut(out_start);
        let in_slot = &in_region[in_start..in_start + shm::SLOT_BYTES];
        let out_slot = &mut out_region[..shm::SLOT_BYTES];
        if get_u64(in_slot, shm::SLOT_OFF_SEQ) != seq {
            return Err(());
        }
        let frames = get_u32(in_slot, shm::SLOT_OFF_FRAMES);
        let channels = get_u32(in_slot, shm::SLOT_OFF_CHANNELS);
        let event_count = get_u32(in_slot, shm::SLOT_OFF_EVENT_COUNT);
        let flags = get_u32(in_slot, shm::SLOT_OFF_FLAGS);
        if frames > wire::WIRE_MAX_FRAMES
            || channels > wire::WIRE_MAX_CHANNELS
            || event_count > wire::WIRE_MAX_EVENTS
            || flags & !shm::FLAG_TRANSPORT != 0
        {
            return Err(());
        }
        // The activated bound — same enforcement order as the real
        // runner (wire bounds first, then the negotiated config).
        if activated_max_frames.is_some_and(|max| frames > max) {
            return Err(());
        }
        let result = if frames == 0 || channels == 0 {
            ZERO_DIM_RESULT
        } else {
            ProcessResult::CONTINUE
        };
        put_u64(out_slot, shm::SLOT_OFF_SEQ, seq);
        put_u32(out_slot, shm::SLOT_OFF_FRAMES, frames);
        put_u32(out_slot, shm::SLOT_OFF_CHANNELS, channels);
        put_u32(out_slot, shm::SLOT_OFF_EVENT_COUNT, 0);
        put_u32(out_slot, shm::SLOT_OFF_FLAGS, 0);
        out_slot[shm::TRANSPORT_OFF..shm::TRANSPORT_OFF + shm::TRANSPORT_LEN].fill(0);
        let mut encoded = Vec::new();
        wire::encode_process_result(&result, &mut encoded);
        out_slot[shm::RESULT_OFF..shm::RESULT_OFF + encoded.len()].copy_from_slice(&encoded);
        out_slot[shm::RESULT_OFF + encoded.len()..shm::RESULT_OFF + shm::RESULT_LEN].fill(0);
        for channel in 0..channels as usize {
            let base = shm::SAMPLES_OFF + channel * shm::SAMPLE_STRIDE;
            for frame in 0..frames as usize {
                let sample = f32::from_le_bytes(
                    in_slot[base + frame * 4..base + frame * 4 + 4]
                        .try_into()
                        .expect("f32 sample is 4 bytes"),
                ) * WORKER_GAIN;
                out_slot[base + frame * 4..base + frame * 4 + 4]
                    .copy_from_slice(&sample.to_le_bytes());
            }
        }
        Ok(result)
    }
}

/// The segment as a read-only byte slice.
fn bytes(mem: &Shmem) -> &[u8] {
    // SAFETY: `Shmem::as_slice` is `unsafe` because the crate cannot
    // prove the mapped range immutable — another process maps the same
    // pages. The L1 slot protocol supplies that guarantee: header
    // bytes are owner-written before spawn and only read here, and
    // each slot is touched by exactly one side at a time under the
    // strict-alternation doorbell rule. Same documented deviation as
    // `ruviform-plugin-export::shm` and `ruviform-plugin-host::l1::shm`.
    #[expect(unsafe_code)]
    unsafe {
        mem.as_slice()
    }
}

/// The segment as a mutable byte slice.
fn bytes_mut(mem: &mut Shmem) -> &mut [u8] {
    // SAFETY: same protocol argument as `bytes` — the out-slot written
    // through `process_block` is owned by this child between doorbells
    // under the strict-alternation rule, and the `&mut Shmem` borrow
    // keeps the slice exclusive within the call.
    #[expect(unsafe_code)]
    unsafe {
        mem.as_slice_mut()
    }
}

fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("u32 field is 4 bytes"),
    )
}

fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("u64 field is 8 bytes"),
    )
}

fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

/// One `BlockIn` doorbell: a lifecycle rejection answers the runner's
/// defined flagged `Reply{seq, instance, Err}`; otherwise the shm
/// protocol runs Acquire → slot read → gain → slot write → Release →
/// `BlockDone` echoing `instance` (a slot-parse failure — including
/// dims over the *activated* `max_frames`, not just the wire max —
/// answers `Reply{seq, instance, Err(Ipc)}` instead). The
/// Acquire/Release edges are real atomic fences
/// (`std::sync::atomic::fence`) — ordering across the process
/// boundary rests on them plus the pipe syscalls.
/// An `Err` means the reply write itself failed — the caller exits.
fn block_in(
    entry: &mut WorkerEntry,
    seq: u64,
    instance: u32,
    block_service_ms: u64,
    stdout: &mut impl Write,
) -> io::Result<()> {
    if let Err(error) = transition(&mut entry.lifecycle, LifecycleEvent::Process) {
        return wire::write_message(
            stdout,
            &wire::Message::Reply {
                seq,
                instance,
                result: Err(error),
            },
            &mut Vec::new(),
        );
    }
    fence(Ordering::Acquire);
    if block_service_ms > 0 {
        // test-only の service-time injection。この child fixture は
        // production RT host ではない。host-side RT callback は non-blocking のままで、
        // 遅延は wire 越しの観測としてだけ現れる。
        std::thread::sleep(std::time::Duration::from_millis(block_service_ms));
    }
    let outcome = entry.segment.process_block(seq, entry.activated_max_frames);
    fence(Ordering::Release);
    if outcome.is_ok() {
        // Wire-v4 report fixture: a processed doorbell queues its
        // deterministic run — rejected/failed blocks queue nothing.
        let count = entry.reports_per_block;
        if count > 0 {
            let base = entry.next_report_index;
            entry.next_report_index = base.saturating_add(count);
            entry.pending_reports.extend(report_events(count, base));
        }
    }
    let message = match outcome {
        Ok(result) => wire::Message::BlockDone {
            seq,
            instance,
            result,
        },
        Err(()) => wire::Message::Reply {
            seq,
            instance,
            result: Err(HostError::Ipc),
        },
    };
    wire::write_message(stdout, &message, &mut Vec::new())
}

/// One `BlockIn` dispatch — `hung` answers nothing (the wedged data
/// plane); past `--reject-blocks-after-msgs` doorbells the worker
/// sends the real block-rejection shape — a flagged `Reply{seq,
/// instance, Err(PluginFailed)}` instead of `BlockDone`; a dead
/// handle answers `Err(InvalidHandle)` like the real runner;
/// otherwise the doorbell runs through [`block_in`]. `Err` means a
/// reply write failed.
fn block_in_dispatch(
    instances: &mut HashMap<u32, WorkerEntry>,
    instance: u32,
    seq: u64,
    blocks_received: u64,
    hung: bool,
    flags: &Flags,
    stdout: &mut impl Write,
) -> io::Result<()> {
    let block_hung = flags
        .hang_blocks_after
        .is_some_and(|limit| blocks_received > limit);
    if hung || block_hung {
        // A wedged data plane answers nothing — the proxy's RT leg
        // must pass through, never block.
        return Ok(());
    }
    if flags
        .reject_blocks_after_msgs
        .is_some_and(|limit| blocks_received > limit)
    {
        return wire::write_message(
            stdout,
            &wire::Message::Reply {
                seq,
                instance,
                result: Err(HostError::PluginFailed),
            },
            &mut Vec::new(),
        );
    }
    match instances.get_mut(&instance) {
        Some(entry) => block_in(entry, seq, instance, flags.block_service_ms, stdout),
        None => wire::write_message(
            stdout,
            &wire::Message::Reply {
                seq,
                instance,
                result: Err(HostError::InvalidHandle),
            },
            &mut Vec::new(),
        ),
    }
}

/// Spawns a stdio-inheriting heir (`--sleep-ms=15000`): the
/// grandchild holds this process's pipes open after this process is
/// reaped, so the parent's reader thread never sees EOF. (The
/// running heir briefly locks this exe image on Windows — its
/// lifetime stays short so rebuilds are not blocked for long.)
fn spawn_heir(flags: &Flags) {
    let mut heir =
        std::process::Command::new(std::env::current_exe().expect("heir needs this exe"));
    heir.arg("--sleep-ms=15000");
    // Forward the heir's own stderr knobs — the heir parses
    // the same flag names, so without this wiring the parsed
    // values would never reach it.
    if let Some(n) = flags.heir_stderr_bytes {
        heir.arg(format!("--heir-stderr-bytes={n}"));
    }
    if let Some(m) = flags.heir_stderr_delay_ms {
        heir.arg(format!("--heir-stderr-delay-ms={m}"));
    }
    let _ = heir.spawn();
}

#[path = "fixtures/scan_only.rs"]
mod scan_fixture;

// The scripted fixture `main` runs past the pedantic line limit —
// the multi-line `wire::write_message` call sites pushed it over.
// Splitting the dispatch is out of this change's causal scope, so
// the allow stays local with its reason recorded.
#[allow(clippy::too_many_lines)]
fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if ruviform_plugin_core::scan_artifact::requests_scan_only(&args) {
        return scan_fixture::run(args);
    }
    let flags = parse_flags();
    if let Some(n) = flags.stderr_bytes {
        // Startup stderr — emitted before `Hello` so the host drain
        // captures pre-handshake output.
        emit_stderr(n);
    }
    if let Some(ms) = flags.sleep_ms {
        // Heir mode — a spawned grandchild that just holds the
        // inherited pipes open, then exits cleanly. The optional
        // delayed stderr write exercises the drain's deadline flags.
        if let Some(delay) = flags.heir_stderr_delay_ms {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        if let Some(n) = flags.heir_stderr_bytes {
            emit_stderr(n);
        }
        std::thread::sleep(std::time::Duration::from_millis(ms));
        return ExitCode::SUCCESS;
    }
    if flags.spawn_heir {
        // Hold-stdio heir now — a later external death still leaves
        // the parent's reader without EOF, so the L1 driver's
        // `try_wait` owns `Failed` convergence and the
        // `InstanceFailed` send lands atomically with the mirror.
        spawn_heir(&flags);
    }
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();

    if wire::write_message(
        &mut stdout,
        &wire::Message::Hello {
            version: flags.hello_version,
            capabilities: wire::WIRE_CAPABILITY_STATE_CAPTURE
                | wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT
                | if flags.gui_capable {
                    wire::WIRE_CAPABILITY_GUI_FLOATING
                } else {
                    0
                }
                | if flags.dock_lease_probe {
                    wire::WIRE_CAPABILITY_GUI_DOCKED
                } else {
                    0
                },
        },
        &mut Vec::new(),
    )
    .is_err()
    {
        return ExitCode::FAILURE;
    }

    // The wire-v2 registry — `CreateInstance` mints an entry keyed by
    // the envelope `instance` (its `shm_key` attaches there — no
    // segment exists before the first `CreateInstance` arrives).
    let mut instances: HashMap<u32, WorkerEntry> = HashMap::new();
    let mut received: u64 = 0;
    // Runner-level scans seen by this child. The handshake scan stays
    // immediate; later scans are the monitor's command-IPC probes and
    // may carry the controlled service delay.
    let mut scans_seen: u64 = 0;
    // Doorbells parsed so far — the `--reject-blocks-after-msgs`
    // counter (deliberately separate from `received`, which counts
    // every parent→child message).
    let mut blocks_received: u64 = 0;
    let mut report_drains = 0_u64;

    loop {
        if flags
            .stop_reading_after_msgs
            .is_some_and(|limit| received >= limit)
        {
            // Wedged-child simulation: stay alive but never drain
            // stdin again — a large parent frame then blocks the
            // proxy driver's `write_all` once the pipe fills. Only
            // `child.kill()` ends this; `Shutdown` is never seen.
            loop {
                std::thread::park();
            }
        }
        if flags
            .leave_heir_after_msgs
            .is_some_and(|limit| received >= limit)
        {
            // Spawn a stdio-inheriting heir then exit: the heir keeps
            // the parent's stdout pipe open after this process is
            // reaped, so the proxy's reader thread never sees EOF.
            spawn_heir(&flags);
            std::process::exit(0);
        }
        let Ok(message) = wire::read_message(&mut stdin, &mut Vec::new()) else {
            // stdin EOF or a broken/malformed frame — clean teardown,
            // same as `Shutdown`.
            return ExitCode::SUCCESS;
        };
        received += 1;
        if let Some(limit) = flags.crash_after_msgs
            && received >= limit
        {
            std::process::exit(flags.crash_exit_code);
        }
        let hung = flags.hang_after_msgs.is_some_and(|limit| received > limit);
        match message {
            wire::Message::Command { seq, instance, cmd } => {
                if flags.crash_on_second_report_drain
                    && matches!(cmd, wire::Command::DrainOutputReports)
                {
                    report_drains += 1;
                    if report_drains == 2 {
                        std::process::exit(flags.crash_exit_code);
                    }
                }
                let gui_hung =
                    flags.hang_gui && matches!(cmd, wire::Command::SetGuiVisibility { .. });
                if !hung && !gui_hung {
                    let delayed_scan = if matches!(cmd, wire::Command::Scan) {
                        scans_seen += 1;
                        scans_seen > 1
                    } else {
                        false
                    };
                    if flags.probe_delay_ms > 0
                        && (matches!(cmd, wire::Command::QueryProvenance)
                            || (flags.dock_lease_probe
                                && matches!(
                                    cmd,
                                    wire::Command::OpenGui { .. }
                                        | wire::Command::SetGuiSize { .. }
                                ))
                            || delayed_scan)
                    {
                        std::thread::sleep(std::time::Duration::from_millis(flags.probe_delay_ms));
                    }
                    let result = dispatch(&mut instances, instance, &cmd, &flags);
                    if wire::write_message(
                        &mut stdout,
                        &wire::Message::Reply {
                            seq,
                            instance,
                            result,
                        },
                        &mut Vec::new(),
                    )
                    .is_err()
                    {
                        return ExitCode::FAILURE;
                    }
                }
            }
            wire::Message::BlockIn { seq, instance } => {
                blocks_received += 1;
                if block_in_dispatch(
                    &mut instances,
                    instance,
                    seq,
                    blocks_received,
                    hung,
                    &flags,
                    &mut stdout,
                )
                .is_err()
                {
                    return ExitCode::FAILURE;
                }
            }
            wire::Message::Shutdown => return ExitCode::SUCCESS,
            // Child→parent kinds arriving this direction are ignored.
            _ => {}
        }
    }
}
