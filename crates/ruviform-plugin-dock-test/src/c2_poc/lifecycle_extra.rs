//! Real C3 lifecycle cases. Only the test-owned window composites a
//! floating child; none of these observations advertise `GUI_DOCKED`.
#[cfg(feature = "c4-device")]
#[path = "device_audio.rs"]
pub(in crate::c2_poc) mod device_audio;
#[cfg(feature = "c4-device")]
#[path = "functional.rs"]
pub(in crate::c2_poc) mod functional;
#[path = "performance.rs"]
pub(super) mod performance;
#[cfg(feature = "c4-device")]
#[path = "replacement.rs"]
pub(in crate::c2_poc) mod replacement;

use super::{
    Arc, AtomicBool, AtomicU64, AttachMode, BLOCK_FRAMES_U32, C3_PUMP_JOIN_BOUND, C3_PUMP_PERIOD,
    C3_READY_BOUND, C3AudioPlane, CONTAINER_CLASS, Dock, Duration, EDITOR_CLASS, EditorOpError,
    EditorSessionError, EditorSessionEvent, EditorSessionState, EndpointBounds, FAULT_EXIT_42,
    HostCommand, HostReply, Instant, L1EditorOps, Ordering, ParentSlotLease, PluginEditorSession,
    PluginEditorSessionId, PluginEditorSessions, PluginHandle, PluginHost, Recorder,
    SessionFailCause, WgcCapture, arm_fault, c3_endpoint_pump, clean_matched, destroy_instance,
    editor_size, ensure_container_visible, eval_c3_audio_plane, fixture_windows, json,
    observe_editor_windows, open_floating_session, prepare_instance, row, send_key,
    session_id_json, settle, thread, wait_failed_and_notification, win32,
};
use crate::c2_poc::{
    capture, captured_to_pixel, color_fraction, green_fraction, input, park_behind_dock,
    poll_until, screen_capture_client,
};
use capture::CapturedFrame;
use serde_json::Value;
use windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE;

const CASES: &[(&str, &str)] = &[
    ("C3.5", "surface-recreate"),
    ("C3.6", "retired-frame-input"),
    ("C3.7", "lease-refused-recover"),
    ("C3.8", "during-close"),
    ("C3.8", "during-resize"),
    ("C3.8", "during-popup"),
    ("C3.10", "capture-stopped"),
    ("C3.11", "host-window-close"),
    ("C3.12", "restore-reopen"),
    ("C3.13", "sibling-isolation"),
];

fn require(value: bool, what: &str) -> Result<(), String> {
    value.then_some(()).ok_or_else(|| what.to_owned())
}

pub(super) fn skipped(rec: &mut Recorder, reason: &str) {
    for &(case, sub) in CASES
        .iter()
        .chain(&[("C3.6", "numeric-hwnd-reuse"), ("C3.10", "device-removed")])
    {
        row(
            rec,
            case,
            sub,
            "NotRun",
            None,
            json!({"reason":reason}),
            reason,
        );
    }
}

pub(super) struct Surface {
    pub(super) dock: Dock,
    pub(super) capture: Option<WgcCapture>,
    pub(super) frame: CapturedFrame,
}

impl Surface {
    pub(super) fn start(
        handle: PluginHandle,
        pid: u32,
        container: u64,
        editor: u64,
        x: i32,
    ) -> Result<Self, String> {
        Self::start_for(
            handle,
            pid,
            container,
            editor,
            x,
            EDITOR_CLASS,
            green_fraction,
        )
    }

    fn start_for(
        handle: PluginHandle,
        pid: u32,
        container: u64,
        editor: u64,
        x: i32,
        editor_class: &str,
        fraction: fn(&crate::ospix::PixelCapture) -> f64,
    ) -> Result<Self, String> {
        require(
            win32::container(pid) == Some(container)
                && win32::editor_named(container, pid, editor_class) == Some(editor),
            "editor no longer belongs to dedicated child",
        )?;
        ensure_container_visible(container)?;
        let dock = Dock::create(x, 60, 780, 604)?;
        park_behind_dock(container, &dock)?;
        let capture = dock.capture(handle, container)?;
        let (frame, _) = poll_until(Duration::from_secs(4), Duration::from_millis(17), || {
            let frame = capture.sink().latest()?;
            (frame.seq > 0 && fraction(&captured_to_pixel(&frame)) > 0.4).then_some(frame)
        })
        .ok_or("no expected WGC buffer on this generation")?;
        dock.present(frame.clone());
        settle(80);
        let surface = Self {
            dock,
            capture: Some(capture),
            frame,
        };
        surface.verify_with(fraction)?;
        surface.dock.shared.relay.set(true);
        Ok(surface)
    }

    fn verify(&self) -> Result<f64, String> {
        self.verify_with(green_fraction)
    }

    fn verify_with(&self, color: fn(&crate::ospix::PixelCapture) -> f64) -> Result<f64, String> {
        let fraction = color(&screen_capture_client(self.dock.hwnd())?);
        require(
            self.dock.hwnd() != 0
                && self.dock.shared.accepts(self.frame.route.as_ref())
                && self.dock.shared.presented_seq.load(Ordering::Relaxed) == self.frame.seq
                && fraction > 0.4,
            "fresh WGC frame not painted to owned dock",
        )?;
        Ok(fraction)
    }

    fn snapshot(&self) -> Result<Value, String> {
        Ok(
            json!({"surface":self.dock.hwnd(),"generation":self.frame.route.as_ref().map(crate::dock_routing::Route::generation),
            "seq":self.frame.seq,"painted":self.dock.shared.presented_seq.load(Ordering::Relaxed),"green":self.verify()?}),
        )
    }

    fn stop(&mut self) -> Result<(), String> {
        self.dock.shared.invalidate();
        drop(self.dock.shared.dib.take());
        if let Some(capture) = self.capture.take() {
            capture.stop()?;
        }
        capture::ensure_clean()
    }

    /// Actively replace the last visible frame. Clearing only the Rust
    /// backing buffer leaves stale pixels in the window until its next paint.
    pub(super) fn blank(&mut self) -> Result<Value, String> {
        let start = Instant::now();
        let hwnd = self.dock.hwnd();
        require(hwnd != 0, "surface vanished before clearing")?;
        self.dock.shared.invalidate();
        win32::invalidate_now(hwnd);
        self.stop()?;
        let before = self.dock.shared.stale_frames.get();
        self.dock.present(self.frame.clone());
        settle(60);
        let screen = screen_capture_client(hwnd)?;
        let slate = color_fraction(&screen, |r, g, b| {
            (r - 40).abs() <= 4 && (g - 52).abs() <= 4 && (b - 48).abs() <= 4
        });
        let green = green_fraction(&screen);
        let blue = color_fraction(&screen, |r, g, b| b > 150 && b > r + 60 && b > g + 60);
        require(
            slate > 0.95
                && green < 0.01
                && blue < 0.01
                && self.dock.shared.presented_seq.load(Ordering::Relaxed) == 0
                && self.dock.shared.stale_frames.get() == before + 1
                && self.dock.shared.latest.lock().is_ok_and(|s| s.is_none())
                && self.dock.shared.dib.borrow().is_none()
                && !self.dock.shared.relay.get(),
            "stale frame, DIB or input survived loss",
        )?;
        Ok(
            json!({"cleared_ms":start.elapsed().as_millis(),"slate":slate,"green":green,"blue":blue,"stale_rejected":true}),
        )
    }

    fn close_window(&mut self) -> Result<(), String> {
        let hwnd = self.dock.hwnd();
        require(
            hwnd != 0 && win32::post_message(hwnd, WM_CLOSE, 0, 0),
            "WM_CLOSE not posted to owned dock",
        )?;
        poll_until(Duration::from_secs(2), Duration::from_millis(5), || {
            (self.dock.hwnd() == 0).then_some(())
        })
        .ok_or("surface close timed out")?;
        require(
            self.dock.shared.dib.borrow().is_none()
                && self.dock.shared.route.borrow().is_none()
                && !self.dock.shared.relay.get()
                && self.dock.shared.queue.borrow().is_empty()
                && self.dock.shared.latest.lock().is_ok_and(|s| s.is_none()),
            "WM_NCDESTROY retained live resources",
        )?;
        self.stop()
    }

    fn queued(&self) -> Result<Vec<input::PendingKey>, String> {
        let hwnd = self.dock.hwnd();
        require(
            hwnd != 0
                && win32::post_message(hwnd, win32::WM_KEYDOWN_MSG, 0x4a, 1)
                && win32::post_message(hwnd, win32::WM_KEYUP_MSG, 0x4a, 1),
            "dock test key pair not posted",
        )?;
        settle(35);
        let batch = self.dock.shared.queue.take();
        require(batch.len() == 2, "missing or contaminated input pair")?;
        Ok(batch)
    }

    fn reject(
        &self,
        host: &mut PluginHost,
        target: PluginHandle,
        frame: &CapturedFrame,
        keys: Vec<input::PendingKey>,
    ) -> Result<(), String> {
        self.reject_for(host, target, frame, keys, green_fraction)
    }

    fn reject_for(
        &self,
        host: &mut PluginHost,
        target: PluginHandle,
        frame: &CapturedFrame,
        keys: Vec<input::PendingKey>,
        color: fn(&crate::ospix::PixelCapture) -> f64,
    ) -> Result<(), String> {
        let before = self.dock.shared.stale_frames.get();
        let rejected = self.dock.shared.stale_inputs.get();
        let mut marked = frame.clone();
        let mut pixels = marked.bgra.as_ref().clone();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&[0, 0, 255, 255]);
        }
        marked.bgra = Arc::new(pixels);
        self.dock.present(marked);
        input::dispatch_batch(host, target, &self.dock, keys);
        settle(50);
        self.verify_with(color)?;
        require(
            self.dock.shared.stale_frames.get() == before + 1
                && self.dock.shared.stale_inputs.get() == rejected + 2,
            "foreign or retired input/frame reached the live surface",
        )
    }
}

struct Live {
    handle: PluginHandle,
    pid: u32,
    container: u64,
    editor: u64,
    sessions: PluginEditorSessions,
    id: PluginEditorSessionId,
}

impl Live {
    fn begin(host: &mut PluginHost, plugin_id: &str, env: &[(&str, &str)]) -> Result<Self, String> {
        let (handle, _, pid) = prepare_instance(host, plugin_id, env)?;
        let mut sessions = PluginEditorSessions::new();
        match open_floating_session(host, &mut sessions, handle, pid) {
            Ok((id, container, editor)) => Ok(Self {
                handle,
                pid,
                container,
                editor,
                sessions,
                id,
            }),
            Err(error) => {
                let destroyed = destroy_instance(host, handle);
                Err(format!("{error}; destroyed={destroyed}"))
            }
        }
    }

    #[cfg(all(feature = "c4-device", feature = "c5-clap"))]
    fn begin_named(
        host: &mut PluginHost,
        plugin_id: &str,
        runner: &str,
        editor_class: &str,
    ) -> Result<Self, String> {
        let (handle, pid) = crate::c2_poc::instantiate_named(host, plugin_id, runner)?;
        let mut sessions = PluginEditorSessions::new();
        let setup = super::drive_to_processing(host, handle).and_then(|()| {
            super::open_floating_session_for(host, &mut sessions, handle, pid, editor_class)
        });
        match setup {
            Ok((id, container, editor)) => Ok(Self {
                handle,
                pid,
                container,
                editor,
                sessions,
                id,
            }),
            Err(error) => {
                let destroyed = destroy_instance(host, handle);
                Err(format!("{error}; destroyed={destroyed}"))
            }
        }
    }

    fn surface(&self, x: i32) -> Result<Surface, String> {
        Surface::start(self.handle, self.pid, self.container, self.editor, x)
    }

    fn current(&mut self) -> Result<&mut PluginEditorSession, String> {
        self.sessions
            .session_mut(self.id)
            .ok_or_else(|| "missing editor session".to_owned())
    }

    fn close(&mut self, host: &mut PluginHost) -> Result<(), String> {
        let h = self.handle;
        let session = self.current()?;
        if !session.concluded() {
            session
                .close(&mut L1EditorOps::new(host, h))
                .map_err(|e| format!("close: {e:?}"))?;
        }
        let events = session.drain_events();
        session.notify_terminated(SessionFailCause::HostLost);
        require(
            session.concluded()
                && session.drain_events().is_empty()
                && events
                    .iter()
                    .filter(|e| {
                        matches!(
                            e,
                            EditorSessionEvent::Terminated { .. } | EditorSessionEvent::Closed
                        )
                    })
                    .count()
                    == 1
                && matches!(
                    events.last(),
                    Some(EditorSessionEvent::Terminated { .. } | EditorSessionEvent::Closed)
                ),
            "missing or duplicate terminal",
        )?;
        self.sessions
            .end_session(self.id)
            .map_err(|e| format!("end_session: {e:?}"))?;
        require(
            self.sessions.session_for_instance(h).is_none()
                && self.sessions.session(self.id).is_none(),
            "session generation not retired",
        )
    }

    fn cleanup(&mut self, host: &mut PluginHost, metrics: &mut Value) -> Result<(), String> {
        self.cleanup_for(
            host,
            metrics,
            &crate::c2_poc::runner_file_name(),
            EDITOR_CLASS,
        )
    }

    fn cleanup_for(
        &mut self,
        host: &mut PluginHost,
        metrics: &mut Value,
        runner: &str,
        editor_class: &str,
    ) -> Result<(), String> {
        let start = Instant::now();
        let close = if self.sessions.session(self.id).is_some() {
            self.close(host)
        } else {
            Ok(())
        };
        let destroyed = destroy_instance(host, self.handle);
        let gone = poll_until(Duration::from_secs(4), Duration::from_millis(20), || {
            let absent = !win32::fixture_runners_named(runner)
                .ok()?
                .contains(&self.pid);
            (absent
                && fixture_windows(CONTAINER_CLASS, self.pid).is_empty()
                && fixture_windows(editor_class, self.pid).is_empty()
                && win32::enum_windows()
                    .iter()
                    .all(|&h| win32::window_pid(h) != self.pid))
            .then_some(())
        })
        .is_some();
        metrics["cleanup"] = json!({"ms":start.elapsed().as_millis(),"closed_once":close.is_ok(),"destroyed":destroyed,"pid_gone":gone,
            "lease_retired":self.sessions.session_for_instance(self.handle).is_none()});
        close?;
        capture::ensure_clean()?;
        require(
            destroyed && gone && self.sessions.session_for_instance(self.handle).is_none(),
            "child, editor or lease survived cleanup",
        )
    }

    fn after_exit(
        &mut self,
        host: &mut PluginHost,
        code: i32,
        m: &mut Value,
    ) -> Result<(), String> {
        let (failed, notification, unrelated) = wait_failed_and_notification(host, self.handle);
        let observed =
            notification.and_then(|(h, exit, _)| (h == self.handle).then_some(exit.code).flatten());
        m["exit"] =
            json!({"expected":code,"observed":observed,"failed":failed,"unrelated":unrelated});
        require(
            failed && observed == Some(code) && unrelated == 0,
            "missing or misattributed child exit",
        )?;
        self.sessions
            .notify_terminated(self.handle, SessionFailCause::HostLost);
        require(
            self.current()?.concluded()
                && matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_))),
            "host or session failed to converge",
        )
    }
}

fn state(host: &mut PluginHost, handle: PluginHandle) -> Result<Vec<u8>, String> {
    match host.execute(HostCommand::SaveState { handle }) {
        Ok(HostReply::State { bytes }) if !bytes.is_empty() => Ok(bytes),
        other => Err(format!("state unavailable (build c3-fixture): {other:?}")),
    }
}

fn reopen(
    host: &mut PluginHost,
    live: &mut Live,
    mut surface: Surface,
    m: &mut Value,
) -> Result<(), String> {
    let handle = live.handle;
    let initial = state(host, handle)?;
    let mut rounds = Vec::new();
    for _ in 0..2 {
        let keys = surface.queued()?;
        let old = surface.frame.clone();
        let id = live.id;
        let before = surface.snapshot()?;
        require(
            arm_fault(host, handle, 0.5 / 9.0) && clean_matched(host, handle, 16) >= 4,
            "inert state event not processed",
        )?;
        let changed = state(host, handle)?;
        require(changed != initial, "state mutation missing")?;
        surface.close_window()?;
        live.close(host)?;
        require(
            matches!(
                host.execute(HostCommand::RestoreState {
                    handle,
                    bytes: initial.clone()
                }),
                Ok(HostReply::Ok)
            ),
            "RestoreState refused",
        )?;
        let start = Instant::now();
        (live.id, live.container, live.editor) =
            open_floating_session(host, &mut live.sessions, handle, live.pid)?;
        require(
            live.id != id && state(host, handle)? == initial,
            "session generation or state not restored",
        )?;
        surface = live.surface(24)?;
        let latency = start.elapsed().as_millis();
        surface.reject(host, handle, &old, keys)?;
        rounds.push(
            json!({"before":before,"after":surface.snapshot()?,"session":session_id_json(live.id),
            "bytes":initial.len(),"mutated":true,"restored":true,"repaint_ms":latency}),
        );
    }
    m["rounds"] = json!(rounds);
    surface.close_window()
}

fn observing_audio(
    host: &mut PluginHost,
    handle: PluginHandle,
    m: &mut Value,
    trigger: impl FnOnce(&mut PluginHost, &mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let endpoint = host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("endpoint: {e:?}"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU64::new(0));
    let flag = Arc::clone(&stop);
    let count = Arc::clone(&calls);
    let worker = thread::Builder::new()
        .name("c3-sibling-audio".into())
        .spawn(move || c3_endpoint_pump(endpoint, &flag, &count))
        .map_err(|e| e.to_string())?;
    let ready = poll_until(C3_READY_BOUND, C3_PUMP_PERIOD, || {
        (calls.load(Ordering::Acquire) >= 16).then_some(())
    })
    .is_some();
    let before = calls.load(Ordering::Acquire);
    let result = if ready {
        trigger(host, m)
    } else {
        Err("audio pump not ready".to_owned())
    };
    let after = calls.load(Ordering::Acquire);
    let post = poll_until(C3_READY_BOUND, C3_PUMP_PERIOD, || {
        (calls.load(Ordering::Acquire) >= after + 48).then_some(())
    });
    stop.store(true, Ordering::Release);
    poll_until(C3_PUMP_JOIN_BOUND, C3_PUMP_PERIOD, || {
        worker.is_finished().then_some(())
    })
    .ok_or("audio pump shutdown timed out")?;
    let report = worker.join().map_err(|_| "audio worker panicked")?;
    let window = report
        .prov
        .get(after as usize..)
        .ok_or("post-trigger provenance missing")?;
    let plane = eval_c3_audio_plane(window);
    m["audio"] = json!({"trigger_calls":after.saturating_sub(before),"class":plane.class.as_str(),
        "observed_native":plane.observed_native,"native_zone_calls":plane.native_zone_calls,
        "carryover_calls":plane.carryover_calls,"unexpected_provenance":plane.unexpected_provenance,
        "errors":report.errors,"non_continue":report.non_continue});
    result?;
    require(
        post.is_some()
            && after > before
            && plane.class == C3AudioPlane::Continued
            && report.errors == 0
            && report.non_continue == 0,
        "no sustained native audio after failure",
    )
}

fn pair(
    host: &mut PluginHost,
    plugin_id: &str,
    a: &mut Live,
    mut first: Surface,
    m: &mut Value,
) -> Result<(), String> {
    let mut b = Live::begin(host, plugin_id, &[])?;
    let result = (|| {
        require(
            a.pid != b.pid
                && a.handle != b.handle
                && a.container != b.container
                && a.editor != b.editor,
            "instance identity collision",
        )?;
        let mut second = b.surface(842)?;
        m["other"] = json!({"pid":b.pid,"container":b.container,"editor":b.editor,"frame":second.snapshot()?});
        second.reject(host, b.handle, &first.frame, first.queued()?)?;
        first.reject(host, a.handle, &second.frame, second.queued()?)?;
        send_key(host, a.handle, 'a', 0x41).map_err(|e| format!("key A: {e:?}"))?;
        send_key(host, b.handle, 'b', 0x42).map_err(|e| format!("key B: {e:?}"))?;
        settle(60);
        let title_a = win32::window_text(a.editor);
        let title_b = win32::window_text(b.editor);
        let ta = "kd:0061:0041";
        let tb = "kd:0062:0042";
        require(
            title_a.contains(ta)
                && !title_a.contains(tb)
                && title_b.contains(tb)
                && !title_b.contains(ta)
                && !title_a.contains(":004a:")
                && !title_b.contains(":004a:"),
            "key token crossed instances",
        )?;
        m["titles"] = json!([title_a, title_b]);
        observing_audio(host, b.handle, m, |host, m| {
            require(arm_fault(host, a.handle, FAULT_EXIT_42), "A fault unarmed")?;
            a.after_exit(host, 42, m)?;
            m["lost"] = first.blank()?;
            Ok(())
        })?;
        let previous = second.frame.seq;
        let capture = second.capture.as_ref().ok_or("second capture missing")?;
        let (next, _) = poll_until(Duration::from_secs(3), Duration::from_millis(20), || {
            if win32::editor(b.container, b.pid) != Some(b.editor) {
                return None;
            }
            win32::redraw_window(b.container);
            capture.sink().latest().filter(|f| f.seq > previous)
        })
        .ok_or("no fresh frame from surviving child")?;
        second.dock.present(next.clone());
        second.frame = next;
        settle(50);
        m["survivor"] = second.snapshot()?;
        send_key(host, b.handle, 'c', 0x43).map_err(|e| format!("survivor: {e:?}"))?;
        require(
            win32::window_text(b.editor).contains("kd:0063:0043")
                && matches!(
                    b.current()?.state(),
                    EditorSessionState::Attached {
                        mode: AttachMode::Floating
                    }
                ),
            "B failed after A exited",
        )?;
        second.close_window()
    })();
    let cleanup = b.cleanup(host, &mut m["other"]);
    result.and(cleanup)
}

fn run_case(
    host: &mut PluginHost,
    plugin_id: &str,
    live: &mut Live,
    sub: &str,
    m: &mut Value,
) -> Result<(), String> {
    let h = live.handle;
    let mut surface = live.surface(24)?;
    m["before"] = surface.snapshot()?;
    match sub {
        "surface-recreate" | "retired-frame-input" => {
            let keys = surface.queued()?;
            let old = surface.frame.clone();
            let prior = surface.dock.hwnd();
            if sub == "surface-recreate" {
                surface.close_window()?;
                surface = live.surface(24)?;
                let hwnd = surface.dock.hwnd();
                let _ = surface.dock.take_size_request();
                win32::set_window_pos(
                    hwnd,
                    0,
                    0,
                    796,
                    610,
                    win32::SWP_NOMOVE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
                    0,
                )?;
                settle(40);
                require(
                    surface.dock.take_size_request().is_some(),
                    "host resize missing",
                )?;
            } else {
                // Same numeric window, new generation. This is *not*
                // proof of an OS-recycled HWND after destruction.
                surface.stop()?;
                let capture = surface.dock.capture(h, live.container)?;
                let (next, _) =
                    poll_until(Duration::from_secs(3), Duration::from_millis(17), || {
                        capture
                            .sink()
                            .latest()
                            .filter(|f| green_fraction(&captured_to_pixel(f)) > 0.4)
                    })
                    .ok_or("no frame after rebind")?;
                surface.capture = Some(capture);
                surface.dock.present(next.clone());
                surface.frame = next;
                surface.dock.shared.relay.set(true);
                require(surface.dock.hwnd() == prior, "dock unexpectedly changed")?;
            }
            surface.reject(host, h, &old, keys)?;
            m["after"] = surface.snapshot()?;
            m["retired"] = json!({"frames":1,"keys":2});
            require(
                !win32::window_text(live.editor).contains(":004a:"),
                "retired key in editor title",
            )?;
        }
        "lease-refused-recover" => {
            let old = surface.frame.clone();
            let keys = surface.queued()?;
            surface.close_window()?;
            let session = live.current()?;
            session.drain_events();
            let request = session.begin_detach().map_err(|e| format!("{e:?}"))?;
            require(
                session.complete_detach(request, Err(EditorOpError::LeaseRejected))
                    == Err(EditorSessionError::Ops(EditorOpError::LeaseRejected))
                    && session.drain_events()
                        == [EditorSessionEvent::Failed {
                            cause: SessionFailCause::LeaseInvalid,
                        }]
                    && session.complete_detach(request, Ok(()))
                        == Err(EditorSessionError::StaleRequest),
                "detach rejection failed",
            )?;
            session
                .recover(
                    &mut L1EditorOps::new(host, h),
                    &ParentSlotLease::new(0),
                    editor_size(),
                    AttachMode::Floating,
                )
                .map_err(|e| format!("recovery: {e:?}"))?;
            require(
                session.drain_events()
                    == [EditorSessionEvent::Recovered {
                        mode: AttachMode::Floating,
                    }],
                "recovery event mismatch",
            )?;
            (live.container, live.editor) =
                observe_editor_windows(live.pid).ok_or("new editor absent/ambiguous")?;
            surface = live.surface(24)?;
            surface.reject(host, h, &old, keys)?;
            m["after"] = surface.snapshot()?;
            m["injected"] = json!("LeaseRejected");
        }
        "during-close" | "during-resize" | "during-popup" => {
            let code = match sub {
                "during-close" => {
                    send_key(host, h, 'q', 0x51).map_err(|e| format!("arm removed: {e:?}"))?;
                    require(
                        win32::window_text(live.editor).contains("kd:0071:0051"),
                        "close arm missing",
                    )?;
                    let result = live.current()?.close(&mut L1EditorOps::new(host, h));
                    require(
                        matches!(result, Err(EditorSessionError::Ops(_))),
                        "missing close failure",
                    )?;
                    81
                }
                "during-resize" => {
                    let mut size = editor_size();
                    size.width = 671.0;
                    size.height = 487.0;
                    let result = live
                        .current()?
                        .set_size(&mut L1EditorOps::new(host, h), size);
                    require(
                        matches!(result, Err(EditorSessionError::Ops(_))),
                        "missing resize failure",
                    )?;
                    82
                }
                _ => {
                    send_key(host, h, 'p', 0x50).map_err(|e| format!("popup: {e:?}"))?;
                    settle(80);
                    let popup = crate::dock_routing::unique(
                        win32::enum_windows().into_iter().filter(|&window| {
                            win32::window_pid(window) == live.pid
                                && win32::is_visible(window)
                                && win32::window_text(window).starts_with("rvf-test-editor-popup-")
                        }),
                    );
                    require(
                        popup.is_some() && win32::window_text(live.editor).contains("po:"),
                        "real popup not observed",
                    )?;
                    m["popup"] = json!(popup);
                    require(arm_fault(host, h, FAULT_EXIT_42), "popup fault unarmed")?;
                    42
                }
            };
            live.after_exit(host, code, m)?;
            m["lost"] = surface.blank()?;
        }
        "capture-stopped" => {
            observing_audio(host, h, m, |host, m| {
                let start = Instant::now();
                let sink = Arc::clone(
                    surface
                        .capture
                        .as_ref()
                        .ok_or("capture already stopped")?
                        .sink(),
                );
                sink.request_stop();
                poll_until(Duration::from_secs(3), Duration::from_millis(20), || {
                    if sink.finished() {
                        return Some(());
                    }
                    if win32::editor(live.container, live.pid) == Some(live.editor) {
                        win32::redraw_window(live.container);
                    }
                    None
                })
                .ok_or("WGC owner did not observe stop request")?;
                m["stop_ms"] = json!(start.elapsed().as_millis());
                m["lost"] = surface.blank()?;
                let session = live.current()?;
                let request = session
                    .begin_detach()
                    .map_err(|e| format!("begin_detach: {e:?}"))?;
                require(
                    session.complete_detach(request, Err(EditorOpError::GraphicsLost))
                        == Err(EditorSessionError::Ops(EditorOpError::GraphicsLost))
                        && session.state()
                            == EditorSessionState::Failed {
                                cause: SessionFailCause::GraphicsLost,
                            }
                        && matches!(host.execute(HostCommand::Scan), Ok(HostReply::Scanned(_))),
                    "no defined graphics failure",
                )?;
                m["failure"] = json!("GraphicsLost");
                Ok(())
            })?;
        }
        "host-window-close" => {
            let _ = surface.queued()?;
            let pending = surface.dock.shared.stale_inputs.get();
            require(
                win32::post_message(surface.dock.hwnd(), win32::WM_KEYDOWN_MSG, 0x41, 1),
                "key not queued",
            )?;
            surface.close_window()?;
            require(
                surface.dock.shared.stale_inputs.get() == pending + 1,
                "pending key not retired",
            )?;
            m["window_closed"] = json!(true);
            return live.close(host);
        }
        "restore-reopen" => return reopen(host, live, surface, m),
        "sibling-isolation" => return pair(host, plugin_id, live, surface, m),
        _ => return Err("unknown C3 case".to_owned()),
    }
    surface.close_window()
}

pub(super) fn run(host: &mut PluginHost, rec: &mut Recorder, plugin_id: &str) {
    let mut blocked = None;
    for &(case, sub) in CASES {
        if let Some(reason) = &blocked {
            row(
                rec,
                case,
                sub,
                "NotRun",
                None,
                json!({"reason":reason}),
                "previous cleanup incomplete; rerun in a clean process",
            );
            continue;
        }
        let env: &[(&str, &str)] = match sub {
            "during-close" => &[("RVF_C3_EXIT_DURING", "removed")],
            "during-resize" => &[("RVF_C3_EXIT_DURING", "onSize")],
            _ => &[],
        };
        let mut m = json!({"native_dock_pass":false,"mode":"Floating"});
        let (registered, released) = crate::c2_poc::DOCKS.with(|r| {
            let d = r.borrow();
            (d.registered, d.released)
        });
        let result = match Live::begin(host, plugin_id, env) {
            Ok(mut live) => {
                m["pid"] = json!(live.pid);
                m["container"] = json!(live.container);
                m["editor"] = json!(live.editor);
                m["session"] = session_id_json(live.id);
                let run = run_case(host, plugin_id, &mut live, sub, &mut m);
                let cleanup = live.cleanup(host, &mut m);
                if let Err(error) = &cleanup {
                    blocked = Some(error.clone());
                }
                run.and(cleanup)
            }
            Err(error) => {
                blocked = Some(error.clone());
                Err(error)
            }
        };
        let (created, dropped) = crate::c2_poc::DOCKS.with(|r| {
            let d = r.borrow();
            (d.registered - registered, d.released - released)
        });
        m["registered"] = json!(created);
        m["released"] = json!(dropped);
        if created != dropped {
            blocked = Some("orphan dock registration".to_owned());
        }
        if let Some(reason) = &blocked {
            m["stop_reason"] = json!(reason);
        }
        let runtime = if m.get("before").is_some() {
            Some("Attached")
        } else {
            None
        };
        match result {
            Ok(()) if blocked.is_none() && created > 0 => row(
                rec,
                case,
                sub,
                "Pass",
                runtime,
                m,
                "VST3 Floating + test surface; not Native Dock",
            ),
            other => row(
                rec,
                case,
                sub,
                "Fail",
                runtime,
                m,
                &other.err().unwrap_or_else(|| "surface leak".to_owned()),
            ),
        }
    }
    row(
        rec,
        "C3.6",
        "numeric-hwnd-reuse",
        "NotRun",
        None,
        json!({"reason":"same-window rebind is not a recycled HWND"}),
        "repeat with an independently owned recycled HWND on Windows",
    );
    row(
        rec,
        "C3.10",
        "device-removed",
        "NotRun",
        None,
        json!({"reason":"capture stop is not device removal"}),
        "rerun with an independently observed DXGI device-removed event",
    );
}
