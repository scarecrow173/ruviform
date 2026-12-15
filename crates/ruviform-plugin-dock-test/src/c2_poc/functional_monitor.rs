//! #1242 C1.7/C2.2: a single test editor session. Pointer input is SendInput-driven;
//! OS display topology changes remain environment operations. Retire the old capture route on a display event;
//! never present a new-epoch frame until its own optical time is fresh.
use super::super::{editor_size, session_id_json};
use super::{
    Duration, Event, Input, Instant, L1EditorOps, Live, Path, PluginHost, Recorder, Surface, Token,
    Value, WM_LBUTTONDOWN, WM_LBUTTONUP, align_source, editor_target, independent_with,
    inject_button, inject_window_down, input_source, json, marker, point, qpc, read_child_rows,
    require, send, settle, thread, title, token_json, top_roi, win32,
};
use crate::c2_poc::{capture::CapturedFrame, coverage_facts, win32::WinRect};
use std::ffi::OsStr;
use std::sync::atomic::Ordering;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_MOVE, WM_SETTINGCHANGE, WM_SIZE,
};

// Screen position at delivery, not a later (possibly moved) cursor query.
// Each axis is signed; e.g. a second display can lie left of the primary.
pub(super) fn cursor_at_dispatch() -> (i32, i32) {
    // SAFETY: no arguments or retained state; called only from the owned WndProc.
    #[expect(unsafe_code)]
    let [a, b, c, d] =
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetMessagePos() }.to_le_bytes();
    (
        i32::from(i16::from_le_bytes([a, b])),
        i32::from(i16::from_le_bytes([c, d])),
    )
}

#[derive(Default)]
pub(super) struct Watch {
    first: Option<i64>,
    counts: [u32; 5],
}

impl Watch {
    pub(super) fn observe(&mut self, hwnd: u64, msg: u32) {
        let Some(i) = [
            WM_DPICHANGED,
            WM_DISPLAYCHANGE,
            WM_SETTINGCHANGE,
            WM_MOVE,
            WM_SIZE,
        ]
        .iter()
        .position(|&m| m == msg) else {
            return;
        };
        self.counts[i] = self.counts[i].saturating_add(1);
        // Settings changes alone need not have changed our display.
        if msg != WM_SETTINGCHANGE && self.first.is_none() {
            self.first = Some(qpc().unwrap_or(0));
            if let Some(shared) = crate::c2_poc::dock_shared(hwnd) {
                // No synchronous repaint while the WndProc borrows its input state.
                shared.invalidate();
                // SAFETY: hwnd is the non-null owned dock dispatching this message.
                #[expect(unsafe_code)]
                unsafe {
                    windows_sys::Win32::Graphics::Gdi::InvalidateRect(
                        hwnd as _,
                        std::ptr::null(),
                        0,
                    );
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Case {
    Dpi,
    Move,
    Plug,
    Mixed,
}

impl Case {
    pub(super) fn parse(s: &OsStr) -> Option<Self> {
        match s.to_str()? {
            "--monitor-dpi" => Some(Self::Dpi),
            "--monitor-move" => Some(Self::Move),
            "--monitor-plug" => Some(Self::Plug),
            "--monitor-mixed" => Some(Self::Mixed),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Dpi => "monitor-dpi",
            Self::Move => "monitor-move",
            Self::Plug => "monitor-plug",
            Self::Mixed => "monitor-mixed",
        }
    }

    fn steps(self) -> &'static [&'static str] {
        if self == Self::Mixed {
            &["base", "second", "span", "resize", "return"]
        } else {
            &["base", "change", "return"]
        }
    }

    fn expected(self, step: &str) -> (usize, u32) {
        match (self, step) {
            (Self::Dpi, "change") => (1, 144),
            (Self::Dpi, _) | (Self::Plug, "base" | "return") => (1, 96),
            (Self::Mixed, "second" | "span" | "resize") => (2, 144),
            _ => (2, 96),
        }
    }

    pub(super) fn exercise(
        self,
        host: &mut PluginHost,
        live: &mut Live,
        out: &Path,
        rec: &mut Recorder,
    ) -> Result<(), String> {
        require(
            host.negotiated_gui_capabilities(live.handle)
                .is_ok_and(|v| v & 0x11 == 1),
            "not the expected Floating fixture",
        )?;
        let mut hz = 0_i64;
        // SAFETY: the OS writes to a valid local LARGE_INTEGER.
        #[expect(unsafe_code)]
        unsafe { windows::Win32::System::Performance::QueryPerformanceFrequency(&raw mut hz) }
            .map_err(|e| e.to_string())?;
        require(hz > 0, "invalid clock")?;
        let mut s = start(live)?;
        let log = out.join("child-input.jsonl");
        let run = (|| {
            title(&s, "Monitor: checking the initial view; wait")?;
            let mut token = None;
            for (index, &step) in self.steps().iter().enumerate() {
                let prior = s.frame.clone();
                let change = if index == 0 {
                    Value::Null
                } else {
                    self.transition(step, host, live, &mut s)?
                };
                let (count, dpi) = self.expected(step);
                let layout = geometry(&s, live)?;
                require(
                    layout["monitors"]
                        .as_array()
                        .is_some_and(|m| m.len() == count)
                        && layout["dpi"] == dpi,
                    "environment_blocked: monitor count or DPI mismatch",
                )?;
                enable(&s);
                let mut stage = Stage {
                    host,
                    live,
                    s: &mut s,
                    log: &log,
                    dpi,
                    layout,
                    token,
                    expected: token.map_or(0, |t: Token| t.event),
                };
                let (view, hint) = stage.sample(qpc()?)?;
                let old = if index == 0 {
                    Value::Null
                } else {
                    stage.stale(&prior)?
                };
                let down = stage.edge(true, hint)?;
                let up = stage.edge(false, hint)?;
                stage.complete()?;
                token = stage.token;
                rec.row_json("C1.7",step,"Required","Pass",Some("Attached"),
                    json!({"pid":stage.live.pid,"editor":stage.live.editor,"container":stage.live.container,
                    "session":session_id_json(stage.live.id),"handle":[stage.live.handle.slot(),stage.live.handle.generation()],
                    "qpc_hz":hz,"layout":stage.layout,"transition":change,"old":old,"first":view,
                    "edges":[down,up]}),
                    "first admitted frame, held click and release; independent monitor audit required");
            }
            Ok::<(), String>(())
        })();
        s.dock.shared.input.take();
        let closed = s.close_window();
        if let Err(reason) = &run {
            rec.row_json(
                "C1.7",
                "interrupted",
                "Required",
                if reason.contains("environment_blocked") {
                    "NotRun"
                } else {
                    "Fail"
                },
                None,
                json!({"case":self.name(),"reason":reason}),
                "not a complete monitor observation",
            );
        }
        run.and(closed)
    }

    fn transition(
        self,
        step: &str,
        host: &mut PluginHost,
        live: &mut Live,
        s: &mut Surface,
    ) -> Result<Value, String> {
        let hwnd = s.dock.hwnd();
        let (count, dpi) = self.expected(step);
        require(hwnd != 0, "invalid monitor surface")?;
        enable(s);
        if matches!(self, Self::Dpi | Self::Plug) {
            title(
                s,
                match (self, step) {
                    (Self::Dpi, "change") => "In Settings set 150%; then wait",
                    (Self::Dpi, _) => "In Settings restore 100%; then wait",
                    (Self::Plug, "change") => "Attach test display in Extend mode; wait",
                    _ => "Remove only the test display; wait",
                },
            )?;
            let deadline = Instant::now() + Duration::from_secs(90);
            loop {
                pump(s)?;
                if win32::display_monitors().len() == count && win32::dpi_for_window(hwnd) == dpi {
                    break;
                }
                require(
                    Instant::now() < deadline,
                    "environment_blocked: no requested topology change",
                )?;
                thread::sleep(Duration::from_millis(25));
            }
        } else {
            title(s, "Moving the test surface; wait")?;
            let screens = monitors()?;
            require(
                screens.len() == 2,
                "environment_blocked: two extended displays required",
            )?;
            let [primary, other] = [screens[0], screens[1]];
            let (x, y) = match step {
                "return" => (primary.left + 32, primary.top + 32),
                "span" | "resize" => {
                    require(
                        other.left == primary.right && other.top == primary.top,
                        "environment_blocked: mixed test needs aligned right-hand display",
                    )?;
                    (
                        other.left - if step == "resize" { 240 } else { 200 },
                        other.top + 32,
                    )
                }
                _ => (other.left + 32, other.top + 32),
            };
            win32::set_window_pos(
                hwnd,
                x,
                y,
                0,
                0,
                win32::SWP_NOZORDER | win32::SWP_NOACTIVATE | win32::SWP_NOSIZE,
                0,
            )?;
        }
        settle(350);
        let changed = watch(s)?;
        let first = changed
            .first
            .filter(|&t| t > 0)
            .ok_or("environment_blocked: no topology message")?;
        require(
            match self {
                Self::Dpi => changed.counts[0] > 0,
                Self::Plug => changed.counts[1] > 0,
                Self::Move | Self::Mixed => changed.counts[3] > 0,
            },
            "environment_blocked: no expected OS message",
        )?;
        // Confirm the invalidated route cannot leave the last image alive.
        require(
            s.dock.shared.route.borrow().is_none(),
            "old capture still routable",
        )?;
        s.stop()?;
        require(s.dock.hwnd() == hwnd, "surface lost during transition")?;
        win32::invalidate_now(hwnd);
        settle(70);
        let slate = slate(hwnd, dpi)?;
        if self == Self::Mixed && matches!(step, "resize" | "return") {
            let mut size = editor_size();
            if step == "resize" {
                (size.width, size.height) = (704.0, 512.0);
            }
            let h = live.handle;
            live.current()?
                .set_size(&mut L1EditorOps::new(host, h), size)
                .map_err(|e| format!("fixture resize: {e:?}"))?;
        }
        // The old per-monitor frame may have nonclient extents different
        // from the new frame. Measure both grids; never multiply by DPI.
        let dock = win32::window_rect(hwnd)?;
        require(
            win32::window_pid(live.container) == live.pid
                && win32::editor(live.container, live.pid) == Some(live.editor),
            "owned source absent before placement",
        )?;
        win32::set_window_pos(
            live.container,
            dock.left,
            dock.top,
            0,
            0,
            win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            1,
        )?;
        settle(100);
        require(
            win32::window_pid(live.container) == live.pid
                && win32::editor(live.container, live.pid) == Some(live.editor),
            "owned source identity changed",
        )?;
        let cap = s.dock.capture(live.handle, live.container)?;
        s.capture = Some(cap);
        let deadline = Instant::now() + Duration::from_secs(4);
        let shape = loop {
            pump(s)?;
            if let Some(f) = s.capture.as_ref().and_then(|c| c.sink().latest()) {
                break (
                    i32::try_from(f.width).map_err(|_| "width")?,
                    i32::try_from(f.height).map_err(|_| "height")?,
                );
            }
            require(Instant::now() < deadline, "no new WGC geometry")?;
            thread::sleep(Duration::from_millis(10));
        };
        require(
            (192..=1280).contains(&shape.0) && (96..=960).contains(&shape.1),
            "invalid new WGC size",
        )?;
        require(s.dock.hwnd() == hwnd, "lost dock before resizing")?;
        let client = win32::client_rect(hwnd)?;
        win32::set_window_pos(
            hwnd,
            dock.left,
            dock.top,
            dock.width() - client.width() + shape.0,
            dock.height() - client.height() + shape.1,
            win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
            0,
        )?;
        settle(100);
        require(
            s.dock.hwnd() == hwnd
                && win32::window_pid(live.container) == live.pid
                && win32::editor(live.container, live.pid) == Some(live.editor),
            "lost fixture before alignment",
        )?;
        align_source(s, live)?;
        settle(100);
        require(
            win32::dpi_for_window(hwnd) == dpi,
            "environment_blocked: monitor scale did not settle",
        )?;
        Ok(
            json!({"first_event_qpc":first,"messages":changed.counts,"cleared_qpc":slate,
             "new_grid":shape}),
        )
    }
}

// Bootstrap only from WGC of the owned source. Do not sample the whole
// screen or even the whole dock client: only the checked token ROI is read.
fn start(live: &Live) -> Result<Surface, String> {
    require(
        win32::container(live.pid) == Some(live.container)
            && win32::editor(live.container, live.pid) == Some(live.editor),
        "dedicated monitor source missing",
    )?;
    let dock = crate::c2_poc::Dock::create(32, 32, 780, 604)?;
    crate::c2_poc::park_behind_dock(live.container, &dock)?;
    let capture = dock.capture(live.handle, live.container)?;
    let (frame, _) =
        crate::c2_poc::poll_until(Duration::from_secs(4), Duration::from_millis(12), || {
            capture.sink().latest()
        })
        .ok_or("no initial WGC sample")?;
    let mut surface = Surface {
        dock,
        capture: Some(capture),
        frame,
    };
    require(
        surface.dock.hwnd() != 0 && win32::container(live.pid) == Some(live.container),
        "monitor source lost during setup",
    )?;
    super::refresh(&mut surface)?;
    align_source(&surface, live)?;
    settle(80);
    Ok(surface)
}

fn visible_source(hwnd: u64) -> Result<[i32; 4], String> {
    use windows_sys::Win32::{
        Foundation::RECT,
        Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
    };
    let mut r = RECT::default();
    // SAFETY: the source HWND is checked by geometry. The OS fills a
    // stack RECT; DWM bounds exclude invisible borders, in physical px.
    #[expect(unsafe_code)]
    let status = unsafe {
        DwmGetWindowAttribute(
            hwnd as _,
            DWMWA_EXTENDED_FRAME_BOUNDS.cast_unsigned(),
            (&raw mut r).cast(),
            u32::try_from(size_of::<RECT>()).map_err(|_| "RECT size")?,
        )
    };
    require(status == 0, "DWM visible bounds unavailable")?;
    Ok([r.left, r.top, r.right, r.bottom])
}

fn enable(s: &Surface) {
    s.dock.shared.input.replace(Some(Input {
        topology: Some(Watch::default()),
        ..Input::default()
    }));
}

fn watch(s: &Surface) -> Result<Watch, String> {
    let input = s.dock.shared.input.take().ok_or("monitor watch missing")?;
    require(
        !input.rejected && !input.held && input.queue.is_empty(),
        "unexpected input while watching topology",
    )?;
    input
        .topology
        .ok_or_else(|| "no display observer".to_owned())
}

fn pump(s: &Surface) -> Result<(), String> {
    require(
        win32::pump_messages() && s.dock.hwnd() != 0,
        "test surface closed",
    )
}

fn slate(hwnd: u64, dpi: u32) -> Result<i64, String> {
    top_roi(hwnd, dpi)?;
    let client = win32::client_screen_rect(hwnd)?;
    let pixels = crate::ospix::capture_screen_rect(crate::ospix::ScreenRect {
        left: client.left,
        top: client.top,
        width: 192,
        height: 96,
    })?;
    top_roi(hwnd, dpi)?;
    require(
        win32::client_screen_rect(hwnd)? == client
            && pixels.rgba.as_chunks::<4>().0.iter().all(|p| {
                p[0].abs_diff(40) <= 4 && p[1].abs_diff(52) <= 4 && p[2].abs_diff(48) <= 4
            }),
        "retired pixels were not cleared",
    )?;
    qpc()
}

fn monitors() -> Result<Vec<WinRect>, String> {
    let mut list = win32::display_monitors();
    require(
        (1..=2).contains(&list.len())
            && list.iter().filter(|m| m.1).count() == 1
            && list
                .iter()
                .all(|m| m.0.width() >= 1280 && m.0.height() >= 800),
        "environment_blocked: one or two extended displays required",
    )?;
    list.sort_by_key(|entry| !entry.1);
    Ok(list.into_iter().map(|m| m.0).collect())
}

fn rect(r: WinRect) -> [i32; 4] {
    [r.left, r.top, r.right, r.bottom]
}

fn geometry(s: &Surface, live: &Live) -> Result<Value, String> {
    let hwnd = s.dock.hwnd();
    let editor = live.editor;
    let all = monitors()?;
    let dpi = win32::dpi_for_window(hwnd);
    let (active, _) = win32::window_monitor(hwnd).ok_or("no Dock display")?;
    require(
        hwnd != 0
            && win32::window_pid(hwnd) == std::process::id()
            && win32::window_pid(live.container) == live.pid
            && win32::editor(live.container, live.pid) == Some(editor)
            && all.contains(&active)
            && matches!(dpi, 96 | 144 | 192)
            && [live.container, editor].iter().all(|&h| {
                win32::dpi_for_window(h) == dpi
                    && win32::window_monitor(h).is_some_and(|m| m.0 == active)
            })
            && coverage_facts(live.container, &s.dock)["fully_covered"] == true,
        "ambiguous monitor, inconsistent PMv2 DPI or exposed source",
    )?;
    let e = win32::client_screen_rect(editor)?;
    let origin = win32::screen_to_client(live.container, e.left, e.top).ok_or("client origin")?;
    Ok(
        json!({"monitors":all.into_iter().map(rect).collect::<Vec<_>>(),
        "active":rect(active),"dpi":dpi,"dock":hwnd,
        "client":rect(win32::client_screen_rect(hwnd)?),
        "outer":rect(win32::window_rect(hwnd)?),
        "source":rect(win32::window_rect(live.container)?),
        "visible":visible_source(live.container)?,
        "container_client":rect(win32::client_screen_rect(live.container)?),
        "editor_client":rect(e),"origin":origin}),
    )
}

struct Stage<'a> {
    host: &'a mut PluginHost,
    live: &'a Live,
    s: &'a mut Surface,
    log: &'a Path,
    dpi: u32,
    layout: Value,
    token: Option<Token>,
    expected: u32,
}

impl Stage<'_> {
    fn sample(&mut self, anchor: i64) -> Result<(Value, (usize, usize)), String> {
        let until = Instant::now() + Duration::from_secs(4);
        let (frame, token, marker) = loop {
            pump(self.s)?;
            if let Some(f) = self.s.capture.as_ref().and_then(|c| c.sink().latest()) {
                let mut hint = (8, 8);
                if let Some(t) =
                    marker::read(&f.bgra, f.width as usize * 4, self.live.pid, &mut hint)
                    && t.qpc >= anchor
                    && t.event >= self.expected
                {
                    let exact = super::grid::locate(&f.bgra, f.width as usize * 4, hint)
                        .ok_or("no unique WGC pixel grid")?;
                    break (f, t, exact);
                }
            }
            require(
                Instant::now() < until,
                "no fresh optical frame after monitor change",
            )?;
            thread::sleep(Duration::from_millis(10));
        };
        let bounds = win32::client_rect(self.s.dock.hwnd())?;
        let active = frame.route.as_ref().ok_or("frame without route")?;
        require(
            token.validate(self.token, anchor, qpc()?)?
                && u64::from(token.child) == self.live.editor
                && token.event == self.expected
                && token.kind == if token.event == 0 { 0 } else { 3 }
                && self.s.dock.shared.accepts(Some(active))
                && active.instance == self.live.handle
                && u32::try_from(bounds.width()) == Ok(frame.width)
                && u32::try_from(bounds.height()) == Ok(frame.height)
                && self.layout == geometry(self.s, self.live)?,
            "stale geometry, identity or capture sequence",
        )?;
        let epoch = active.generation();
        self.s.dock.present(frame.clone());
        self.s.frame = frame;
        settle(64);
        let report = independent_with(
            self.s,
            self.live.pid,
            token,
            "--observe-monitor",
            &[self.dpi.to_string()],
        )?;
        require(
            report["marker"] == json!(marker)
                && report["client"] == self.layout["client"]
                && self.s.dock.shared.presented_seq.load(Ordering::Relaxed) == self.s.frame.seq
                && self.layout == geometry(self.s, self.live)?,
            "marker position, display pixels or geometry diverged",
        )?;
        self.token = Some(token);
        Ok((
            json!({"anchor":anchor,"wgc":token_json(token),"display":report,"marker":marker,
            "epoch":epoch,"seq":self.s.frame.seq,"grid":[bounds.width(),bounds.height()]}),
            marker,
        ))
    }

    fn stale(&self, prior: &CapturedFrame) -> Result<Value, String> {
        let old = prior.route.as_ref().ok_or("prior route absent")?;
        let current = self.s.frame.route.as_ref().ok_or("current route absent")?;
        let before = self.s.dock.shared.stale_frames.get();
        self.s.dock.present(prior.clone());
        require(
            !current.accepts(old)
                && current.generation() > old.generation()
                && self.s.dock.shared.stale_frames.get() == before + 1
                && self.s.dock.shared.presented_seq.load(Ordering::Relaxed) == self.s.frame.seq,
            "prior monitor capture or input route still valid",
        )?;
        Ok(json!({"retired":old.generation(),"rejected_frames":1,"route_accepted":false}))
    }

    fn wait(&self, down: bool, after: i64) -> Result<Event, String> {
        title(
            self.s,
            if down {
                "Monitor: inject LEFT DOWN at 3/4 width; hold"
            } else {
                "Monitor: inject LEFT release"
            },
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            pump(self.s)?;
            if let Some(input) = self.s.dock.shared.input.borrow_mut().as_mut() {
                require(
                    !input.rejected && input.topology.as_ref().is_some_and(|w| w.first.is_none()),
                    "input source lost or display changed during gesture",
                )?;
                if !input.queue.is_empty() {
                    let event = input.queue.remove(0);
                    if !down && event.msg == super::WM_MOUSEMOVE {
                        continue;
                    }
                    require(
                        event.qpc >= after
                            && event.msg == if down { WM_LBUTTONDOWN } else { WM_LBUTTONUP },
                        "unexpected or premature injected input",
                    )?;
                    return Ok(event);
                }
            }
            require(Instant::now() < deadline, "injected monitor step timed out")?;
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn edge(&mut self, down: bool, hint: (usize, usize)) -> Result<Value, String> {
        let after = qpc()?;
        if down {
            let at = editor_target(
                super::DockGeometry {
                    surface: self.s,
                    container: self.live.container,
                    editor: self.live.editor,
                    hint,
                },
                super::PointerTarget::RightQuarter,
                None,
            )?;
            inject_window_down(self.s.dock.hwnd(), at, win32::MouseButton::Left)?;
        } else {
            inject_button(win32::MouseButton::Left, false)?;
        }
        let event = self.wait(down, after)?;
        require(
            self.layout == geometry(self.s, self.live)?,
            "topology drift at dispatch",
        )?;
        let screen = event.screen.ok_or("no physical screen position")?;
        require(
            win32::screen_to_client(self.s.dock.hwnd(), screen.0, screen.1) == Some(event.xy),
            "screen and client coordinates diverged",
        )?;
        let xy = point(self.s, self.live, event.xy, hint)?;
        let e = win32::client_screen_rect(self.live.editor)?;
        let (cx, cy) =
            win32::screen_to_client(self.live.container, e.left, e.top).ok_or("origin")?;
        let (x, y) = (xy.0 - cx, xy.1 - cy);
        require(
            (x * 4 - e.width() * 3).abs() <= e.width() / 2
                && (y * 2 - e.height()).abs() <= e.height() / 2,
            "pointer outside monitor control target",
        )?;
        send(self.host, self.live, event, Some(xy))?;
        self.expected += 1;
        let (view, origin) = self.sample(qpc()?)?;
        require(origin == hint, "marker moved within a click")?;
        let rows = read_child_rows(self.log)?;
        let ptr = rows
            .iter()
            .filter(|row| row["msg_id"] == "0x0201" || row["msg_id"] == "0x0202")
            .collect::<Vec<_>>();
        let row = ptr.last().ok_or("missing child receipt")?;
        let lp = x + y * 65536;
        require(
            ptr.len() == self.expected as usize
                && row["hwnd"] == self.live.editor
                && row["msg_id"] == format!("0x{:04x}", event.msg)
                && row["wp"] == format!("0x{:08x}", u32::from(down))
                && row["lp"] == format!("0x{lp:08x}"),
            "child receipt differs from measured pointer",
        )?;
        let (input_origin, hardware) = input_source(event);
        Ok(
            json!({"hardware":hardware,"input_origin":input_origin,"origin_id":event.origin_id,
            "device_type":event.device_type,"input_qpc":event.qpc,"screen":screen,"client":event.xy,"wire":xy,
            "child":[x,y],"child_seq":row["seq"],"held":down,"view":view}),
        )
    }

    fn complete(&self) -> Result<(), String> {
        pump(self.s)?;
        require(
            watch(self.s)?.first.is_none() && geometry(self.s, self.live)? == self.layout,
            "screen changed during current-generation observation",
        )
    }
}
