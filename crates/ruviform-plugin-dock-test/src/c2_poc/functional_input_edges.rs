//! SendInput-driven C2 negative control. Captures only within two owned windows,
//! never routes an incomplete gesture and never registers a global hotkey.
#![expect(unsafe_code)]
use super::{
    DeviceArm, EndpointBounds, Event, Input, Live, Path, PluginHost, Recorder, Surface, TIME,
    Token, Value, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, inject_button,
    inject_window_down, inject_window_key, inject_window_move, input_source, json, next,
    open_surface, qpc, read_child_rows, receipt, require, send, title, token_json, win32,
    window_center,
};
use crate::c2_poc::Dock;
use crate::dock_pointer::{self as pointer, Action, Geometry, Sample, Step};
use crate::dock_routing::Route;
use ruviform_plugin_core::{GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind};
use ruviform_plugin_host::HostCommand;
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::POINT,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        WindowsAndMessaging::WindowFromPoint,
    },
};

fn captured() -> u64 {
    unsafe { GetCapture() as usize as u64 }
}

struct Capture(u64, u64);

impl Drop for Capture {
    fn drop(&mut self) {
        // Both handles are this automated trial's own UI-thread fixture windows.
        if [self.0, self.1].contains(&captured()) {
            unsafe { ReleaseCapture() };
        }
    }
}

fn press(surface: &mut Surface, msg: u32, after: i64) -> Result<Event, String> {
    let end = Instant::now() + TIME;
    loop {
        let e = next(surface, end)?;
        if e.msg == msg && e.qpc > after {
            return Ok(e);
        }
        require(e.msg == WM_MOUSEMOVE, "unexpected gesture edge")?;
    }
}

struct Trial<'a> {
    host: &'a mut PluginHost,
    live: &'a Live,
    s: &'a mut Surface,
    rec: &'a mut Recorder,
    audio: &'a DeviceArm,
    raw: &'a Path,
    token: Token,
}

impl Trial<'_> {
    fn mark(&self) -> Result<usize, String> {
        Ok(read_child_rows(self.raw)?.len())
    }

    fn inputs(&self, from: usize, code: &str) -> Result<Vec<Value>, String> {
        Ok(read_child_rows(self.raw)?
            .into_iter()
            .skip(from)
            .filter(|r| {
                r["hwnd"] == self.live.editor
                    && r["msg_id"].as_str().is_some_and(|id| id.starts_with(code))
            })
            .collect())
    }

    fn observe(&mut self, delta: u32, kind: u8) -> Result<Value, String> {
        require(!self.audio.is_finished(), "fixture callbacks ended early")?;
        let (t, _, display) = receipt(self.s, self.live, qpc()?, self.token.event + delta, kind)?;
        require(
            t.seq > self.token.seq && t.generation == self.token.generation,
            "stale C2 route",
        )?;
        self.token = t;
        Ok(json!({"wgc":token_json(t),"display":display,
            "route_generation":self.s.frame.route.as_ref().map(Route::generation)}))
    }

    fn keys(&mut self, reserved: bool) -> Result<(), String> {
        let mark = self.mark()?;
        title(
            self.s,
            if reserved {
                "Host reservation active: inject D once on this Dock"
            } else {
                "Host reservation disabled: inject the SAME D once"
            },
        )?;
        let after = qpc()?;
        inject_window_key(self.s.dock.hwnd(), 0x44, true)?;
        let down = press(self.s, WM_KEYDOWN, after)?;
        inject_window_key(self.s.dock.hwnd(), 0x44, false)?;
        let up = press(self.s, WM_KEYUP, down.qpc)?;
        require(
            [down, up].iter().all(|e| e.vk == 0x44)
                && win32::foreground_window() == self.s.dock.hwnd()
                && win32::get_focus() == self.s.dock.hwnd(),
            "injected key not on the same Dock",
        )?;
        if !reserved {
            send(self.host, self.live, down, None)?;
            send(self.host, self.live, up, None)?;
        }
        let visible = self.observe(
            u32::from(!reserved),
            if reserved { self.token.kind } else { 1 },
        )?;
        require(
            if reserved {
                !win32::window_text(self.live.editor).contains(":0044:")
            } else {
                win32::window_text(self.live.editor).contains("kd:0064:0044:0000,ku:0064:0044:0000")
            },
            "reserved key leaked or unreserved key failed to deliver",
        )?;
        let raw = self.inputs(mark, "0x010")?;
        require(
            raw.iter().all(|r| r["wp"] != "0x00000044"),
            "raw HWND log showed an unexpected direct D bypassing IPlugView",
        )?;
        self.rec.row_json(
            "VST3",
            if reserved {
                "reserved-d"
            } else {
                "forwarded-d"
            },
            "Required",
            "Pass",
            Some("Attached"),
            json!({"reserved":reserved,"relay":!reserved,
            "vk":0x44,"injected_pairs":1,"edges":[down.qpc,up.qpc],
            "hardware":([down,up].map(|e| input_source(e).1)),
            "input_origin":([down,up].map(|e| input_source(e).0)),
            "origin_id":([down,up].map(|e| e.origin_id)),"device_type":([down,up].map(|e| e.device_type)),
            "foreground":self.s.dock.hwnd(),
            "child_abi":if reserved {"none"} else {"IPlugView"},"visible":visible}),
            "fixture-local reservation on the same injected C2 Dock; no global hotkey",
        );
        Ok(())
    }

    fn geometry(&self) -> Result<Geometry, String> {
        let d = win32::client_rect(self.s.dock.hwnd())?;
        let c = win32::client_rect(self.live.container)?;
        let e = win32::client_screen_rect(self.live.editor)?;
        let origin =
            win32::screen_to_client(self.live.container, e.left, e.top).ok_or("editor offset")?;
        Ok(Geometry {
            display: (d.width(), d.height()),
            container: (c.width(), c.height()),
            editor_origin: origin,
            editor: (e.width(), e.height()),
            dpi: [self.s.dock.hwnd(), self.live.container, self.live.editor]
                .map(win32::dpi_for_window),
        })
    }

    fn owned_point(&self, e: Event, aux: u64) -> Result<bool, String> {
        let d = win32::client_screen_rect(self.s.dock.hwnd())?;
        let (x, y) = (d.left + e.xy.0, d.top + e.xy.1);
        // SAFETY: read-only handle query. Do not inspect another window's title or pixels.
        let hit = unsafe { WindowFromPoint(POINT { x, y }) } as usize as u64;
        require(
            [self.s.dock.hwnd(), aux].contains(&hit),
            "drag left the two owned test windows",
        )?;
        Ok(hit == aux)
    }

    fn replay(&mut self, steps: &[Step]) -> Result<(), String> {
        for s in steps {
            let kind = match s.action {
                Action::Down => GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                Action::Move => GuiPointerKind::Move,
                Action::Up => GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                Action::Lost => return Err("capture loss cannot enter wire".into()),
            };
            self.host
                .execute(HostCommand::SendGuiPointer {
                    handle: self.live.handle,
                    event: GuiPointerEvent {
                        kind,
                        x: f64::from(s.surface.0),
                        y: f64::from(s.surface.1),
                        modifiers: GuiModifiers::NONE,
                    },
                })
                .map_err(|e| format!("C2 buffered gesture: {e:?}"))?;
        }
        Ok(())
    }

    fn drag(&mut self, aux: &Dock, name: &str) -> Result<(), String> {
        let dock = self.s.dock.hwnd();
        let aux = aux.hwnd();
        require(
            captured() == 0,
            "mouse already captured; release buttons and retry",
        )?;
        self.s.dock.shared.input.replace(Some(Input::default()));
        let mark = self.mark()?;
        let geo = self.geometry()?;
        let r = self.s.frame.route.clone().ok_or("stale C2 route")?;
        let make = |e: Event, action, buttons| Sample {
            route: r.clone(),
            action,
            client: e.xy,
            buttons,
        };
        let (prompt, next_prompt) = match name {
            "capture-loss" => (
                "CAPTURE LOSS: inject LEFT DOWN inside Dock, near right side",
                "Inject drag RIGHT into the right-hand test window; hold",
            ),
            "outside-reject" => (
                "OUTSIDE: inject LEFT DOWN inside Dock, near right side",
                "Inject drag RIGHT into the right-hand test window; release there",
            ),
            _ => (
                "INSIDE: inject LEFT DOWN near center; hold",
                "Inject drag right at least 32 px inside Dock; hold",
            ),
        };
        title(self.s, prompt)?;
        let dock_rect = win32::client_rect(dock)?;
        let start_at = if name == "inside-replay" {
            (dock_rect.width() / 2, dock_rect.height() / 2)
        } else {
            (dock_rect.width() - 8, dock_rect.height() / 2)
        };
        let after = qpc()?;
        inject_window_down(dock, start_at, win32::MouseButton::Left)?;
        let down = press(self.s, WM_LBUTTONDOWN, after)?;
        require(
            !self.owned_point(down, aux)?,
            "initial drag edge not in Dock",
        )?;
        let guard = Capture(dock, aux);
        // SAFETY: SetCapture is limited to this trial's two HWNDs on our GUI thread.
        unsafe { SetCapture(dock as usize as _) };
        require(captured() == dock, "could not capture active Dock gesture")?;
        title(self.s, next_prompt)?;
        if name == "inside-replay" {
            inject_window_move(dock, (down.xy.0 + 48, down.xy.1))?;
        } else {
            let aux_center = window_center(aux)?;
            inject_window_move(aux, aux_center)?;
        }
        let end = Instant::now() + TIME;
        let movement = loop {
            let e = next(self.s, end)?;
            require(
                e.msg == WM_MOUSEMOVE && e.qpc > down.qpc,
                "released before reaching drag control",
            )?;
            let outside = self.owned_point(e, aux)?;
            if outside == (name != "inside-replay") && (outside || e.xy.0 >= down.xy.0 + 32) {
                break e;
            }
        };
        let mut trace = vec![make(down, Action::Down, 1)];
        let mut loss = None;
        let (up, release) = if name == "capture-loss" {
            // Ask Windows to transfer capture to an owned target while the
            // mouse button is held. WM_CAPTURECHANGED is emitted by OS, not posted.
            require(
                captured() == dock,
                "capture was lost before controlled transfer",
            )?;
            unsafe { SetCapture(aux as usize as _) };
            require(captured() == aux, "owned capture transfer was not observed")?;
            let event = self
                .s
                .dock
                .shared
                .input
                .borrow()
                .as_ref()
                .and_then(|i| i.capture_loss)
                .ok_or("Windows did not deliver WM_CAPTURECHANGED")?;
            require(
                event.0 == aux && event.1 >= movement.qpc,
                "unrelated capture-loss notification",
            )?;
            loss = Some(event);
            trace.push(make(down, Action::Lost, 1));
            drop(guard);
            title(
                self.s,
                "Inject release inside the right-hand window, then click the Dock center once",
            )?;
            inject_button(win32::MouseButton::Left, false)?;
            self.s.dock.shared.input.replace(Some(Input::default()));
            let center = window_center(dock)?;
            let click_after = qpc()?;
            inject_window_down(dock, center, win32::MouseButton::Left)?;
            let a = press(self.s, WM_LBUTTONDOWN, click_after)?;
            inject_button(win32::MouseButton::Left, false)?;
            let b = press(self.s, WM_LBUTTONUP, a.qpc)?;
            (Some(b.qpc), None)
        } else {
            if name == "inside-replay" {
                title(self.s, "Inject release inside the Dock")?;
            }
            inject_button(win32::MouseButton::Left, false)?;
            let up_edge = press(self.s, WM_LBUTTONUP, movement.qpc)?;
            require(
                self.owned_point(up_edge, aux)? == (name == "outside-reject") && captured() == dock,
                "released outside the expected owned target or lost capture",
            )?;
            trace.push(make(movement, Action::Move, 1));
            trace.push(make(up_edge, Action::Up, 0));
            drop(guard);
            (Some(up_edge.qpc), Some(up_edge.xy))
        };
        self.s.dock.shared.input.take();
        require(
            captured() == 0 && self.geometry()? == geo,
            "capture leaked or fixture geometry changed",
        )?;
        let route = self
            .s
            .frame
            .route
            .as_ref()
            .ok_or("lost active capture route")?;
        let plan = pointer::plan(route, geo, &trace, true);
        require(route.accepts(&r), "stale gesture route must not replay")?;
        let expected = match name {
            "capture-loss" => "capture lost",
            "outside-reject" => "outside x",
            _ => "inside",
        };
        let (sent, delta, kind) = if name == "inside-replay" {
            let plan = plan.map_err(|e| format!("inside gesture: {e}"))?;
            require(plan.len() == 3, "incorrect inside gesture size")?;
            self.replay(&plan)?;
            (plan, 3, 3)
        } else {
            require(
                plan.as_ref().err() == Some(&expected),
                "wrong fail-closed driver decision",
            )?;
            (Vec::new(), 0, self.token.kind)
        };
        let visible = self.observe(delta, kind)?;
        let raw = self.inputs(mark, "0x020")?;
        let mut confirmed = Vec::new();
        if sent.is_empty() {
            require(
                raw.iter().all(|r| {
                    r["msg_id"] != "0x0201"
                        && r["msg_id"] != "0x0202"
                        && !(r["msg_id"] == "0x0200" && r["wp"] == "0x00000001")
                }),
                "partial aborted gesture reached the child",
            )?;
        } else {
            let mut rest = raw.into_iter();
            for (i, s) in sent.iter().enumerate() {
                let (x, y) = (s.child.0.cast_unsigned(), s.child.1.cast_unsigned());
                let lp = format!("0x{:08x}", x | (y << 16));
                let (id, wp) = [
                    ("0x0201", "0x00000001"),
                    ("0x0200", "0x00000001"),
                    ("0x0202", "0x00000000"),
                ][i];
                let found = rest
                    .find(|r| r["msg_id"] == id && r["wp"] == wp && r["lp"] == lp)
                    .ok_or("ordered exact child replay coordinates missing")?;
                confirmed.push(found);
            }
        }
        let (input_origin, hardware) = input_source(down);
        self.rec.row_json(
            "VST3",
            name,
            "Required",
            "Pass",
            Some("Attached"),
            json!({"dock":dock,"aux":aux,"editor":self.live.editor,"hardware":hardware,
                "input_origin":input_origin,"origin_id":down.origin_id,"device_type":down.device_type,
                "display_size":geo.display,"container_size":geo.container,
                "editor_size":geo.editor,"editor_origin":geo.editor_origin,
                "down":down.xy,"move":movement.xy,"release":release,
                "qpc":[Some(down.qpc),Some(movement.qpc),up],"capture_loss":loss,
                "capture_gone":true,"decision":expected,"forwarded":sent.len(),
                "child_receipts":confirmed,"visible":visible}),
            "bounded injected fixture gesture; no plugin-side cross-process capture implied",
        );
        Ok(())
    }
}

pub(super) fn exercise(
    host: &mut PluginHost,
    live: &mut Live,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    require(
        host.negotiated_gui_capabilities(live.handle)
            .is_ok_and(|m| m & 0x11 == 1),
        "input edges require the Floating-only VST3 fixture",
    )?;
    let mut surface = open_surface(live)?;
    title(
        &surface,
        "Testing C2 input edges: injected input in progress",
    )?;
    let endpoint = host
        .prepare_endpoint(
            live.handle,
            EndpointBounds {
                max_frames: super::BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("same-instance endpoint: {e:?}"))?;
    let audio = DeviceArm::start_for_popups(endpoint, out.join("audio.jsonl"))?;
    let did = (|| {
        let (token, _, display) = receipt(&mut surface, live, qpc()?, 0, 0)?;
        let outer = win32::window_rect(surface.dock.hwnd())?;
        let aux = Dock::create(outer.right, outer.top + 80, 230, 300)?;
        surface.dock.shared.input.replace(Some(Input::default()));
        title(
            &surface,
            "Inject Dock center click once to begin (left test window)",
        )?;
        let center = window_center(surface.dock.hwnd())?;
        let after = qpc()?;
        inject_window_down(surface.dock.hwnd(), center, win32::MouseButton::Left)?;
        let down = press(&mut surface, WM_LBUTTONDOWN, after)?;
        inject_button(win32::MouseButton::Left, false)?;
        let up = press(&mut surface, WM_LBUTTONUP, down.qpc)?;
        rec.row_json("VST3","input-edges-start","Required","Pass",Some("Attached"),
            json!({"pid":live.pid,"editor":live.editor,"dock":surface.dock.hwnd(),"aux":aux.hwnd(),
                "wgc":token_json(token),"display":display,"focus_pair_qpc":[down.qpc,up.qpc],
                "hardware":([down,up].map(|e| input_source(e).1)),
                "input_origin":([down,up].map(|e| input_source(e).0)),
                "origin_id":([down,up].map(|e| e.origin_id)),"device_type":([down,up].map(|e| e.device_type)),
                "route_generation":surface.frame.route.as_ref().map(Route::generation)}),
            "same injected C2 Dock; adjacent window owned by this trial");
        let mut t = Trial {
            host,
            live,
            s: &mut surface,
            rec,
            audio: &audio,
            raw: &out.join("child-input.jsonl"),
            token,
        };
        t.keys(true)?;
        t.keys(false)?;
        t.drag(&aux, "outside-reject")?;
        t.drag(&aux, "capture-loss")?;
        t.drag(&aux, "inside-replay")?;
        let hwnd = aux.hwnd();
        drop(aux);
        require(
            !win32::is_window(hwnd) && captured() == 0,
            "aux window/capture still alive",
        )?;
        Ok::<(), String>(())
    })();
    audio.cancel();
    let samples = audio.stop();
    let closed = if surface.dock.hwnd() != 0 {
        surface.close_window()
    } else {
        Ok(())
    };
    let (endpoint, _, report) = samples?;
    drop(endpoint);
    rec.row_json(
        "VST3",
        "wasapi",
        "Required",
        "NotRun",
        Some("Attached"),
        report,
        "raw same-instance callback receipts; no device xrun claim",
    );
    did?;
    closed
}
