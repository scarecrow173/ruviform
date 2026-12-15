//! RF#1242 C3 Lifecycle / Isolation lane (`plugin-dock-c3-lifecycle`
//! bin — feature `c2-poc`, test-only).
//!
//! Measures the Phase 3 entry cases C3.1–C3.4 and C3.9 of
//! #1242 (Phase 0) §7 on this machine's real
//! Windows session against the production `PluginHost` driving a
//! dedicated out-of-process L1 `test_editor` VST3 child — the same
//! substrate the C1/C2 `PoC` lanes and the `real-session-*` cases
//! use. Each case gets a fresh instance; the host process, the
//! test-only dock surface, and the lane itself are the survival
//! oracles.
//!
//! | case | injection | property under test |
//! | ---- | --------- | ------------------- |
//! | C3.1 `abort`/`exit-42` | armed `Fault` `abort` / `exit(42)` | child death → defined `Failed`/`InstanceFailed`/session `Terminated{HostLost}` convergence, host+audio+surface survival, zero orphans |
//! | C3.2 `process-hang` | armed `Fault` `hang` | wedged `process()` → host UI stays responsive, audio degrades to defined pass-through, `command_timeout` watchdog fires `Failed{Timeout}` |
//! | C3.3 `editor-keydown-hang` | `RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58` + `SendGuiKey` | editor/UI-thread-only hang → does DSP/audio continue? measured by a checked-out `PluginEndpoint` pumped on a second thread *while* the key command blocks — `Observed` provenance is the only real-render evidence; window `Observed` splits into carryover stragglers vs native renders so one in-flight block cannot pass as DSP continuation |
//! | C3.4 `attach-fail-open` | `RVF_TEST_EDITOR_ATTACH_FAIL=1` | `attached` refusal → defined `Err`/`Failed{PluginFailed}` session convergence, no audio/sibling-instance propagation |
//!
//! Honest scope: the only attach mode on this wire is `Floating`
//! (`GUI_DOCKED` is never advertised — `OpenGuiWithMode{Docked}` is
//! recorded as the defined `Unsupported` gate row, not a case
//! verdict). "Dock surface" here is the test-only Win32 dock window
//! plus WGC frame-delivery observation of the child-owned
//! `RuviformL1GuiContainer`; there is no docked pixel path yet.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![expect(unsafe_code)]
#![expect(clippy::too_many_lines)]

#[path = "lifecycle_extra.rs"]
pub(super) mod extra;
#[cfg(all(feature = "c4-device", feature = "c5-clap"))]
pub(super) use extra::functional::clap as interactive_clap;
#[cfg(feature = "c4-device")]
pub use extra::functional::run as run_functional;
#[cfg(feature = "c4-device")]
pub use extra::performance::device::run as run_device;
pub use extra::performance::run as run_perf;
#[cfg(all(feature = "c4-device", feature = "c5-clap"))]
pub(super) use extra::replacement::run_clap as pair_clap;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    Event, EventKind, EventList, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiSize, HostError,
    HostInput, HostOutput, LifecycleState, ParamEvent, ParamId, ParamValue, ParentLease,
    ProcessConfig, ProcessStatus, wire,
};
use ruviform_plugin_host::{
    AttachMode, ChildExit, EditorOpError, EditorSessionError, EditorSessionEvent,
    EditorSessionState, EndpointBounds, EndpointProcessOutcome, FailureCause, HostCommand,
    HostNotification, HostReply, L1EditorOps, OutOfProcessIsolation, OutOfProcessSpec,
    ParentSlotLease, PluginEditorSession, PluginEditorSessionId, PluginEditorSessions,
    PluginEndpoint, PluginHandle, PluginHost, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability, SessionFailCause,
};
use ruviform_plugin_vst3::host::Vst3Library;
use serde_json::json;

use super::capture::WgcCapture;
use super::win32;
use super::{
    BLOCK_FRAMES, BLOCK_FRAMES_U32, CONTAINER_CLASS, Dock, EDITOR_CLASS, Recorder,
    fixture_lib_name, instantiate, runner_file_name, settle,
};
use crate::scenario::{editor_size, events_debug, session_closed_concluded, session_id_json};

// ---------------------------------------------------------------------
// constants — bounds and injection values
// ---------------------------------------------------------------------

/// Post-mint command deadline for every case's route — the same
/// 500 ms bound `real-session-hang` established: wedged-child
/// commands converge inside it while healthy commands answer in
/// single-digit ms.
const COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
/// Bounded wait for `Failed` convergence + `InstanceFailed`.
const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);
/// Consecutive substituted-output blocks proving the child's
/// `serve_loop` is wedged (the `oos_session_body` wedge signature).
const WEDGE_STREAK: u32 = 12;
/// Arm-fault resend bound — the event rides submits until one lands.
const ARM_RESEND_CALLS: u32 = 8;
/// `Fault` parameter id (fixture law — `ParamId(0)`, plain [0,9]).
const FAULT_PARAM: ParamId = ParamId(0);
/// `abort` mode normalized value → plain `1.125` ∈ `[1,2)`.
const FAULT_ABORT: f64 = 0.125;
/// `hang` mode normalized value → plain `3.375` ∈ `[3,4)`.
const FAULT_HANG: f64 = 0.375;
/// `exit(42)` normalized value → plain `2.42` → `exit(42)`.
const FAULT_EXIT_42: f64 = 2.42 / 9.0;
/// `SendGuiKey` `key_code` that triggers the C3.3 editor hang —
/// `0x58` ('X'), distinct from the fixture's `VK_P` popup key.
const HANG_VK: i16 = 0x58;
/// Control key proving the wire key path before the hang arm.
const CONTROL_VK: i16 = 0x41;
/// UI-dispatch probe timeout — far above any healthy latency, far
/// below the wedge window.
const UI_PROBE_TIMEOUT_MS: u32 = 2_000;
/// UI probes taken inside each wedge window.
const UI_PROBE_COUNT: usize = 8;
/// C3.3 endpoint pump cadence — denser than the rt-boundary pump's
/// block period so the ~500 ms wedge window still yields ~100
/// provenance samples.
const C3_PUMP_PERIOD: Duration = Duration::from_millis(5);
/// C3.3 pump call bound — defensive ceiling; the wedge window is
/// ~500 ms so a few hundred calls is the honest expectation.
const C3_PUMP_MAX_CALLS: usize = 4_096;
/// C3.3 pump wall-clock ceiling — second leg of its termination
/// contract alongside `stop`.
const C3_PUMP_DEADLINE: Duration = Duration::from_secs(20);
/// Join bound for the C3.3 pump report.
const C3_PUMP_JOIN_BOUND: Duration = Duration::from_secs(10);
/// C3.3 pre-trigger pump readiness — the pump must have cycled this
/// many calls before `SendGuiKey` blocks the lane thread, or the
/// during-trigger window slices whatever a cold-started thread
/// managed to run (possibly nothing) instead of the wedge.
const C3_PUMP_READY_CALLS: u64 = 8;
/// Bound on the whole pre-trigger readiness wait (pump cadence +
/// both probe threads parked on their triggers).
const C3_READY_BOUND: Duration = Duration::from_secs(2);
/// C3.3 carryover bound — the first this-many calls of the
/// during-trigger window can still be pre-park renders: the
/// `c0`-snapshot → `SendGuiKey` issue → child serve-loop park gap
/// (IPC write + `ui.verb` marshal + UI dispatch — single-digit ms
/// typical) plus the in-flight block depth (~1). At the 5 ms pump
/// cadence 8 calls ≈ 40 ms — several× the expected gap and <10% of
/// the ~95-call window. `Observed` inside it is a measurement-
/// timing straggler, never evidence of during-wedge DSP.
const C3_CARRYOVER_CALLS: usize = 8;
/// Minimum during-window calls before the audio plane can carry a
/// product verdict — well-formed windows measure ~93–98 calls; a
/// shorter slice means the measurement threads missed the wedge
/// (lane artifact), which classifies `inconclusive`, not `starved`.
const C3_MIN_WINDOW_CALLS: usize = 16;
/// `continued` requires BOTH at least this many native renders AND
/// at least this fraction of the post-carryover zone. Measured
/// healthy runs observe ~55–80% of pump calls while the wedge
/// window observes 0–1 total — the regimes are bimodal, so 8
/// absolute / 1-in-4 rate sits >20× above the straggler floor and
/// ~2–3× below the healthy rate.
const C3_CONTINUED_MIN_NATIVE: u64 = 8;
const C3_CONTINUED_MIN_RATE: (u64, u64) = (1, 4);
/// Editor-UI-thread dispatch probe timeout inside the C3.3 wedge.
/// The probe starts ~80 ms after the trigger and must resolve
/// *before* the ~500 ms `command_timeout` kill — a longer timeout
/// lets the in-flight send resolve during process teardown and
/// record a false "answered". A healthy UI thread answers in ~2 ms,
/// so 250 ms is still two orders of margin.
const EDITOR_PROBE_TIMEOUT_MS: u32 = 250;

// ---------------------------------------------------------------------
// small shared helpers
// ---------------------------------------------------------------------

/// One stereo block through `PluginHost::process` carrying `events`
/// — `super::submit_block`'s shape plus the event list the fault arm
/// needs. Same counter-delta classification.
fn submit_events(
    host: &mut PluginHost,
    handle: PluginHandle,
    events: EventList<'_>,
) -> super::BlockOutcome {
    let left = [0.5_f32; BLOCK_FRAMES];
    let right = [-0.25_f32; BLOCK_FRAMES];
    let input = [&left[..], &right[..]];
    let input_view = PlanarBufferView::new(&input[..]).expect("stereo input view");
    let inputs = [HostInput(&input_view)];
    let mut out_left = [0.0_f32; BLOCK_FRAMES];
    let mut out_right = [0.0_f32; BLOCK_FRAMES];
    let mut out_list = [&mut out_left[..], &mut out_right[..]];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).expect("stereo output view");
    let mut outputs = [HostOutput(&mut output_view)];
    let before = super::counter_tuple(host, handle);
    let t0 = Instant::now();
    let result = host.process(handle, &inputs, &mut outputs, events, None);
    let elapsed = t0.elapsed();
    let after = super::counter_tuple(host, handle);
    let (dp, dd, df, dr) = match (before, after) {
        (Some(b), Some(a)) => (
            a.0.saturating_sub(b.0),
            a.1.saturating_sub(b.1),
            a.2.saturating_sub(b.2),
            a.3.saturating_sub(b.3),
        ),
        _ => (u64::MAX, u64::MAX, u64::MAX, u64::MAX),
    };
    // A `Failed` mirror answers `process` with defined silence
    // (`Substituted(FailedConvergence)`) *without* moving any of the
    // four counters — zero deltas alone would misread it as a real
    // child render. The lifecycle read is the honest override.
    let failed_mirror = host.lifecycle_state(handle) == Some(LifecycleState::Failed);
    let exact = result.is_ok()
        && out_left
            .iter()
            .zip(left.iter())
            .all(|(o, i)| o.to_bits() == i.to_bits())
        && out_right
            .iter()
            .zip(right.iter())
            .all(|(o, i)| o.to_bits() == i.to_bits());
    let host_error = result.err();
    // A host-side `Err` is neither a child render nor defined
    // substitution — the block never reached (or never returned
    // from) the data plane, so `matched`/`substituted` require an
    // `Ok` and the error lands in `failed` independent of the
    // counter deltas. Without this gate a `Failed`-mirror zero-
    // counter block whose `process` call errored would read as
    // defined pass-through.
    super::BlockOutcome {
        matched: host_error.is_none()
            && !failed_mirror
            && dp == 0
            && dd == 0
            && df == 0
            && dr == 0
            && before.is_some(),
        substituted: host_error.is_none() && (failed_mirror || dp > 0),
        dropped: dd > 0,
        failed: df > 0 || dr > 0 || host_error.is_some(),
        exact,
        host_error,
        out_left: out_left.to_vec(),
        elapsed,
    }
}

/// Host-side `process` error tally for one measurement window —
/// total count plus a per-`HostError`-kind breakdown so the
/// evidence row shows *which* host errors fired, not just that
/// some did.
#[derive(Default)]
struct HostErrorTally {
    count: u32,
    kinds: std::collections::BTreeMap<String, u32>,
}

impl HostErrorTally {
    fn record(&mut self, error: HostError) {
        self.count += 1;
        *self.kinds.entry(format!("{error:?}")).or_insert(0) += 1;
    }

    /// `{"count": n, "kinds": {"<Debug>": n, ...}}` — empty kinds
    /// still serialize so the metric's presence is uniform.
    fn into_metrics(self) -> serde_json::Value {
        let Self { count, kinds } = self;
        json!({"count": count, "kinds": kinds})
    }
}

/// `Initialize` + `Activate` (48 kHz, block `1..=512`) +
/// `StartProcessing` — the `oos_drive_to_processing` shape.
fn drive_to_processing(host: &mut PluginHost, handle: PluginHandle) -> Result<(), String> {
    let rate = SampleRate::new(48_000).map_err(|e| format!("sample rate: {e}"))?;
    let config =
        ProcessConfig::new(rate, 1, BLOCK_FRAMES_U32).map_err(|e| format!("ProcessConfig: {e}"))?;
    for cmd in [
        HostCommand::Initialize { handle },
        HostCommand::Activate { handle, config },
        HostCommand::StartProcessing { handle },
    ] {
        host.execute(cmd).map_err(|e| format!("{e}"))?;
    }
    Ok(())
}

/// Clean pass-through blocks — counts only blocks the child really
/// rendered (`matched`: zero counter deltas on all four axes).
fn clean_matched(host: &mut PluginHost, handle: PluginHandle, blocks: u32) -> u32 {
    let empty = EventList::empty(BLOCK_FRAMES_U32);
    let mut matched = 0_u32;
    for _ in 0..blocks {
        let out = submit_events(host, handle, empty);
        if out.matched {
            matched += 1;
        }
        super::pace_submit();
    }
    matched
}

/// One `Fault` `ParamValue` event at frame offset 0 — `normalized`
/// is the wire value (`plain = normalized × 9.0`).
fn fault_event(normalized: f64) -> Event {
    Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: FAULT_PARAM,
            value: ParamValue::new(normalized).expect("normalized fault value is in [0,1]"),
        }),
    )
}

/// Arms `normalized` on the shared `Fault` parameter — the event
/// rides submits until a `dropped == 0` block reports the arm
/// reached the child's queue. A host-side `Err` never staged the
/// event, so it cannot confirm the arm. `true` on a landing inside
/// [`ARM_RESEND_CALLS`]; `false` is the honest unarmed report.
fn arm_fault(host: &mut PluginHost, handle: PluginHandle, normalized: f64) -> bool {
    let events = [fault_event(normalized)];
    for _ in 0..ARM_RESEND_CALLS {
        let list = EventList::new(&events, BLOCK_FRAMES_U32).expect("fixed fault event list");
        let out = submit_events(host, handle, list);
        if out.host_error.is_none() && !out.dropped {
            return true;
        }
        super::pace_submit();
    }
    false
}

/// Bounded polls for `LifecycleState::Failed` plus the
/// `InstanceFailed` notification **for `handle`** — `(failed_ok,
/// Option<(handle, exit, cause)>, other_notifications)`. A
/// non-matching notification (a stray `InstanceFailed` for another
/// handle or any other variant) is drained and counted, never
/// mistaken for this instance's convergence signal.
fn wait_failed_and_notification(
    host: &mut PluginHost,
    handle: PluginHandle,
) -> (bool, Option<(PluginHandle, ChildExit, FailureCause)>, u32) {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    let mut failed = false;
    while Instant::now() < deadline {
        if host.lifecycle_state(handle) == Some(LifecycleState::Failed) {
            failed = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let mut notification = None;
    let mut other_notifications = 0_u32;
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    while Instant::now() < deadline {
        match host.try_recv_notification() {
            Some(HostNotification::InstanceFailed {
                handle: notified,
                exit,
                cause,
                ..
            }) if notified == handle => {
                notification = Some((notified, exit, cause));
                break;
            }
            Some(_) => other_notifications += 1,
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
    (failed, notification, other_notifications)
}

/// Count orphans only for this instance, never another active fixture.
fn fixture_windows(class: &str, pid: u32) -> Vec<u64> {
    win32::find_all_by_class(class)
        .into_iter()
        .filter(|&h| win32::window_pid(h) == pid)
        .collect()
}

/// Bind to the runner created by this Instantiate, never a sibling.
fn observe_editor_windows(pid: u32) -> Option<(u64, u64)> {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    loop {
        if let Some(container) = win32::container(pid)
            && let Some(editor) = win32::editor(container, pid)
        {
            return Some((container, editor));
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Defined teardown — the `teardown()` sequence the C1 lanes
/// established: `CloseGui → StopProcessing → Deactivate → Destroy`.
/// `Destroy` is illegal from `Activated`/`Processing` (the
/// lifecycle gate rejects it before the wire), so a healthy
/// instance must walk the chain; a `Failed` instance rejects the
/// middle verbs at the same gate (fast `Err`, no wire traffic)
/// and accepts `Destroy` directly. Every step is best-effort —
/// a wedged child burns `command_timeout` per verb, bounded.
/// Returns `true` when the slot actually freed.
fn destroy_instance(host: &mut PluginHost, handle: PluginHandle) -> bool {
    let _ = host.execute(HostCommand::CloseGui { handle });
    let _ = host.execute(HostCommand::StopProcessing { handle });
    let _ = host.execute(HostCommand::Deactivate { handle });
    if host.execute(HostCommand::Destroy { handle }).is_err() {
        // Last resort for a still-`Processing` wedge: kill, let the
        // async `Failed` convergence land, then `Destroy` (legal
        // from `Failed`).
        let _ = host.kill_child(handle);
        let deadline = Instant::now() + Duration::from_secs(3);
        while host.lifecycle_state(handle) != Some(LifecycleState::Failed)
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(20));
        }
        settle(100);
        if host.execute(HostCommand::Destroy { handle }).is_err() {
            return false;
        }
    }
    // Slot removal is synchronous on the composite; poll briefly
    // for the generation check to settle rather than sampling once.
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if host.lifecycle_state(handle).is_none() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Bounded poll for a window's death — `IsWindow` goes false once
/// the owning process is gone (kernel destroys its windows).
fn wait_window_gone(hwnd: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !win32::is_window(hwnd) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    !win32::is_window(hwnd)
}

/// Host-UI responsiveness probe — `UI_PROBE_COUNT` timed
/// `SendMessageTimeoutW(WM_NULL)` dispatches against the dock's own
/// thread. Returns `(max_ms, failures)`.
fn ui_probe_series(dock_hwnd: u64) -> (f64, u32) {
    let mut max_ms = 0.0_f64;
    let mut failures = 0_u32;
    for _ in 0..UI_PROBE_COUNT {
        match win32::dispatch_probe(dock_hwnd, UI_PROBE_TIMEOUT_MS) {
            Ok(elapsed) => {
                max_ms = max_ms.max(elapsed.as_secs_f64() * 1000.0);
            }
            Err(_) => failures += 1,
        }
        thread::sleep(Duration::from_millis(10));
    }
    (max_ms, failures)
}

/// Spawns the dock surface on a dedicated UI thread — the "host UI"
/// whose responsiveness the hang cases measure while the lane
/// thread issues blocking plugin commands. Returns the HWND once
/// the window exists; the thread pumps until `stop` rises, then
/// drops the `Dock` (`DestroyWindow` on its own thread).
fn spawn_dock_ui() -> Result<(u64, Arc<AtomicBool>, thread::JoinHandle<()>), String> {
    let (tx, rx) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let ui_stop = Arc::clone(&stop);
    let join = thread::Builder::new()
        .name("c3-dock-ui".into())
        .spawn(move || {
            let dock = match Dock::create(120, 120, 840, 620) {
                Ok(dock) => dock,
                Err(error) => {
                    let _ = tx.send(Err(error));
                    return;
                }
            };
            let _ = tx.send(Ok(dock.hwnd()));
            while !ui_stop.load(Ordering::Relaxed) {
                win32::pump_messages();
                thread::sleep(Duration::from_millis(2));
            }
            drop(dock);
        })
        .map_err(|e| format!("dock ui thread spawn: {e}"))?;
    let hwnd = rx
        .recv()
        .map_err(|_| "dock ui thread died before create".to_string())??;
    Ok((hwnd, stop, join))
}

/// Sets `vars` in this process's environment for the duration of
/// `f` — the L1 runner child inherits the parent's environment block
/// at `CreateProcess`, so the fixture's `OnceLock` env hooks see it.
/// SAFETY: `env::set_var`/`remove_var` are `unsafe` in edition 2024
/// because concurrent env access is unsynchronized; this lane's
/// other threads (dock UI pump) never read the environment, and the
/// mutation window covers only the synchronous `Instantiate` spawn.
fn with_spawn_env<T>(
    vars: &[(&str, &str)],
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    for &(key, value) in vars {
        // SAFETY: see the function doc — no concurrent env readers.
        unsafe { std::env::set_var(key, value) };
    }
    let result = f();
    for &(key, _) in vars {
        // SAFETY: same window — removal runs before `f`'s result is
        // inspected and before any later spawn.
        unsafe { std::env::remove_var(key) };
    }
    result
}

// ---------------------------------------------------------------------
// per-case bodies
// ---------------------------------------------------------------------

/// Shared prelude: spawn env (if any) → instantiate → Processing
/// drive → baseline matched blocks. Returns the handle plus the
/// baseline matched count.
fn prepare_instance(
    host: &mut PluginHost,
    plugin_id: &str,
    spawn_env: &[(&str, &str)],
) -> Result<(PluginHandle, u32, u32), String> {
    let (handle, runner_pid) = with_spawn_env(spawn_env, || instantiate(host, plugin_id))?;
    if let Err(error) = drive_to_processing(host, handle) {
        let destroyed = destroy_instance(host, handle);
        return Err(format!("{error}; destroyed={destroyed}"));
    }
    // Warmup — drain lookahead substitution before the baseline.
    let _ = clean_matched(host, handle, 4);
    let baseline = clean_matched(host, handle, 8);
    if baseline < 4 {
        let _ = destroy_instance(host, handle);
        return Err(format!(
            "baseline audio oracle: only {baseline}/8 matched blocks"
        ));
    }
    Ok((handle, baseline, runner_pid))
}

fn ensure_container_visible(container: u64) -> Result<(), String> {
    if win32::is_visible(container) {
        return Ok(());
    }
    win32::show_window(container, win32::SHOW_SHOW);
    settle(200);
    win32::is_visible(container)
        .then_some(())
        .ok_or_else(|| format!("container {container} stayed hidden"))
}

/// Opens a floating editor session on `handle` and returns
/// `(session_id, container_hwnd, editor_hwnd)` — the
/// `oos_session_body` attach sequence.
fn open_floating_session(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    handle: PluginHandle,
    runner_pid: u32,
) -> Result<(PluginEditorSessionId, u64, u64), String> {
    open_floating_session_for(host, sessions, handle, runner_pid, EDITOR_CLASS)
}

fn open_floating_session_for(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    handle: PluginHandle,
    runner_pid: u32,
    class: &str,
) -> Result<(PluginEditorSessionId, u64, u64), String> {
    let id = sessions
        .begin_session(handle)
        .map_err(|e| format!("begin_session: {e}"))?;
    let open = sessions.session_mut(id).map(|session| {
        session.open(
            &mut L1EditorOps::new(host, handle),
            &ParentSlotLease::new(0),
            editor_size(),
            AttachMode::Floating,
        )
    });
    match open {
        Some(Ok(_)) => {}
        Some(Err(e)) => return Err(format!("session.open: {e}")),
        None => return Err("session vanished before open".to_string()),
    }
    let ((container, editor), _) =
        super::poll_until(NOTIFY_TIMEOUT, Duration::from_millis(50), || {
            let container = win32::container(runner_pid)?;
            let editor = win32::editor_named(container, runner_pid, class)?;
            Some((container, editor))
        })
        .ok_or_else(|| format!("editor HWNDs absent or ambiguous for runner {runner_pid}"))?;
    ensure_container_visible(container)?;
    Ok((id, container, editor))
}

/// Post-convergence session oracle — `notify_terminated(HostLost)`
/// must land `Terminated{HostLost}` → `Closed`+concluded exactly
/// once. Returns `(events_debug, events_ok, concluded_ok)` where
/// `events_ok` requires an `Attached{Floating}` history, a terminal
/// `Terminated{HostLost}`, and no `Failed` event.
fn converge_session(
    sessions: &mut PluginEditorSessions,
    handle: PluginHandle,
    id: PluginEditorSessionId,
) -> (Vec<String>, bool, bool) {
    sessions.notify_terminated(handle, SessionFailCause::HostLost);
    let events = sessions
        .session_mut(id)
        .map_or_else(Vec::new, PluginEditorSession::drain_events);
    // Exactly-once: a second notify on the already-Closed session
    // must emit nothing.
    sessions.notify_terminated(handle, SessionFailCause::HostLost);
    let after = sessions
        .session_mut(id)
        .map_or_else(Vec::new, PluginEditorSession::drain_events);
    let attached = EditorSessionEvent::Attached {
        mode: AttachMode::Floating,
    };
    let terminated = EditorSessionEvent::Terminated {
        cause: SessionFailCause::HostLost,
    };
    let events_ok = events.contains(&attached)
        && events.last() == Some(&terminated)
        && !events
            .iter()
            .any(|e| matches!(e, EditorSessionEvent::Failed { .. }));
    let concluded_ok = session_closed_concluded(sessions, id) && after.is_empty();
    (events_debug(&events), events_ok, concluded_ok)
}

/// A `SendGuiKey` Down+Up pair — returns the raw execute result.
fn send_key(
    host: &mut PluginHost,
    handle: PluginHandle,
    key: char,
    key_code: i16,
) -> Result<HostReply, HostError> {
    host.execute(HostCommand::SendGuiKey {
        handle,
        event: GuiKeyEvent {
            direction: GuiKeyDirection::Down,
            key,
            key_code,
            modifiers: GuiModifiers::NONE,
        },
    })?;
    host.execute(HostCommand::SendGuiKey {
        handle,
        event: GuiKeyEvent {
            direction: GuiKeyDirection::Up,
            key,
            key_code,
            modifiers: GuiModifiers::NONE,
        },
    })
}

/// Case-row emitter — wraps `rec.row_json` with the shared
/// requirement axis.
fn row(
    rec: &mut Recorder,
    case: &str,
    sub: &str,
    verdict: &str,
    runtime: Option<&str>,
    metrics: serde_json::Value,
    detail: &str,
) {
    rec.row_json(case, sub, "Required", verdict, runtime, metrics, detail);
}

// ---------------------------------------------------------------------
// lane entry
// ---------------------------------------------------------------------

/// # Panics
/// Never in practice — `expect`s cover infallible-by-construction
/// values (fixed buffer views, in-domain fault normalizations).
pub fn run(evidence_path: &Path) -> Result<i32, String> {
    super::capture::checked_run(evidence_path, run_lifecycle)
}

fn run_lifecycle(evidence_path: &Path) -> Result<i32, String> {
    let mut rec = Recorder::create(evidence_path)?;
    let extended = std::env::var("RVF_C3_EXTENDED").as_deref() == Ok("1");
    if std::env::var_os("RVF_C3_EXIT_DURING").is_some() {
        return Err(
            "RVF_C3_EXIT_DURING is reserved for dedicated callback probes; unset and rerun"
                .to_owned(),
        );
    }

    // -- environment ---------------------------------------------------
    let monitors = win32::display_monitors();
    row(
        &mut rec,
        "environment",
        "phase3-c3",
        "Pass",
        None,
        json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "monitors": monitors.iter().map(|(r, p)| json!({
                "rect": [r.left, r.top, r.right, r.bottom],
                "primary": p,
            })).collect::<Vec<_>>(),
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "command_timeout_ms": COMMAND_TIMEOUT.as_millis(),
        }),
        "phase3-lifecycle environment record",
    );

    // -- dock surface on its own UI thread ------------------------------
    let (dock_hwnd, dock_stop, dock_join) = match spawn_dock_ui() {
        Ok(parts) => parts,
        Err(error) => {
            if extended {
                extra::skipped(&mut rec, "C3 setup failed; see primary case rows");
            }
            for case in ["C3.1", "C3.2", "C3.3", "C3.4", "C3.9"] {
                row(
                    &mut rec,
                    case,
                    "all",
                    "NotRun",
                    None,
                    json!({"reason": format!("dock ui spawn failed: {error}")}),
                    "headless or window-station restricted session",
                );
            }
            return Ok(0);
        }
    };
    row(
        &mut rec,
        "dock-surface",
        "ui-thread",
        "Pass",
        Some("Attached"),
        json!({"hwnd": dock_hwnd}),
        "test-only Win32 dock surface on a dedicated UI thread — the host-UI responsiveness oracle",
    );

    // -- fixture + host --------------------------------------------------
    let bin_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let plugin_dir = std::env::var_os("RVF_C2_PLUGIN_DIR").map_or(bin_dir, PathBuf::from);
    let fixture_path = plugin_dir.join(fixture_lib_name());
    let runner_path = plugin_dir.join(runner_file_name());
    if !fixture_path.is_file() || !runner_path.is_file() {
        let detail = format!(
            "fixture={} runner={} — build with `cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner`",
            fixture_path.display(),
            runner_path.display(),
        );
        if extended {
            extra::skipped(&mut rec, "C3 setup failed; see primary case rows");
        }
        for case in ["C3.1", "C3.2", "C3.3", "C3.4", "C3.9"] {
            row(
                &mut rec,
                case,
                "all",
                "NotRun",
                None,
                json!({"reason": detail}),
                "build artifacts missing",
            );
        }
        dock_stop.store(true, Ordering::Relaxed);
        let _ = dock_join.join();
        return Ok(0);
    }
    let library = match Vst3Library::load(&fixture_path) {
        Ok(l) => l,
        Err(e) => {
            if extended {
                extra::skipped(&mut rec, "C3 setup failed; see primary case rows");
            }
            for case in ["C3.1", "C3.2", "C3.3", "C3.4", "C3.9"] {
                row(
                    &mut rec,
                    case,
                    "all",
                    "Fail",
                    None,
                    json!({"error": e.to_string()}),
                    "Vst3Library::load failed",
                );
            }
            dock_stop.store(true, Ordering::Relaxed);
            let _ = dock_join.join();
            return Ok(0);
        }
    };
    let Some(descriptor) = library
        .descriptors()
        .iter()
        .find(|d| d.name == "test_editor")
        .copied()
    else {
        if extended {
            extra::skipped(&mut rec, "C3 setup failed; see primary case rows");
        }
        for case in ["C3.1", "C3.2", "C3.3", "C3.4", "C3.9"] {
            row(
                &mut rec,
                case,
                "all",
                "Fail",
                None,
                json!({}),
                "no test_editor descriptor in fixture",
            );
        }
        dock_stop.store(true, Ordering::Relaxed);
        let _ = dock_join.join();
        return Ok(0);
    };

    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, runner_path.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    spec.command_timeout = COMMAND_TIMEOUT;
    if let Err(e) = host.register_out_of_process(spec) {
        if extended {
            extra::skipped(&mut rec, "C3 setup failed; see primary case rows");
        }
        for case in ["C3.1", "C3.2", "C3.3", "C3.4", "C3.9"] {
            row(
                &mut rec,
                case,
                "all",
                "Fail",
                None,
                json!({"error": e.to_string()}),
                "register_out_of_process failed",
            );
        }
        dock_stop.store(true, Ordering::Relaxed);
        let _ = dock_join.join();
        return Ok(0);
    }
    row(
        &mut rec,
        "route",
        "out-of-process",
        "Pass",
        None,
        json!({
            "plugin_id": descriptor.id,
            "isolation": "dedicated",
            "command_timeout_ms": COMMAND_TIMEOUT.as_millis(),
        }),
        "dedicated L1 child route registered; GUI_DOCKED is never advertised",
    );

    // -- cases -----------------------------------------------------------
    case_c3_1(
        &mut host,
        &mut rec,
        dock_hwnd,
        descriptor.id,
        "abort",
        FAULT_ABORT,
        1.125,
    );
    case_c3_1(
        &mut host,
        &mut rec,
        dock_hwnd,
        descriptor.id,
        "exit-42",
        FAULT_EXIT_42,
        2.42,
    );
    case_c3_2(&mut host, &mut rec, dock_hwnd, descriptor.id);
    if super::capture::ensure_clean().is_ok() {
        case_c3_3(&mut host, &mut rec, dock_hwnd, descriptor.id, extended);
    }
    if super::capture::ensure_clean().is_ok() {
        case_c3_4(&mut host, &mut rec, dock_hwnd, descriptor.id);
        case_c3_9(&mut host, &mut rec, descriptor.id);
    } else {
        row(
            &mut rec,
            "C3.9",
            "explicit-floating-fallback",
            "NotRun",
            None,
            json!({"reason":"previous capture failed to shut down"}),
            "do not start another instance after a cleanup failure",
        );
    }

    if extended {
        if super::capture::ensure_clean().is_ok() {
            extra::run(&mut host, &mut rec, descriptor.id);
        } else {
            extra::skipped(&mut rec, "prior capture cleanup failure");
        }
    }

    // -- lane teardown ----------------------------------------------------
    dock_stop.store(true, Ordering::Relaxed);
    let _ = dock_join.join();
    super::capture::ensure_clean()?;
    row(
        &mut rec,
        "lane",
        "complete",
        "Pass",
        None,
        json!({}),
        "requested C3 sequence finished; verdicts are per-case rows",
    );
    Ok(0)
}

// ---------------------------------------------------------------------
// C3.1 — plugin process crash (abort / exit)
// ---------------------------------------------------------------------

/// `plain` is the diagnostic plain-value label for the row detail.
fn case_c3_1(
    host: &mut PluginHost,
    rec: &mut Recorder,
    dock_hwnd: u64,
    plugin_id: &str,
    sub: &str,
    normalized: f64,
    plain: f64,
) {
    let mut steps: Vec<serde_json::Value> = Vec::new();
    let mut metrics = serde_json::Map::new();
    let case = "C3.1";

    // --- prelude: instance + Processing + floating session ----------
    let (handle, baseline, runner_pid) = match prepare_instance(host, plugin_id, &[]) {
        Ok(prepared) => prepared,
        Err(detail) => {
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "instance prelude failed",
            );
            return;
        }
    };
    metrics.insert("baseline_matched".into(), json!(baseline));
    metrics.insert("runner_pid".into(), json!(runner_pid));
    steps.push(json!({"step": "baseline", "matched": baseline}));

    let mut sessions = PluginEditorSessions::new();
    let session = open_floating_session(host, &mut sessions, handle, runner_pid);
    let (session_id, container, editor) = match session {
        Ok(parts) => {
            steps.push(json!({"step": "session_open", "verdict": "pass"}));
            parts
        }
        Err(detail) => {
            steps.push(json!({"step": "session_open", "verdict": "fail", "error": detail}));
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"steps": steps}),
                "floating session open failed before fault injection",
            );
            return;
        }
    };
    metrics.insert("container_hwnd".into(), json!(container));
    metrics.insert("editor_hwnd".into(), json!(editor));
    metrics.insert("session".into(), session_id_json(session_id));

    // --- arm the crash fault ------------------------------------------
    let armed = arm_fault(host, handle, normalized);
    steps.push(json!({"step": "fault_armed", "armed": armed, "normalized": normalized}));
    if !armed {
        let _ = destroy_instance(host, handle);
        row(
            rec,
            case,
            sub,
            "Fail",
            None,
            json!({"steps": steps, "baseline_matched": baseline}),
            "armed fault never landed — case must not poll a fault that never landed",
        );
        return;
    }

    // --- convergence first: Failed + exactly one InstanceFailed ------
    // The audio oracle below must measure *post-death* output —
    // blocks submitted while the child is still dying would read
    // real renders, not the defined post-crash degradation.
    settle(300);
    let (failed_ok, notification, other_notifications) = wait_failed_and_notification(host, handle);
    steps.push(json!({"step": "instance_failed", "converged": failed_ok}));
    let mut notified_ok = false;
    if let Some((notified, exit, failure_cause)) = notification {
        notified_ok = notified == handle;
        metrics.insert(
            "exit".into(),
            json!({"code": exit.code, "signal": exit.signal}),
        );
        metrics.insert("cause".into(), json!(format!("{failure_cause:?}")));
    }
    steps.push(json!({
        "step": "instance_failed_notification",
        "attributed": notified_ok,
        "other_notifications": other_notifications,
    }));

    // --- post-crash audio oracle ---------------------------------------
    // With `Failed` confirmed, every block must answer `Ok` with the
    // defined substituted-silence path (`FailedConvergence`) — the
    // `submit_events` lifecycle guard classifies it; a real render
    // (`matched`) or a host-side error is the honest failure.
    let mut substituted = 0_u32;
    let mut matched = 0_u32;
    let mut audio_errors = 0_u32;
    let mut host_errors = HostErrorTally::default();
    for _ in 0..24 {
        let out = submit_events(host, handle, EventList::empty(BLOCK_FRAMES_U32));
        if out.matched {
            matched += 1;
        }
        if out.substituted || out.dropped {
            substituted += 1;
        }
        if out.failed {
            audio_errors += 1;
        }
        if let Some(error) = out.host_error {
            host_errors.record(error);
        }
        super::pace_submit();
    }
    metrics.insert("post_crash_substituted".into(), json!(substituted));
    metrics.insert("post_crash_matched".into(), json!(matched));
    metrics.insert("post_crash_audio_errors".into(), json!(audio_errors));
    metrics.insert("post_crash_host_errors".into(), host_errors.into_metrics());

    // Surface oracle: the child-owned container dies with the
    // process — `IsWindow` goes false and the orphan scan finds zero
    // foreign windows of either class.
    let container_gone = wait_window_gone(container, Duration::from_secs(5));
    settle(200);
    let orphan_containers = fixture_windows(CONTAINER_CLASS, runner_pid).len();
    let orphan_editors = fixture_windows(EDITOR_CLASS, runner_pid).len();
    metrics.insert("container_gone".into(), json!(container_gone));
    metrics.insert("orphan_containers".into(), json!(orphan_containers));
    metrics.insert("orphan_editors".into(), json!(orphan_editors));
    steps.push(json!({
        "step": "surface_teardown",
        "container_gone": container_gone,
        "orphans": orphan_containers + orphan_editors,
    }));

    // Host UI + host command surface survival.
    let (ui_max_ms, ui_failures) = ui_probe_series(dock_hwnd);
    metrics.insert("ui_probe_max_ms".into(), json!(ui_max_ms));
    metrics.insert("ui_probe_failures".into(), json!(ui_failures));
    let scan_ok = matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_)));
    steps.push(json!({"step": "host_survives", "scan_ok": scan_ok}));

    // Sibling non-interference: a fresh instance on the same host
    // must instantiate, process, and destroy cleanly.
    let sibling = prepare_instance(host, plugin_id, &[]);
    let sibling_ok = match sibling {
        Ok((sibling_handle, _, _)) => destroy_instance(host, sibling_handle),
        Err(_) => false,
    };
    metrics.insert("sibling_instance_ok".into(), json!(sibling_ok));
    steps.push(json!({"step": "sibling_instance", "ok": sibling_ok}));

    // Session verdict: Terminated{HostLost} → Closed.
    let (events, session_events_ok, concluded_ok) =
        converge_session(&mut sessions, handle, session_id);
    metrics.insert("session_events".into(), json!(events));
    metrics.insert("session_events_ok".into(), json!(session_events_ok));
    metrics.insert("session_concluded".into(), json!(concluded_ok));
    steps.push(json!({"step": "session_terminated", "concluded": concluded_ok}));
    let _ = sessions.end_session(session_id);

    // Instance teardown.
    let destroyed = destroy_instance(host, handle);
    steps.push(json!({"step": "destroy", "ok": destroyed}));

    // --- verdict --------------------------------------------------------
    // 合格条件: host 生存・audio 継続（defined pass-through）・
    // session defined verdict・orphan なし。Abort condition:
    // host process が道連れで落ちる → the lane itself would be dead
    // (it is not — every row below is post-crash evidence).
    let audio_ok = substituted > 0 && matched == 0 && audio_errors == 0;
    let oracles_ok = failed_ok
        && notified_ok
        && container_gone
        && orphan_containers == 0
        && orphan_editors == 0
        && scan_ok
        && sibling_ok
        && session_events_ok
        && concluded_ok
        && destroyed
        && ui_failures == 0;
    let verdict = if audio_ok && oracles_ok {
        "Pass"
    } else {
        "Fail"
    };
    metrics.insert("steps".into(), json!(steps));
    metrics.insert("plain_fault_value".into(), json!(plain));
    row(
        rec,
        case,
        sub,
        verdict,
        Some("Attached"),
        serde_json::Value::Object(metrics),
        &format!(
            "armed Fault plain={plain} ({normalized}) — host survived, audio degraded to defined substitution, \
             session converged Terminated{{HostLost}}, zero orphans"
        ),
    );
}

// ---------------------------------------------------------------------
// C3.2 — plugin process hang (armed `Fault` `hang`)
// ---------------------------------------------------------------------

fn case_c3_2(host: &mut PluginHost, rec: &mut Recorder, dock_hwnd: u64, plugin_id: &str) {
    let case = "C3.2";
    let sub = "process-hang";
    let mut steps: Vec<serde_json::Value> = Vec::new();
    let mut metrics = serde_json::Map::new();

    // --- prelude ---------------------------------------------------------
    let (handle, baseline, runner_pid) = match prepare_instance(host, plugin_id, &[]) {
        Ok(prepared) => prepared,
        Err(detail) => {
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "instance prelude failed",
            );
            return;
        }
    };
    metrics.insert("baseline_matched".into(), json!(baseline));
    metrics.insert("runner_pid".into(), json!(runner_pid));

    let mut sessions = PluginEditorSessions::new();
    let session = open_floating_session(host, &mut sessions, handle, runner_pid);
    let (session_id, container, _editor) = match session {
        Ok(parts) => parts,
        Err(detail) => {
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "floating session open failed before fault injection",
            );
            return;
        }
    };
    metrics.insert("container_hwnd".into(), json!(container));
    metrics.insert("session".into(), session_id_json(session_id));

    // --- WGC stale-frame baseline ----------------------------------------
    let capture = WgcCapture::start(container).ok();
    let wgc_sink = capture.as_ref().map(|c| Arc::clone(c.sink()));
    let wgc_baseline = wgc_sink.as_ref().map(|sink| {
        let before = sink.frame_count();
        settle(500);
        sink.frame_count() - before
    });
    metrics.insert("wgc_baseline_frames_500ms".into(), json!(wgc_baseline));

    // --- arm the hang fault ----------------------------------------------
    let armed = arm_fault(host, handle, FAULT_HANG);
    steps.push(json!({"step": "fault_armed", "armed": armed}));
    if !armed {
        if let Some(c) = capture {
            let _ = c.stop();
        }
        let _ = destroy_instance(host, handle);
        row(
            rec,
            case,
            sub,
            "Fail",
            None,
            json!({"steps": steps}),
            "hang fault never landed",
        );
        return;
    }

    // --- wedge confirmation: substituted-output streak -------------------
    let wedge_deadline = Instant::now() + NOTIFY_TIMEOUT;
    let mut streak = 0_u32;
    let mut wedge_blocks = 0_u32;
    let mut wedge_substituted = 0_u32;
    let mut wedge_matched = 0_u32;
    let mut wedge_failed = 0_u32;
    let mut wedge_host_errors = HostErrorTally::default();
    while Instant::now() < wedge_deadline {
        let out = submit_events(host, handle, EventList::empty(BLOCK_FRAMES_U32));
        wedge_blocks += 1;
        if let Some(error) = out.host_error {
            wedge_host_errors.record(error);
        }
        if out.failed {
            // A failure-class block — child-observed `RESULT_FAILED`,
            // a result-channel drop, or a host-side `process` `Err` —
            // is neither wedge evidence nor a render; it breaks the
            // substituted streak rather than extending it.
            wedge_failed += 1;
            streak = 0;
        } else if out.matched {
            wedge_matched += 1;
            streak = 0;
        } else if out.substituted || out.dropped {
            wedge_substituted += 1;
            streak += 1;
            if streak >= WEDGE_STREAK {
                break;
            }
        } else {
            streak = 0;
        }
        super::pace_submit();
    }
    let wedge_landed = streak >= WEDGE_STREAK;
    steps.push(json!({"step": "wedge_landed", "landed": wedge_landed, "blocks": wedge_blocks}));
    metrics.insert("wedge_blocks".into(), json!(wedge_blocks));
    metrics.insert("wedge_substituted".into(), json!(wedge_substituted));
    metrics.insert("wedge_matched".into(), json!(wedge_matched));
    metrics.insert("wedge_failed".into(), json!(wedge_failed));
    metrics.insert("wedge_host_errors".into(), wedge_host_errors.into_metrics());

    // --- during-wedge oracles ---------------------------------------------
    // Host UI: the dock's own thread must keep dispatching — the
    // child wedge must not synchronously drag the host UI.
    let (ui_max_ms, ui_failures) = ui_probe_series(dock_hwnd);
    metrics.insert("ui_probe_max_ms".into(), json!(ui_max_ms));
    metrics.insert("ui_probe_failures".into(), json!(ui_failures));
    steps.push(json!({"step": "host_ui_responsive", "max_ms": ui_max_ms, "failures": ui_failures}));

    // Audio continuation: fire-and-forget submits keep answering Ok
    // with defined substitution — the C3.2 pass criterion is
    // "継続または defined pass-through". Failure-class blocks
    // (child-observed failures or host-side `process` `Err`s) are
    // counted separately: they are neither continuation nor
    // defined pass-through.
    let mut continued_ok = 0_u32;
    let mut substituted_ok = 0_u32;
    let mut during_wedge_failed = 0_u32;
    let mut during_wedge_host_errors = HostErrorTally::default();
    for _ in 0..8 {
        let out = submit_events(host, handle, EventList::empty(BLOCK_FRAMES_U32));
        if out.matched {
            continued_ok += 1;
        } else if out.substituted || out.dropped {
            substituted_ok += 1;
        }
        if out.failed {
            during_wedge_failed += 1;
        }
        if let Some(error) = out.host_error {
            during_wedge_host_errors.record(error);
        }
        super::pace_submit();
    }
    metrics.insert("during_wedge_matched".into(), json!(continued_ok));
    metrics.insert("during_wedge_substituted".into(), json!(substituted_ok));
    metrics.insert("during_wedge_failed".into(), json!(during_wedge_failed));
    metrics.insert(
        "during_wedge_host_errors".into(),
        during_wedge_host_errors.into_metrics(),
    );

    // Stale frame: WGC delivery of the still-alive-but-wedged
    // container must stop — frame_count delta over the wedge window.
    let wgc_during = wgc_sink.as_ref().map(|sink| {
        let before = sink.frame_count();
        thread::sleep(Duration::from_millis(700));
        sink.frame_count() - before
    });
    metrics.insert("wgc_frames_during_wedge".into(), json!(wgc_during));
    if let Some(c) = capture {
        let _ = c.stop();
    }

    // Timeout firing: a control command must hit `command_timeout`
    // → `Err(Ipc)` — the watchdog's defined deadline evidence.
    let t0 = Instant::now();
    let save_probe = host.execute(HostCommand::SaveState { handle });
    let save_elapsed = t0.elapsed();
    // Expected window: `command_timeout` (500 ms) ± scheduling
    // slack — expressed as absolute bounds, not `Duration` math.
    let timeout_fired = matches!(&save_probe, Err(HostError::Ipc))
        && (Duration::from_millis(450)..=Duration::from_millis(900)).contains(&save_elapsed);
    metrics.insert("save_state_probe".into(), json!(format!("{save_probe:?}")));
    metrics.insert(
        "save_state_elapsed_ms".into(),
        json!(save_elapsed.as_secs_f64() * 1000.0),
    );
    metrics.insert("timeout_fired".into(), json!(timeout_fired));
    steps.push(json!({
        "step": "command_timeout_fired",
        "elapsed_ms": save_elapsed.as_secs_f64() * 1000.0,
        "result": format!("{save_probe:?}"),
    }));

    // --- convergence ------------------------------------------------------
    let (failed_ok, notification, other_notifications) = wait_failed_and_notification(host, handle);
    steps.push(json!({"step": "instance_failed", "converged": failed_ok}));
    let mut cause_timeout = false;
    let mut notified_ok = false;
    if let Some((notified, exit, failure_cause)) = notification {
        notified_ok = notified == handle;
        cause_timeout = failure_cause == FailureCause::Timeout;
        metrics.insert(
            "exit".into(),
            json!({"code": exit.code, "signal": exit.signal}),
        );
        metrics.insert("cause".into(), json!(format!("{failure_cause:?}")));
    }
    steps.push(json!({
        "step": "instance_failed_notification",
        "attributed": notified_ok,
        "cause_timeout": cause_timeout,
        "other_notifications": other_notifications,
    }));

    // Post-kill surface + host survival.
    settle(300);
    let container_gone = wait_window_gone(container, Duration::from_secs(3));
    let orphan_containers = fixture_windows(CONTAINER_CLASS, runner_pid).len();
    let orphan_editors = fixture_windows(EDITOR_CLASS, runner_pid).len();
    metrics.insert("container_gone_after_kill".into(), json!(container_gone));
    metrics.insert("orphans".into(), json!(orphan_containers + orphan_editors));
    let (ui_max_after, ui_failures_after) = ui_probe_series(dock_hwnd);
    metrics.insert("ui_probe_max_ms_after".into(), json!(ui_max_after));
    metrics.insert("ui_probe_failures_after".into(), json!(ui_failures_after));
    let scan_ok = matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_)));
    let sibling = prepare_instance(host, plugin_id, &[]);
    let sibling_ok = sibling.is_ok_and(|(h, _, _)| destroy_instance(host, h));
    metrics.insert("sibling_instance_ok".into(), json!(sibling_ok));

    // Session verdict.
    let (events, session_events_ok, concluded_ok) =
        converge_session(&mut sessions, handle, session_id);
    metrics.insert("session_events".into(), json!(events));
    metrics.insert("session_events_ok".into(), json!(session_events_ok));
    metrics.insert("session_concluded".into(), json!(concluded_ok));
    let _ = sessions.end_session(session_id);
    let destroyed = destroy_instance(host, handle);
    metrics.insert("destroyed".into(), json!(destroyed));

    // --- verdict ------------------------------------------------------------
    // 合格条件: host UI freeze なし (≤500 ms provisional)・audio
    // 継続または defined pass-through（failure-class block が
    // wedge / during-wedge の両 window で 0）・stale frame の扱いが
    // 定義 (watchdog Timeout → kill → surface teardown)・timeout 発火。
    let ui_ok = ui_max_ms <= 500.0 && ui_failures == 0;
    let audio_ok =
        (continued_ok + substituted_ok) > 0 && wedge_failed == 0 && during_wedge_failed == 0;
    let stale_defined = wgc_during.is_none_or(|n| n == 0) || container_gone;
    let oracles_ok = wedge_landed
        && failed_ok
        && notified_ok
        && cause_timeout
        && timeout_fired
        && container_gone
        && orphan_containers == 0
        && orphan_editors == 0
        && scan_ok
        && sibling_ok
        && session_events_ok
        && concluded_ok
        && destroyed
        && ui_failures_after == 0;
    let verdict = if ui_ok && audio_ok && stale_defined && oracles_ok {
        "Pass"
    } else {
        "Fail"
    };
    metrics.insert("steps".into(), json!(steps));
    row(
        rec,
        case,
        sub,
        verdict,
        Some("Attached"),
        serde_json::Value::Object(metrics),
        "armed Fault hang (plain 3.375) — wedged process() → defined pass-through audio, \
         host UI dispatch stayed ≤500 ms, command_timeout watchdog fired Failed{Timeout}",
    );
}

// ---------------------------------------------------------------------
// C3.3 — editor thread hang (`RVF_TEST_EDITOR_HANG_ON_KEYDOWN`)
// ---------------------------------------------------------------------

/// One provenance bucket per endpoint block — the honest audio
/// oracle: `Observed` is the only kind that means the child really
/// rendered the block; every other kind is a defined fallback or
/// an honest error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prov {
    /// The child/ plugin returned this block's real result.
    Observed,
    /// Defined lookahead-warmup substitution — submit still landed.
    Warmup,
    /// The submit itself was dropped (backpressure/slot gate).
    SubmitDropped,
    /// `Failed` convergence silence — post-death defined output.
    FailedConv,
    /// Activation arm violated the endpoint bound (unreachable
    /// in-protocol backstop).
    InvalidAct,
    /// No completion inside the lookahead horizon.
    UnobsMissing,
    /// The completion was a rejection/failure marker.
    UnobsRejected,
    /// A completion arrived but could not be matched to the
    /// expected sequence.
    UnobsMismatch,
    /// A provenance variant this lane does not name — recorded,
    /// never silently folded into another bucket.
    Other,
    /// `endpoint.process_with_provenance` returned `Err`.
    Err,
}

/// Classifies one endpoint outcome into its [`Prov`] bucket.
fn prov_of(outcome: &Result<EndpointProcessOutcome, HostError>) -> Prov {
    let Ok(outcome) = outcome else {
        return Prov::Err;
    };
    match outcome.provenance {
        ProcessOutcomeProvenance::Observed => Prov::Observed,
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup) => {
            Prov::Warmup
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped) => {
            Prov::SubmitDropped
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::FailedConvergence) => {
            Prov::FailedConv
        }
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::InvalidActivation) => {
            Prov::InvalidAct
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing) => {
            Prov::UnobsMissing
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Rejected) => {
            Prov::UnobsRejected
        }
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch) => {
            Prov::UnobsMismatch
        }
        _ => Prov::Other,
    }
}

/// Stable metric key per [`Prov`] bucket.
fn prov_name(kind: Prov) -> &'static str {
    match kind {
        Prov::Observed => "observed",
        Prov::Warmup => "warmup",
        Prov::SubmitDropped => "submit_dropped",
        Prov::FailedConv => "failed_convergence",
        Prov::InvalidAct => "invalid_activation",
        Prov::UnobsMissing => "unobservable_missing",
        Prov::UnobsRejected => "unobservable_rejected",
        Prov::UnobsMismatch => "unobservable_mismatch",
        Prov::Other => "other",
        Prov::Err => "err",
    }
}

/// Provenance histogram over a call slice — `{"observed": n, ...}`.
fn prov_histogram(prov: &[Prov]) -> serde_json::Value {
    let mut counts = std::collections::BTreeMap::<&'static str, u64>::new();
    for &kind in prov {
        *counts.entry(prov_name(kind)).or_default() += 1;
    }
    json!(counts)
}

/// The during-wedge audio-plane classification — the redesigned
/// C3.3 oracle's verdict input. Window `Observed` provenance splits
/// into *carryover* (the first [`C3_CARRYOVER_CALLS`] calls —
/// pre-park renders and in-flight stragglers, i.e. measurement
/// timing) and *native* (renders the child produced after the wedge
/// should have parked the serve loop). Only native renders evidence
/// DSP continuation; the previous `during_observed > 0` oracle
/// counted a single straggler as continuation and flapped
/// Pass/Fail on scheduling luck.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum C3AudioPlane {
    /// Sustained native renders — the editor hang did not stop DSP.
    Continued,
    /// Zero native renders and every window call sits inside the
    /// starvation signature — the serve-loop `ui.verb` park
    /// starving `BlockIn` (PR #1314's confirmed mechanism).
    Starved,
    /// Some native renders but below the continuation bar — real
    /// mid-wedge output without sustained DSP.
    Sporadic,
    /// The window cannot support a product verdict: too short, a
    /// provenance bucket outside the starvation signature, or no
    /// pump report.
    Inconclusive,
}

impl C3AudioPlane {
    /// Stable metric string for the evidence row.
    fn as_str(self) -> &'static str {
        match self {
            Self::Continued => "continued",
            Self::Starved => "starved",
            Self::Sporadic => "sporadic",
            Self::Inconclusive => "inconclusive",
        }
    }
}

/// The evaluated window components the evidence row records.
struct C3PlaneEval {
    class: C3AudioPlane,
    carryover_calls: usize,
    native_zone_calls: usize,
    observed_carryover: u64,
    observed_native: u64,
    unexpected_provenance: bool,
}

/// Provenance buckets a starved wedge window can legitimately
/// contain: carryover `Observed` renders, submit-queue backpressure
/// drops, lookahead misses, and the post-kill `Failed` convergence.
/// Any other bucket is provenance the starvation signature does not
/// explain → the window classifies `inconclusive`, never folds into
/// `starved`.
fn starvation_signature(kind: Prov) -> bool {
    matches!(
        kind,
        Prov::Observed | Prov::SubmitDropped | Prov::UnobsMissing | Prov::FailedConv
    )
}

/// Classifies one during-trigger window — pure over the [`Prov`]
/// slice so the threshold behavior is unit-testable.
fn eval_c3_audio_plane(window: &[Prov]) -> C3PlaneEval {
    let carryover_calls = C3_CARRYOVER_CALLS.min(window.len());
    let native_zone = &window[carryover_calls..];
    let observed_carryover = u64::try_from(
        window[..carryover_calls]
            .iter()
            .filter(|&&k| k == Prov::Observed)
            .count(),
    )
    .unwrap_or(u64::MAX);
    let observed_native =
        u64::try_from(native_zone.iter().filter(|&&k| k == Prov::Observed).count())
            .unwrap_or(u64::MAX);
    let unexpected_provenance = window.iter().any(|&k| !starvation_signature(k));
    let class = if window.len() < C3_MIN_WINDOW_CALLS || unexpected_provenance {
        C3AudioPlane::Inconclusive
    } else if observed_native == 0 {
        C3AudioPlane::Starved
    } else {
        let zone_calls = u64::try_from(native_zone.len()).unwrap_or(u64::MAX);
        let continued = observed_native >= C3_CONTINUED_MIN_NATIVE
            && observed_native.saturating_mul(C3_CONTINUED_MIN_RATE.1)
                >= zone_calls.saturating_mul(C3_CONTINUED_MIN_RATE.0);
        if continued {
            C3AudioPlane::Continued
        } else {
            C3AudioPlane::Sporadic
        }
    };
    C3PlaneEval {
        class,
        carryover_calls,
        native_zone_calls: native_zone.len(),
        observed_carryover,
        observed_native,
        unexpected_provenance,
    }
}

/// What the C3.3 pump observed — the per-call [`Prov`] sequence
/// plus aggregates. `prov[i]` is call `i`'s bucket; the caller
/// slices `[c0, c1)` for the during-trigger window.
struct C3PumpReport {
    calls: u64,
    prov: Vec<Prov>,
    errors: u64,
    non_continue: u64,
    max_call_ms: f64,
    wall_ms: f64,
}

/// The detached-leg drive — owns the checked-out [`PluginEndpoint`]
/// and pumps `process_with_provenance` at [`C3_PUMP_PERIOD`]
/// cadence until `stop` rises (or the call/wall bounds hit).
/// `process_with_provenance` is the documented non-blocking RT
/// surface; views and buffers are built once outside the loop —
/// a construction failure reports `errors: 1` and an empty
/// sequence, which the caller's window slice reads as zero
/// `Observed` evidence (honest `Fail`, never a panic).
fn c3_endpoint_pump(
    mut endpoint: PluginEndpoint,
    stop: &AtomicBool,
    calls: &AtomicU64,
) -> C3PumpReport {
    let in_left = [0.5_f32; BLOCK_FRAMES];
    let in_right = [-0.25_f32; BLOCK_FRAMES];
    let mut out_left = [0.0_f32; BLOCK_FRAMES];
    let mut out_right = [0.0_f32; BLOCK_FRAMES];
    let input = [&in_left[..], &in_right[..]];
    let mut out_list = [&mut out_left[..], &mut out_right[..]];
    let views = PlanarBufferView::new(&input[..])
        .ok()
        .zip(PlanarBufferViewMut::new(&mut out_list).ok());
    let Some((input_view, mut output_view)) = views else {
        return C3PumpReport {
            calls: 0,
            prov: Vec::new(),
            errors: 1,
            non_continue: 0,
            max_call_ms: 0.0,
            wall_ms: 0.0,
        };
    };
    let mut prov = Vec::new();
    let mut errors = 0_u64;
    let mut non_continue = 0_u64;
    let mut max_call_ms = 0.0_f64;
    let wall = Instant::now();
    while !stop.load(Ordering::Relaxed)
        && prov.len() < C3_PUMP_MAX_CALLS
        && wall.elapsed() < C3_PUMP_DEADLINE
    {
        let inputs = [HostInput(&input_view)];
        let mut outputs = [HostOutput(&mut output_view)];
        let t0 = Instant::now();
        let outcome = endpoint.process_with_provenance(
            &inputs,
            &mut outputs,
            EventList::empty(BLOCK_FRAMES_U32),
            None,
        );
        let kind = prov_of(&outcome);
        if let Ok(outcome) = &outcome
            && !matches!(outcome.result.status, ProcessStatus::Continue)
        {
            non_continue += 1;
        }
        if outcome.is_err() {
            errors += 1;
        }
        max_call_ms = max_call_ms.max(t0.elapsed().as_secs_f64() * 1000.0);
        prov.push(kind);
        calls.fetch_add(1, Ordering::Relaxed);
        thread::sleep(C3_PUMP_PERIOD);
    }
    C3PumpReport {
        calls: u64::try_from(prov.len()).unwrap_or(u64::MAX),
        prov,
        errors,
        non_continue,
        max_call_ms,
        wall_ms: wall.elapsed().as_secs_f64() * 1000.0,
    }
}

/// The pump evidence sliced at the trigger bounds — the
/// pre-trigger baseline histogram, the during-window detail, pump
/// totals, and the audio-plane classification. A missing pump
/// report yields empty metrics plus `inconclusive` — the oracle
/// never ran, which the row's `pump_ok`/`dsp_continued` fail
/// honestly while the class keeps the reason visible.
struct C3WindowMetrics {
    pre_trigger: serde_json::Value,
    during_trigger: serde_json::Value,
    pump: serde_json::Value,
    plane_metrics: serde_json::Value,
    plane: C3AudioPlane,
    dsp_continued: bool,
}

fn c3_window_metrics(report: Option<&C3PumpReport>, c0: u64, c1: u64) -> C3WindowMetrics {
    let Some(r) = report else {
        return C3WindowMetrics {
            pre_trigger: json!({}),
            during_trigger: json!({
                "calls": 0,
                "observed": 0,
                "histogram": {},
            }),
            pump: json!({}),
            plane_metrics: json!({
                "class": C3AudioPlane::Inconclusive.as_str(),
                "reason": "pump report missing",
            }),
            plane: C3AudioPlane::Inconclusive,
            dsp_continued: false,
        };
    };
    let end = usize::try_from(c1).unwrap_or(0).min(r.prov.len());
    let start = usize::try_from(c0).unwrap_or(0).min(end);
    let pre = &r.prov[..start];
    let window = &r.prov[start..end];
    let eval = eval_c3_audio_plane(window);
    let pre_observed =
        u64::try_from(pre.iter().filter(|&&k| k == Prov::Observed).count()).unwrap_or(u64::MAX);
    let during_observed =
        u64::try_from(window.iter().filter(|&&k| k == Prov::Observed).count()).unwrap_or(u64::MAX);
    // Window-relative positions of `Observed` calls (capped) — the
    // straggler-vs-native evidence: carryover renders cluster at
    // the window head, native renders spread through it.
    let observed_positions: Vec<usize> = window
        .iter()
        .enumerate()
        .filter_map(|(i, &k)| (k == Prov::Observed).then_some(i))
        .take(32)
        .collect();
    C3WindowMetrics {
        pre_trigger: json!({
            "calls": pre.len(),
            "observed": pre_observed,
            "histogram": prov_histogram(pre),
        }),
        during_trigger: json!({
            "calls": window.len(),
            "observed": during_observed,
            "observed_carryover": eval.observed_carryover,
            "observed_native": eval.observed_native,
            "observed_positions": observed_positions,
            "histogram": prov_histogram(window),
        }),
        pump: json!({
            "calls": r.calls,
            "errors": r.errors,
            "non_continue": r.non_continue,
            "max_call_ms": r.max_call_ms,
            "wall_ms": r.wall_ms,
            "histogram": prov_histogram(&r.prov),
        }),
        plane_metrics: json!({
            "class": eval.class.as_str(),
            "carryover_calls": eval.carryover_calls,
            "native_zone_calls": eval.native_zone_calls,
            "observed_carryover": eval.observed_carryover,
            "observed_native": eval.observed_native,
            "unexpected_provenance": eval.unexpected_provenance,
            "min_window_calls": C3_MIN_WINDOW_CALLS,
            "continued_min_native": C3_CONTINUED_MIN_NATIVE,
            "continued_min_rate": format!(
                "{}/{}",
                C3_CONTINUED_MIN_RATE.0, C3_CONTINUED_MIN_RATE.1
            ),
        }),
        plane: eval.class,
        dsp_continued: eval.class == C3AudioPlane::Continued,
    }
}

fn case_c3_3(
    host: &mut PluginHost,
    rec: &mut Recorder,
    dock_hwnd: u64,
    plugin_id: &str,
    extended: bool,
) {
    let case = "C3.3";
    let sub = "editor-keydown-hang";
    let mut steps: Vec<serde_json::Value> = Vec::new();
    let mut metrics = serde_json::Map::new();

    // Env is fixed at child spawn — arm the fixture hook only for
    // this instance's runner process.
    let prepared = with_spawn_env(&[("RVF_TEST_EDITOR_HANG_ON_KEYDOWN", "0x58")], || {
        prepare_instance(host, plugin_id, &[])
    });
    let (handle, baseline, runner_pid) = match prepared {
        Ok(prepared) => prepared,
        Err(detail) => {
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "instance prelude failed",
            );
            return;
        }
    };
    metrics.insert("baseline_matched".into(), json!(baseline));
    metrics.insert("runner_pid".into(), json!(runner_pid));
    metrics.insert(
        "hang_injection".into(),
        json!("RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58"),
    );

    let mut sessions = PluginEditorSessions::new();
    let session = open_floating_session(host, &mut sessions, handle, runner_pid);
    let (session_id, container, editor) = match session {
        Ok(parts) => parts,
        Err(detail) => {
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "session open failed",
            );
            return;
        }
    };
    metrics.insert("container_hwnd".into(), json!(container));
    metrics.insert("editor_hwnd".into(), json!(editor));
    metrics.insert("session".into(), session_id_json(session_id));

    // Control key — proves the wire key path reaches `onKeyDown`
    // while the editor thread is healthy (title carries `kd:`).
    let control = send_key(host, handle, 'a', CONTROL_VK);
    settle(100);
    let title = win32::window_text(editor);
    let control_ok = control.is_ok() && title.contains("kd:0061:0041");
    metrics.insert("control_key_ok".into(), json!(control_ok));
    metrics.insert("editor_title_after_control".into(), json!(title));
    steps.push(json!({"step": "control_key", "ok": control_ok}));

    // WGC baseline for the stale-frame oracle.
    let mut active = if extended {
        match extra::Surface::start(handle, runner_pid, container, editor, 24) {
            Ok(surface) => Some(surface),
            Err(error) => {
                let destroyed = destroy_instance(host, handle);
                row(
                    rec,
                    case,
                    sub,
                    "Fail",
                    None,
                    json!({"error":error,"destroyed":destroyed}),
                    "stale-pixel control unavailable",
                );
                return;
            }
        }
    } else {
        None
    };
    let capture = if let Some(surface) = active.as_mut() {
        surface.capture.take()
    } else {
        WgcCapture::start(container).ok()
    };
    let wgc_sink = capture.as_ref().map(|c| Arc::clone(c.sink()));
    let wgc_baseline = wgc_sink.as_ref().map(|sink| {
        let before = sink.frame_count();
        settle(500);
        sink.frame_count() - before
    });
    metrics.insert("wgc_baseline_frames_500ms".into(), json!(wgc_baseline));

    // --- endpoint checkout + provenance pump --------------------------
    // The during-wedge audio oracle needs the RT leg on a second
    // thread: `SendGuiKey` below blocks the lane thread for the
    // whole `command_timeout`, so `host.process` cannot measure
    // inside the wedge. `process_with_provenance` is the only
    // surface separating a real child render (`Observed`) from
    // the defined fallbacks.
    let endpoint = match host.prepare_endpoint(
        handle,
        EndpointBounds {
            max_frames: BLOCK_FRAMES_U32,
            channels: 2,
        },
    ) {
        Ok(endpoint) => {
            steps.push(json!({"step": "endpoint_mint", "verdict": "pass"}));
            endpoint
        }
        Err(error) => {
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"steps": steps, "error": error.to_string()}),
                "endpoint mint failed — the during-wedge audio oracle cannot run",
            );
            return;
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU64::new(0));
    let (report_tx, report_rx) = mpsc::channel::<C3PumpReport>();
    let pump_stop = Arc::clone(&stop);
    let pump_calls = Arc::clone(&calls);
    let pump_join = thread::Builder::new()
        .name("c3-endpoint-pump".into())
        .spawn(move || {
            let report = c3_endpoint_pump(endpoint, &pump_stop, &pump_calls);
            let _ = report_tx.send(report);
        })
        .map_err(|error| error.to_string());
    let pump_join = match pump_join {
        Ok(join) => {
            steps.push(json!({"step": "pump_spawn", "verdict": "pass"}));
            Some(join)
        }
        Err(error) => {
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"steps": steps, "error": error}),
                "endpoint pump thread failed to spawn — the during-wedge audio oracle cannot run",
            );
            return;
        }
    };

    // Trigger-synchronised probes: both park on their `trig`
    // channels until the lane thread is about to block inside
    // `SendGuiKey`, so every measurement lands *inside* the wedge —
    // a probe that ran before the key dispatch would measure the
    // healthy path and lie. The trigger wait must outlast the
    // pre-trigger readiness bound below plus `settle`, so it is
    // deliberately far wider than the readiness window itself.
    let (trig_ui_tx, trig_ui_rx) = mpsc::channel::<()>();
    let (ui_tx, ui_rx) = mpsc::channel();
    let (ui_ready_tx, ui_ready_rx) = mpsc::channel();
    let ui_join = thread::Builder::new()
        .name("c3-ui-probe".into())
        .spawn(move || {
            let _ = ui_ready_tx.send(());
            if trig_ui_rx.recv_timeout(Duration::from_secs(15)).is_ok() {
                let _ = ui_tx.send(ui_probe_series(dock_hwnd));
            }
        })
        .ok();

    // Editor-UI-thread dispatch probe *during* the wedge — the
    // child's UI thread must stop answering `WM_NULL` once
    // `onKeyDown` spins; this is the direct wedge-landing evidence
    // on the thread the case is about. It waits for the trigger,
    // then sits ~80 ms so the key has landed and the spin has
    // begun; the 250 ms probe bound resolves before the ~500 ms
    // kill, so a wedged thread records `answered: false` instead
    // of a teardown-time false answer.
    let (trig_ed_tx, trig_ed_rx) = mpsc::channel::<()>();
    let (ed_tx, ed_rx) = mpsc::channel();
    let (ed_ready_tx, ed_ready_rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("c3-editor-probe".into())
        .spawn(move || {
            let _ = ed_ready_tx.send(());
            if trig_ed_rx.recv_timeout(Duration::from_secs(15)).is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(80));
            let alive = win32::is_window(editor);
            let t0 = Instant::now();
            let answered = win32::dispatch_probe(editor, EDITOR_PROBE_TIMEOUT_MS).is_ok();
            let _ = ed_tx.send((alive, t0.elapsed(), answered));
        });

    // --- pre-trigger readiness ---------------------------------------
    // Cold-start scheduling must not decide the verdict: the pump
    // has to be cycling and both probes parked on their triggers
    // *before* `SendGuiKey` parks the lane thread for the whole
    // wedge. A thread first scheduled after the ~500 ms wedge+kill
    // would slice an empty `during_trigger` window and probe a
    // post-kill editor — a lane artifact recorded as a product
    // Fail. Gate the trigger on real readiness instead.
    let ready_deadline = Instant::now() + C3_READY_BOUND;
    while calls.load(Ordering::Relaxed) < C3_PUMP_READY_CALLS && Instant::now() < ready_deadline {
        thread::sleep(Duration::from_millis(5));
    }
    let pump_ready = calls.load(Ordering::Relaxed) >= C3_PUMP_READY_CALLS;
    let probes_ready = [&ui_ready_rx, &ed_ready_rx].iter().all(|rx| {
        rx.recv_timeout(ready_deadline.saturating_duration_since(Instant::now()))
            .is_ok()
    });
    if !(pump_ready && probes_ready) {
        stop.store(true, Ordering::Relaxed);
        let _ = report_rx.recv_timeout(C3_PUMP_JOIN_BOUND);
        if let Some(join) = pump_join {
            let _ = join.join();
        }
        let _ = sessions.end_session(session_id);
        let _ = destroy_instance(host, handle);
        row(
            rec,
            case,
            sub,
            "Fail",
            Some("Attached"),
            json!({
                "steps": steps,
                "reason": "measurement threads did not reach readiness before the hang trigger",
                "pump_calls_at_trigger": calls.load(Ordering::Relaxed),
                "pump_ready": pump_ready,
                "probes_ready": probes_ready,
            }),
            "lane scheduling artifact — the during-wedge oracles never ran",
        );
        return;
    }

    // --- trigger: SendGuiKey Down on the hang VK -------------------------
    // The verb marshals to the child's UI thread → `onKeyDown` spins
    // forever → the command thread parks inside `ui.verb`'s
    // unbounded reply wait → `command_timeout` fires parent-side.
    // The pump + probes above measure the whole window concurrently.
    settle(150); // let the pump reach cadence
    let c0 = calls.load(Ordering::Relaxed);
    let wgc_before = wgc_sink.as_ref().map(|sink| sink.frame_count());
    let _ = trig_ui_tx.send(());
    let _ = trig_ed_tx.send(());
    let t0 = Instant::now();
    let hang_probe = host.execute(HostCommand::SendGuiKey {
        handle,
        event: GuiKeyEvent {
            direction: GuiKeyDirection::Down,
            key: 'x',
            key_code: HANG_VK,
            modifiers: GuiModifiers::NONE,
        },
    });
    let hang_elapsed = t0.elapsed();
    let c1 = calls.load(Ordering::Relaxed);
    let wgc_after = wgc_sink.as_ref().map(|sink| sink.frame_count());
    metrics.insert("hang_key_result".into(), json!(format!("{hang_probe:?}")));
    metrics.insert(
        "hang_key_elapsed_ms".into(),
        json!(hang_elapsed.as_secs_f64() * 1000.0),
    );
    // Same `command_timeout` bound as C3.2, wider upper slack for
    // the marshal+timeout path.
    let timeout_fired = matches!(&hang_probe, Err(HostError::Ipc))
        && (Duration::from_millis(450)..=Duration::from_millis(1_100)).contains(&hang_elapsed);
    metrics.insert("timeout_fired".into(), json!(timeout_fired));
    steps.push(json!({
        "step": "editor_hang_triggered",
        "elapsed_ms": hang_elapsed.as_secs_f64() * 1000.0,
        "result": format!("{hang_probe:?}"),
    }));

    // --- collect the concurrent measurements ----------------------------
    let ui_during = ui_rx.recv_timeout(Duration::from_secs(5)).ok();
    if let Some(join) = ui_join {
        let _ = join.join();
    }
    let (ui_during_max, ui_during_failures) =
        ui_during.map_or((None, None), |(m, f)| (Some(m), Some(f)));
    metrics.insert("ui_probe_during_max_ms".into(), json!(ui_during_max));
    metrics.insert("ui_probe_during_failures".into(), json!(ui_during_failures));

    let editor_probe = ed_rx.recv_timeout(Duration::from_secs(3)).ok();
    let (ed_alive, ed_elapsed_ms, ed_answered) =
        editor_probe.map_or((None, None, None), |(alive, elapsed, answered)| {
            (
                Some(alive),
                Some(elapsed.as_secs_f64() * 1000.0),
                Some(answered),
            )
        });
    // The UI thread provably wedged when it was alive at probe
    // start and never answered the dispatch inside the timeout —
    // `SendMessageTimeoutW` returning early on window death still
    // records `answered: false`, which is the honest "never
    // dispatched" fact either way.
    let editor_ui_wedged = ed_alive == Some(true) && ed_answered == Some(false);
    metrics.insert(
        "editor_probe".into(),
        json!({
            "alive_at_probe": ed_alive,
            "elapsed_ms": ed_elapsed_ms,
            "answered": ed_answered,
            "wedged": editor_ui_wedged,
        }),
    );
    steps.push(json!({
        "step": "editor_ui_wedged",
        "alive": ed_alive,
        "answered": ed_answered,
        "elapsed_ms": ed_elapsed_ms,
    }));

    let wgc_during = match (wgc_before, wgc_after) {
        (Some(before), Some(after)) => Some(after.saturating_sub(before)),
        _ => None,
    };
    metrics.insert("wgc_frames_during_trigger".into(), json!(wgc_during));
    let clear_ok = if let Some(surface) = active.as_mut() {
        surface.capture = capture;
        match surface.blank() {
            Ok(evidence) => {
                metrics.insert("lost".into(), evidence);
                true
            }
            Err(error) => {
                metrics.insert("lost_error".into(), json!(error));
                false
            }
        }
    } else {
        capture.is_none_or(|c| c.stop().is_ok())
    };

    // --- stop the pump; slice the during-trigger window -------------
    stop.store(true, Ordering::Relaxed);
    let report = match report_rx.recv_timeout(C3_PUMP_JOIN_BOUND) {
        Ok(report) => {
            if let Some(join) = pump_join {
                let _ = join.join();
            }
            Some(report)
        }
        Err(_) => None, // pump never reported — verdict fails honestly
    };
    let window_metrics = c3_window_metrics(report.as_ref(), c0, c1);
    metrics.insert("pre_trigger".into(), window_metrics.pre_trigger);
    metrics.insert("during_trigger".into(), window_metrics.during_trigger);
    metrics.insert("audio_plane".into(), window_metrics.plane_metrics);
    metrics.insert("pump".into(), window_metrics.pump);
    // The DSP-isolation property, redefined: *sustained* native
    // `Observed` renders inside the wedge. Carryover stragglers —
    // in-flight blocks completing inside the window — are
    // measurement timing, not continuation; the previous
    // `during_observed > 0` oracle let a single one flip the
    // verdict.
    metrics.insert("dsp_continued".into(), json!(window_metrics.dsp_continued));
    let audio_plane = window_metrics.plane;

    // --- convergence --------------------------------------------------------
    let (failed_ok, notification, other_notifications) = wait_failed_and_notification(host, handle);
    steps.push(json!({"step": "instance_failed", "converged": failed_ok}));
    let mut cause_timeout = false;
    let mut notified_ok = false;
    if let Some((notified, exit, failure_cause)) = notification {
        notified_ok = notified == handle;
        cause_timeout = failure_cause == FailureCause::Timeout;
        metrics.insert(
            "exit".into(),
            json!({"code": exit.code, "signal": exit.signal}),
        );
        metrics.insert("cause".into(), json!(format!("{failure_cause:?}")));
    }
    steps.push(json!({
        "step": "instance_failed_notification",
        "attributed": notified_ok,
        "cause_timeout": cause_timeout,
        "other_notifications": other_notifications,
    }));

    settle(300);
    let container_gone = wait_window_gone(container, Duration::from_secs(3));
    let orphan_containers = fixture_windows(CONTAINER_CLASS, runner_pid).len();
    let orphan_editors = fixture_windows(EDITOR_CLASS, runner_pid).len();
    metrics.insert("container_gone_after_kill".into(), json!(container_gone));
    metrics.insert("orphans".into(), json!(orphan_containers + orphan_editors));
    let (ui_max_after, ui_failures_after) = ui_probe_series(dock_hwnd);
    metrics.insert("ui_probe_max_ms_after".into(), json!(ui_max_after));
    let scan_ok = matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_)));
    let sibling = prepare_instance(host, plugin_id, &[]);
    let sibling_ok = sibling.is_ok_and(|(h, _, _)| destroy_instance(host, h));
    metrics.insert("sibling_instance_ok".into(), json!(sibling_ok));

    // Session verdict + instance teardown — the convergence oracles
    // below fold these in.
    let (events, session_events_ok, concluded_ok) =
        converge_session(&mut sessions, handle, session_id);
    metrics.insert("session_events".into(), json!(events));
    metrics.insert("session_events_ok".into(), json!(session_events_ok));
    metrics.insert("session_concluded".into(), json!(concluded_ok));
    let _ = sessions.end_session(session_id);
    let destroyed = destroy_instance(host, handle);
    metrics.insert("destroyed".into(), json!(destroyed));

    // Host-UI responsiveness *during* the wedge is part of the
    // convergence contract — a missing probe (spawn/timeout) cannot
    // prove the property, so it fails honestly.
    let ui_during_ok = ui_during_max.is_some_and(|m| m <= 500.0) && ui_during_failures == Some(0);
    // The pump report must exist and be error-free — a wedged or
    // absent pump means the audio oracle never ran.
    let pump_ok = report
        .as_ref()
        .is_some_and(|r| r.errors == 0 && r.calls > 0);
    let convergence_ok = clear_ok
        && control_ok
        && timeout_fired
        && editor_ui_wedged
        && failed_ok
        && notified_ok
        && cause_timeout
        && container_gone
        && orphan_containers == 0
        && orphan_editors == 0
        && scan_ok
        && sibling_ok
        && session_events_ok
        && concluded_ok
        && destroyed
        && ui_during_ok
        && ui_failures_after == 0
        && pump_ok;
    // The DSP-isolation property: the during-wedge audio plane must
    // classify `continued` — sustained native `Observed` renders
    // after the carryover zone. `starved`/`sporadic`/
    // `inconclusive` all fail honestly; the class names which.
    let dsp_ok = audio_plane == C3AudioPlane::Continued;
    let verdict = if dsp_ok && convergence_ok {
        "Pass"
    } else {
        "Fail"
    };
    metrics.insert("steps".into(), json!(steps));
    metrics.insert("ui_probe_during_ok".into(), json!(ui_during_ok));
    metrics.insert("pump_ok".into(), json!(pump_ok));
    metrics.insert("convergence_oracles_ok".into(), json!(convergence_ok));
    row(
        rec,
        case,
        sub,
        verdict,
        Some("Attached"),
        serde_json::Value::Object(metrics),
        "editor-thread hang via SendGuiKey(0x58) → onKeyDown spin on the child's UI thread; \
         the during-wedge audio plane is classified from `Observed` provenance on the checked-out \
         RT leg — the first 8 window calls are carryover (pre-park renders + in-flight stragglers, \
         measurement timing), only native renders count toward `continued`; host-UI latency and the \
         editor-thread dispatch probe run concurrently too",
    );
}

// ---------------------------------------------------------------------
// C3.4 — editor open failure (`RVF_TEST_EDITOR_ATTACH_FAIL`)
// ---------------------------------------------------------------------

fn case_c3_4(host: &mut PluginHost, rec: &mut Recorder, _dock_hwnd: u64, plugin_id: &str) {
    let case = "C3.4";
    let sub = "attach-fail-open";
    let mut steps: Vec<serde_json::Value> = Vec::new();
    let mut metrics = serde_json::Map::new();

    // --- prelude: instance + Processing, NO gui yet ----------------------
    let prepared = with_spawn_env(&[("RVF_TEST_EDITOR_ATTACH_FAIL", "1")], || {
        prepare_instance(host, plugin_id, &[])
    });
    let (handle, baseline, runner_pid) = match prepared {
        Ok(prepared) => prepared,
        Err(detail) => {
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": detail}),
                "instance prelude failed",
            );
            return;
        }
    };
    metrics.insert("baseline_matched".into(), json!(baseline));
    metrics.insert("runner_pid".into(), json!(runner_pid));
    metrics.insert(
        "open_failure_injection".into(),
        json!("RVF_TEST_EDITOR_ATTACH_FAIL=1"),
    );

    // --- raw OpenGui probe: the defined wire-level Err --------------------
    let open_probe = host.execute(HostCommand::OpenGuiWithMode {
        handle,
        mode: wire::OpenGuiMode::Floating,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    let open_err_plugin_failed = matches!(&open_probe, Err(HostError::PluginFailed));
    metrics.insert("open_gui_result".into(), json!(format!("{open_probe:?}")));
    steps.push(json!({
        "step": "open_gui_defined_err",
        "plugin_failed": open_err_plugin_failed,
        "result": format!("{open_probe:?}"),
    }));

    // --- session-level verdict: Failed{PluginFailed} ----------------------
    let mut sessions = PluginEditorSessions::new();
    let session_id = match sessions.begin_session(handle) {
        Ok(id) => id,
        Err(e) => {
            let _ = destroy_instance(host, handle);
            row(
                rec,
                case,
                sub,
                "Fail",
                None,
                json!({"reason": format!("begin_session: {e}")}),
                "begin_session failed",
            );
            return;
        }
    };
    let open_result = sessions.session_mut(session_id).map(|session| {
        session.open(
            &mut L1EditorOps::new(host, handle),
            &ParentSlotLease::new(0),
            editor_size(),
            AttachMode::Floating,
        )
    });
    let session_failed_plugin = match open_result {
        Some(Err(EditorSessionError::Ops(EditorOpError::Plugin))) => {
            steps.push(json!({"step": "session_open_refused", "verdict": "pass"}));
            true
        }
        other => {
            steps.push(json!({
                "step": "session_open_refused",
                "verdict": "fail",
                "result": format!("{other:?}"),
            }));
            false
        }
    };
    let failed_state = sessions.session(session_id).is_some_and(|s| {
        matches!(
            s.state(),
            EditorSessionState::Failed {
                cause: SessionFailCause::PluginFailed
            }
        )
    });
    metrics.insert(
        "session_failed_plugin_failed_state".into(),
        json!(failed_state),
    );
    let events = sessions
        .session_mut(session_id)
        .map_or_else(Vec::new, PluginEditorSession::drain_events);
    metrics.insert("session_events".into(), json!(events_debug(&events)));

    // --- docked gate context row -------------------------------------------
    // `OpenGuiWithMode{Docked}` must be the wire-gate `Unsupported`
    // regardless of the attach injection — the gate fires before any
    // plugin call. Recorded as evidence, not a case verdict (C3.9's
    // property).
    let docked_probe = host.execute(HostCommand::OpenGuiWithMode {
        handle,
        mode: wire::OpenGuiMode::Docked,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    let docked_unsupported = matches!(&docked_probe, Err(HostError::Unsupported));
    metrics.insert(
        "docked_gate_result".into(),
        json!(format!("{docked_probe:?}")),
    );
    row(
        rec,
        case,
        "docked-gate-context",
        if docked_unsupported { "Pass" } else { "Fail" },
        None,
        json!({"result": format!("{docked_probe:?}")}),
        "OpenGuiWithMode{Docked} → defined Unsupported (GUI_DOCKED unadvertised, wire gate) — context row, C3.9's property",
    );

    // --- non-propagation: audio continues, instance stays Processing ---------
    settle(100);
    let mut matched_after = 0_u32;
    let mut substituted_after = 0_u32;
    let mut failed_after = 0_u32;
    let mut host_errors = HostErrorTally::default();
    for _ in 0..12 {
        let out = submit_events(host, handle, EventList::empty(BLOCK_FRAMES_U32));
        if out.matched {
            matched_after += 1;
        } else if out.substituted || out.dropped {
            substituted_after += 1;
        }
        // Failure-class blocks (child-observed `RESULT_FAILED`, a
        // result-channel drop, or a host-side `process` `Err`) are
        // neither unaffected audio nor defined substitution — the
        // C3 oracle contract counts them separately.
        if out.failed {
            failed_after += 1;
        }
        if let Some(error) = out.host_error {
            host_errors.record(error);
        }
        super::pace_submit();
    }
    metrics.insert("post_fail_matched".into(), json!(matched_after));
    metrics.insert("post_fail_substituted".into(), json!(substituted_after));
    metrics.insert("post_fail_failed".into(), json!(failed_after));
    metrics.insert("post_fail_host_errors".into(), host_errors.into_metrics());
    let lifecycle = host.lifecycle_state(handle);
    metrics.insert("lifecycle_state".into(), json!(format!("{lifecycle:?}")));
    let audio_unaffected = matched_after >= 8 && substituted_after == 0 && failed_after == 0;
    let lifecycle_ok = matches!(
        lifecycle,
        Some(LifecycleState::Processing | LifecycleState::Activated)
    );
    steps.push(json!({
        "step": "audio_unaffected",
        "matched": matched_after,
        "substituted": substituted_after,
        "lifecycle": format!("{lifecycle:?}"),
    }));

    // --- orphan scan: failed open must leave no container ---------------
    settle(200);
    let orphan_containers = fixture_windows(CONTAINER_CLASS, runner_pid).len();
    let orphan_editors = fixture_windows(EDITOR_CLASS, runner_pid).len();
    metrics.insert("orphans".into(), json!(orphan_containers + orphan_editors));
    steps.push(json!({
        "step": "surface_cleanup",
        "orphans": orphan_containers + orphan_editors,
    }));

    // --- sibling non-interference -----------------------------------------
    // A second instance spawned AFTER the env was removed must open
    // its editor normally — the failure was instance-scoped.
    let sibling = prepare_instance(host, plugin_id, &[]);
    let (sibling_ok, sibling_open_ok) = match sibling {
        Ok((sibling_handle, _, sibling_pid)) => {
            let mut sibling_sessions = PluginEditorSessions::new();
            let open =
                open_floating_session(host, &mut sibling_sessions, sibling_handle, sibling_pid);
            let open_ok = open.is_ok();
            if let Ok((sid, _c, _e)) = open {
                let _ = sibling_sessions.end_session(sid);
            }
            let destroyed = destroy_instance(host, sibling_handle);
            (destroyed, open_ok)
        }
        Err(_) => (false, false),
    };
    metrics.insert("sibling_instance_ok".into(), json!(sibling_ok));
    metrics.insert("sibling_open_ok".into(), json!(sibling_open_ok));
    steps.push(
        json!({"step": "sibling_instance", "destroyed": sibling_ok, "open_ok": sibling_open_ok}),
    );

    // --- session cleanup: Failed → close → Closed → end --------------------
    let closed = sessions
        .session_mut(session_id)
        .map(|session| session.close(&mut L1EditorOps::new(host, handle)))
        .and_then(Result::ok);
    let concluded = session_closed_concluded(&sessions, session_id);
    let _ = sessions.end_session(session_id);
    let destroyed = destroy_instance(host, handle);
    metrics.insert(
        "session_closed".into(),
        json!(closed.is_some() && concluded),
    );
    metrics.insert("destroyed".into(), json!(destroyed));

    // --- verdict ----------------------------------------------------------------
    // 合格条件: defined Err → Failed{cause} 収束、波及なし。
    let oracles_ok = open_err_plugin_failed
        && session_failed_plugin
        && failed_state
        && audio_unaffected
        && lifecycle_ok
        && orphan_containers == 0
        && orphan_editors == 0
        && sibling_ok
        && sibling_open_ok
        && concluded
        && destroyed;
    let verdict = if oracles_ok { "Pass" } else { "Fail" };
    metrics.insert("steps".into(), json!(steps));
    row(
        rec,
        case,
        sub,
        verdict,
        Some("Attached"),
        serde_json::Value::Object(metrics),
        "attached() refused via RVF_TEST_EDITOR_ATTACH_FAIL → OpenGui Err(PluginFailed), \
         session Failed{PluginFailed}; audio/instance/sibling unaffected, zero orphans",
    );
}

// C3.9 uses an independent healthy child and a fresh session, never the
// attach-failure injection of C3.4. Native Dock remains unverified.
fn case_c3_9(host: &mut PluginHost, rec: &mut Recorder, plugin_id: &str) {
    use ruviform_plugin_host::EditorSessionOps;
    let sub = "explicit-floating-fallback";
    let (handle, baseline, pid) = match prepare_instance(host, plugin_id, &[]) {
        Ok(prepared) => prepared,
        Err(error) => {
            row(
                rec,
                "C3.9",
                sub,
                "Fail",
                None,
                json!({"reason":error}),
                "healthy dedicated child could not start",
            );
            return;
        }
    };
    let size = editor_size();
    let mask = host.negotiated_gui_capabilities(handle).ok();
    let expected_caps = mask.is_some_and(|bits| {
        bits & wire::WIRE_CAPABILITY_GUI_FLOATING != 0
            && bits & wire::WIRE_CAPABILITY_GUI_DOCKED == 0
    });
    let gate = host.execute(HostCommand::OpenGuiWithMode {
        handle,
        mode: wire::OpenGuiMode::Docked,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: size.width,
            height: size.height,
        },
    });
    let gate_ok = matches!(gate, Err(HostError::Unsupported));
    let mut metrics = json!({"runner_pid":pid,"baseline_matched":baseline,
        "expected_capabilities":expected_caps,"negotiated_mask":mask,
        "gate":format!("{gate:?}"),"wire_version":wire::WIRE_VERSION,
        "native_dock_pass":false});
    let mut session_ok = false;
    let mut runtime = None;
    let mut sessions = PluginEditorSessions::new();
    if gate_ok
        && expected_caps
        && let Ok(id) = sessions.begin_session(handle)
        && let Some(session) = sessions.session_mut(id)
    {
        let mut ops = L1EditorOps::new(host, handle);
        let observation = crate::dock_fallback::observe(session, |sid, lease, geometry, mode| {
            ops.open(sid, lease, geometry, mode)
        });
        let pair = if observation.degraded {
            runtime = Some("Degraded");
            observe_editor_windows(pid)
        } else {
            None
        };
        let close = session.close(&mut ops);
        let terminal = session.drain_events();
        let closed = close.is_ok()
            && session_closed_concluded(&sessions, id)
            && terminal == [EditorSessionEvent::Closed];
        let ended = sessions.end_session(id).is_ok();
        session_ok = observation.valid && closed && ended && pair.is_some();
        metrics["fallback"] = observation.metrics;
        metrics["window_pair"] = json!(pair);
        metrics["close"] = json!(format!("{close:?}"));
        metrics["close_events"] = json!(events_debug(&terminal));
        metrics["closed"] = json!(closed);
        metrics["retired"] = json!(ended);
    }
    let destroyed = destroy_instance(host, handle);
    let orphans =
        fixture_windows(CONTAINER_CLASS, pid).len() + fixture_windows(EDITOR_CLASS, pid).len();
    metrics["destroyed"] = json!(destroyed);
    metrics["orphans"] = json!(orphans);
    row(
        rec,
        "C3.9",
        sub,
        if gate_ok && expected_caps && session_ok && destroyed && orphans == 0 {
            "Pass"
        } else {
            "Fail"
        },
        runtime,
        metrics,
        "typed Docked refusal and one explicit Floating fallback only; not a Native Dock acceptance",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The measured starvation signature — ~93 dropped submits, ~3
    /// lookahead misses, 0–1 carryover straggler inside the first
    /// [`C3_CARRYOVER_CALLS`] calls — must classify `starved`
    /// identically whether the straggler landed or not. This is the
    /// flap the redesign removes: the old `during_observed > 0`
    /// oracle passed on the straggler run and failed on the clean
    /// one.
    #[test]
    fn c3_audio_plane_starvation_signature_is_stable() {
        for stragglers in 0..=1_usize {
            let mut window = vec![Prov::SubmitDropped; 93];
            window.extend(std::iter::repeat_n(Prov::UnobsMissing, 3));
            for slot in window.iter_mut().take(stragglers) {
                *slot = Prov::Observed;
            }
            let eval = eval_c3_audio_plane(&window);
            assert_eq!(eval.class, C3AudioPlane::Starved, "stragglers={stragglers}");
            assert_eq!(eval.observed_native, 0);
            assert_eq!(eval.observed_carryover, stragglers as u64);
        }
    }

    /// `Observed` spread through the native zone at roughly the
    /// measured ~60% healthy rate classifies `continued` — the only
    /// class that satisfies the DSP-isolation property.
    #[test]
    fn c3_audio_plane_sustained_renders_continue() {
        let window: Vec<Prov> = (0..96_usize)
            .map(|i| {
                if i % 5 < 3 {
                    Prov::Observed
                } else {
                    Prov::SubmitDropped
                }
            })
            .collect();
        let eval = eval_c3_audio_plane(&window);
        assert_eq!(eval.class, C3AudioPlane::Continued);
        assert!(eval.observed_native >= C3_CONTINUED_MIN_NATIVE);
    }

    /// A handful of mid-wedge renders is `sporadic` — real native
    /// output but below the continuation bar, so neither `continued`
    /// nor `starved`.
    #[test]
    fn c3_audio_plane_below_threshold_is_sporadic() {
        let mut window = vec![Prov::SubmitDropped; 96];
        for i in [10_usize, 40, 70] {
            window[i] = Prov::Observed;
        }
        let eval = eval_c3_audio_plane(&window);
        assert_eq!(eval.class, C3AudioPlane::Sporadic);
        assert_eq!(eval.observed_native, 3);
        assert_eq!(eval.observed_carryover, 0);
    }

    /// A short window is a lane artifact — `inconclusive`, never a
    /// product verdict, even when every call observed.
    #[test]
    fn c3_audio_plane_short_window_is_inconclusive() {
        let window = vec![Prov::Observed; C3_MIN_WINDOW_CALLS - 1];
        let eval = eval_c3_audio_plane(&window);
        assert_eq!(eval.class, C3AudioPlane::Inconclusive);
    }

    /// Provenance outside the starvation signature makes the window
    /// unexplainable — `inconclusive`, never folded into `starved`.
    #[test]
    fn c3_audio_plane_unexpected_provenance_is_inconclusive() {
        for kind in [
            Prov::Warmup,
            Prov::FailedConv,
            Prov::InvalidAct,
            Prov::UnobsRejected,
            Prov::UnobsMismatch,
            Prov::Other,
            Prov::Err,
        ] {
            // `FailedConv` is signature-legal (kill boundary); the
            // rest must each force inconclusive on their own.
            let mut window = vec![Prov::SubmitDropped; 96];
            window[50] = kind;
            let eval = eval_c3_audio_plane(&window);
            if kind == Prov::FailedConv {
                assert_eq!(eval.class, C3AudioPlane::Starved, "{kind:?}");
            } else {
                assert_eq!(eval.class, C3AudioPlane::Inconclusive, "{kind:?}");
                assert!(eval.unexpected_provenance);
            }
        }
    }

    /// Position, not just count, drives the carryover/native split:
    /// one straggler at the window head plus one late render is
    /// `sporadic` with `observed_native == 1` — the late render is
    /// real mid-wedge output the old count-only oracle could not
    /// name.
    #[test]
    fn c3_audio_plane_late_single_render_is_native() {
        let mut window = vec![Prov::SubmitDropped; 96];
        window[0] = Prov::Observed;
        window[90] = Prov::Observed;
        let eval = eval_c3_audio_plane(&window);
        assert_eq!(eval.class, C3AudioPlane::Sporadic);
        assert_eq!(eval.observed_carryover, 1);
        assert_eq!(eval.observed_native, 1);
    }
}
