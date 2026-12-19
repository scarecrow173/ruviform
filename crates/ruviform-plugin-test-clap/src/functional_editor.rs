//! Opt-in window-message journal in the dedicated test runners, plus the
//! C5 physical-operation paint/popup receipts behind `c5-fixture`.
#![expect(unsafe_code)]

#[cfg(feature = "c5-fixture")]
use super::display_token::State;
use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicU16, Ordering};
#[cfg(feature = "c5-fixture")]
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
#[cfg(feature = "c5-fixture")]
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, BeginPaint, CreateSolidBrush, DIB_RGB_COLORS, DeleteObject,
    EndPaint, FillRect, GetDC, InvalidateRect, PAINTSTRUCT, ReleaseDC, SetDIBitsToDevice,
};
use windows_sys::Win32::UI::Input::{
    GetCurrentInputMessageSource, IMDT_MOUSE, IMDT_UNAVAILABLE, IMO_HARDWARE, IMO_UNAVAILABLE,
    INPUT_MESSAGE_SOURCE,
    KeyboardAndMouse::{GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, GA_ROOT, GWLP_WNDPROC, GetAncestor, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, SetWindowLongPtrW, WM_ACTIVATE, WM_ACTIVATEAPP, WM_CAPTURECHANGED,
    WM_CHAR, WM_DEADCHAR, WM_IME_CHAR, WM_IME_COMPOSITION, WM_IME_COMPOSITIONFULL, WM_IME_CONTROL,
    WM_IME_ENDCOMPOSITION, WM_IME_KEYDOWN, WM_IME_KEYUP, WM_IME_NOTIFY, WM_IME_REQUEST,
    WM_IME_SELECT, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETFOCUS, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP,
};
#[cfg(feature = "c5-fixture")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetTimer, SetWindowPos, WM_PAINT, WM_TIMER,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(value: *mut i64) -> i32;
}

#[cfg(feature = "c5-fixture")]
const TIMER: usize = 0x1243;
#[cfg(feature = "c5-fixture")]
static BOX: RECT = RECT {
    left: 8,
    top: 8,
    right: 136,
    bottom: 24,
};
static GENERATION: AtomicU16 = AtomicU16::new(0);
thread_local! {
    static TRACK: RefCell<Vec<Editor>> = const { RefCell::new(Vec::new()) };
}

struct Editor {
    window: usize,
    generation: u16,
    #[cfg(feature = "c5-fixture")]
    seq: u32,
    #[cfg(feature = "c5-fixture")]
    kind: u8,
    event: u32,
    log: std::fs::File,
    #[cfg(feature = "c5-fixture")]
    popup: usize,
    /// The active capture-test attempt id, stamped onto every journal
    /// record so the orchestrator can reject foreign contamination
    /// inside the measurement interval. Zero means no test is open.
    attempt: u64,
    /// Sticky journal fault: once a write fails, every later record
    /// carries the flag and the measurement is inconclusive — degraded
    /// journals never silently pass as complete ones.
    fault: bool,
}

/// Capture-test protocol messages (`WM_APP` range), posted by the
/// orchestrator with the attempt id in `wParam`. The editor's own
/// window proc answers them with start/end journal records — proof the
/// editor thread pumped the message — carrying the thread's
/// `GetCapture` observation at that instant.
const CAPTURE_TEST_START_MSG: u32 = 0x8040;
const CAPTURE_TEST_END_MSG: u32 = 0x8041;

/// Test-only IMM32 composition drive trigger (`WM_APP` range), posted
/// by the orchestrator (RF#1794). The editor's own window proc performs
/// the drive on the editor thread itself — the only thread where IMM32
/// composition for this HWND is legal — so the resulting `WM_IME_*`/
/// `WM_CHAR` traffic is the real OS composition pipeline rather than
/// injected window messages.
const IME_DRIVE_MSG: u32 = 0x8042;

/// Test-only TSF focus-context probe trigger (`WM_APP` range), posted
/// by the orchestrator (RF#1803). The probe runs on the editor thread
/// because TSF activation and focus state are thread-affined; it observes
/// whether a focus document manager and context already exist and never
/// creates or associates one.
const TSF_PROBE_MSG: u32 = 0x8043;

fn qpc() -> Option<i64> {
    let mut value = 0;
    // SAFETY: writable local value and no pointer retention.
    (unsafe { QueryPerformanceCounter(&raw mut value) } != 0 && value > 0).then_some(value)
}

pub(super) fn install(hwnd: HWND) -> bool {
    let single = std::env::var_os("RVF_CLAP_FUNCTIONAL_INPUT_LOG");
    let pair = std::env::var_os("RVF_CLAP_PAIR_LOG_DIR");
    let path = match (single, pair) {
        (Some(path), None) => std::path::PathBuf::from(path),
        (None, Some(root)) => {
            std::path::Path::new(&root).join(format!("child-{}.jsonl", std::process::id()))
        }
        (None, None) => return true,
        (Some(_), Some(_)) => return false,
    };
    // The dedicated production runner, the Issue #1732 test-only B0
    // direct-attach copy, and the B0 orchestrator's in-process control arm
    // are the runner identities this journal may install in. Arbitrary
    // hosts loading the cdylib never match.
    if !std::env::current_exe().is_ok_and(|p| {
        let stem = p.file_stem();
        stem == Some(std::ffi::OsStr::new("ruviform-plugin-test-clap-l1-runner"))
            || stem == Some(std::ffi::OsStr::new("ruviform-plugin-clap-artifact-runner"))
            || stem == Some(std::ffi::OsStr::new("plugin-dock-b0-l1-runner"))
            || stem == Some(std::ffi::OsStr::new("plugin-dock-b0-poc"))
    }) {
        return false;
    }
    let Ok(log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return false;
    };
    let Ok(prior) =
        GENERATION.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
    else {
        return false;
    };
    TRACK.with_borrow_mut(|current| {
        if current.iter().any(|editor| editor.window == hwnd as usize) {
            return false;
        }
        // SAFETY: own fresh child, created on this thread; the original
        // WndProc is DefWindowProcW. Only this window is subclassed.
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) } != DefWindowProcW as *const () as isize
            || unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wnd as *const () as isize) } == 0
        {
            return false;
        }
        current.push(Editor {
            window: hwnd as usize,
            generation: prior + 1,
            #[cfg(feature = "c5-fixture")]
            seq: 0,
            #[cfg(feature = "c5-fixture")]
            kind: 0,
            event: 0,
            log,
            #[cfg(feature = "c5-fixture")]
            popup: 0,
            attempt: 0,
            fault: false,
        });
        #[cfg(feature = "c5-fixture")]
        {
            // SAFETY: message timer for the currently owned HWND, no callback.
            if unsafe { SetTimer(hwnd, TIMER, 16, None) } == 0 {
                // SAFETY: this install failure rolls back the subclass it just
                // installed on its own fresh child.
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, DefWindowProcW as *const () as isize)
                };
                current.pop();
                return false;
            }
        }
        true
    })
}

fn capture_identity(editor: &Editor) -> String {
    if editor.attempt == 0 {
        return String::new();
    }
    let pid = std::process::id();
    // SAFETY: returns the identity of the calling fixture thread.
    let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!(
        ",\"capture_pid\":{pid},\"capture_tid\":{tid},\"capture_generation\":{}",
        editor.generation
    )
}

fn record(hwnd: usize, kind: u8, msg: u32, wp: usize, lp: isize) {
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd) else { return; };
        let Some(stamp) = qpc() else { return; };
        let Some(event) = ed.event.checked_add(1) else { return; };
        let pid = std::process::id();
        let mut source = INPUT_MESSAGE_SOURCE::default();
        // SAFETY: ownership was checked above; no raw handles leave the
        // child except its own IDs and one bounded current message record.
        let pointer = matches!(
            msg,
            WM_MOUSEMOVE
                | WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_LBUTTONDBLCLK
                | WM_RBUTTONDOWN
                | WM_RBUTTONUP
                | WM_RBUTTONDBLCLK
                | WM_MBUTTONDOWN
                | WM_MBUTTONUP
                | WM_MBUTTONDBLCLK
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
        );
        let (hardware, origin_id, device_type, root, foreground) = unsafe {
            let root = GetAncestor(hwnd as HWND, GA_ROOT);
            let foreground = GetForegroundWindow();
            let queried = pointer && GetCurrentInputMessageSource(&raw mut source) != 0;
            (
                queried && source.originId == IMO_HARDWARE && source.deviceType == IMDT_MOUSE,
                if queried { source.originId } else { IMO_UNAVAILABLE },
                if queried { source.deviceType } else { IMDT_UNAVAILABLE },
                root as usize,
                if foreground == root { foreground as usize } else { 0 },
            )
        };
        // `GetCapture` is meaningful only on the thread that owns the
        // capture — exactly this thread — so the per-record value is the
        // honest capture owner at the moment the message was dispatched.
        // SAFETY: no arguments; queries this thread's capture state.
        let capture = if pointer { unsafe { GetCapture() as usize } } else { 0 };
        // Pre-write numbering: the sequence is committed before the
        // write, so a failed write leaves a visible gap instead of
        // renumbering later records — the orchestrator's completeness
        // oracle depends on exactly this.
        ed.event = event;
        #[cfg(feature = "c5-fixture")]
        {
            ed.kind = kind;
        }
        let attempt = ed.attempt;
        let fault = ed.fault;
        let identity = capture_identity(ed);
        if writeln!(ed.log, "{{\"pid\":{pid},\"hwnd\":{hwnd},\"generation\":{},\"event\":{event},\"seq\":{event},\"attempt\":{attempt},\"kind\":{kind},\"msg\":{msg},\"wp\":{wp},\"lp\":{},\"qpc\":{stamp},\"hardware\":{hardware},\"origin_id\":{origin_id},\"device_type\":{device_type},\"root\":{root},\"foreground\":{foreground},\"capture\":{capture},\"journal_fault\":{fault}{identity}}}",
            ed.generation, lp.cast_unsigned() & 0xffff_ffff).is_err()
        {
            ed.fault = true;
        }
    });
}

#[cfg(feature = "c5-fixture")]
pub(super) fn control(hwnd: usize, kind: u8) {
    record(hwnd, kind, 0, 0, 0);
}

/// Appends one capture-transition marker line so the orchestrator can
/// sequence the fixture's own `SetCapture`/`ReleaseCapture` against the
/// wire-injected message stream.
fn record_capture_transition(hwnd: usize, event: &str) {
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd) else { return; };
        let Some(stamp) = qpc() else { return; };
        let Some(seq) = ed.event.checked_add(1) else { return; };
        ed.event = seq;
        // SAFETY: no arguments; queries this thread's capture state.
        let capture = unsafe { GetCapture() as usize };
        let pid = std::process::id();
        let attempt = ed.attempt;
        let fault = ed.fault;
        let identity = capture_identity(ed);
        if writeln!(ed.log, "{{\"pid\":{pid},\"hwnd\":{hwnd},\"seq\":{seq},\"attempt\":{attempt},\"capture_event\":\"{event}\",\"capture\":{capture},\"qpc\":{stamp},\"journal_fault\":{fault}{identity}}}").is_err() {
            ed.fault = true;
        }
    });
}

/// Journals one capture-test protocol marker (start/end) inside the
/// editor's window proc — the same-thread confirmation the measurement
/// uses to prove the marker was pumped, with `GetCapture` at that
/// instant. The marker consumes the same pre-write sequence as every
/// other record so the interval stays gap-checkable.
fn record_capture_test_marker(hwnd: usize, phase: &str) {
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd) else { return; };
        let Some(stamp) = qpc() else { return; };
        let Some(seq) = ed.event.checked_add(1) else { return; };
        ed.event = seq;
        // SAFETY: no arguments; queries this thread's capture state.
        let capture = unsafe { GetCapture() as usize };
        let pid = std::process::id();
        let attempt = ed.attempt;
        let fault = ed.fault;
        let identity = capture_identity(ed);
        if writeln!(ed.log, "{{\"pid\":{pid},\"hwnd\":{hwnd},\"seq\":{seq},\"attempt\":{attempt},\"capture_test\":\"{phase}\",\"capture\":{capture},\"qpc\":{stamp},\"journal_fault\":{fault}{identity}}}").is_err() {
            ed.fault = true;
        }
    });
}

/// Probes the TSF focus state of this editor window on its owning
/// thread. The shared test-input crate owns the unsafe COM details;
/// this fixture only writes the facts in journal order. Win32 focus is
/// set inside the shared probe only to reproduce the physical-input
/// prestate and is restored before the record is written.
fn probe_tsf_context(hwnd: HWND, target: HWND) {
    let facts = ruviform_plugin_test_input::probe_window_context(target as u64);
    let facts_json = facts.to_string();
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd as usize) else { return; };
        let Some(stamp) = qpc() else { return; };
        let Some(seq) = ed.event.checked_add(1) else { return; };
        ed.event = seq;
        let pid = std::process::id();
        let attempt = ed.attempt;
        let fault = ed.fault;
        let identity = capture_identity(ed);
        if writeln!(ed.log, "{{\"pid\":{pid},\"hwnd\":{},\"seq\":{seq},\"attempt\":{attempt},\"tsf_probe\":\"complete\",\"target_hwnd\":{},\"tsf\":{facts_json},\"qpc\":{stamp},\"journal_fault\":{fault}{identity}}}", hwnd as usize, target as usize).is_err() {
            ed.fault = true;
        }
    });
}

/// Drives one bounded IMM32 composition (`かな`) on this editor thread
/// for `hwnd` — the fixture half of the RF#1794 IME oracle. Every API
/// outcome is journaled in one `ime_drive` marker record; the
/// composition/commit messages the OS generates are ordinary journal
/// records on the same thread, so the orchestrator can correlate drive
/// success with actual delivery. No composition state is faked:
/// `ImmSetCompositionStringW` either convinces the real active
/// IME/IMM32 layer or fails honestly into the record. The drive
/// mirrors the in-process `os_ime` baseline exactly: `SetFocus`
/// first — composition delivery targets the focused window, so
/// skipping it would measure an artifact — then the open/set/complete
/// sequence. Focus and foreground facts land in the record so the
/// orchestrator can attribute a non-delivery instead of guessing.
fn drive_imm32_composition(hwnd: HWND) {
    use windows_sys::Win32::UI::Input::Ime::{
        CPS_COMPLETE, GCS_COMPSTR, ImmGetContext, ImmNotifyIME, ImmReleaseContext,
        ImmSetCompositionStringW, ImmSetOpenStatus, NI_COMPOSITIONSTR, SCS_SETSTR,
    };
    // SAFETY: every call targets this thread's own editor HWND from
    // inside its own message procedure — exactly the thread-affinity
    // contract IMM32 composition requires. `SetFocus`/`GetFocus` target
    // the same own-thread window; the foreground queries are pure
    // observations. `wide` outlives the call and its byte length
    // follows the `SCS_SETSTR|GCS_COMPSTR` contract; the context is
    // released exactly once.
    let (
        focus_before,
        focus_after,
        foreground,
        foreground_pid,
        context,
        opened,
        composition,
        notified,
        observability,
    ) = unsafe {
        let previous_focus = GetFocus();
        let focus_before = previous_focus == hwnd;
        SetFocus(hwnd);
        let focus_after = GetFocus() == hwnd;
        let foreground = GetForegroundWindow() as usize;
        let mut foreground_pid = 0u32;
        if foreground != 0 {
            GetWindowThreadProcessId(foreground as HWND, &raw mut foreground_pid);
        }
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            if focus_after && !focus_before && !previous_focus.is_null() {
                SetFocus(previous_focus);
            }
            (
                focus_before,
                focus_after,
                foreground,
                foreground_pid,
                false,
                false,
                false,
                false,
                ruviform_plugin_test_input::measure_imm32_observability(hwnd as usize as u64),
            )
        } else {
            let opened = ImmSetOpenStatus(himc, 1) != 0;
            let wide: Vec<u16> = "かな".encode_utf16().collect();
            let len = u32::try_from(wide.len() * 2).unwrap_or(u32::MAX);
            let composition = ImmSetCompositionStringW(
                himc,
                SCS_SETSTR | GCS_COMPSTR,
                wide.as_ptr().cast(),
                len,
                std::ptr::null(),
                0,
            ) != 0;
            let observability =
                ruviform_plugin_test_input::measure_imm32_observability(hwnd as usize as u64);
            let notified = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0) != 0;
            ImmReleaseContext(hwnd, himc);
            // Posted composition/commit records are already addressed
            // to this HWND — delivery no longer depends on focus — so
            // the stolen focus returns to its previous owner now rather
            // than at editor teardown, where the late reactivation churn
            // would land on the host window just before the lane session
            // ends.
            if focus_after && !focus_before && !previous_focus.is_null() {
                SetFocus(previous_focus);
            }
            (
                focus_before,
                focus_after,
                foreground,
                foreground_pid,
                true,
                opened,
                composition,
                notified,
                observability,
            )
        }
    };
    let observability_json = observability.to_string();
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd as usize) else { return; };
        let Some(stamp) = qpc() else { return; };
        let Some(seq) = ed.event.checked_add(1) else { return; };
        ed.event = seq;
        let pid = std::process::id();
        let attempt = ed.attempt;
        let fault = ed.fault;
        let identity = capture_identity(ed);
        if writeln!(ed.log, "{{\"pid\":{pid},\"hwnd\":{},\"seq\":{seq},\"attempt\":{attempt},\"ime_drive\":\"complete\",\"focus_before\":{focus_before},\"focus_after\":{focus_after},\"foreground_hwnd\":{foreground},\"foreground_pid\":{foreground_pid},\"imm_context\":{context},\"open_set\":{opened},\"composition_set\":{composition},\"complete_notified\":{notified},\"ime_observability\":{observability_json},\"qpc\":{stamp},\"journal_fault\":{fault}{identity}}}", hwnd as usize).is_err() {
            ed.fault = true;
        }
    });
}

/// Handles one capture-test protocol message: start opens the attempt
/// (its id lands in `wParam`), end closes it, and both journal the
/// same-thread confirmation. Returns true when the message belonged to
/// the protocol.
fn on_capture_test_message(hwnd: usize, msg: u32, wparam: usize) -> bool {
    let phase = match msg {
        CAPTURE_TEST_START_MSG => "start",
        CAPTURE_TEST_END_MSG => "end",
        _ => return false,
    };
    if msg == CAPTURE_TEST_START_MSG {
        TRACK.with_borrow_mut(|tracked| {
            if let Some(ed) = tracked.iter_mut().find(|e| e.window == hwnd) {
                ed.attempt = wparam as u64;
            }
        });
    }
    record_capture_test_marker(hwnd, phase);
    true
}

#[cfg(feature = "c5-fixture")]
pub(super) fn focus(hwnd: usize) {
    // SAFETY: GetFocus reads this UI thread's queue only.
    if unsafe { GetFocus() } as usize == hwnd {
        record(hwnd, 2, 7, 0, 0);
    }
}

#[cfg(feature = "c5-fixture")]
pub(super) fn prepare_popup(editor: usize, popup: usize) {
    TRACK.with_borrow_mut(|tracked| {
        let Some(ed) = tracked
            .iter_mut()
            .find(|e| e.window == editor && e.popup == 0)
        else {
            return;
        };
        // SAFETY: dedicated non-top-level popup, created/owned on this
        // thread. Confirm the system proc before subclassing.
        unsafe {
            let hwnd = popup as HWND;
            if GetWindowLongPtrW(hwnd, GWLP_WNDPROC) == DefWindowProcW as *const () as isize
                && SetWindowLongPtrW(hwnd, GWLP_WNDPROC, popup_wnd as *const () as isize) != 0
            {
                ed.popup = popup;
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    220,
                    120,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                );
                InvalidateRect(hwnd, std::ptr::null(), 1);
            }
        }
    });
}

#[cfg(feature = "c5-fixture")]
unsafe extern "system" fn popup_wnd(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        // SAFETY: valid synchronous paint scope on the owned CLAP popup.
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &raw mut ps);
            let brush = CreateSolidBrush(0x0000_b8ff); // RGB (255,184,0)
            if !dc.is_null() && !brush.is_null() {
                FillRect(dc, &raw const ps.rcPaint, brush);
            }
            if !brush.is_null() {
                DeleteObject(brush);
            }
            EndPaint(hwnd, &raw const ps);
        }
        return 0;
    } else if msg == WM_NCDESTROY {
        TRACK.with_borrow_mut(|tracked| {
            for editor in tracked.iter_mut() {
                if editor.popup == hwnd as usize {
                    editor.popup = 0;
                }
            }
        });
        // SAFETY: the fixture owns this HWND on this thread.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, DefWindowProcW as *const () as isize) };
    }
    // SAFETY: the system supplied the message and argument lifetimes.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe extern "system" fn wnd(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE
        | WM_SETFOCUS
        | WM_KILLFOCUS
        | WM_ACTIVATEAPP
        | WM_KEYDOWN
        | WM_KEYUP
        | WM_CHAR
        | WM_DEADCHAR
        | WM_SYSKEYDOWN
        | WM_SYSKEYUP
        | WM_SYSCHAR
        | WM_SYSDEADCHAR
        | WM_IME_STARTCOMPOSITION
        | WM_IME_ENDCOMPOSITION
        | WM_IME_COMPOSITION
        | WM_IME_SETCONTEXT
        | WM_IME_NOTIFY
        | WM_IME_CONTROL
        | WM_IME_COMPOSITIONFULL
        | WM_IME_SELECT
        | WM_IME_CHAR
        | WM_IME_REQUEST
        | WM_IME_KEYDOWN
        | WM_IME_KEYUP => {
            record(hwnd as usize, 3, msg, wp, lp);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONUP
        | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MBUTTONDBLCLK | WM_MOUSEWHEEL
        | WM_MOUSEHWHEEL | WM_MOUSEMOVE => {
            record(hwnd as usize, 3, msg, wp, lp);
            // Plugin-owned mouse capture, the same pattern a real editor
            // uses to keep a drag alive outside its client bounds:
            // capture on left button down, release on up. A missing
            // out-of-bounds delivery with capture held proves the
            // delivery path is capture-blind rather than proving that
            // nobody captured.
            if msg == WM_LBUTTONDOWN {
                // SAFETY: `hwnd` is this thread's own live editor window.
                unsafe { SetCapture(hwnd) };
                record_capture_transition(hwnd as usize, "set");
            } else if msg == WM_LBUTTONUP {
                // SAFETY: releasing this thread's own capture is always safe.
                unsafe { ReleaseCapture() };
                record_capture_transition(hwnd as usize, "release");
            }
        }
        WM_CAPTURECHANGED => record(hwnd as usize, 3, msg, wp, lp),
        CAPTURE_TEST_START_MSG | CAPTURE_TEST_END_MSG => {
            on_capture_test_message(hwnd as usize, msg, wp);
            return 0;
        }
        IME_DRIVE_MSG => {
            drive_imm32_composition(hwnd);
            return 0;
        }
        TSF_PROBE_MSG => {
            probe_tsf_context(hwnd, if lp == 0 { hwnd } else { lp as HWND });
            return 0;
        }
        #[cfg(feature = "c5-fixture")]
        WM_TIMER if wp == TIMER => {
            // SAFETY: valid HWND and static local-region rectangle.
            unsafe { InvalidateRect(hwnd, &raw const BOX, 0) };
            return 0;
        }
        WM_NCDESTROY => {
            // SAFETY: return this window to the system proc before releasing
            // fixture state. No persistent class callback in the DLL.
            unsafe {
                #[cfg(feature = "c5-fixture")]
                KillTimer(hwnd, TIMER);
                SetWindowLongPtrW(hwnd, GWLP_WNDPROC, DefWindowProcW as *const () as isize);
            }
            TRACK.with_borrow_mut(|tracked| {
                if let Some(index) = tracked
                    .iter()
                    .position(|editor| editor.window == hwnd as usize)
                {
                    tracked.remove(index);
                }
            });
        }
        #[cfg(feature = "c5-fixture")]
        WM_PAINT => {
            let state = TRACK.with_borrow_mut(|tracked| {
                let editor = tracked
                    .iter_mut()
                    .find(|editor| editor.window == hwnd as usize)?;
                editor.seq = editor.seq.checked_add(1)?;
                Some(State {
                    window: editor.window,
                    generation: editor.generation,
                    seq: editor.seq,
                    kind: editor.kind,
                    event: editor.event,
                })
            });
            // SAFETY: release the ordinary paint region (solid class brush)
            // before drawing the optical patch. Neither DC is retained.
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &raw mut ps);
                EndPaint(hwnd, &raw const ps);
            }
            if let Some(state) = state {
                paint(hwnd, state);
            }
            return 0;
        }
        _ => {}
    }
    // SAFETY: same window and untouched system message arguments.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

#[cfg(feature = "c5-fixture")]
fn paint(hwnd: HWND, state: State) {
    let Some(stamp) = qpc() else {
        return;
    };
    let pixels = state.pixels(std::process::id(), stamp);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or_default(),
            biWidth: 128,
            biHeight: -16,
            biPlanes: 1,
            biBitCount: 32,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: complete top-down pixels and BITMAPINFO stay valid for
    // this synchronous call. Release the DC exactly once.
    unsafe {
        let dc = GetDC(hwnd);
        if !dc.is_null() {
            SetDIBitsToDevice(
                dc,
                BOX.left,
                BOX.top,
                128,
                16,
                0,
                0,
                0,
                16,
                pixels.as_ptr().cast(),
                &raw const info,
                DIB_RGB_COLORS,
            );
            ReleaseDC(hwnd, dc);
        }
    }
}
