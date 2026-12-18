//! Native controls for the opt-in Windows popup diagnostic. These are direct OS
//! windows owned by the same test editor process, never product Dock surfaces.
#![expect(unsafe_code)]
use std::{
    cell::Cell,
    fs::OpenOptions,
    io::Write,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Gdi::{CreateSolidBrush, UpdateWindow},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{
            ICC_WIN95_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TTF_ABSOLUTE,
            TTF_IDISHWND, TTF_TRACK, TTM_ADDTOOLW, TTM_TRACKACTIVATE, TTM_TRACKPOSITION,
            TTS_ALWAYSTIP, TTS_NOANIMATE, TTS_NOFADE, TTS_NOPREFIX, TTTOOLINFOW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CBN_CLOSEUP, CBN_DROPDOWN,
            CBN_SELENDCANCEL, CBN_SELENDOK, CBS_DROPDOWNLIST, CreatePopupMenu, CreateWindowExW,
            DefWindowProcW, DestroyMenu, DestroyWindow, EndMenu, GA_ROOT, GWLP_WNDPROC,
            GetAncestor, KillTimer, MF_STRING, PostMessageW, RegisterClassW, SW_SHOW,
            SW_SHOWNOACTIVATE, SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
            ShowWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP,
            WM_CLOSE, WM_COMMAND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_RBUTTONUP, WM_TIMER,
            WNDCLASSW, WS_BORDER, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_POPUP, WS_TABSTOP, WS_VISIBLE,
        },
    },
};

const TRIGGER: u32 = WM_APP + 117;
const FINISH: u32 = WM_APP + 118;
const TIMER: usize = 1;
const OP_MENU: usize = 1;
const OP_COMBO: usize = 2;
const OP_TOOLTIP: usize = 3;
const CLASS: windows_sys::core::PCWSTR = windows_sys::w!("RuviformTestNativePopupSidecar");
const TITLE: windows_sys::core::PCWSTR = windows_sys::w!("RF1242 native popup fixture");
const TIP: windows_sys::core::PWSTR = windows_sys::w!("RF1242 real tracking tooltip").cast_mut();
const MENU_COMMIT: usize = 41;
const X: i32 = 870;
const Y: i32 = 108;

#[derive(Clone, Copy)]
struct Trial {
    panel: HWND,
    aux: HWND,
    op: usize,
    seq: u32,
    before: isize,
    outcome: Option<bool>,
    window_closed: bool,
    timed_out: bool,
}

thread_local! {
    static ACTIVE: Cell<Option<Trial>> = const { Cell::new(None) };
    static SEQ: Cell<u32> = const { Cell::new(0) };
    static COMBO: Cell<isize> = const { Cell::new(0) };
    static MENU: Cell<isize> = const { Cell::new(0) };
}

fn path() -> Option<&'static str> {
    static LOG: OnceLock<Option<String>> = OnceLock::new();
    LOG.get_or_init(|| {
        (matches!(std::env::current_exe().ok()?.file_stem()?, stem if stem == "ruviform-plugin-test-vst3-l1-runner" || stem == "ruviform-plugin-vst3-artifact-runner"))
            .then(|| std::env::var("RVF_TEST_EDITOR_NATIVE_POPUPS").ok())
            .flatten()
            .filter(|s| !s.is_empty())
    })
    .as_deref()
}

fn row(t: Trial, phase: &str, value: isize) {
    let Some(path) = path() else { return };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let line = format!(
            "{{\"op\":{},\"seq\":{},\"phase\":\"{phase}\",\"panel\":{},\"aux\":{},\"before\":{},\"value\":{value}}}\n",
            t.op, t.seq, t.panel as usize, t.aux as usize, t.before
        );
        let _ = file.write_all(line.as_bytes());
    }
}

fn tooltip_info(panel: HWND) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: u32::try_from(size_of::<TTTOOLINFOW>()).unwrap_or_default(),
        uFlags: TTF_TRACK | TTF_ABSOLUTE | TTF_IDISHWND,
        hwnd: panel,
        uId: panel as usize,
        lpszText: TIP,
        ..Default::default()
    }
}

// Win32 calls below act only on HWNDs created by this test fixture in its own
// message thread. Child IDs, constant strings and structs passed to synchronous
// controls stay live until the API returns.
unsafe extern "system" fn panel_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    let active = ACTIVE.get().filter(|t| t.panel == hwnd);
    if let Some(mut t) = active {
        match msg {
            WM_COMMAND if t.op == OP_COMBO && l.cast_unsigned() == t.aux as usize => {
                let [_, _, lo, hi, ..] = w.to_le_bytes();
                match u32::from(u16::from_le_bytes([lo, hi])) {
                    CBN_DROPDOWN => row(t, "open", t.before),
                    CBN_SELENDOK | CBN_SELENDCANCEL | CBN_CLOSEUP => {
                        if u32::from(u16::from_le_bytes([lo, hi])) == CBN_CLOSEUP {
                            t.window_closed = true;
                        } else {
                            t.outcome =
                                Some(u32::from(u16::from_le_bytes([lo, hi])) == CBN_SELENDOK);
                        }
                        ACTIVE.set(Some(t));
                        if t.window_closed && t.outcome.is_some() {
                            // Do not destroy the ComboBox during its own notification.
                            unsafe { PostMessageW(hwnd, FINISH, 0, 0) };
                        }
                    }
                    _ => (),
                }
            }
            FINISH if t.op == OP_COMBO => {
                let value = unsafe { SendMessageW(t.aux, CB_GETCURSEL, 0, 0) };
                let phase = match t.outcome {
                    Some(true) => {
                        COMBO.set(value);
                        "commit"
                    }
                    Some(false) => "cancel",
                    None => "error",
                };
                finish(t, phase, value);
                return 0;
            }
            WM_TIMER if t.op == OP_MENU && w == TIMER => {
                t.timed_out = true;
                ACTIVE.set(Some(t));
                unsafe {
                    KillTimer(hwnd, TIMER);
                    EndMenu();
                }
                return 0;
            }
            WM_TIMER if t.op == OP_TOOLTIP && w == TIMER => {
                let mut tool = tooltip_info(hwnd);
                // The tool text is static; this local tool description is read
                // synchronously by the common control.
                unsafe {
                    KillTimer(hwnd, TIMER);
                    SendMessageW(t.aux, TTM_TRACKACTIVATE, 1, (&raw mut tool) as isize);
                }
                row(t, "open", 0);
                return 0;
            }
            WM_CLOSE => return 0, // The bounded parent trial owns teardown.
            _ => (),
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn finish(t: Trial, phase: &str, value: isize) {
    // A menu completed its native loop; ComboBox completion was posted out of
    // WM_COMMAND. Destruction is local and the parent observer checks HWND death.
    ACTIVE.set(None);
    unsafe { DestroyWindow(t.panel) };
    row(t, phase, value);
}

fn create_panel(owner: HWND, op: usize) -> HWND {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    // This class's default procedure is permanent user32 code. The temporary
    // DLL subclass is installed on the live HWND only and dies with that HWND.
    unsafe {
        let instance = GetModuleHandleW(null());
        if !*REGISTERED.get_or_init(|| {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: instance,
                hbrBackground: CreateSolidBrush(0x0066_3516),
                lpszClassName: CLASS,
                ..Default::default()
            }) != 0
        }) {
            return null_mut();
        }
        let panel = CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | if op == OP_TOOLTIP {
                    WS_EX_NOACTIVATE
                } else {
                    0
                },
            CLASS,
            TITLE,
            WS_POPUP | WS_BORDER,
            X,
            Y,
            336,
            234,
            owner,
            null_mut(),
            instance,
            null(),
        );
        if !panel.is_null() {
            let _ = SetWindowLongPtrW(
                panel,
                GWLP_WNDPROC,
                (panel_proc as *const () as usize).cast_signed(),
            );
            ShowWindow(
                panel,
                if op == OP_TOOLTIP {
                    SW_SHOWNOACTIVATE
                } else {
                    SW_SHOW
                },
            );
            UpdateWindow(panel);
        }
        panel
    }
}

fn menu(t: Trial) {
    // TrackPopupMenuEx is a native message loop. It must run from the posted
    // private notification, never from within the synchronous L1 input relay.
    unsafe {
        let m = CreatePopupMenu();
        if m.is_null()
            || AppendMenuW(m, MF_STRING, MENU_COMMIT, windows_sys::w!("Commit A")) == 0
            || AppendMenuW(m, MF_STRING, 42, windows_sys::w!("Other item")) == 0
        {
            if !m.is_null() {
                DestroyMenu(m);
            }
            finish(t, "error", -1);
            return;
        }
        // Hard stop: an unattended fixture must not strand a menu loop.
        if SetTimer(t.panel, TIMER, 24_000, None) == 0 {
            DestroyMenu(m);
            finish(t, "error", -1);
            return;
        }
        row(t, "ready", t.before);
        let result = TrackPopupMenuEx(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            X + 35,
            Y + 55,
            t.panel,
            null_mut(),
        );
        KillTimer(t.panel, TIMER);
        DestroyMenu(m);
        if ACTIVE.get().is_none_or(|s| s.timed_out) {
            finish(t, "error", -1);
            return;
        }
        if result != 0 {
            MENU.set(result as isize);
        }
        let phase = if result == 0 { "cancel" } else { "commit" };
        finish(t, phase, MENU.get());
    }
}

fn combo(mut t: Trial) {
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            windows_sys::w!("COMBOBOX"),
            null(),
            WS_CHILD
                | WS_VISIBLE
                | WS_TABSTOP
                | u32::try_from(CBS_DROPDOWNLIST).unwrap_or_default(),
            25,
            34,
            208,
            160,
            t.panel,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if hwnd.is_null()
            || SendMessageW(hwnd, CB_ADDSTRING, 0, windows_sys::w!("Alpha") as isize) != 0
            || SendMessageW(hwnd, CB_ADDSTRING, 0, windows_sys::w!("Beta") as isize) != 1
            || SendMessageW(hwnd, CB_SETCURSEL, t.before.cast_unsigned(), 0) != t.before
        {
            finish(t, "error", -1);
            return;
        }
        t.aux = hwnd;
        ACTIVE.set(Some(t));
        row(t, "ready", t.before);
    }
}

fn tooltip(mut t: Trial) {
    unsafe {
        let classes = INITCOMMONCONTROLSEX {
            dwSize: u32::try_from(size_of::<INITCOMMONCONTROLSEX>()).unwrap_or_default(),
            dwICC: ICC_WIN95_CLASSES,
        };
        if InitCommonControlsEx(&raw const classes) == 0 {
            finish(t, "error", -1);
            return;
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            windows_sys::w!("tooltips_class32"),
            null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOANIMATE | TTS_NOFADE | TTS_NOPREFIX,
            0,
            0,
            0,
            0,
            t.panel,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        let mut tool = tooltip_info(t.panel);
        if hwnd.is_null() || SendMessageW(hwnd, TTM_ADDTOOLW, 0, (&raw mut tool) as isize) == 0 {
            finish(t, "error", -1);
            return;
        }
        t.aux = hwnd;
        ACTIVE.set(Some(t));
        let pos = (Y + 56) * 65_536 + X + 32;
        SendMessageW(
            hwnd,
            TTM_TRACKPOSITION,
            0,
            isize::try_from(pos).unwrap_or_default(),
        );
        if SetTimer(t.panel, TIMER, 350, None) == 0 {
            finish(t, "error", -1);
            return;
        }
        row(t, "ready", 0);
    }
}

pub(super) fn on_editor_message(editor: HWND, msg: u32, l: LPARAM) -> Option<isize> {
    path()?;
    // A posted, private event decouples native modal behavior from L1's
    // SendMessage relay. No keyboard/mouse input is generated by the fixture.
    if msg == TRIGGER {
        let op = l.cast_unsigned();
        let seq = SEQ.get() + 1;
        if ACTIVE.get().is_some() || seq > 5 || !matches!(op, OP_MENU | OP_COMBO | OP_TOOLTIP) {
            return Some(0);
        }
        SEQ.set(seq);
        let owner = unsafe { GetAncestor(editor, GA_ROOT) };
        let panel = create_panel(owner, op);
        let t = Trial {
            panel,
            aux: null_mut(),
            op,
            seq,
            before: match op {
                OP_MENU => MENU.get(),
                OP_COMBO => COMBO.get(),
                _ => 0,
            },
            outcome: None,
            window_closed: false,
            timed_out: false,
        };
        if owner.is_null() || panel.is_null() {
            row(t, "error", -1);
            return Some(0);
        }
        if op != OP_TOOLTIP && unsafe { SetForegroundWindow(panel) } == 0 {
            finish(t, "error", -1);
            return Some(0);
        }
        ACTIVE.set(Some(t));
        match op {
            OP_MENU => menu(t),
            OP_COMBO => combo(t),
            _ => tooltip(t),
        }
        return Some(0);
    }
    if msg == WM_NCDESTROY {
        if let Some(t) = ACTIVE.take() {
            unsafe { DestroyWindow(t.panel) };
        }
        return None;
    }
    let [lo, hi, ..] = l.to_le_bytes();
    let x = i16::from_le_bytes([lo, hi]);
    let action = match (msg, SEQ.get(), ACTIVE.get()) {
        (WM_RBUTTONUP, 0 | 1, None) => OP_MENU,
        (WM_LBUTTONUP, 2 | 3, None) => OP_COMBO,
        (WM_MOUSEMOVE, 4, None) if x >= 350 => OP_TOOLTIP,
        (WM_MOUSEMOVE, 5, Some(t)) if t.op == OP_TOOLTIP && x <= 240 => {
            let mut tool = tooltip_info(t.panel);
            unsafe {
                SendMessageW(t.aux, TTM_TRACKACTIVATE, 0, (&raw mut tool) as isize);
                DestroyWindow(t.aux);
            }
            finish(t, "dismiss", 0);
            return None;
        }
        _ => return None,
    };
    unsafe {
        PostMessageW(
            editor,
            TRIGGER,
            0,
            isize::try_from(action).unwrap_or_default(),
        )
    };
    None
}
