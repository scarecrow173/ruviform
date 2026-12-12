//! RF#1242 C3 Lifecycle / Isolation lane (`plugin-dock-c3-lifecycle`
//! bin — feature `c2-poc`, test-only).
//!
//! Measures the Phase 3 entry cases C3.1–C3.2 of
//! `evidence/rf1242/poc-phase0-plan.md` §7 on this machine's real
//! Windows session against the production `PluginHost` driving a
//! dedicated out-of-process L1 `test_editor` VST3 child — the same
//! substrate the C1/C2 `PoC` lanes and the `real-session-*` cases
//! use. Each case gets a fresh instance; the host process, the
//! test-only dock surface, and the lane itself are the survival
//! oracles. (C3.3/C3.4 landed in a follow-up slice.)
//!
//! | case | injection | property under test |
//! | ---- | --------- | ------------------- |
//! | C3.1 `abort`/`exit-42` | armed `Fault` `abort` / `exit(42)` | child death → defined `Failed`/`InstanceFailed`/session `Terminated{HostLost}` convergence, host+audio+surface survival, zero orphans |
//! | C3.2 `process-hang` | armed `Fault` `hang` | wedged `process()` → host UI stays responsive, audio degrades to defined pass-through, `command_timeout` watchdog fires `Failed{Timeout}` |
//!
//! Honest scope: the only attach mode on this wire is `Floating`
//! (`GUI_DOCKED` is never advertised). "Dock surface" here is the
//! test-only Win32 dock window plus WGC frame-delivery observation
//! of the child-owned `RuviformL1GuiContainer`; there is no docked
//! pixel path yet.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![expect(unsafe_code)]
#![expect(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    Event, EventKind, EventList, HostError, HostInput, HostOutput, LifecycleState, ParamEvent,
    ParamId, ParamValue, ProcessConfig,
};
use ruviform_plugin_host::{
    AttachMode, ChildExit, EditorSessionEvent, FailureCause, HostCommand, HostNotification,
    HostReply, L1EditorOps, OutOfProcessIsolation, OutOfProcessSpec, ParentSlotLease,
    PluginEditorSession, PluginEditorSessionId, PluginEditorSessions, PluginHandle, PluginHost,
    SessionFailCause,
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
/// UI-dispatch probe timeout — far above any healthy latency, far
/// below the wedge window.
const UI_PROBE_TIMEOUT_MS: u32 = 2_000;
/// UI probes taken inside each wedge window.
const UI_PROBE_COUNT: usize = 8;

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

/// Foreign-pid top-level windows of `class` — the orphan scan:
/// every `RuviformL1GuiContainer`/`RuviformTestEditor` (popup)
/// toplevel must belong to a child process; after teardown the
/// count must be zero.
fn foreign_windows_of_class(class: &str) -> Vec<u64> {
    let own = std::process::id();
    win32::find_all_by_class(class)
        .into_iter()
        .filter(|&hwnd| win32::window_pid(hwnd) != own)
        .collect()
}

/// The child-owned floating container + its editor child HWND,
/// attributed by class + foreign pid (the `oos_observe_floating_window`
/// oracle). `None` when either never appeared inside the bound.
fn observe_editor_windows() -> Option<(u64, u64)> {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    loop {
        if let Some(container) = foreign_windows_of_class(CONTAINER_CLASS).into_iter().next()
            && let Some(editor) = win32::find_child_by_class(container, EDITOR_CLASS)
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
    vars: &[(&'static str, &'static str)],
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
    spawn_env: &[(&'static str, &'static str)],
) -> Result<(PluginHandle, u32), String> {
    let handle = with_spawn_env(spawn_env, || instantiate(host, plugin_id))?;
    drive_to_processing(host, handle)?;
    // Warmup — drain lookahead substitution before the baseline.
    let _ = clean_matched(host, handle, 4);
    let baseline = clean_matched(host, handle, 8);
    if baseline < 4 {
        let _ = destroy_instance(host, handle);
        return Err(format!(
            "baseline audio oracle: only {baseline}/8 matched blocks"
        ));
    }
    Ok((handle, baseline))
}

/// Opens a floating editor session on `handle` and returns
/// `(session_id, container_hwnd, editor_hwnd)` — the
/// `oos_session_body` attach sequence.
fn open_floating_session(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    handle: PluginHandle,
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
    let (container, editor) =
        observe_editor_windows().ok_or_else(|| "editor HWNDs never appeared".to_string())?;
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
    let mut rec = Recorder::create(evidence_path)?;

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
            for case in ["C3.1", "C3.2"] {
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
        for case in ["C3.1", "C3.2"] {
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
            for case in ["C3.1", "C3.2"] {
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
        for case in ["C3.1", "C3.2"] {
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
        for case in ["C3.1", "C3.2"] {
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

    // -- lane teardown ----------------------------------------------------
    dock_stop.store(true, Ordering::Relaxed);
    let _ = dock_join.join();
    row(
        &mut rec,
        "lane",
        "complete",
        "Pass",
        None,
        json!({}),
        "C3.1–C3.2 sequence finished; verdicts are per-case rows",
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
    let (handle, baseline) = match prepare_instance(host, plugin_id, &[]) {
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
    steps.push(json!({"step": "baseline", "matched": baseline}));

    let mut sessions = PluginEditorSessions::new();
    let session = open_floating_session(host, &mut sessions, handle);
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
    let orphan_containers = foreign_windows_of_class(CONTAINER_CLASS).len();
    let orphan_editors = foreign_windows_of_class(EDITOR_CLASS).len();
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
        Ok((sibling_handle, _)) => destroy_instance(host, sibling_handle),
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
    let (handle, baseline) = match prepare_instance(host, plugin_id, &[]) {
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

    let mut sessions = PluginEditorSessions::new();
    let session = open_floating_session(host, &mut sessions, handle);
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
            c.stop();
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
        c.stop();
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
    let orphan_containers = foreign_windows_of_class(CONTAINER_CLASS).len();
    let orphan_editors = foreign_windows_of_class(EDITOR_CLASS).len();
    metrics.insert("container_gone_after_kill".into(), json!(container_gone));
    metrics.insert("orphans".into(), json!(orphan_containers + orphan_editors));
    let (ui_max_after, ui_failures_after) = ui_probe_series(dock_hwnd);
    metrics.insert("ui_probe_max_ms_after".into(), json!(ui_max_after));
    metrics.insert("ui_probe_failures_after".into(), json!(ui_failures_after));
    let scan_ok = matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_)));
    let sibling = prepare_instance(host, plugin_id, &[]);
    let sibling_ok = sibling.is_ok_and(|(h, _)| destroy_instance(host, h));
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
