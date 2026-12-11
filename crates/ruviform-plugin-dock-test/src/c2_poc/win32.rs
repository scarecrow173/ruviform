//! Query/mutation Win32 window helpers for the RF#1242 C2 Phase 1
//! capture `PoC` (`plugin-dock-c2-poc` bin — feature `c2-poc`).
//!
//! Integer-cast boundaries are inherent to the `u64`-narrowed-handle
//! convention (same as the sibling `os*` probes): sign/truncation/
//! precision lints are expected at module scope rather than waived
//! per call site.
//!
//! Same boundary convention as the sibling `ospix`/`osmut` modules:
//! every value crossing this module's boundary is a plain integer or
//! string — no Win32 type reaches the caller. The module covers the
//! window-enumeration, geometry, style, monitor/DPI, and bounded
//! mutation surface the C1.x cases need that `ospix`/`osmut` do not
//! already expose (they stay read-mostly; concealment mutations here
//! are explicit case steps, always recorded).
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![cfg(windows)]
#![expect(unsafe_code)]
#![expect(clippy::cast_sign_loss)]
#![expect(clippy::cast_possible_truncation)]
#![expect(clippy::cast_possible_wrap)]

use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, UpdateWindow,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumChildWindows, EnumWindows,
    GetClassNameW, GetClientRect, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
    MONITORINFOF_PRIMARY, PeekMessageW, PostThreadMessageW, RegisterClassW, SW_HIDE, SW_MINIMIZE,
    SW_RESTORE, SW_SHOW, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_QUIT,
    WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows_sys::core::BOOL;

/// `SetWindowPos` flags used by the concealment/placement steps.
pub(crate) const SWP_NOSIZE: u32 = 0x0001;
pub(crate) const SWP_NOMOVE: u32 = 0x0002;
pub(crate) const SWP_NOZORDER: u32 = 0x0004;
pub(crate) const SWP_NOACTIVATE: u32 = 0x0010;

/// `ShowWindow` command aliases kept local so call sites read as the
/// case vocabulary (`show`/`hide`/`minimize`/`restore`).
pub(crate) const SHOW_SHOW: i32 = SW_SHOW;
pub(crate) const SHOW_HIDE: i32 = SW_HIDE;
pub(crate) const SHOW_MINIMIZE: i32 = SW_MINIMIZE;
pub(crate) const SHOW_RESTORE: i32 = SW_RESTORE;

/// A window rectangle in virtual-screen coordinates (physical px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WinRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WinRect {
    pub(crate) fn width(self) -> i32 {
        self.right - self.left
    }
    pub(crate) fn height(self) -> i32 {
        self.bottom - self.top
    }
}

fn last_error(what: &str) -> String {
    format!("{what}: win32 error {}", unsafe {
        windows_sys::Win32::Foundation::GetLastError()
    })
}

/// `IsWindowVisible` on an opaque handle value.
pub(crate) fn is_visible(hwnd: u64) -> bool {
    unsafe { IsWindowVisible(hwnd as HWND) != 0 }
}

/// `IsIconic` (minimized) on an opaque handle value.
pub(crate) fn is_iconic(hwnd: u64) -> bool {
    unsafe { IsIconic(hwnd as HWND) != 0 }
}

/// `IsWindow` — handle liveness. Distinguishes "window destroyed"
/// (foreign-process container torn down mid-lane) from "query
/// failed on a live window" — the C1.7 DPI/monitor reads need it
/// to attribute a null/0 result honestly.
pub(crate) fn is_window(hwnd: u64) -> bool {
    unsafe { IsWindow(hwnd as HWND) != 0 }
}

/// `GetWindowRect` mapped to [`WinRect`].
pub(crate) fn window_rect(hwnd: u64) -> Result<WinRect, String> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out-param; `hwnd` is an opaque handle.
    if unsafe { GetWindowRect(hwnd as HWND, &raw mut rect) } == 0 {
        return Err(last_error("GetWindowRect"));
    }
    Ok(WinRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// `GetClientRect` mapped to [`WinRect`] (client-relative origin).
pub(crate) fn client_rect(hwnd: u64) -> Result<WinRect, String> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a valid out-param; `hwnd` is an opaque handle.
    if unsafe { GetClientRect(hwnd as HWND, &raw mut rect) } == 0 {
        return Err(last_error("GetClientRect"));
    }
    Ok(WinRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    })
}

/// Wide window text (`GetWindowTextW`).
pub(crate) fn window_text(hwnd: u64) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd as HWND) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    // SAFETY: `buf` holds `len + 1` u16s — the documented capacity
    // `GetWindowTextLengthW` sized it for plus the terminator.
    let n = unsafe { GetWindowTextW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

/// `GetWindowLongPtrW` reads — `GWL_STYLE`/`GWL_EXSTYLE` etc.
pub(crate) fn window_long(hwnd: u64, index: i32) -> isize {
    // SAFETY: read-only query on an opaque handle.
    unsafe { GetWindowLongPtrW(hwnd as HWND, index) }
}

/// `SetWindowLongPtrW` on an opaque handle — returns the previous
/// value, or `Err` with the Win32 error when the call fails
/// (cross-process style writes are the case this probes).
pub(crate) fn set_window_long(hwnd: u64, index: i32, value: isize) -> Result<isize, String> {
    // SAFETY: `hwnd` is an opaque handle; `index`/`value` are the
    // caller's explicit style/owner slot.
    let prev = unsafe { SetWindowLongPtrW(hwnd as HWND, index, value) };
    if prev == 0 && unsafe { windows_sys::Win32::Foundation::GetLastError() } != 0 {
        return Err(last_error("SetWindowLongPtrW"));
    }
    Ok(prev)
}

/// `ShowWindow` command on an opaque handle.
pub(crate) fn show_window(hwnd: u64, cmd: i32) -> bool {
    // SAFETY: bounded window-state command on an opaque handle.
    unsafe { ShowWindow(hwnd as HWND, cmd) != 0 }
}

/// `SetWindowPos` on an opaque handle — position/size/z-order with
/// the caller's explicit flags; `after` is the z-order anchor
/// (`HWND_BOTTOM` = 1, `HWND_TOP` = 0, or an opaque HWND).
pub(crate) fn set_window_pos(
    hwnd: u64,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    flags: u32,
    after: u64,
) -> Result<(), String> {
    // SAFETY: bounded placement mutation on an opaque handle; `after`
    // is an opaque z-order anchor.
    if unsafe { SetWindowPos(hwnd as HWND, after as HWND, x, y, cx, cy, flags) } == 0 {
        return Err(last_error("SetWindowPos"));
    }
    Ok(())
}

/// `GetClientRect` + `ClientToScreen` — the client area's rect in
/// virtual-screen coordinates (the dock surface's screen oracle
/// region).
pub(crate) fn client_screen_rect(hwnd: u64) -> Result<WinRect, String> {
    let client = client_rect(hwnd)?;
    let mut origin = POINT {
        x: client.left,
        y: client.top,
    };
    // SAFETY: `origin` is a valid in/out POINT; `hwnd` is opaque.
    unsafe {
        ClientToScreen(hwnd as HWND, &raw mut origin);
    }
    Ok(WinRect {
        left: origin.x,
        top: origin.y,
        right: origin.x + client.width(),
        bottom: origin.y + client.height(),
    })
}

/// `InvalidateRect` + `UpdateWindow` — schedules and immediately
/// dispatches a `WM_PAINT` on the calling thread's windows.
pub(crate) fn invalidate_now(hwnd: u64) {
    // SAFETY: full-client invalidation on an opaque handle; null
    // rect + erase=TRUE is the whole-client contract.
    unsafe {
        let _ = InvalidateRect(hwnd as HWND, ptr::null(), 1);
        let _ = UpdateWindow(hwnd as HWND);
    }
}

/// `RedrawWindow(hwnd, NULL, NULL,
/// RDW_INVALIDATE|RDW_ERASE|RDW_ALLCHILDREN|RDW_UPDATENOW)` — the
/// controlled repaint trigger: forces `WM_PAINT`/`WM_ERASEBKGND`
/// through the target window *and* its descendants (the plugin's
/// editor child lives under the runner's container), synchronously
/// draining the update region. Cross-process safe — the owning
/// thread's message loop performs the actual paint.
pub(crate) fn redraw_window(hwnd: u64) {
    use windows_sys::Win32::Graphics::Gdi::{
        RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
    };
    // SAFETY: null update-rect/region = whole window; the flags are
    // the documented invalidate+erase+children+update-now contract.
    unsafe {
        let _ = RedrawWindow(
            hwnd as HWND,
            ptr::null(),
            ptr::null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW,
        );
    }
}

/// `MonitorFromWindow` + `GetMonitorInfoW` — the monitor a window
/// currently sits on (rect + primary flag).
pub(crate) fn window_monitor(hwnd: u64) -> Option<(WinRect, bool)> {
    // SAFETY: read-only monitor query on an opaque handle.
    let mon = unsafe { MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST) };
    if mon.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).ok()?,
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a valid out-param sized by `cbSize`.
    if unsafe { GetMonitorInfoW(mon, &raw mut info) } == 0 {
        return None;
    }
    let r = info.rcMonitor;
    Some((
        WinRect {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        },
        info.dwFlags & MONITORINFOF_PRIMARY != 0,
    ))
}

/// `GetDpiForWindow` — the DPI the window is currently scaled at.
/// Returns 0 on failure (e.g. a stale or foreign-process handle
/// mid-transition); callers that need a stable value cross-check
/// with [`monitor_dpi_for_window`].
pub(crate) fn dpi_for_window(hwnd: u64) -> u32 {
    // SAFETY: read-only DPI query on an opaque handle.
    unsafe { GetDpiForWindow(hwnd as HWND) }
}

/// `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` on the monitor `hwnd` sits
/// on — the monitor-side DPI fact, independent of the window's own
/// DPI-awareness context. `Err` carries which leg failed so evidence
/// rows can record the reason instead of a bare null.
pub(crate) fn monitor_dpi_for_window(hwnd: u64) -> Result<u32, String> {
    // SAFETY: read-only monitor + DPI queries on opaque handles;
    // `x`/`y` are valid out-params for the call's duration.
    let mon = unsafe { MonitorFromWindow(hwnd as HWND, MONITOR_DEFAULTTONEAREST) };
    if mon.is_null() {
        return Err(last_error("MonitorFromWindow"));
    }
    let (mut x, mut y) = (0u32, 0u32);
    let hr = unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &raw mut x, &raw mut y) };
    if hr < 0 {
        return Err(format!("GetDpiForMonitor failed: hr={hr:#x}"));
    }
    Ok(x)
}

/// Every top-level window handle on this desktop (`EnumWindows`).
pub(crate) fn enum_windows() -> Vec<u64> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `&mut Vec<isize>` the caller passed and
        // that outlives the enumeration.
        let out = unsafe { &mut *(lp as *mut Vec<isize>) };
        out.push(hwnd as isize);
        1
    }
    let mut out: Vec<isize> = Vec::new();
    // SAFETY: `cb` appends to `out` which outlives the call; the
    // LPARAM round-trips the pointer as `isize`.
    unsafe {
        EnumWindows(Some(cb), &raw mut out as LPARAM);
    }
    out.into_iter().map(|h| h as u64).collect()
}

/// Every child window of `parent` (`EnumChildWindows`).
pub(crate) fn enum_children(parent: u64) -> Vec<u64> {
    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: same pointer-lifetime contract as `enum_windows`.
        let out = unsafe { &mut *(lp as *mut Vec<isize>) };
        out.push(hwnd as isize);
        1
    }
    let mut out: Vec<isize> = Vec::new();
    // SAFETY: same pointer-lifetime contract as `enum_windows`.
    unsafe {
        EnumChildWindows(parent as HWND, Some(cb), &raw mut out as LPARAM);
    }
    out.into_iter().map(|h| h as u64).collect()
}

/// Class-name equality without allocating the wide string twice.
fn class_name_eq(hwnd: u64, needle: &[u16]) -> bool {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a valid writable out-buffer; `hwnd` opaque.
    let n = unsafe { GetClassNameW(hwnd as HWND, buf.as_mut_ptr(), buf.len() as i32) };
    n > 0 && buf[..n as usize] == *needle
}

/// Every top-level window whose class name equals `class`.
pub(crate) fn find_all_by_class(class: &str) -> Vec<u64> {
    let needle = class.encode_utf16().collect::<Vec<u16>>();
    enum_windows()
        .into_iter()
        .filter(|&hwnd| class_name_eq(hwnd, &needle))
        .collect()
}

/// First top-level window whose class name equals `class`.
pub(crate) fn find_window_by_class(class: &str) -> Option<u64> {
    find_all_by_class(class).into_iter().next()
}

/// First descendant of `parent` whose class name equals `class`.
pub(crate) fn find_child_by_class(parent: u64, class: &str) -> Option<u64> {
    let needle = class.encode_utf16().collect::<Vec<u16>>();
    enum_children(parent)
        .into_iter()
        .find(|&hwnd| class_name_eq(hwnd, &needle))
}

/// Owning PID of an opaque handle (`GetWindowThreadProcessId`
/// out-param).
pub(crate) fn window_pid(hwnd: u64) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out-param.
    unsafe {
        GetWindowThreadProcessId(hwnd as HWND, &raw mut pid);
    }
    pid
}

/// `WindowFromPoint` → `(hwnd, class, title)` — which window is
/// topmost at a screen point. The occlusion diagnostic: names the
/// window actually covering a measurement rect.
pub(crate) fn window_at_point(x: i32, y: i32) -> Option<(u64, String, String)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::WindowFromPoint;
    // SAFETY: read-only point query; null result maps to None.
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    if hwnd.is_null() {
        return None;
    }
    let h = hwnd as u64;
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a valid writable out-buffer.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let class = if n > 0 {
        String::from_utf16_lossy(&buf[..n as usize])
    } else {
        String::new()
    };
    Some((h, class, window_text(h)))
}

/// `PostThreadMessageW(WM_QUIT)` — ends a thread's message loop
/// (the WGC capture thread's exit path).
pub(crate) fn post_quit_to_thread(thread_id: u32) {
    // SAFETY: fire-and-forget quit post to a thread id the caller
    // observed alive; failure is benign (thread already gone).
    unsafe {
        let _ = PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
    }
}

/// Current thread id — recorded by the WGC capture thread so the
/// orchestrator can `PostThreadMessageW(WM_QUIT)` it on teardown.
pub(crate) fn current_thread_id() -> u32 {
    // SAFETY: pure query.
    unsafe { GetCurrentThreadId() }
}

/// All monitors (`EnumDisplayMonitors`) — rect + primary flag.
pub(crate) fn display_monitors() -> Vec<(WinRect, bool)> {
    unsafe extern "system" fn cb(mon: HMONITOR, _hdc: HDC, _rect: *mut RECT, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `&mut Vec<(i32,i32,i32,i32,bool)>` the
        // caller passed and that outlives the enumeration.
        let out = unsafe { &mut *(lp as *mut Vec<(i32, i32, i32, i32, bool)>) };
        let mut info = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
            ..MONITORINFO::default()
        };
        // SAFETY: `info` is a valid out-param sized by `cbSize`.
        if unsafe { GetMonitorInfoW(mon, &raw mut info) } != 0 {
            let r = info.rcMonitor;
            out.push((
                r.left,
                r.top,
                r.right,
                r.bottom,
                info.dwFlags & MONITORINFOF_PRIMARY != 0,
            ));
        }
        1
    }
    let mut out: Vec<(i32, i32, i32, i32, bool)> = Vec::new();
    // SAFETY: `cb` appends to `out` which outlives the call.
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(cb),
            &raw mut out as LPARAM,
        );
    }
    out.into_iter()
        .map(|(l, t, r, b, p)| {
            (
                WinRect {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                p,
            )
        })
        .collect()
}

/// Minimal top-level window creation for the `PoC` dock surface —
/// `CreateWindowExW` + `RegisterClassW` with a caller wndproc. The
/// returned handle is opaque (`u64`); `class` is kept alive for the
/// window's lifetime (Windows does not copy `lpszClassName`).
pub(crate) struct DockWindow {
    pub hwnd: u64,
    _class: Vec<u16>,
}

impl DockWindow {
    /// Registers `class_name` (wide) and creates a visible
    /// `WS_OVERLAPPEDWINDOW` top-level at (`x`,`y`,`w`,`h`). The
    /// wndproc is the caller's `unsafe extern "system" fn`.
    ///
    /// # Safety
    /// `wnd_proc` must be a valid `WNDPROC`-compatible function.
    pub(crate) unsafe fn create(
        class_name: &str,
        title: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        wnd_proc: unsafe extern "system" fn(HWND, u32, usize, isize) -> isize,
    ) -> Result<Self, String> {
        let class: Vec<u16> = class_name
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: unsafe {
                windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(ptr::null())
            },
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        // SAFETY: `wc` is a valid WNDCLASSW; class-name reuse across
        // runs is benign for a test-only lane.
        unsafe {
            let _ = RegisterClassW(&raw const wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                x,
                y,
                w,
                h,
                ptr::null_mut(),
                ptr::null_mut(),
                wc.hInstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(last_error("CreateWindowExW"));
        }
        Ok(Self {
            hwnd: hwnd as u64,
            _class: class,
        })
    }
}

impl Drop for DockWindow {
    fn drop(&mut self) {
        // SAFETY: `hwnd` is our created window; `DestroyWindow` is
        // the paired teardown.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd as HWND);
        }
    }
}

/// Non-blocking message pump — dispatches every queued message once.
/// Returns `false` when `WM_QUIT` was seen.
pub(crate) fn pump_messages() -> bool {
    let mut msg = windows_sys::Win32::UI::WindowsAndMessaging::MSG::default();
    // SAFETY: `msg` is a valid out-param; PM_REMOVE drains the queue.
    while unsafe {
        PeekMessageW(
            &raw mut msg,
            ptr::null_mut(),
            0,
            0,
            windows_sys::Win32::UI::WindowsAndMessaging::PM_REMOVE,
        )
    } != 0
    {
        if msg.message == WM_QUIT {
            return false;
        }
        // SAFETY: `msg` is a fully populated MSG from PeekMessageW.
        unsafe {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
    true
}

/// `DefWindowProcW` forwarder for wndproc tails the dock state does
/// not handle.
pub(crate) unsafe fn def_window_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    // SAFETY: pass-through to the system default handler.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
