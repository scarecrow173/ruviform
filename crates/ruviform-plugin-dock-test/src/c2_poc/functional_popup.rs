//! A bounded C2 diagnostic, not a product auxiliary-surface compositor.
#![expect(unsafe_code)]
use super::{
    DeviceArm, EndpointBounds, Event, Input, Live, Path, PluginHost, PopupInput, Recorder, Surface,
    Value, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, inject_button,
    inject_window_down, inject_window_key, inject_window_move, input_source, json, next,
    open_surface, point, qpc, read_child_rows, receipt, refresh, require, title, token_json, win32,
    window_center,
};
use ruviform_plugin_core::{GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind};
use ruviform_plugin_host::HostCommand;
use std::{
    ffi::OsStr,
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::{
    Controls::{COMBOBOXINFO, GetComboBoxInfo},
    WindowsAndMessaging::{
        AllowSetForegroundWindow, GA_ROOT, GUI_INMENUMODE, GW_OWNER, GetAncestor, GetClassNameW,
        GetParent, GetWindow, WindowFromPoint,
    },
};
use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::GetPixel};

const WAIT: Duration = Duration::from_secs(20);
const PANEL_TITLE: &str = "RF1242 native popup fixture";
const PANEL_CLASS: &str = "RuviformTestNativePopupSidecar";
const CLASS: [&str; 3] = ["#32768", "ComboLBox", "tooltips_class32"];

fn owner(w: u64) -> u64 {
    unsafe { GetWindow(w as usize as _, GW_OWNER) as usize as u64 }
}

fn parent(w: u64) -> u64 {
    unsafe { GetParent(w as usize as _) as usize as u64 }
}

fn root(w: u64) -> u64 {
    unsafe { GetAncestor(w as usize as _, GA_ROOT) as usize as u64 }
}

fn class(w: u64) -> String {
    let mut text = [0u16; 64];
    let len = unsafe { GetClassNameW(w as usize as _, text.as_mut_ptr(), 64) };
    String::from_utf16_lossy(&text[..usize::try_from(len).unwrap_or_default()])
}

fn in_panel(w: u64) -> Result<win32::WinRect, String> {
    let r = win32::window_rect(w)?;
    require(
        r.left >= 870
            && r.top >= 108
            && r.right <= 1206
            && r.bottom <= 342
            && (14..=336).contains(&r.width())
            && (10..=234).contains(&r.height()),
        "popup outside fixture-only coordinates",
    )?;
    Ok(r)
}

fn control(root_window: u64, panel: u64, aux: u64, op: usize) -> Result<(u64, u32, u32), String> {
    let cls = CLASS
        .get(op.wrapping_sub(1))
        .ok_or("invalid popup operation")?;
    let pid = win32::window_pid(root_window);
    let tid = win32::window_thread_id(root_window);
    require(
        pid != 0
            && tid != 0
            && root_window != panel
            && class(panel) == PANEL_CLASS
            && win32::window_text(panel) == PANEL_TITLE
            && owner(panel) == root_window
            && win32::window_pid(panel) == pid
            && win32::window_thread_id(panel) == tid
            && win32::dpi_for_window(panel) == 96
            && win32::is_visible(panel),
        "wrong sidecar identity, DPI or ownership",
    )?;
    in_panel(panel)?;
    let is_widget = |w| {
        win32::window_pid(w) == pid
            && win32::window_thread_id(w) == tid
            && win32::is_visible(w)
            && class(w).eq_ignore_ascii_case(cls)
    };
    let found = match op {
        1 => {
            let info = win32::gui_thread_info(tid).ok_or("menu thread information absent")?;
            require(
                info.flags & GUI_INMENUMODE != 0
                    && info.hwnd_menu_owner == panel
                    && win32::foreground_window() == panel
                    && aux == 0,
                "native menu owner not active",
            )?;
            let wins = win32::enum_windows()
                .into_iter()
                .filter(|&w| is_widget(w))
                .collect::<Vec<_>>();
            let [w] = wins.as_slice() else {
                return Err("native menu absent or ambiguous".into());
            };
            *w
        }
        2 => {
            require(
                class(aux).eq_ignore_ascii_case("ComboBox")
                    && parent(aux) == panel
                    && win32::window_pid(aux) == pid
                    && win32::window_thread_id(aux) == tid
                    && win32::foreground_window() == panel,
                "wrong native dropdown parent or foreground",
            )?;
            let mut info = COMBOBOXINFO {
                cbSize: u32::try_from(size_of::<COMBOBOXINFO>()).unwrap_or_default(),
                ..Default::default()
            };
            let ok = unsafe { GetComboBoxInfo(aux as usize as _, &raw mut info) };
            require(
                ok != 0 && info.hwndCombo as usize as u64 == aux,
                "ComboBoxInfo mismatch",
            )?;
            info.hwndList as usize as u64
        }
        3 => {
            require(owner(aux) == panel, "wrong native tooltip owner")?;
            aux
        }
        _ => return Err("unknown popup operation".into()),
    };
    require(
        found != panel && is_widget(found),
        "native widget identity or visibility mismatch",
    )?;
    in_panel(found)?;
    Ok((found, pid, tid))
}

fn own_pixel(x: i32, y: i32, hwnd: u64, panel: u64, tooltip: bool) -> bool {
    // Transparent tracking tips can hit-test through to a known, colored
    // fixture backdrop. An unrelated HWND is never a permitted point.
    // SAFETY: read-only handle query; do not read titles of unrelated windows.
    let h = unsafe { WindowFromPoint(POINT { x, y }) } as usize as u64;
    h == hwnd || (tooltip && h == panel)
}

struct ScreenDc(usize);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if self.0 != 0 {
            win32::release_dc(0, self.0);
        }
    }
}

fn contrast_pixels(
    bounds: win32::WinRect,
    widget: u64,
    panel: u64,
    tooltip: bool,
) -> Result<(usize, usize, usize), String> {
    let dc = ScreenDc(win32::get_dc(0));
    require(dc.0 != 0, "desktop pixel context unavailable")?;
    let mut lumas = [0usize; 256];
    let mut count = 0;
    for y in (bounds.top + 3..bounds.bottom - 3).step_by(2) {
        for x in (bounds.left + 3..bounds.right - 3).step_by(3) {
            require(
                own_pixel(x, y, widget, panel, tooltip),
                "native widget ROI occluded",
            )?;
            // SAFETY: live observer DC; sample one validated fixture point
            // only. No bitmap or unrelated desktop bytes are retained.
            let p = unsafe { GetPixel(dc.0 as _, x, y) };
            require(
                p != u32::MAX && own_pixel(x, y, widget, panel, tooltip),
                "native widget moved or was obscured during pixel read",
            )?;
            let [r, g, b, _] = p.to_le_bytes();
            let gray = (usize::from(r) + usize::from(g) + usize::from(b)) / 3;
            lumas[gray] += 1;
            count += 1;
        }
    }
    let background = lumas.iter().copied().max().unwrap_or_default();
    let contrast = lumas
        .iter()
        .position(|&n| n >= 3)
        .zip(lumas.iter().rposition(|&n| n >= 3))
        .map_or(0, |(a, b)| b - a);
    Ok((count, contrast, count.saturating_sub(background)))
}

fn sample(host: u32, source: u64, panel: u64, aux: u64, op: usize) -> Result<Value, String> {
    let (widget, pid, tid) = control(source, panel, aux, op)?;
    require(
        host != 0 && host != pid && host != std::process::id() && pid != std::process::id(),
        "popup pixel observer is not independent",
    )?;
    let bounds = in_panel(widget)?;
    require(
        root(widget) == widget || op == 2,
        "unexpected native popup root window",
    )?;
    let (count, contrast, outliers) = contrast_pixels(bounds, widget, panel, op == 3)?;
    require(
        control(source, panel, aux, op)? == (widget, pid, tid) && in_panel(widget)? == bounds,
        "native widget moved/replaced during observation",
    )?;
    require(
        count >= 32 && contrast >= 45 && outliers >= 15,
        "no independently visible native widget text/background contrast",
    )?;
    Ok(json!({
        "source":"independent-native-popup-pixels","observer_pid":std::process::id(),
        "host_pid":host,"child_pid":pid,"thread_id":tid,"root":source,"panel":panel,
        "aux":aux,"widget":widget,"class":CLASS[op-1],"op":op,
        "ownership_source": match op {
            1 => "GetGUIThreadInfo:menu-owner", 2 => "GetComboBoxInfo:list",
            _ => "GetWindow:tooltip-owner",
        },
        "rect":[bounds.left,bounds.top,bounds.right,bounds.bottom],
        "pixel_count":count,"contrast":contrast,
        "outliers":outliers,"observed_qpc":qpc()?
    }))
}

pub(super) fn observe(
    host: &OsStr,
    source: &OsStr,
    panel: &OsStr,
    aux: &OsStr,
    op: &OsStr,
) -> Result<(), String> {
    fn n<T: std::str::FromStr>(arg: &OsStr) -> Result<T, String> {
        arg.to_str()
            .ok_or("non-UTF-8 observer arg")?
            .parse()
            .map_err(|_| "invalid observer arg".into())
    }
    println!(
        "{}",
        sample(n(host)?, n(source)?, n(panel)?, n(aux)?, n(op)?)?
    );
    Ok(())
}

fn independent(
    surface: &mut Surface,
    live: &Live,
    panel: u64,
    aux: u64,
    op: usize,
) -> Result<Value, String> {
    let host = std::process::id();
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args([
            "--observe-native-popup",
            &host.to_string(),
            &live.container.to_string(),
            &panel.to_string(),
            &aux.to_string(),
            &op.to_string(),
        ])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let end = Instant::now() + Duration::from_secs(3);
    let status = (|| loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Ok(status);
        }
        if Instant::now() >= end {
            break Err(String::from("popup pixel observer timed out"));
        }
        refresh(surface)?;
        thread::sleep(Duration::from_millis(10));
    })();
    if status.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    require(
        status?.success(),
        "independent popup pixel observer rejected the surface",
    )?;
    let mut data = vec![];
    child
        .stdout
        .take()
        .ok_or("popup observer pipe")?
        .take(4096)
        .read_to_end(&mut data)
        .map_err(|e| e.to_string())?;
    let row: Value = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    require(
        row["observer_pid"] == child.id()
            && row["child_pid"] == live.pid
            && row["root"] == live.container
            && row["panel"] == panel
            && row["op"] == op,
        "wrong independent observer identity",
    )?;
    Ok(row)
}

fn wait_row(
    surface: &mut Surface,
    audio: &DeviceArm,
    log: &Path,
    seq: u32,
    phase: &str,
) -> Result<Value, String> {
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        require(
            win32::pump_messages() && !audio.is_finished(),
            "test window or callback stopped",
        )?;
        // Reader may intersect the single append system call; never accept a
        // malformed ledger, but allow an in-flight append to finish.
        if let Ok(rows) = read_child_rows(log) {
            for row in rows {
                if row["seq"] == seq {
                    require(row["phase"] != "error", "native popup fixture failed")?;
                    if row["phase"] == phase {
                        return Ok(row);
                    }
                    require(
                        !matches!(row["phase"].as_str(), Some("commit" | "cancel" | "dismiss")),
                        "unexpected or premature native terminal outcome",
                    )?;
                }
            }
        }
        refresh(surface)?;
        thread::sleep(Duration::from_millis(16));
    }
    Err(format!("fixture popup {seq} did not reach {phase}"))
}

fn observed_input(
    surface: &mut Surface,
    msg: u32,
    after: i64,
    hover: Option<bool>,
) -> Result<Event, String> {
    let end = Instant::now() + WAIT;
    loop {
        let event = next(surface, end)?;
        if event.msg == msg
            && event.qpc >= after
            && hover.is_none_or(|right| {
                if right {
                    event.xy.0 >= 375
                } else {
                    event.xy.0 <= 210
                }
            })
        {
            return Ok(event);
        }
        require(event.msg == WM_MOUSEMOVE, "unexpected injected popup input")?;
    }
}

fn click_fraction(
    hwnd: u64,
    x_num: i32,
    x_den: i32,
    y_num: i32,
    y_den: i32,
    button: win32::MouseButton,
) -> Result<(), String> {
    let rect = win32::client_rect(hwnd)?;
    let at = (rect.width() * x_num / x_den, rect.height() * y_num / y_den);
    inject_window_down(hwnd, at, button)?;
    inject_button(button, false)
}

fn press_escape(hwnd: u64) -> Result<(), String> {
    inject_window_key(hwnd, 0x1b, true)?;
    inject_window_key(hwnd, 0x1b, false)
}

fn relay(
    host: &mut PluginHost,
    live: &Live,
    surface: &Surface,
    hint: (usize, usize),
    event: Event,
) -> Result<Value, String> {
    let (cx, cy) = point(surface, live, event.xy, hint)?;
    let (kind, wp) = match event.msg {
        WM_RBUTTONDOWN => (GuiPointerKind::ButtonDown(GuiPointerButton::Right), 2),
        WM_RBUTTONUP => (GuiPointerKind::ButtonUp(GuiPointerButton::Right), 0),
        WM_LBUTTONDOWN => (GuiPointerKind::ButtonDown(GuiPointerButton::Left), 1),
        WM_LBUTTONUP => (GuiPointerKind::ButtonUp(GuiPointerButton::Left), 0),
        WM_MOUSEMOVE => (GuiPointerKind::Move, 0),
        _ => return Err("unexpected injected popup message".into()),
    };
    let e = win32::client_screen_rect(live.editor)?;
    let child = win32::screen_to_client(live.container, e.left, e.top).ok_or("source offset")?;
    let x = u16::try_from(cx - child.0).map_err(|_| "source x")?;
    let y = u16::try_from(cy - child.1).map_err(|_| "source y")?;
    host.execute(HostCommand::SendGuiPointer {
        handle: live.handle,
        event: GuiPointerEvent {
            kind,
            x: f64::from(cx),
            y: f64::from(cy),
            modifiers: GuiModifiers::NONE,
        },
    })
    .map_err(|e| format!("popup fixture L1 relay: {e:?}"))?;
    let (input_origin, hardware) = input_source(event);
    Ok(json!({
        "hardware":hardware,"input_origin":input_origin,"origin_id":event.origin_id,
        "device_type":event.device_type,"qpc":event.qpc,"wm":event.msg,
        "child_x":x,"child_y":y,"wp":format!("0x{wp:08x}"),
        "lp":format!("0x{:08x}",u32::from(x) | (u32::from(y) << 16))
    }))
}

struct Trial<'a> {
    host: &'a mut PluginHost,
    live: &'a Live,
    surface: &'a mut Surface,
    audio: &'a DeviceArm,
    rec: &'a mut Recorder,
    out: &'a Path,
    token: super::Token,
    hint: (usize, usize),
}

impl Trial<'_> {
    fn step(
        &mut self,
        seq: u32,
        op: usize,
        phase: &str,
        expected: i32,
        terminal_prompt: &str,
    ) -> Result<(), String> {
        let log = self.out.join("native-popup.jsonl");
        let mut opening = Vec::new();
        let raw = self.out.join("child-input.jsonl");
        let raw_offset = read_child_rows(&raw)?.len();
        if op == 3 {
            // No buttons. Only the right-half hover is forwarded; movement
            // until the independent observation is not relayed.
            title(
                self.surface,
                "TOOLTIP: inject move to right quarter of Dock and stop",
            )?;
            self.surface.dock.shared.input.replace(Some(Input {
                popup_kind: PopupInput::Hover,
                ..Default::default()
            }));
            let dock_rect = win32::client_rect(self.surface.dock.hwnd())?;
            let at = (dock_rect.width() * 3 / 4, dock_rect.height() / 2);
            let after = qpc()?;
            inject_window_move(self.surface.dock.hwnd(), at)?;
            let event = observed_input(self.surface, WM_MOUSEMOVE, after, Some(true))?;
            opening.push(relay(self.host, self.live, self.surface, self.hint, event)?);
            self.surface.dock.shared.input.take();
        } else {
            let msg = if op == 1 { "RIGHT" } else { "LEFT" };
            title(
                self.surface,
                &format!("{seq}/5 inject {msg} click on Dock center"),
            )?;
            self.surface.dock.shared.input.replace(Some(Input {
                popup_kind: PopupInput::Buttons,
                ..Default::default()
            }));
            let center = window_center(self.surface.dock.hwnd())?;
            let button = if op == 1 {
                win32::MouseButton::Right
            } else {
                win32::MouseButton::Left
            };
            let after = qpc()?;
            inject_window_down(self.surface.dock.hwnd(), center, button)?;
            let down = observed_input(
                self.surface,
                if op == 1 {
                    WM_RBUTTONDOWN
                } else {
                    WM_LBUTTONDOWN
                },
                after,
                None,
            )?;
            inject_button(button, false)?;
            let up = observed_input(
                self.surface,
                if op == 1 { WM_RBUTTONUP } else { WM_LBUTTONUP },
                down.qpc + 1,
                None,
            )?;
            require(
                unsafe { AllowSetForegroundWindow(self.live.pid) } != 0,
                "Windows did not authorize the fixture's native sidecar focus",
            )?;
            opening.push(relay(self.host, self.live, self.surface, self.hint, down)?);
            opening.push(relay(self.host, self.live, self.surface, self.hint, up)?);
            self.surface.dock.shared.input.take();
        }
        let ready = wait_row(self.surface, self.audio, &log, seq, "ready")?;
        let panel = ready["panel"].as_u64().ok_or("no sidecar window")?;
        let aux = ready["aux"].as_u64().ok_or("no widget fixture identity")?;
        let combo_open = if op == 2 {
            title(
                self.surface,
                "Inject click on the RIGHT-HAND ComboBox down-arrow; wait before selecting",
            )?;
            let combo_rect = win32::client_rect(aux)?;
            inject_window_down(aux, (combo_rect.width() - 12, 8), win32::MouseButton::Left)?;
            inject_button(win32::MouseButton::Left, false)?;
            let open = wait_row(self.surface, self.audio, &log, seq, "open")?;
            require(
                open["panel"] == panel && open["aux"] == aux,
                "dropdown identity changed",
            )?;
            Some(open)
        } else if op == 3 {
            let open = wait_row(self.surface, self.audio, &log, seq, "open")?;
            require(
                open["panel"] == panel && open["aux"] == aux,
                "tooltip identity changed",
            )?;
            Some(open)
        } else {
            None
        };
        let end = Instant::now() + WAIT;
        while control(self.live.container, panel, aux, op).is_err() {
            require(
                Instant::now() < end && win32::pump_messages() && !self.audio.is_finished(),
                "timed out waiting for expected child-owned native popup",
            )?;
            refresh(self.surface)?;
            thread::sleep(Duration::from_millis(16));
        }
        // Allow system popup animation to settle before reading the actual
        // screen. This is not a popup latency threshold.
        super::settle(160);
        let seen = independent(self.surface, self.live, panel, aux, op)?;
        title(self.surface, terminal_prompt)?;
        match (op, phase) {
            (1, "commit") => click_fraction(
                control(self.live.container, panel, aux, op)?.0,
                1,
                2,
                1,
                4,
                win32::MouseButton::Left,
            )?,
            (1, "cancel") => press_escape(panel)?,
            (2, "commit") => click_fraction(
                control(self.live.container, panel, aux, op)?.0,
                1,
                2,
                3,
                4,
                win32::MouseButton::Left,
            )?,
            (2, "cancel") => {
                let list = control(self.live.container, panel, aux, op)?.0;
                let rect = win32::client_rect(list)?;
                inject_window_move(list, (rect.width() / 2, rect.height() / 4))?;
                press_escape(panel)?;
            }
            _ => {}
        }
        if op == 3 {
            require(
                win32::foreground_window() == self.surface.dock.hwnd(),
                "tooltip stole focus",
            )?;
            self.surface.dock.shared.input.replace(Some(Input {
                popup_kind: PopupInput::Hover,
                ..Default::default()
            }));
            let dock_rect = win32::client_rect(self.surface.dock.hwnd())?;
            let at = (dock_rect.width() / 4, dock_rect.height() / 2);
            let after = qpc()?;
            inject_window_move(self.surface.dock.hwnd(), at)?;
            let event = observed_input(self.surface, WM_MOUSEMOVE, after, Some(false))?;
            opening.push(relay(self.host, self.live, self.surface, self.hint, event)?);
            self.surface.dock.shared.input.take();
        }
        let terminal = wait_row(self.surface, self.audio, &log, seq, phase)?;
        let widget = seen["widget"]
            .as_u64()
            .ok_or("no independent widget HWND")?;
        let gone = crate::c2_poc::poll_until(
            Duration::from_millis(1200),
            Duration::from_millis(15),
            || {
                (!win32::is_window(panel)
                    && !win32::is_window(widget)
                    && (aux == 0 || !win32::is_window(aux)))
                .then_some(())
            },
        )
        .is_some();
        require(
            terminal["op"] == op
                && terminal["panel"] == panel
                && terminal["aux"] == aux
                && terminal["value"] == expected
                && gone,
            "native result wrong or sidecar/control survived",
        )?;
        let mut raw_receipts = Vec::new();
        let input = read_child_rows(&raw)?;
        let mut previous = raw_offset;
        for edge in &opening {
            let id = format!(
                "0x{:04x}",
                edge["wm"].as_u64().ok_or("missing Win32 message")?
            );
            let (offset, row) = input
                .iter()
                .enumerate()
                .skip(previous)
                .find(|(_, r)| {
                    r["hwnd"] == self.live.editor
                        && r["msg_id"] == id
                        && r["lp"] == edge["lp"]
                        && r["wp"] == edge["wp"]
                })
                .ok_or("mapped child-side WM receipt missing")?;
            previous = offset + 1;
            raw_receipts.push(row.clone());
        }
        // Return focus by injected input with relay OFF; this cannot be
        // mistaken for production automatic focus restoration.
        title(
            self.surface,
            "Return focus: inject LEFT click on Dock center",
        )?;
        self.surface
            .dock
            .shared
            .input
            .replace(Some(Input::default()));
        let center = window_center(self.surface.dock.hwnd())?;
        let after = qpc()?;
        inject_window_down(self.surface.dock.hwnd(), center, win32::MouseButton::Left)?;
        let down = observed_input(self.surface, WM_LBUTTONDOWN, after, None)?;
        inject_button(win32::MouseButton::Left, false)?;
        let up = observed_input(self.surface, WM_LBUTTONUP, down.qpc + 1, None)?;
        self.surface.dock.shared.input.take();
        require(
            win32::foreground_window() == self.surface.dock.hwnd()
                && win32::get_focus() == self.surface.dock.hwnd(),
            "injected click did not regain Dock focus",
        )?;
        let expected_event = self.token.event + if op == 2 { 2 } else { 0 };
        let expected_kind = if op == 2 { 3 } else { self.token.kind };
        let (token, hint, display) = receipt(
            self.surface,
            self.live,
            qpc()?,
            expected_event,
            expected_kind,
        )?;
        require(
            token.generation == self.token.generation && token.seq > self.token.seq,
            "Dock route lost after popup",
        )?;
        self.token = token;
        self.hint = hint;
        self.rec.row_json(
            "VST3",
            &format!("native-popup-{seq}"),
            "Required",
            "Pass",
            Some("Attached"),
            json!({"op":op,"seq":seq,"ready":ready,"open":combo_open,"terminal":terminal,
                "opening_and_hover_edges":opening,"raw_child":raw_receipts,"surface":seen,
                "destroyed":true,"focus_return_input_qpc":[down.qpc,up.qpc],
                "focus_return_hardware":([down,up].map(|e| input_source(e).1)),
                "focus_return_input_origin":([down,up].map(|e| input_source(e).0)),
                "focus_return_origin_id":([down,up].map(|e| e.origin_id)),
                "focus_return_device_type":([down,up].map(|e| e.device_type)),
                "foreground":self.surface.dock.hwnd(),"editor":self.live.editor,
                "wgc":token_json(token),"display":display,
                "route_generation":self.surface.frame.route.as_ref().map(crate::dock_routing::Route::generation),
                "popup_composition":"NotRun",
                "native_terminal_input":"injected-os-surface"}),
            "native sidecar controls, not composited auxiliary input",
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
        "native controls require the Floating-only test fixture",
    )?;
    let mut surface = open_surface(live)?;
    title(
        &surface,
        "Native popup diagnostics: injected input in progress",
    )?;
    let endpoint = host
        .prepare_endpoint(
            live.handle,
            EndpointBounds {
                max_frames: super::BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("popup control audio endpoint: {e:?}"))?;
    let audio = DeviceArm::start_for_popups(endpoint, out.join("audio.jsonl"))?;
    let did = (|| {
        let (token, hint, display) = receipt(&mut surface, live, qpc()?, 0, 0)?;
        rec.row_json(
            "VST3",
            "native-popup-start",
            "Required",
            "Pass",
            Some("Attached"),
            json!({"pid":live.pid,"root":live.container,"editor":live.editor,
                "device_xrun":"NotRun","wgc":token_json(token),"display":display,
                "route_generation":surface.frame.route.as_ref().map(crate::dock_routing::Route::generation)}),
            "same L1 instance, separate injected native sidecar",
        );
        let mut t = Trial {
            host,
            live,
            surface: &mut surface,
            audio: &audio,
            rec,
            out,
            token,
            hint,
        };
        t.step(
            1,
            1,
            "commit",
            41,
            "Inject click on Commit A in RIGHT-HAND native context menu",
        )?;
        t.step(
            2,
            1,
            "cancel",
            41,
            "Inject Escape once to cancel RIGHT-HAND native context menu",
        )?;
        t.step(
            3,
            2,
            "commit",
            1,
            "Inject click on Beta in RIGHT-HAND native dropdown",
        )?;
        t.step(
            4,
            2,
            "cancel",
            1,
            "Inject hover over Alpha without clicking, then Escape to cancel",
        )?;
        t.step(
            5,
            3,
            "dismiss",
            0,
            "Tooltip observed: inject move to LEFT quarter of Dock without clicking",
        )?;
        require(
            !audio.is_finished(),
            "audio callback stopped before terminal observation",
        )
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
        "raw callback receipts audited independently; no device xrun claim",
    );
    did?;
    closed
}
