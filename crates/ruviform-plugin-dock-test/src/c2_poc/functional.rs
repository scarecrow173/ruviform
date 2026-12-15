//! Bounded operator-driven test; no `SendInput`, hooks, reparent, or C4 budget.
#![expect(unsafe_code)]
use super::{BLOCK_FRAMES_U32, EndpointBounds, L1EditorOps, PluginHost, open_floating_session};
use super::{Live, Surface, device_audio::DeviceArm, require, state};
use crate::c2_poc::{
    Recorder, capture, coverage_facts, fixture_lib_name, runner_file_name, settle, win32,
};
use ruviform_plugin_core::{
    GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind,
    wire,
};
use ruviform_plugin_host::{HostCommand, OutOfProcessIsolation, OutOfProcessSpec};
use ruviform_plugin_vst3::host::Vst3Library;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use crate::c2_poc::marker::{self, Token};
#[path = "functional_floating.rs"]
mod floating;
#[path = "functional_focus.rs"]
mod focus;
#[path = "functional_followup.rs"]
mod followup;
#[path = "monitor_grid.rs"]
mod grid;
#[path = "functional_input_edges.rs"]
mod input_edges;
#[path = "functional_monitor.rs"]
mod monitor;
#[path = "functional_popup.rs"]
mod popup;
use std::os::windows::process::CommandExt;
use windows_sys::Win32::UI::{
    HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
    Input::{
        GetCurrentInputMessageSource, IMDT_KEYBOARD, IMDT_MOUSE, IMO_HARDWARE, INPUT_MESSAGE_SOURCE,
    },
    WindowsAndMessaging::{
        SetWindowTextW, WM_CAPTURECHANGED, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP,
    },
};

#[cfg(feature = "c5-clap")]
#[path = "functional_clap.rs"]
pub(in crate::c2_poc) mod clap;

const TIME: Duration = Duration::from_secs(8);
const WINDOW_TITLE: &str = "RF1242 Functional:";
const MARKER_ENV: &[(&str, &str)] = &[("RVF_C4_MARKER", "1"), ("RVF_FUNCTIONAL_MARKER", "1")];

#[derive(Clone, Copy)]
struct Event {
    msg: u32,
    xy: (i32, i32),
    qpc: i64,
    vk: u16,
    screen: Option<(i32, i32)>,
}

#[derive(Default, PartialEq, Eq)]
enum PopupInput {
    #[default]
    Disabled,
    Buttons,
    Hover,
}

#[derive(Default)]
pub(in crate::c2_poc) struct Input {
    queue: Vec<Event>,
    rejected: bool,
    held: bool,
    popup_kind: PopupInput,
    capture_loss: Option<(u64, i64)>,
    // Opt-in topology observer; all other lanes keep this disabled.
    topology: Option<monitor::Watch>,
    #[cfg(feature = "c5-clap")]
    clap: bool,
}

pub(super) fn qpc() -> Result<i64, String> {
    let mut ticks = 0;
    // SAFETY: valid local output; no retained pointer.
    unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&raw mut ticks) }
        .map_err(|e| e.to_string())?;
    Ok(ticks)
}

impl Input {
    pub(in crate::c2_poc) fn observe(&mut self, hwnd: u64, msg: u32, wp: usize, lp: isize) {
        if let Some(watch) = &mut self.topology {
            watch.observe(hwnd, msg);
        }
        if msg == WM_CAPTURECHANGED
            && self.held
            && let Ok(now) = qpc()
        {
            self.capture_loss = Some((lp.cast_unsigned() as u64, now));
        }
        if msg == WM_KILLFOCUS && self.held {
            self.rejected = true;
        }
        let ty = match msg {
            WM_LBUTTONDOWN if wp == 1 => IMDT_MOUSE,
            WM_LBUTTONUP if wp == 0 => IMDT_MOUSE,
            WM_MOUSEMOVE if wp == 1 && self.held => IMDT_MOUSE,
            WM_MOUSEMOVE if wp == 0 && self.popup_kind == PopupInput::Hover => IMDT_MOUSE,
            WM_RBUTTONDOWN if wp == 2 && self.popup_kind == PopupInput::Buttons => IMDT_MOUSE,
            WM_RBUTTONUP if wp == 0 && self.popup_kind == PopupInput::Buttons => IMDT_MOUSE,
            WM_KEYDOWN | WM_KEYUP if wp == 0x44 => IMDT_KEYBOARD,
            #[cfg(feature = "c5-clap")]
            WM_KEYDOWN | WM_KEYUP if self.clap && wp == 0x50 => IMDT_KEYBOARD,
            _ => return,
        };
        let mut source = INPUT_MESSAGE_SOURCE::default();
        // SAFETY: This runs only from the fixture window's WndProc. Windows
        // supplies the source of the currently dispatched input message.
        if unsafe { GetCurrentInputMessageSource(&raw mut source) } == 0
            || source.originId != IMO_HARDWARE
            || source.deviceType != ty
            || win32::foreground_window() != hwnd
            || self.queue.len() == 512
        {
            self.rejected = true;
            return;
        }
        if msg == WM_LBUTTONDOWN {
            self.held = true;
        }
        if msg == WM_LBUTTONUP {
            self.held = false;
        }
        let Ok(qpc) = qpc() else {
            self.rejected = true;
            return;
        };
        // The low/high words carry signed client coordinates.
        let [x0, x1, y0, y1, ..] = lp.to_le_bytes();
        self.queue.push(Event {
            screen: self
                .topology
                .as_ref()
                .map(|_| monitor::cursor_at_dispatch()),
            msg,
            qpc,
            vk: u16::try_from(wp).unwrap_or_default(),
            xy: (
                i32::from(i16::from_le_bytes([x0, x1])),
                i32::from(i16::from_le_bytes([y0, y1])),
            ),
        });
    }
}

pub(super) fn title(surface: &Surface, text: &str) -> Result<(), String> {
    eprintln!("{text}");
    let value = format!("{WINDOW_TITLE} {text}")
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    let hwnd = surface.dock.hwnd();
    // SAFETY: the HWND belongs to this fixture thread and the UTF-16
    // string remains valid and nul terminated for the synchronous call.
    require(
        hwnd != 0 && unsafe { SetWindowTextW(hwnd as usize as _, value.as_ptr()) } != 0,
        "dock window lost",
    )
}

fn token_json(t: Token) -> Value {
    json!({"child":t.child,"generation":t.generation,"seq":t.seq,"event":t.event,"kind":t.kind,"qpc":t.qpc})
}

fn top_roi(hwnd: u64, dpi: u32) -> Result<(), String> {
    let r = win32::client_screen_rect(hwnd)?;
    require(
        win32::is_visible(hwnd)
            && !win32::is_iconic(hwnd)
            && win32::dpi_for_window(hwnd) == dpi
            && r.width() >= 192
            && r.height() >= 96,
        "fixture ROI not visible",
    )?;
    // No screenshot file or other window is ever returned.
    for (x, y) in [(0, 0), (191, 0), (0, 95), (191, 95), (96, 48)] {
        require(
            win32::window_at_point(r.left + x, r.top + y).is_some_and(|(h, c, t)| {
                h == hwnd && c == "RuviformC2PocDock" && t.starts_with(WINDOW_TITLE)
            }),
            "fixture ROI is occluded",
        )?;
    }
    Ok(())
}

fn desktop(hwnd: u64, host: u32, child: u32) -> Result<(), String> {
    println!("{}", desktop_report(hwnd, host, child)?);
    Ok(())
}

fn desktop_report(hwnd: u64, host: u32, child: u32) -> Result<Value, String> {
    let mut report = observe_roi(hwnd, host, child, 96, false)?;
    let fields = report.as_object_mut().ok_or("observer report")?;
    for key in ["marker", "client", "dpi"] {
        fields.remove(key);
    }
    Ok(report)
}

fn observe_roi(hwnd: u64, host: u32, child: u32, dpi: u32, exact: bool) -> Result<Value, String> {
    require(
        win32::window_pid(hwnd) == host && host != std::process::id() && child != host,
        "not a separate observer for this fixture",
    )?;
    top_roi(hwnd, dpi)?;
    let r = win32::client_screen_rect(hwnd)?;
    let pixels = crate::ospix::capture_screen_rect(crate::ospix::ScreenRect {
        left: r.left,
        top: r.top,
        width: 192,
        height: 96,
    })?;
    top_roi(hwnd, dpi)?;
    require(
        win32::client_screen_rect(hwnd)? == r,
        "ROI moved while observing",
    )?;
    // The marker is black/white; RGB(A) versus BGR(A) has no effect.
    let mut origin = (8, 8);
    let token =
        marker::read(&pixels.rgba, 192 * 4, child, &mut origin).ok_or("no desktop token")?;
    if exact {
        origin = grid::locate(&pixels.rgba, 192 * 4, origin).ok_or("no unique desktop grid")?;
    }
    Ok(
        json!({"source":"independent-screen-pixels","pid":std::process::id(),
        "dock":hwnd,"qpc":qpc()?,"token":token_json(token),"marker":origin,
        "dpi":dpi,"client":[r.left,r.top,r.right,r.bottom]}),
    )
}

fn independent_for(surface: &Surface, pid: u32, token: Token) -> Result<Value, String> {
    independent_with(surface, pid, token, "--observe", &[])
}

fn independent_with(
    surface: &Surface,
    pid: u32,
    token: Token,
    mode: &str,
    extra: &[String],
) -> Result<Value, String> {
    let hwnd = surface.dock.hwnd();
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args([
            mode,
            &hwnd.to_string(),
            &std::process::id().to_string(),
            &pid.to_string(),
        ])
        .args(extra)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW: never steal operator focus.
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let result = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        if Instant::now() >= deadline {
            break None;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let Some(status) = result else {
        let _ = child.kill();
        let _ = child.wait();
        return Err("owned pixel observer timed out".into());
    };
    require(status.success(), "owned pixel observer failed")?;
    let mut data = vec![];
    child
        .stdout
        .take()
        .ok_or("observer pipe")?
        .take(4096)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    let evidence: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    require(
        evidence["pid"] == child.id()
            && evidence["dock"] == hwnd
            && evidence["source"] == "independent-screen-pixels"
            && evidence["token"] == token_json(token)
            && evidence["qpc"].as_i64().is_some_and(|t| t >= token.qpc),
        "WGC token not seen on the independently observed desktop",
    )?;
    Ok(evidence)
}

fn refresh(surface: &mut Surface) -> Result<(), String> {
    let cap = surface.capture.as_ref().ok_or("no WGC capture")?;
    let frame = cap.sink().latest().ok_or("no captured frame")?;
    let cr = win32::client_rect(surface.dock.hwnd())?;
    let dimensions = (
        i32::try_from(frame.width).map_err(|_| "wide frame")?,
        i32::try_from(frame.height).map_err(|_| "tall frame")?,
    );
    require(
        (192..=1000).contains(&dimensions.0) && (96..=800).contains(&dimensions.1),
        "unexpected fixture dimensions",
    )?;
    if (cr.width(), cr.height()) != dimensions {
        let w = surface.dock.hwnd();
        let outer = win32::window_rect(w)?;
        win32::set_window_pos(
            w,
            32,
            32,
            outer.width() - cr.width() + dimensions.0,
            outer.height() - cr.height() + dimensions.1,
            win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
            0,
        )?;
    }
    surface.dock.present(frame.clone());
    surface.frame = frame;
    Ok(())
}

pub(super) fn receipt(
    surface: &mut Surface,
    live: &Live,
    not_before: i64,
    expected: u32,
    kind: u8,
) -> Result<(Token, (usize, usize), Value), String> {
    receipt_for(
        surface,
        (live.pid, live.container, live.editor, super::EDITOR_CLASS),
        not_before,
        expected,
        kind,
    )
}

pub(super) fn receipt_for(
    surface: &mut Surface,
    (pid, container, editor, class): (u32, u64, u64, &str),
    not_before: i64,
    expected: u32,
    kind: u8,
) -> Result<(Token, (usize, usize), Value), String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        require(win32::pump_messages(), "dock message loop stopped")?;
        require(
            win32::editor_named(container, pid, class) == Some(editor),
            "fixture editor replaced",
        )?;
        refresh(surface)?;
        let mut hint = (8, 8);
        if let Some(t) = marker::read(
            &surface.frame.bgra,
            surface.frame.width as usize * 4,
            pid,
            &mut hint,
        ) && t.qpc >= not_before
        {
            t.validate(None, not_before, qpc()?)?;
            require(t.event <= expected, "unexpected fixture input")?;
            if t.event == expected {
                require(
                    t.kind == kind
                        && u64::from(t.child) == editor
                        && surface.dock.shared.accepts(surface.frame.route.as_ref()),
                    "wrong captured editor or route",
                )?;
                // Freeze this frame only while the separate process reads it.
                settle(64);
                let visible = independent_for(surface, pid, t)?;
                return Ok((t, hint, visible));
            }
        }
        if Instant::now() >= deadline {
            return Err("expected live WGC event absent".into());
        }
        thread::sleep(Duration::from_millis(12));
    }
}

fn next(surface: &mut Surface, deadline: Instant) -> Result<Event, String> {
    while Instant::now() < deadline {
        require(
            win32::pump_messages() && surface.dock.hwnd() != 0,
            "dock closed",
        )?;
        if let Some(input) = surface.dock.shared.manual.borrow_mut().as_mut() {
            require(!input.rejected, "injected, out-of-focus or excessive input")?;
            if !input.queue.is_empty() {
                return Ok(input.queue.remove(0));
            }
        }
        refresh(surface)?;
        thread::sleep(Duration::from_millis(12));
    }
    Err("operator step timed out".into())
}

fn point(
    surface: &Surface,
    live: &Live,
    at: (i32, i32),
    hint: (usize, usize),
) -> Result<(i32, i32), String> {
    point_for(surface, live.container, live.editor, at, hint)
}

fn point_for(
    surface: &Surface,
    container: u64,
    editor: u64,
    at: (i32, i32),
    hint: (usize, usize),
) -> Result<(i32, i32), String> {
    let r = win32::client_screen_rect(surface.dock.hwnd())?;
    require(
        coverage_facts(container, &surface.dock)["fully_covered"] == true
            && win32::window_at_point(r.left + at.0, r.top + at.1)
                .is_some_and(|h| h.0 == surface.dock.hwnd()),
        "observed point is outside the owned, fully concealed dock",
    )?;
    let e = win32::client_screen_rect(editor)?;
    let origin = win32::screen_to_client(container, e.left, e.top).ok_or("editor origin")?;
    let x = at.0 + 8 - i32::try_from(hint.0).map_err(|_| "marker x")?;
    let y = at.1 + 8 - i32::try_from(hint.1).map_err(|_| "marker y")?;
    require(
        (0..e.width()).contains(&x) && (0..e.height()).contains(&y),
        "outside editor content",
    )?;
    Ok((x + origin.0, y + origin.1))
}

fn send(
    host: &mut PluginHost,
    live: &Live,
    event: Event,
    xy: Option<(i32, i32)>,
) -> Result<(), String> {
    send_for(host, live.handle, event, xy)
}

fn send_for(
    host: &mut PluginHost,
    handle: super::super::PluginHandle,
    event: Event,
    xy: Option<(i32, i32)>,
) -> Result<(), String> {
    let cmd = if let Some((x, y)) = xy {
        let kind = match event.msg {
            WM_LBUTTONDOWN => GuiPointerKind::ButtonDown(GuiPointerButton::Left),
            WM_MOUSEMOVE => GuiPointerKind::Move,
            WM_LBUTTONUP => GuiPointerKind::ButtonUp(GuiPointerButton::Left),
            _ => return Err("unexpected pointer action".into()),
        };
        HostCommand::SendGuiPointer {
            handle,
            event: GuiPointerEvent {
                kind,
                x: f64::from(x),
                y: f64::from(y),
                modifiers: GuiModifiers::NONE,
            },
        }
    } else {
        HostCommand::SendGuiKey {
            handle,
            event: GuiKeyEvent {
                direction: if event.msg == WM_KEYDOWN {
                    GuiKeyDirection::Down
                } else {
                    GuiKeyDirection::Up
                },
                key: if event.vk == 0x50 { 'p' } else { 'd' },
                key_code: i16::try_from(event.vk).map_err(|_| "illegal virtual key")?,
                modifiers: GuiModifiers::NONE,
            },
        }
    };
    host.execute(cmd)
        .map_err(|e| format!("fixture relay: {e:?}"))?;
    Ok(())
}

pub(super) fn align_source(surface: &Surface, live: &Live) -> Result<(), String> {
    align_source_for(surface, live.container)
}

fn align_source_for(surface: &Surface, container: u64) -> Result<(), String> {
    let outer = win32::window_rect(surface.dock.hwnd())?;
    let src = win32::window_rect(container)?;
    require(
        outer.width() >= src.width() && outer.height() >= src.height(),
        "the unscaled dock cannot fully conceal this source",
    )?;
    // Place the owned source within the outer dock (not +8 inside its
    // client, which can expose the right/bottom edge of an unscaled image).
    win32::set_window_pos(
        container,
        outer.left,
        outer.top,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        1,
    )?;
    require(
        coverage_facts(container, &surface.dock)["fully_covered"] == true,
        "source was not geometrically concealed",
    )
}

fn open_surface(live: &Live) -> Result<Surface, String> {
    let mut surface = live.surface(32)?;
    surface.dock.shared.relay.set(false);
    refresh(&mut surface)?;
    align_source(&surface, live)?;
    Ok(surface)
}

fn read_child_rows(path: &Path) -> Result<Vec<Value>, String> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    require(
        data.len() <= 4 * 1024 * 1024,
        "fixture child input log exceeds limit",
    )?;
    data.lines()
        .map(|s| serde_json::from_str(s).map_err(|e| e.to_string()))
        .collect()
}

struct Check<'a> {
    host: &'a mut PluginHost,
    live: &'a mut Live,
    surface: &'a mut Surface,
    audio: &'a DeviceArm,
    rec: &'a mut Recorder,
    token: Token,
    hint: (usize, usize),
    op: u32,
    child_log: PathBuf,
}

impl Check<'_> {
    fn child_rows(&self) -> Result<Vec<Value>, String> {
        read_child_rows(&self.child_log)
    }

    fn step(
        &mut self,
        prompt: &str,
        msg: u32,
        relay: bool,
        previous: Option<Event>,
    ) -> Result<Event, String> {
        let child_mark = self.child_rows()?.len();
        title(self.surface, prompt)?;
        let before = if msg == WM_KEYUP {
            previous.ok_or("no key press")?.qpc + 1
        } else {
            qpc()?
        };
        let deadline = Instant::now() + TIME;
        let event = loop {
            let event = next(self.surface, deadline)?;
            if event.msg == msg
                && event.qpc >= before
                && (msg != WM_MOUSEMOVE || previous.is_some_and(|e| event.xy.0 >= e.xy.0 + 32))
            {
                break event;
            }
            require(
                event.msg == WM_MOUSEMOVE && msg != WM_LBUTTONDOWN,
                "unexpected or premature operator input",
            )?;
        };
        require(
            !self.audio.is_finished(),
            "audio worker ended during operation",
        )?;
        let xy = if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE) {
            Some(point(self.surface, self.live, event.xy, self.hint)?)
        } else {
            None
        };
        if relay {
            send(self.host, self.live, event, xy)?;
        }
        let delta = u32::from(relay && msg != WM_KEYUP);
        let kind = if delta == 0 {
            self.token.kind
        } else if xy.is_some() {
            3
        } else {
            1
        };
        let (t, hint, seen) = receipt(
            self.surface,
            self.live,
            qpc()?,
            self.token.event + delta,
            kind,
        )?;
        require(
            t.generation == self.token.generation && t.seq > self.token.seq && hint == self.hint,
            "mixed generation or moved marker mid-operation",
        )?;
        let observed = if let Some((cx, cy)) = xy {
            let rows = self.child_rows()?;
            let code = format!("0x{msg:04x}");
            let mut found = rows
                .get(child_mark..)
                .ok_or("child log regressed")?
                .iter()
                .filter(|r| r["hwnd"] == self.live.editor && r["msg_id"] == code);
            if relay {
                let child = found.next().ok_or("child pointer receipt missing")?;
                let e = win32::client_screen_rect(self.live.editor)?;
                let (x, y) = win32::screen_to_client(self.live.container, e.left, e.top)
                    .ok_or("child offset")?;
                let x = u16::try_from(cx - x).map_err(|_| "child pointer x")?;
                let y = u16::try_from(cy - y).map_err(|_| "child pointer y")?;
                let lparam = u32::from(x) | (u32::from(y) << 16);
                require(
                    child["lp"] == format!("0x{lparam:08x}")
                        && child["wp"]
                            == if msg == WM_LBUTTONUP {
                                "0x00000000"
                            } else {
                                "0x00000001"
                            }
                        && found.next().is_none(),
                    "child pointer coordinates, order or state mismatch",
                )?;
                json!({"seq":child["seq"],"x":x,"y":y,"held":msg!=WM_LBUTTONUP})
            } else {
                require(
                    found.next().is_none(),
                    "child received direct physical input with relay off",
                )?;
                Value::Null
            }
        } else {
            Value::Null
        };
        self.op += 1;
        self.rec.row_json("VST3", &format!("op-{}",self.op), "Required","Pass",Some("Attached"),
            json!({"operation":self.op,"pid":self.live.pid,"gui_session":super::session_id_json(self.live.id),
                "hardware":true,"wm":msg,"received_qpc":event.qpc,"relay":relay,
                "client":xy.map(|_|event.xy),"container_client":xy,"child_pointer":observed,
                "wgc_seq":self.surface.frame.seq,"wgc_generation":self.surface.frame.route.as_ref().map(crate::dock_routing::Route::generation),
                "wgc":token_json(t),"display":seen}),prompt);
        self.token = t;
        Ok(event)
    }

    fn run(&mut self) -> Result<(), String> {
        self.surface
            .dock
            .shared
            .manual
            .replace(Some(Input::default()));
        self.step(
            "Control: LEFT DOWN in center and HOLD",
            WM_LBUTTONDOWN,
            false,
            None,
        )?;
        self.step("Control: RELEASE", WM_LBUTTONUP, false, None)?;
        self.step(
            "Click: LEFT DOWN in center and HOLD",
            WM_LBUTTONDOWN,
            true,
            None,
        )?;
        self.step("Click: RELEASE", WM_LBUTTONUP, true, None)?;
        let from = self.step(
            "Drag: LEFT DOWN at left quarter and HOLD",
            WM_LBUTTONDOWN,
            true,
            None,
        )?;
        let to = self.step(
            "Drag: MOVE right at least 32px; keep holding",
            WM_MOUSEMOVE,
            true,
            Some(from),
        )?;
        require(to.xy.0.abs_diff(from.xy.0) >= 32, "drag too short")?;
        self.step("Drag: RELEASE", WM_LBUTTONUP, true, None)?;
        let key = self.step("Tap D once", WM_KEYDOWN, true, None)?;
        self.step("Checking D release", WM_KEYUP, true, Some(key))?;
        let title = win32::window_text(self.live.editor);
        require(
            title.contains("kd:0064:0044:0000,ku:0064:0044:0000"),
            "fixture did not see matched key down/up",
        )?;
        self.surface.dock.shared.manual.take();
        Ok(())
    }
}

fn state_hash(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn exercise(
    host: &mut PluginHost,
    live: &mut Live,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    let mut dock = open_surface(live)?;
    title(&dock, "Preparing same-instance WASAPI; wait")?;
    let initial = state(host, live.handle)?;
    let h = live.handle;
    require(
        host.negotiated_gui_capabilities(h)
            .is_ok_and(|caps| caps & 0x11 == wire::WIRE_CAPABILITY_GUI_FLOATING),
        "unexpected GUI_DOCKED capability",
    )?;
    let endpt = host
        .prepare_endpoint(
            h,
            EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("endpoint: {e:?}"))?;
    let audio = DeviceArm::start(endpt, None, 60, out.join("audio.jsonl"))?;
    let result = (|| -> Result<(), String> {
        let start = qpc()?;
        let (token, hint, visible) = receipt(&mut dock, live, start, 0, 0)?;
        rec.row_json("VST3","baseline","Required","Pass",Some("Attached"),
            json!({"pid":live.pid,"container":live.container,"editor":live.editor,
                "handle":{"slot":h.slot(),"generation":h.generation()},"session":super::session_id_json(live.id),
                "wgc":token_json(token),"display":visible}),"same instance started");
        let mut test = Check {
            host,
            live,
            surface: &mut dock,
            audio: &audio,
            rec,
            token,
            hint,
            op: 0,
            child_log: out.join("child-input.jsonl"),
        };
        test.run()?;
        let prior = test.token;

        title(&dock, "Reopening: do not interact")?;
        let old = dock.frame.clone();
        let old_id = live.id;
        let saved = state(host, h)?;
        // Reuse C3's route rejection helper for synthetic negative control
        // only. It posts two keys to this owned window, never the desktop.
        dock.dock.shared.relay.set(true);
        let stale = dock.queued()?;
        dock.close_window()?;
        live.close(host)?;
        (live.id, live.container, live.editor) =
            open_floating_session(host, &mut live.sessions, h, live.pid)?;
        require(
            live.id != old_id && state(host, h)? == saved,
            "GUI reopen lost state or reused session",
        )?;
        dock = open_surface(live)?;
        title(&dock, "Checking fresh editor at 704 x 512")?;
        dock.dock.shared.relay.set(true);
        dock.reject(host, h, &old, stale)?;
        dock.dock.shared.relay.set(false);
        let mut size = super::editor_size();
        (size.width, size.height) = (704.0, 512.0);
        live.current()?
            .set_size(&mut L1EditorOps::new(host, h), size)
            .map_err(|e| format!("resize: {e:?}"))?;
        // Repaint the real container after the explicit size change.
        win32::redraw_window(live.container);
        let (fresh, _, seen) = receipt(&mut dock, live, qpc()?, 0, 0)?;
        align_source(&dock, live)?;
        let ed = win32::client_rect(live.editor)?;
        require(
            fresh.generation > prior.generation && (ed.width(), ed.height()) == (704, 512),
            "editor did not resize/reopen on a fresh attachment",
        )?;
        require(
            matches!(
                host.execute(HostCommand::RestoreState {
                    handle: h,
                    bytes: initial.clone()
                }),
                Ok(ruviform_plugin_host::HostReply::Ok)
            ) && state(host, h)? == initial,
            "initial state not restored",
        )?;
        rec.row_json("VST3","reopen","Required","Pass",Some("Attached"),
            json!({"pid":live.pid,"new_session":super::session_id_json(live.id),"stale_frames_rejected":1,
                "stale_keys_rejected":2,"editor_size":[704,512],"baseline_sha256":state_hash(&initial),
                "reopened_sha256":state_hash(&saved),"wgc":token_json(fresh),"display":seen}),
            "same audio handle; new editor; stale control is synthetic");
        require(
            !audio.is_finished(),
            "audio worker stopped before reopen completed",
        )?;
        settle(250);
        Ok(())
    })();
    let ended = qpc();
    audio.cancel();
    let samples = audio.stop();
    let close = if dock.dock.hwnd() != 0 {
        dock.close_window()
    } else {
        Ok(())
    };
    let (primary, _, report) = samples?;
    drop(primary);
    rec.row_json(
        "VST3",
        "wasapi",
        "Required",
        "NotRun",
        Some("Attached"),
        report,
        "raw callback receipts are independently audited; endpoint xrun not measured",
    );
    result?;
    close?;
    let ended = ended?;
    rec.row_json(
        "VST3",
        "function-end",
        "Required",
        "Pass",
        None,
        json!({"end_qpc":ended}),
        "functional controls complete; independent audio audit required",
    );
    Ok(())
}

pub fn run() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    // SAFETY: Set before allocating windows; the process has no other UI.
    require(
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } != 0,
        "DPI setup",
    )?;
    if let [mode, hwnd, host, child, dpi] = args.as_slice()
        && mode == "--observe-monitor"
    {
        let dpi = dpi.to_string_lossy().parse().map_err(|_| "DPI")?;
        require(matches!(dpi, 96 | 144 | 192), "unsupported control scale")?;
        println!(
            "{}",
            observe_roi(
                hwnd.to_string_lossy()
                    .parse()
                    .map_err(|_| "observer hwnd")?,
                host.to_string_lossy()
                    .parse()
                    .map_err(|_| "observer host")?,
                child
                    .to_string_lossy()
                    .parse()
                    .map_err(|_| "observer child")?,
                dpi,
                true
            )?
        );
        return Ok(());
    }
    if let [mode, hwnd, host, child] = args.as_slice()
        && mode == "--observe"
    {
        return desktop(
            hwnd.to_string_lossy()
                .parse()
                .map_err(|_| "observer hwnd")?,
            host.to_string_lossy()
                .parse()
                .map_err(|_| "observer host")?,
            child
                .to_string_lossy()
                .parse()
                .map_err(|_| "observer child")?,
        );
    }
    if let [mode, editor, pid] = args.as_slice()
        && mode == "--observe-floating"
    {
        return floating::observe(editor, pid);
    }
    if let [mode, host, root, sidecar, aux, op] = args.as_slice()
        && mode == "--observe-native-popup"
    {
        return popup::observe(host, root, sidecar, aux, op);
    }
    let [confirm, path] = args.as_slice() else {
        return Err("usage: plugin-dock-functional (--manual-vst3 | --manual-vst3-reopen | --manual-vst3-focus | --manual-vst3-floating | --manual-vst3-native-popups | --manual-vst3-input-edges | --monitor-{dpi,move,plug,mixed}) NEW_OUTPUT_DIRECTORY".into());
    };
    let monitor = monitor::Case::parse(confirm);
    let is_followup = confirm == "--manual-vst3-reopen";
    let is_focus = confirm == "--manual-vst3-focus";
    let is_floating = confirm == "--manual-vst3-floating";
    let is_popup = confirm == "--manual-vst3-native-popups";
    let is_input_edges = confirm == "--manual-vst3-input-edges";
    require(
        (confirm == "--manual-vst3"
            || is_followup
            || is_focus
            || is_floating
            || is_popup
            || is_input_edges
            || monitor.is_some())
            && !cfg!(debug_assertions)
            && cfg!(target_arch = "x86_64"),
        "interactive release x64 fixture only",
    )?;
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        require(
            !(key.starts_with("RVF_TEST_EDITOR_")
                || key.starts_with("RVF_C3_")
                || key.starts_with("RVF_C4_")
                || key.starts_with("RVF_FUNCTIONAL_")
                || key == "RVF_C2_PLUGIN_DIR"
                || key == "RUVIFORM_L1_REAL_PLUGIN_DIR"),
            "fixture override present; use a clean shell",
        )?;
    }
    if monitor.is_none() {
        let screens = win32::display_monitors();
        require(
            screens.len() == 1
                && screens[0].1
                && screens[0].0.width() >= 1280
                && screens[0].0.height() >= 800,
            "one unobscured desktop required",
        )?;
    }
    let out = PathBuf::from(path);
    fs::create_dir(&out).map_err(|e| format!("new output directory required: {e}"))?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("executable directory")?;
    let fixture = dir.join(fixture_lib_name());
    let runner = dir.join(runner_file_name());
    let hash = |p: &Path| crate::sha256_hex(p).map_err(|e| e.to_string());
    let mut rec = Recorder::create(&out.join("functional.jsonl"))?;
    rec.row_json(
        "VST3",
        "identity",
        "Required",
        "Pass",
        None,
        json!({"abi":"vst3","host_pid":std::process::id(),
        "fixture_sha256":hash(&fixture)?,"runner_sha256":hash(&runner)?,"exe_sha256":hash(&exe)?,
        "native_dock_pass":false,"mode":if let Some(case) = monitor {case.name()} else if is_followup {"reopen"} else if is_focus {"focus"} else if is_floating {"floating-control"} else if is_popup {"native-popups"} else if is_input_edges {"input-edges"} else {"baseline"}}),
        if is_floating {
            "Directly visible Floating control; no composited host surface"
        } else {
            "Floating source composited onto a test surface"
        },
    );
    let library = Vst3Library::load(&fixture).map_err(|e| e.to_string())?;
    let descriptor = *library
        .descriptors()
        .iter()
        .find(|v| v.name == "test_editor")
        .ok_or("test_editor missing")?;
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, runner.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    host.register_out_of_process(spec)
        .map_err(|e| e.to_string())?;
    capture::ensure_clean()?;
    let log = out.join("child-input.jsonl");
    let log = log.to_str().ok_or("fixture output is not UTF-8")?;
    let mut vars = MARKER_ENV.to_vec();
    vars.push(("RVF_TEST_EDITOR_INPUT_LOG", log));
    if is_floating {
        vars.push(("RVF_TEST_EDITOR_DIRECT", "1"));
    }
    if monitor.is_some() {
        vars.push(("RVF_TEST_EDITOR_MONITOR_DPI", "1"));
    }
    let popup_log =
        std::path::absolute(out.join("native-popup.jsonl")).map_err(|e| e.to_string())?;
    if is_popup {
        vars.push((
            "RVF_TEST_EDITOR_NATIVE_POPUPS",
            popup_log.to_str().ok_or("non-UTF-8 popup output")?,
        ));
    }
    let mut live = Live::begin(&mut host, descriptor.id, &vars)?;
    let did = if let Some(case) = monitor {
        case.exercise(&mut host, &mut live, &out, &mut rec)
    } else if is_followup {
        followup::exercise(&mut host, &mut live, &out, &mut rec)
    } else if is_focus {
        focus::exercise(&mut host, &mut live, &out, &mut rec)
    } else if is_floating {
        floating::exercise(&mut host, &mut live, &out, &mut rec)
    } else if is_popup {
        popup::exercise(&mut host, &mut live, &out, &mut rec)
    } else if is_input_edges {
        input_edges::exercise(&mut host, &mut live, &out, &mut rec)
    } else {
        exercise(&mut host, &mut live, &out, &mut rec)
    };
    let mut cleanup = json!({});
    let clean = live.cleanup(&mut host, &mut cleanup);
    rec.row_json(
        "VST3",
        "cleanup",
        "Required",
        if clean.is_ok() { "Pass" } else { "Fail" },
        None,
        cleanup,
        "owned capture, windows, child and session released",
    );
    if is_popup && did.is_ok() && clean.is_ok() {
        // Destroying the L1 child can append final focus/activation rows.
        // Hash only once that producer is gone and cleanup is checked.
        rec.row_json(
            "VST3",
            "native-popup-source",
            "Required",
            "Pass",
            None,
            json!({"fixture_rows_sha256":hash(&popup_log)?,
                "child_rows_sha256":hash(&out.join("child-input.jsonl"))?}),
            "final trace digests after verified child exit; no desktop images",
        );
    }
    if is_input_edges && did.is_ok() && clean.is_ok() {
        rec.row_json(
            "VST3",
            "input-edge-source",
            "Required",
            "Pass",
            None,
            json!({"child_rows_sha256":hash(&out.join("child-input.jsonl"))?,
                "aux_destroyed":true,"capture_gone":true}),
            "owned capture cleanup and final trace after the verified L1 exit",
        );
    }
    if let Some(e) = did.as_ref().err().or(clean.as_ref().err()) {
        rec.row_json(
            "VST3",
            "stop",
            "Required",
            "Fail",
            None,
            json!({"reason":e}),
            "trial stopped",
        );
    }
    did.and(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_case_dir() -> PathBuf {
        std::env::temp_dir().join(format!(
            "rf1242-functional-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn missing_child_input_log_is_empty() {
        let dir = temp_case_dir();
        fs::create_dir(&dir).unwrap();
        let rows = read_child_rows(&dir.join("child-input.jsonl")).unwrap();
        assert_eq!(rows, Vec::<Value>::new());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn malformed_child_input_log_still_fails() {
        let dir = temp_case_dir();
        fs::create_dir(&dir).unwrap();
        let path = dir.join("child-input.jsonl");
        fs::write(&path, b"{not json}\n").unwrap();
        assert!(read_child_rows(&path).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_child_input_path_still_fails() {
        let dir = temp_case_dir();
        fs::create_dir(&dir).unwrap();
        assert!(read_child_rows(&dir).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
