//! Independent CLAP injected-input→child→WGC→desktop test on continuous WASAPI.
use super::{
    BLOCK_FRAMES_U32, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, DeviceArm, EndpointBounds, Event,
    HostCommand, Input, OutOfProcessIsolation, OutOfProcessSpec, PluginHost, PointerTarget,
    Recorder, SetProcessDpiAwarenessContext, Surface, TIME, Token, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, align_source_for, capture, desktop, desktop_report,
    fs, independent_with, inject_button, inject_dock_target, inject_window_down, input_source,
    json, next, point_for, qpc, read_child_rows, receipt_for, refresh, require, send_for, settle,
    title, token_json, win32,
};
use crate::c2_poc::{
    PixelCapture,
    clap::{CLASS, RUNNER, Surface as Editor, Trial},
    color_fraction, lifecycle, poll_until, wire,
};
use crate::clap_controls as controls;
use ruviform_plugin_clap::host::ClapLibrary;
use ruviform_plugin_core::{GuiPopupKind, GuiSize, HostError};
use ruviform_plugin_host::{EndpointDetachStatus, HostReply};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[path = "functional_clap_floating.rs"]
mod floating;

fn blue(p: &PixelCapture) -> f64 {
    color_fraction(p, controls::blue)
}

fn row(rec: &mut Recorder, sub: &str, verdict: &str, metrics: Value) {
    rec.row_json(
        "CLAP",
        sub,
        "Required",
        verdict,
        None,
        metrics,
        "independent C5 functional controls; not native adoption",
    );
}

fn edit_surface(t: &Trial, ed: &Editor) -> Result<Surface, String> {
    let mut s = Surface::start_for(t.handle, t.pid, ed.container, ed.editor, 32, CLASS, blue)?;
    s.dock.shared.relay.set(false);
    refresh(&mut s)?;
    align_source_for(&s, ed.container)?;
    Ok(s)
}

#[derive(Clone, Copy)]
struct OpStep {
    wm: u32,
    vk: u16,
    relay: bool,
    previous: Option<Event>,
    target: PointerTarget,
}

struct Check<'a> {
    trial: &'a mut Trial,
    editor: &'a Editor,
    surface: &'a mut Surface,
    audio: &'a DeviceArm,
    rec: &'a mut Recorder,
    log: PathBuf,
    prior: Token,
    hint: (usize, usize),
}

impl Check<'_> {
    fn see(
        &mut self,
        action: &str,
        not_before: i64,
        increment: bool,
        kind: u8,
        wm: u32,
        extra: &Value,
    ) -> Result<(), String> {
        require(
            !self.audio.is_finished(),
            "WASAPI did not cover CLAP operation",
        )?;
        let old = self.prior;
        let event = old
            .event
            .checked_add(u32::from(increment))
            .ok_or("event overflow")?;
        let (t, hint, mut display) = receipt_for(
            self.surface,
            (
                self.trial.pid,
                self.editor.container,
                self.editor.editor,
                CLASS,
            ),
            not_before,
            event,
            kind,
        )?;
        require(
            t.generation == old.generation
                && t.seq > old.seq
                && t.qpc > old.qpc
                && hint == self.hint,
            "borrowed CLAP optical marker, generation, or coordinates",
        )?;
        let rows = read_child_rows(&self.log)?;
        let mut values = rows.iter().filter(|r| {
            r["pid"] == self.trial.pid
                && r["hwnd"] == self.editor.editor
                && r["generation"] == t.generation
                && r["event"] == t.event
        });
        let raw = if increment {
            let v = values.next().ok_or("CLAP marker has no child receipt")?;
            require(
                values.next().is_none()
                    && v["kind"] == kind
                    && v["msg"] == wm
                    && v["qpc"]
                        .as_i64()
                        .is_some_and(|x| x >= not_before && x <= t.qpc),
                "CLAP child receipt does not identify this action",
            )?;
            if let Some(lp) = extra["child_lparam"].as_u64() {
                require(
                    v["lp"] == lp && v["wp"] == u32::from(wm != WM_LBUTTONUP),
                    "CLAP child pointer disagrees with expected editor coordinates",
                )?;
            }
            Some(v)
        } else {
            require(
                !rows.iter().any(|r| {
                    r["pid"] == self.trial.pid
                        && r["hwnd"] == self.editor.editor
                        && r["generation"] == t.generation
                        && r["event"].as_u64().is_some_and(|x| x > u64::from(t.event))
                }),
                "child changed under no-delivery control",
            )?;
            None
        };
        if let Some(rect) = extra["popup_client_center"].as_array() {
            let [x, y] = rect.as_slice() else {
                return Err("popup sample coordinates".into());
            };
            let x = usize::try_from(x.as_u64().ok_or("popup x")?).map_err(|e| e.to_string())?;
            let y = usize::try_from(y.as_u64().ok_or("popup y")?).map_err(|e| e.to_string())?;
            let px = (
                (x + hint.0).checked_sub(8).ok_or("popup x")?,
                (y + hint.1).checked_sub(8).ok_or("popup y")?,
            );
            require(
                px.0 < self.surface.frame.width as usize
                    && px.1 < self.surface.frame.height as usize,
                "WGC popup sample outside capture",
            )?;
            let stride = self.surface.frame.width as usize * 4;
            let i = px.1 * stride + px.0 * 4;
            let pixel = self
                .surface
                .frame
                .bgra
                .get(i..i + 4)
                .ok_or("WGC popup sample outside capture")?;
            let target = extra["gone"] != true;
            require(
                if target {
                    amber(
                        i32::from(pixel[2]),
                        i32::from(pixel[1]),
                        i32::from(pixel[0]),
                    )
                } else {
                    controls::blue(
                        i32::from(pixel[2]),
                        i32::from(pixel[1]),
                        i32::from(pixel[0]),
                    )
                },
                "WGC popup did not change to required color",
            )?;
            display = independent_with(
                self.surface,
                self.trial.pid,
                t,
                "--observe-popup",
                &[
                    px.0.to_string(),
                    px.1.to_string(),
                    if target { "open" } else { "closed" }.to_owned(),
                ],
            )?;
            require(
                display["popup"] == if target { "open" } else { "closed" },
                "independent desktop popup evidence absent",
            )?;
        }
        row(
            self.rec,
            action,
            "Pass",
            json!({
                "pid":self.trial.pid,"container":self.editor.container,"editor":self.editor.editor,
                "handle_slot":self.trial.handle.slot(),"handle_generation":self.trial.handle.generation(),
                "wgc_route":self.surface.frame.route.as_ref().map(crate::dock_routing::Route::generation),
                "wgc_seq":self.surface.frame.seq,"wgc":token_json(t),"display":display,"child":raw,"stimulus":extra
            }),
        );
        self.prior = t;
        Ok(())
    }

    fn op(&mut self, action: &str, prompt: &str, step: OpStep) -> Result<Event, String> {
        let OpStep {
            wm,
            vk,
            relay,
            previous,
            target,
        } = step;
        title(self.surface, prompt)?;
        let before = if wm == WM_KEYUP {
            previous.ok_or("no key down")?.qpc + 1
        } else {
            qpc()?
        };
        inject_dock_target(
            super::DockGeometry {
                surface: self.surface,
                container: self.editor.container,
                editor: self.editor.editor,
                hint: self.hint,
            },
            wm,
            target,
            previous,
            vk,
        )?;
        let deadline = Instant::now() + TIME;
        let e = loop {
            let e = next(self.surface, deadline)?;
            if e.msg == wm
                && e.qpc >= before
                && (vk == 0 || e.vk == vk)
                && (wm != WM_MOUSEMOVE || previous.is_some_and(|p| e.xy.0 >= p.xy.0 + 32))
            {
                break e;
            }
            require(
                e.msg == WM_MOUSEMOVE && wm != WM_LBUTTONDOWN,
                "unexpected CLAP input",
            )?;
        };
        let (input_origin, hardware) = input_source(e);
        let mut extra = json!({"hardware":hardware,"input_origin":input_origin,
            "origin_id":e.origin_id,"device_type":e.device_type,
            "relay":relay,"wm":e.msg,"vk":vk,"qpc":e.qpc});
        let is_pointer = matches!(wm, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE);
        let at = if is_pointer {
            let xy = point_for(
                self.surface,
                self.editor.container,
                self.editor.editor,
                e.xy,
                self.hint,
            )?;
            let r = win32::client_screen_rect(self.editor.editor)?;
            let origin = win32::screen_to_client(self.editor.container, r.left, r.top)
                .ok_or("CLAP editor origin")?;
            let x = u16::try_from(xy.0 - origin.0).map_err(|_| "CLAP editor x")?;
            let y = u16::try_from(xy.1 - origin.1).map_err(|_| "CLAP editor y")?;
            if action == "resized-down" {
                require(x >= 640, "click did not exercise newly exposed CLAP width")?;
            }
            extra["client"] = json!(e.xy);
            extra["container_client"] = json!(xy);
            extra["editor_client"] = json!([x, y]);
            if relay {
                extra["child_lparam"] = json!(u32::from(x) | (u32::from(y) << 16));
            }
            Some(xy)
        } else {
            None
        };
        let handle = self.trial.handle;
        // Focus request is driven by the real click. Child proof requires
        // GetFocus()==editor on the child UI thread (not title alone).
        if action == "click-down" {
            let start = qpc()?;
            self.trial.exec(HostCommand::SetGuiFocus {
                handle,
                focused: true,
            })?;
            self.see(
                "focus",
                start,
                true,
                2,
                7,
                &json!({"click_qpc":e.qpc,"focused":true}),
            )?;
        }
        if relay {
            send_for(&mut self.trial.host, handle, e, at)?;
        }
        if matches!(wm, WM_KEYDOWN | WM_KEYUP) {
            extra["child_title"] = json!(win32::window_text(self.editor.editor));
        }
        let inc = relay && wm != WM_KEYUP;
        let kind = if inc {
            if is_pointer { 3 } else { 1 }
        } else {
            self.prior.kind
        };
        self.see(
            action,
            e.qpc,
            inc,
            kind,
            if is_pointer { wm } else { 0 },
            &extra,
        )?;
        Ok(e)
    }

    fn popup(&mut self) -> Result<(), String> {
        let p = self.op(
            "popup-key-down",
            "Inject P key down to request CLAP popup",
            OpStep {
                wm: WM_KEYDOWN,
                vk: 0x50,
                relay: true,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        self.op(
            "popup-key-up",
            "Inject P key release",
            OpStep {
                wm: WM_KEYUP,
                vk: 0x50,
                relay: true,
                previous: Some(p),
                target: PointerTarget::Center,
            },
        )?;
        let handle = self.trial.handle;
        let stamp = qpc()?;
        self.trial.exec(HostCommand::SetGuiPopup {
            handle,
            kind: GuiPopupKind::ChildWindow,
            open: true,
        })?;
        let mut popups = win32::enum_children(self.editor.editor)
            .into_iter()
            .filter(|h| {
                win32::window_pid(*h) == self.trial.pid
                    && win32::is_visible(*h)
                    && win32::window_text(*h) == "rvf-test-editor-popup-1"
            });
        let popup = popups
            .next()
            .ok_or("CLAP fixture did not create its real popup")?;
        require(popups.next().is_none(), "ambiguous popup")?;
        let r = win32::client_rect(popup)?;
        require(
            (r.width(), r.height()) == (200, 100),
            "wrong CLAP popup extent",
        )?;
        self.see("popup-open", stamp, true, 2, 0,
            &json!({"key_qpc":p.qpc,"hwnd":popup,"size":[r.width(),r.height()],"popup_client_center":[320,170]}))?;
        let stamp = qpc()?;
        self.trial.exec(HostCommand::SetGuiPopup {
            handle,
            kind: GuiPopupKind::ChildWindow,
            open: false,
        })?;
        require(!win32::is_window(popup), "CLAP popup survived close")?;
        self.see(
            "popup-close",
            stamp,
            true,
            2,
            0,
            &json!({"hwnd":popup,"gone":true,"popup_client_center":[320,170]}),
        )
    }
}

fn exercise(
    trial: &mut Trial,
    initial: Editor,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    let handle = trial.handle;
    let mut ed = initial;
    let mut dock = edit_surface(trial, &ed)?;
    title(&dock, "Preparing same CLAP instance WASAPI; wait")?;
    require(
        trial.save()? == controls::INITIAL
            && trial
                .host
                .negotiated_gui_capabilities(handle)
                .is_ok_and(|flags| {
                    flags & (wire::WIRE_CAPABILITY_GUI_FLOATING | wire::WIRE_CAPABILITY_GUI_DOCKED)
                        == wire::WIRE_CAPABILITY_GUI_FLOATING
                }),
        "wrong CLAP state fixture or capabilities",
    )?;
    let ep = trial
        .host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|resize_click| resize_click.to_string())?;
    let token = ep.detach_token().ok_or("missing CLAP detach token")?;
    let audio = DeviceArm::start(ep, None, 60, out.join("audio.jsonl"))?;
    let result = (|| {
        let (first, hint, display) = receipt_for(
            &mut dock,
            (trial.pid, ed.container, ed.editor, CLASS),
            qpc()?,
            0,
            0,
        )?;
        row(
            rec,
            "baseline",
            "Pass",
            json!({"pid":trial.pid,"editor":ed.editor,"container":ed.container,
            "handle_slot":handle.slot(),"handle_generation":handle.generation(),"wire":wire::WIRE_VERSION,
            "wgc":token_json(first),"display":display,"gui":format!("{:?}", ed.gui),
            "wgc_route":dock.frame.route.as_ref().map(crate::dock_routing::Route::generation),"wgc_seq":dock.frame.seq,"initial":"5243453100000000ffffffff"}),
        );
        dock.dock.shared.input.replace(Some(Input {
            clap: true,
            ..Input::default()
        }));
        let child_log = out.join("child-input.jsonl");
        let mut check = Check {
            trial,
            editor: &ed,
            surface: &mut dock,
            audio: &audio,
            rec,
            log: child_log.clone(),
            prior: first,
            hint,
        };
        check.op(
            "control-down",
            "Control: inject LEFT DOWN in center; hold",
            OpStep {
                wm: WM_LBUTTONDOWN,
                vk: 0,
                relay: false,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        check.op(
            "control-up",
            "Control: inject LEFT release",
            OpStep {
                wm: WM_LBUTTONUP,
                vk: 0,
                relay: false,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        check.op(
            "click-down",
            "Click: inject LEFT DOWN in center; hold",
            OpStep {
                wm: WM_LBUTTONDOWN,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        check.op(
            "click-up",
            "Click: inject LEFT release",
            OpStep {
                wm: WM_LBUTTONUP,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        let from = check.op(
            "drag-down",
            "Drag: inject LEFT DOWN left of center; hold",
            OpStep {
                wm: WM_LBUTTONDOWN,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::LeftQuarter,
            },
        )?;
        check.op(
            "drag-move",
            "Drag: inject MOVE right at least 32 px; hold",
            OpStep {
                wm: WM_MOUSEMOVE,
                vk: 0,
                relay: true,
                previous: Some(from),
                target: PointerTarget::RightOfPrevious(48),
            },
        )?;
        check.op(
            "drag-up",
            "Drag: inject LEFT release",
            OpStep {
                wm: WM_LBUTTONUP,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        let key_down = check.op(
            "key-down",
            "Inject D key down",
            OpStep {
                wm: WM_KEYDOWN,
                vk: 0x44,
                relay: true,
                previous: None,
                target: PointerTarget::Center,
            },
        )?;
        check.op(
            "key-up",
            "Inject D key release",
            OpStep {
                wm: WM_KEYUP,
                vk: 0x44,
                relay: true,
                previous: Some(key_down),
                target: PointerTarget::Center,
            },
        )?;
        require(
            win32::window_text(ed.editor).contains("kd:0064:0044:0000,ku:0064:0044:0000"),
            "child did not receive exact D down/up",
        )?;
        check.popup()?;
        require(
            win32::window_text(ed.editor).contains("kd:0070:0050:0000,ku:0070:0050:0000"),
            "child did not receive exact P down/up",
        )?;
        let stamp = qpc()?;
        check.trial.exec(HostCommand::RestoreState {
            handle,
            bytes: controls::MARKED.to_vec(),
        })?;
        require(
            check.trial.save()? == controls::MARKED
                && win32::window_text(ed.editor).contains("|s:76543210"),
            "non-default bookmark absent from same CLAP editor",
        )?;
        check.see(
            "bookmark",
            stamp,
            true,
            2,
            0,
            &json!({"saved":"5243453110325476efcdab89"}),
        )?;
        let old = check.prior;
        dock.dock.shared.input.take();
        title(&dock, "Reopening: injected input paused")?;
        let old_frame = dock.frame.clone();
        dock.dock.shared.relay.set(true);
        let stale = dock.queued()?;
        let old_gui = ed.gui;
        dock.close_window()?;
        trial.close(&ed)?;
        ed = trial.open(2)?;
        require(
            ed.gui != old_gui
                && controls::state_matches(&trial.save()?, &win32::window_text(ed.editor), true),
            "CLAP used old GUI or lost the non-default bookmark",
        )?;
        dock = edit_surface(trial, &ed)?;
        title(&dock, "Resizing CLAP to 704 x 512: wait")?;
        dock.dock.shared.relay.set(true);
        dock.reject_for(&mut trial.host, handle, &old_frame, stale, blue)?;
        dock.dock.shared.relay.set(false);
        trial.exec(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: 704.0,
                height: 512.0,
            },
        })?;
        win32::redraw_window(ed.container);
        let (fresh, hint, display) = receipt_for(
            &mut dock,
            (trial.pid, ed.container, ed.editor, CLASS),
            qpc()?,
            0,
            0,
        )?;
        align_source_for(&dock, ed.container)?;
        let size = win32::client_rect(ed.editor)?;
        require(
            fresh.generation > old.generation && (size.width(), size.height()) == (704, 512),
            "old CLAP generation or wrong resize",
        )?;
        row(
            rec,
            "reopen",
            "Pass",
            json!({"pid":trial.pid,"editor":ed.editor,"container":ed.container,
            "wgc":token_json(fresh),"display":display,"gui":format!("{:?}", ed.gui),
            "wgc_route":dock.frame.route.as_ref().map(crate::dock_routing::Route::generation),"wgc_seq":dock.frame.seq,
            "stale_wgc":1,"stale_keys":2,"size":[size.width(),size.height()],"saved":"5243453110325476efcdab89"}),
        );
        dock.dock.shared.input.replace(Some(Input {
            clap: true,
            ..Input::default()
        }));
        let mut check = Check {
            trial,
            editor: &ed,
            surface: &mut dock,
            audio: &audio,
            rec,
            log: child_log,
            prior: fresh,
            hint,
        };
        check.op(
            "resized-down",
            "Resized editor: inject LEFT DOWN in last 64 px at right; hold",
            OpStep {
                wm: WM_LBUTTONDOWN,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::RightEdge,
            },
        )?;
        check.op(
            "resized-up",
            "Resized editor: inject LEFT release",
            OpStep {
                wm: WM_LBUTTONUP,
                vk: 0,
                relay: true,
                previous: None,
                target: PointerTarget::RightEdge,
            },
        )?;
        let stamp = qpc()?;
        check.trial.exec(HostCommand::RestoreState {
            handle,
            bytes: controls::INITIAL.to_vec(),
        })?;
        let after = check.trial.save()?;
        require(
            after == controls::INITIAL && !win32::window_text(ed.editor).contains("|s:"),
            "default bookmark was not restored",
        )?;
        check.see(
            "restore",
            stamp,
            true,
            2,
            0,
            &json!({"saved":"5243453100000000ffffffff"}),
        )?;
        dock.dock.shared.input.take();
        settle(250);
        Ok::<_, String>(())
    })();
    audio.cancel();
    let report = audio.stop().map(|(primary, _, report)| {
        drop(primary);
        report
    });
    let close_surface = if dock.dock.hwnd() != 0 {
        dock.close_window()
    } else {
        Ok(())
    };
    let registered = dock.dock.finish();
    let close_editor = trial.close(&ed);
    let returned =
        trial.host.finalize_endpoint_detach_receipt(token).status == EndpointDetachStatus::Success;
    let mut report = report?;
    report["pid"] = json!(trial.pid);
    report["handle_slot"] = json!(handle.slot());
    report["handle_generation"] = json!(handle.generation());
    row(rec, "wasapi", "NotRun", report);
    close_surface?;
    close_editor?;
    let docking = registered?;
    require(returned, "CLAP endpoint did not return exactly once")?;
    row(
        rec,
        "teardown",
        "Pass",
        json!({"endpoint_returned":true,"wgc_stopped":true,"windows_gone":true,
            "registered":docking["registered"],"released":docking["released"]}),
    );
    result
}

fn execute(out: &Path, direct: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let fixture = exe.with_file_name("ruviform_plugin_test_clap.dll");
    let runner = exe.with_file_name(RUNNER);
    let digest = |p: &Path| crate::sha256_hex(p).map_err(|e| e.to_string());
    let library = ClapLibrary::load(&fixture).map_err(|e| e.to_string())?;
    let descriptor =
        controls::editor(library.descriptors()).ok_or("missing or ambiguous CLAP editor")?;
    let log_name = if direct {
        "floating-clap.jsonl"
    } else {
        "functional-clap.jsonl"
    };
    let mut rec = Recorder::create(&out.join(log_name))?;
    row(
        &mut rec,
        "identity",
        "Pass",
        json!({"abi":"clap","fixture_id":descriptor.id,"editor_class":CLASS,
        "host_pid":std::process::id(),"fixture_sha256":digest(&fixture)?,"runner_sha256":digest(&runner)?,
        "exe_sha256":digest(&exe)?,"native_dock_pass":false}),
    );
    capture::ensure_clean()?;
    let mut spec = OutOfProcessSpec::new(descriptor, runner.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    let mut host = PluginHost::new();
    host.register_out_of_process(spec)
        .map_err(|e| e.to_string())?;
    let before = win32::fixture_runners_named(RUNNER)?;
    let log = out.join("child-input.jsonl");
    let location = log.to_str().ok_or("child log path is not UTF-8")?;
    let handle =
        lifecycle::with_spawn_env(
            &[("RVF_CLAP_FUNCTIONAL_INPUT_LOG", location)],
            || match host.execute(HostCommand::Instantiate {
                plugin_id: descriptor.id.to_owned(),
            }) {
                Ok(HostReply::Instantiated { handle }) => Ok(handle),
                other => Err(format!("instantiate CLAP child: {other:?}")),
            },
        )?;
    let pid = crate::dock_routing::new_runner(&before, &win32::fixture_runners_named(RUNNER)?)
        .ok_or("missing or ambiguous dedicated CLAP runner")?;
    let mut t = Trial { host, handle, pid };
    let did = (|| {
        lifecycle::drive_to_processing(&mut t.host, handle)?;
        let ed = t.open(1)?;
        if direct {
            floating::exercise(&mut t, &ed, out, &mut rec)
        } else {
            exercise(&mut t, ed, out, &mut rec)
        }
    })();
    if did.is_err() {
        let _ = t.exec(HostCommand::CloseGui { handle });
    }
    let destroyed = lifecycle::destroy_instance(&mut t.host, handle);
    let stale = t.host.execute(HostCommand::SaveState { handle }) == Err(HostError::InvalidHandle);
    drop(t);
    let gone = poll_until(Duration::from_secs(4), Duration::from_millis(20), || {
        (!win32::fixture_runners_named(RUNNER).ok()?.contains(&pid)
            && win32::enum_windows()
                .iter()
                .all(|h| win32::window_pid(*h) != pid))
        .then_some(())
    })
    .is_some();
    let clean = destroyed && stale && gone && capture::ensure_clean().is_ok();
    row(
        &mut rec,
        "cleanup",
        if clean { "Pass" } else { "Fail" },
        json!({"pid":pid,"destroyed":destroyed,
        "pid_gone":gone,"old_handle_rejected":stale,"wgc_clean":clean}),
    );
    if let Err(reason) = &did {
        row(&mut rec, "stop", "Fail", json!({"reason":reason}));
    }
    did.and(require(clean, "CLAP cleanup incomplete"))
}

fn amber(r: i32, g: i32, b: i32) -> bool {
    r > 230 && (164..=204).contains(&g) && b < 20
}

fn observe_popup(
    h: u64,
    host: u32,
    child: u32,
    x: i32,
    y: i32,
    action: &str,
) -> Result<(), String> {
    require(
        (180..450).contains(&x) && (100..240).contains(&y) && matches!(action, "open" | "closed"),
        "popup ROI outside CLAP fixture bounds",
    )?;
    let mut report = desktop_report(h, host, child)?;
    let r = win32::client_screen_rect(h)?;
    require(
        x + 4 < r.width()
            && y + 4 < r.height()
            && win32::window_at_point(r.left + x, r.top + y).is_some_and(|w| w.0 == h),
        "CLAP popup ROI occluded",
    )?;
    let pixels = crate::ospix::capture_screen_rect(crate::ospix::ScreenRect {
        left: r.left + x,
        top: r.top + y,
        width: 4,
        height: 4,
    })?;
    let selected = if action == "open" {
        amber
    } else {
        controls::blue
    };
    require(
        color_fraction(&pixels, selected) > 0.95
            && win32::client_screen_rect(h)? == r
            && win32::window_at_point(r.left + x, r.top + y).is_some_and(|w| w.0 == h),
        "independently observed CLAP popup color differs from WGC",
    )?;
    report["popup"] = json!(action);
    report["popup_point"] = json!([x, y]);
    println!("{report}");
    Ok(())
}

pub(in crate::c2_poc) fn run(args: &[OsString]) -> Result<(), String> {
    // SAFETY: new test process; set awareness before opening any UI.
    require(
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } != 0,
        "DPI setup",
    )?;
    if let [mode, h, host, child] = args
        && mode == "--observe"
    {
        return desktop(
            h.to_string_lossy().parse().map_err(|_| "observer hwnd")?,
            host.to_string_lossy()
                .parse()
                .map_err(|_| "observer host")?,
            child
                .to_string_lossy()
                .parse()
                .map_err(|_| "observer child")?,
        );
    }
    if let [mode, h, host, child, x, y, action] = args
        && mode == "--observe-popup"
    {
        return observe_popup(
            h.to_string_lossy().parse().map_err(|_| "observer hwnd")?,
            host.to_string_lossy()
                .parse()
                .map_err(|_| "observer host")?,
            child
                .to_string_lossy()
                .parse()
                .map_err(|_| "observer child")?,
            x.to_string_lossy().parse().map_err(|_| "popup x")?,
            y.to_string_lossy().parse().map_err(|_| "popup y")?,
            &action.to_string_lossy(),
        );
    }
    if let [mode, editor, pid] = args
        && mode == "--observe-floating"
    {
        return super::floating::observe_for(editor, pid, CLASS);
    }
    let [mode, out] = args else {
        return Err("usage: plugin-dock-c5-clap (--sendinput | --floating) NEW_DIR".into());
    };
    require(
        (mode == "--sendinput" || mode == "--floating")
            && !cfg!(debug_assertions)
            && cfg!(target_arch = "x86_64"),
        "visible-desktop release x64 CLAP fixture only",
    )?;
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        require(
            ![
                "RVF_C2_",
                "RVF_C3_",
                "RVF_C4_",
                "RVF_FUNCTIONAL_",
                "RVF_CLAP_",
                "RVF_TEST_",
                "RUVIFORM_L1_",
            ]
            .iter()
            .any(|p| key.starts_with(p)),
            "fixture override present; use a clean shell",
        )?;
    }
    let screens = win32::display_monitors();
    require(
        screens.len() == 1
            && screens[0].1
            && screens[0].0.width() >= 1280
            && screens[0].0.height() >= 800,
        "one unobscured desktop required",
    )?;
    let out = Path::new(out);
    fs::create_dir(out).map_err(|e| format!("new output directory required: {e}"))?;
    execute(
        &fs::canonicalize(out).map_err(|e| e.to_string())?,
        mode == "--floating",
    )
}
