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
    GetClassNameW, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, MONITORINFOF_PRIMARY, PeekMessageW, PostThreadMessageW, RegisterClassW,
    SMTO_ABORTIFHUNG, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SendMessageTimeoutW, SetParent,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_NULL, WM_QUIT, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};
use windows_sys::core::BOOL;

/// `SetWindowPos` flags used by the concealment/placement steps.
pub(crate) const SWP_NOSIZE: u32 = 0x0001;
pub(crate) const SWP_NOMOVE: u32 = 0x0002;
pub(crate) const SWP_NOZORDER: u32 = 0x0004;
pub(crate) const SWP_NOACTIVATE: u32 = 0x0010;
/// `HWND_NOTOPMOST` z-order anchor for `set_window_pos` — drops the
/// window out of the topmost band (the `u64` spelling of
/// `(HWND)0xFFFFFFFE`; `u64::MAX` is `HWND_TOPMOST`).
pub(crate) const HWND_NOTOPMOST: u64 = u64::MAX - 1;
/// `HWND_BOTTOM`/`HWND_TOP` as the module's `u64` z-order vocabulary.
pub(crate) const HWND_BOTTOM: u64 = 1;
pub(crate) const HWND_TOP: u64 = 0;
#[cfg(feature = "c4-device")]
pub(crate) const HWND_TOPMOST: u64 = u64::MAX;
/// `WM_SYSCOMMAND` plus the minimize/restore commands used by the
/// ownerless-floating UX probe. These are window-management messages,
/// never input injection.
pub(crate) const WM_SYSCOMMAND: u32 = 0x0112;
pub(crate) const SC_MINIMIZE: usize = 0xF020;
pub(crate) const SC_RESTORE: usize = 0xF120;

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

/// `DestroyWindow` on an opaque handle — the explicit teardown member
/// of the dangerous-GUI-operation family. Callers own the consequences;
/// this module only records the BOOL.
pub(crate) fn destroy_window(hwnd: u64) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
    // SAFETY: explicit caller-owned window teardown; the handle is opaque.
    unsafe { DestroyWindow(hwnd as HWND) != 0 }
}

/// `SetFocus` on an opaque handle — returns the previous focus HWND
/// (`0` when none or the call failed; `GetLastError` distinguishes).
pub(crate) fn set_focus(hwnd: u64) -> (u64, u32) {
    // SAFETY: bounded focus mutation on an opaque handle.
    let previous =
        unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd as HWND) };
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    (previous as u64, error)
}

/// `SetParent` on an opaque handle — returns the previous parent HWND
/// (`0` on failure; `GetLastError` distinguishes).
pub(crate) fn set_parent(hwnd: u64, parent: u64) -> (u64, u32) {
    // SAFETY: explicit parent mutation on opaque handles — the
    // dangerous-operation family this test-only prototype measures.
    let previous = unsafe { SetParent(hwnd as HWND, parent as HWND) };
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    (previous as u64, error)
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
    if unsafe { ClientToScreen(hwnd as HWND, &raw mut origin) } == 0 {
        return Err(last_error("ClientToScreen"));
    }
    Ok(WinRect {
        left: origin.x,
        top: origin.y,
        right: origin.x + client.width(),
        bottom: origin.y + client.height(),
    })
}

/// `GetDC`/`ReleaseDC` pair as opaque integers — immediate painting
/// outside `WM_PAINT` for callers whose contract is synchronous.
pub(crate) fn get_dc(hwnd: u64) -> usize {
    // SAFETY: `hwnd` is an opaque live-or-null window handle; the
    // caller pairs the returned DC with `release_dc`.
    unsafe { windows_sys::Win32::Graphics::Gdi::GetDC(hwnd as HWND) as usize }
}

pub(crate) fn release_dc(hwnd: u64, hdc: usize) {
    // SAFETY: `hdc` came from `get_dc(hwnd)` and is released once.
    unsafe {
        windows_sys::Win32::Graphics::Gdi::ReleaseDC(hwnd as HWND, hdc as _);
    }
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
pub(crate) fn class_name_eq(hwnd: u64, needle: &[u16]) -> bool {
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

/// Only direct children bearing the exact test runner's file name.
/// The caller brackets one synchronous dedicated Instantiate; a changed set
/// with zero or multiple new runners is not an identity.
pub(super) fn fixture_runners() -> Result<Vec<u32>, String> {
    fixture_runners_named(&super::runner_file_name())
}

pub(crate) fn fixture_runners_named(filename: &str) -> Result<Vec<u32>, String> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, GetLastError, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    let name = filename.encode_utf16().collect::<Vec<_>>();
    let mut result = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap(),
        ..Default::default()
    };
    // SAFETY: read-only snapshot; the initialized out-buffer is live for
    // each call. No process is opened. Always close the snapshot.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return Err(last_error("fixture snapshot"));
        }
        let mut valid = Process32FirstW(snap, &raw mut entry);
        while valid != 0 {
            if entry.th32ParentProcessID == std::process::id()
                && entry.szExeFile.split(|ch| *ch == 0).next() == Some(name.as_slice())
            {
                result.push(entry.th32ProcessID);
            }
            valid = Process32NextW(snap, &raw mut entry);
        }
        let status = GetLastError();
        CloseHandle(snap);
        if status != ERROR_NO_MORE_FILES {
            return Err(format!("fixture snapshot incomplete: {status}"));
        }
    }
    Ok(result)
}

pub(crate) fn container(pid: u32) -> Option<u64> {
    crate::dock_routing::matching_window(
        pid,
        find_all_by_class(super::CONTAINER_CLASS)
            .into_iter()
            .map(|hwnd| (hwnd, window_pid(hwnd))),
    )
}

/// Only a direct editor child, not a top-level owned window or descendant
/// from a nested fixture. HWND and both process observations must agree.
pub(super) fn editor(parent: u64, pid: u32) -> Option<u64> {
    editor_named(parent, pid, super::EDITOR_CLASS)
}

pub(crate) fn editor_named(parent: u64, pid: u32, class: &str) -> Option<u64> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GA_PARENT;
    if pid == 0 || parent == 0 || window_pid(parent) != pid {
        return None;
    }
    let needle = class.encode_utf16().collect::<Vec<u16>>();
    let child = crate::dock_routing::matching_window(
        pid,
        enum_children(parent)
            .into_iter()
            .filter(|&hwnd| {
                class_name_eq(hwnd, &needle)
            // SAFETY: read-only OS query. GA_PARENT excludes an owner.
            && unsafe {GetAncestor(hwnd as HWND, GA_PARENT)} as u64 == parent
            })
            .map(|hwnd| (hwnd, window_pid(hwnd))),
    )?;
    (window_pid(parent) == pid && window_pid(child) == pid).then_some(child)
}

/// `GetAncestor(hwnd, GA_ROOT)` — the top-level ancestor of any
/// window in the hit chain, so a `WindowFromPoint` hit on a plugin
/// *child* can be attributed to the container it belongs to.
pub(crate) fn root_ancestor(hwnd: u64) -> u64 {
    // SAFETY: pure query; failure/loops answer the input hwnd.
    let root = unsafe { GetAncestor(hwnd as HWND, GA_ROOT) };
    if root.is_null() {
        hwnd
    } else {
        root as usize as u64
    }
}

/// Owning PID of an opaque handle (`GetWindowThreadProcessId`
/// out-param).
pub(crate) fn window_pid(hwnd: u64) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out-param.
    unsafe {
        if GetWindowThreadProcessId(hwnd as HWND, &raw mut pid) == 0 {
            return 0;
        }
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

/// Force creation of the owner message queue before publishing its ID.
pub(crate) fn prepare_capture_queue() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE};
    let mut msg = MSG::default();
    // SAFETY: valid writable MSG; do not remove a pending message.
    unsafe {
        PeekMessageW(&raw mut msg, ptr::null_mut(), 0, 0, PM_NOREMOVE);
    }
    current_thread_id()
}

/// Post once, retaining the OS error before any other API call.
pub(crate) fn post_quit_to_thread(thread_id: u32) -> Result<(), String> {
    // SAFETY: the owner published this ID after queue creation. No pointers.
    if unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) } == 0 {
        return Err(last_error("PostThreadMessageW(WM_QUIT)"));
    }
    Ok(())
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
        if self.hwnd == 0 {
            return;
        }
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
pub(crate) unsafe extern "system" fn def_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    // SAFETY: pass-through to the system default handler.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

// ---------------------------------------------------------------------------
// Phase 2 (RF#1242 Interaction fidelity slice): real OS input injection and
// focus/thread-state observation. Everything below feeds the `input.rs`
// lane's measurement oracles — injection goes through `SendInput` (the same
// queue physical input uses), observation reads window state back through
// query-only APIs plus the fixture's opt-in message recorder.
// ---------------------------------------------------------------------------

use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::Threading::AttachThreadInput;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, GetKeyState, GetKeyboardState, INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MapVirtualKeyW, SendInput, ToUnicode,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GUITHREADINFO, GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics,
    PostMessageW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SetForegroundWindow,
};

/// Modifier virtual-key codes used by the input lane (wParam/`wVk`
/// space). Letter keys are passed as their ASCII code point.
pub(crate) const VK_SHIFT: u16 = 0x10;
pub(crate) const VK_CONTROL: u16 = 0x11;
pub(crate) const VK_MENU: u16 = 0x12;

/// Window messages the input lane posts or observes on the dock.
pub(crate) const WM_KEYDOWN_MSG: u32 = 0x0100;
pub(crate) const WM_KEYUP_MSG: u32 = 0x0101;
pub(crate) const WM_LBUTTONDOWN_MSG: u32 = 0x0201;
pub(crate) const WM_LBUTTONUP_MSG: u32 = 0x0202;

/// `GetGUIThreadInfo` snapshot — the per-thread focus/active/capture
/// ownership oracle for the C2.7 focus-ownership measurements.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GuiThreadInfo {
    pub flags: u32,
    pub hwnd_active: u64,
    pub hwnd_focus: u64,
    pub hwnd_capture: u64,
    pub hwnd_menu_owner: u64,
    pub hwnd_caret: u64,
}

/// Which physical button a mouse injection targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MouseButton {
    Left,
    Right,
}

impl MouseButton {
    fn down_flag(self) -> u32 {
        match self {
            Self::Left => MOUSEEVENTF_LEFTDOWN,
            Self::Right => MOUSEEVENTF_RIGHTDOWN,
        }
    }
    fn up_flag(self) -> u32 {
        match self {
            Self::Left => MOUSEEVENTF_LEFTUP,
            Self::Right => MOUSEEVENTF_RIGHTUP,
        }
    }
}

/// Number of `INPUT` records `SendInput` accepted (0 = total
/// rejection — the lane records the count, never assumes delivery).
fn send_inputs(inputs: &[INPUT]) -> u32 {
    if inputs.is_empty() {
        return 0;
    }
    // SAFETY: `inputs` is a live slice of fully initialized `INPUT`
    // records; `cbSize` is the ABI-required element stride and
    // `cInputs` the record count.
    unsafe {
        SendInput(
            u32::try_from(inputs.len()).unwrap_or(u32::MAX),
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    }
}

fn keyboard_input(vk: u16, down: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if down { 0 } else { KEYEVENTF_KEYUP },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_input(dx: i32, dy: i32, data: u32, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Injects one real keyboard event through `SendInput` — physical-
/// input-equivalent delivery into the foreground thread's queue.
/// Returns the accepted record count (1 on success).
pub(crate) fn inject_key(vk: u16, down: bool) -> u32 {
    send_inputs(&[keyboard_input(vk, down)])
}

/// Injects a modifier+key chord as one `SendInput` batch so no other
/// thread can interleave between the modifier and the key.
pub(crate) fn inject_chord(vk: u16, modifiers: &[u16]) -> u32 {
    let mut inputs: Vec<INPUT> = modifiers.iter().map(|m| keyboard_input(*m, true)).collect();
    inputs.push(keyboard_input(vk, true));
    inputs.push(keyboard_input(vk, false));
    inputs.extend(modifiers.iter().rev().map(|m| keyboard_input(*m, false)));
    send_inputs(&inputs)
}

/// Virtual-screen bounds for `MOUSEEVENTF_ABSOLUTE` normalization —
/// `SendInput` absolute mouse coords span 0..=65535 across the whole
/// virtual desktop, not per-monitor pixels.
pub(crate) fn virtual_screen() -> (i32, i32, i32, i32) {
    // SAFETY: `GetSystemMetrics` is a pure query.
    unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    }
}

/// `round(num / den)` for `den > 0`, sign-aware. The normalized
/// absolute-coordinate conversion must round, not truncate:
/// truncation biases every target up-left and the occlusion-
/// contrast capstone asserts the delivered pixel exactly.
fn div_round(num: i64, den: i64) -> i64 {
    debug_assert!(den > 0);
    if num >= 0 {
        (num + den / 2) / den
    } else {
        -((-num + den / 2) / den)
    }
}

/// Normalized `MOUSEEVENTF_ABSOLUTE` coordinate for a virtual-screen
/// pixel offset — `0..=65535` across the whole virtual desktop.
fn norm_coord(pixel_offset: i32, span_minus_one: i32) -> i64 {
    div_round(i64::from(pixel_offset) * 65535, i64::from(span_minus_one))
}

/// Moves the real cursor to virtual-screen pixel `(x, y)` via an
/// absolute `SendInput` mouse-move — the same path a physical mouse
/// takes, so `WM_MOUSEMOVE`/`WM_SETCURSOR` hit-testing runs for real.
pub(crate) fn inject_mouse_move(x: i32, y: i32) -> u32 {
    let (vx, vy, vw, vh) = virtual_screen();
    if vw <= 1 || vh <= 1 {
        return 0;
    }
    let nx = norm_coord(x - vx, vw - 1);
    let ny = norm_coord(y - vy, vh - 1);
    send_inputs(&[mouse_input(
        nx as i32,
        ny as i32,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )])
}

/// `GetCursorPos` in virtual-screen pixels — the read-back oracle
/// for [`move_cursor_exact`].
pub(crate) fn cursor_pos() -> Option<(i32, i32)> {
    let mut pt = POINT::default();
    // SAFETY: `pt` is a valid `POINT` out-parameter.
    unsafe {
        if GetCursorPos(&raw mut pt) == 0 {
            return None;
        }
    }
    Some((pt.x, pt.y))
}

/// Absolute positioning with verification: injects
/// `MOUSEEVENTF_ABSOLUTE` moves until `GetCursorPos` reports the
/// requested virtual-screen pixel (bounded retries — the
/// normalized→pixel map is many-to-one at pixel edges, so even a
/// correctly rounded first guess can land one pixel off; each retry
/// corrects in normalized space from the measured error). Returns
/// the verified actual position, `None` when the cursor cannot be
/// read back.
pub(crate) fn move_cursor_exact(x: i32, y: i32) -> Option<(i32, i32)> {
    let (vx, vy, vw, vh) = virtual_screen();
    if vw <= 1 || vh <= 1 {
        return None;
    }
    let mut nx = norm_coord(x - vx, vw - 1);
    let mut ny = norm_coord(y - vy, vh - 1);
    for _ in 0..4 {
        send_inputs(&[mouse_input(
            nx as i32,
            ny as i32,
            0,
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        )]);
        // Let the injected move drain through the input queue before
        // reading the cursor back.
        std::thread::sleep(std::time::Duration::from_millis(25));
        let (ax, ay) = cursor_pos()?;
        if ax == x && ay == y {
            return Some((ax, ay));
        }
        nx = (nx + norm_coord(x - ax, vw - 1)).clamp(0, 65535);
        ny = (ny + norm_coord(y - ay, vh - 1)).clamp(0, 65535);
    }
    cursor_pos()
}

/// Injects a real mouse-button down/up at the cursor's current
/// position (move first with [`inject_mouse_move`]).
pub(crate) fn inject_mouse_button(button: MouseButton, down: bool) -> u32 {
    send_inputs(&[mouse_input(
        0,
        0,
        0,
        if down {
            button.down_flag()
        } else {
            button.up_flag()
        },
    )])
}

/// Injects a real wheel event at the cursor's current position.
/// `delta` is the wheel delta in `WHEEL_DELTA` units (120 = one
/// notch, positive = away from user).
pub(crate) fn inject_wheel(delta: i32) -> u32 {
    send_inputs(&[mouse_input(0, 0, delta as u32, MOUSEEVENTF_WHEEL)])
}

/// `SendMessageTimeoutW(WM_NULL)` dispatch-latency probe — the
/// lifecycle lane's host-UI responsiveness oracle: measures how long
/// the window's *owning thread* takes to pump and dispatch one
/// message while a foreign child is crashed/hung. `Ok(elapsed)` on
/// dispatch inside `timeout_ms`; `Err` on timeout or call failure —
/// a hung UI thread answers neither, which is exactly the signal the
/// case records.
pub(crate) fn dispatch_probe(hwnd: u64, timeout_ms: u32) -> Result<std::time::Duration, String> {
    let mut result = 0usize;
    let start = std::time::Instant::now();
    // SAFETY: `result` is a valid out-param; `WM_NULL` carries no
    // payload and `hwnd` is an opaque handle.
    let ret = unsafe {
        SendMessageTimeoutW(
            hwnd as HWND,
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG,
            timeout_ms,
            &raw mut result,
        )
    };
    let elapsed = start.elapsed();
    if ret == 0 {
        return Err(last_error("SendMessageTimeoutW"));
    }
    Ok(elapsed)
}

/// Posts a message to `hwnd`'s owning thread queue — the
/// synthetic-but-not-wire control arm: it exercises the real window
/// procedure path without `SendInput`, proving the fixture recorder
/// sees message traffic that never traversed the OS input pipeline.
pub(crate) fn post_message(hwnd: u64, msg: u32, wparam: usize, lparam: isize) -> bool {
    // SAFETY: `PostMessageW` is async-safe on any valid HWND; a dead
    // handle is a defined `FALSE` return.
    unsafe { PostMessageW(hwnd as HWND, msg, wparam, lparam) != 0 }
}

/// `GetGUIThreadInfo` for `tid` — the focus/active/capture oracle.
/// Returns `None` when the thread has no GUI queue or the call fails.
pub(crate) fn gui_thread_info(tid: u32) -> Option<GuiThreadInfo> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..GUITHREADINFO::default()
    };
    // SAFETY: `info` is a valid out-param sized via `cbSize`.
    if unsafe { GetGUIThreadInfo(tid, &raw mut info) } == 0 {
        return None;
    }
    Some(GuiThreadInfo {
        flags: info.flags,
        hwnd_active: info.hwndActive as usize as u64,
        hwnd_focus: info.hwndFocus as usize as u64,
        hwnd_capture: info.hwndCapture as usize as u64,
        hwnd_menu_owner: info.hwndMenuOwner as usize as u64,
        hwnd_caret: info.hwndCaret as usize as u64,
    })
}

/// Owning thread id of `hwnd` (0 on failure).
pub(crate) fn window_thread_id(hwnd: u64) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out-param; pure query.
    unsafe { GetWindowThreadProcessId(hwnd as HWND, &raw mut pid) }
}

/// The current foreground window handle (0 = none).
pub(crate) fn foreground_window() -> u64 {
    // SAFETY: pure query.
    unsafe { GetForegroundWindow() as usize as u64 }
}

/// Attempts `SetForegroundWindow` — the OS enforces foreground-lock
/// rules; the return value is recorded, never assumed.
pub(crate) fn set_foreground_window(hwnd: u64) -> bool {
    // SAFETY: valid HWND argument; failure is a defined `FALSE`.
    unsafe { SetForegroundWindow(hwnd as HWND) != 0 }
}

/// Attaches (`attach=true`) or detaches this thread's input queue
/// from `tid`'s — the documented cross-thread `SetFocus`/
/// `SetForegroundWindow` workaround the lane measures honestly.
pub(crate) fn attach_thread_input(tid: u32, attach: bool) -> bool {
    // SAFETY: thread ids from `window_thread_id`; failure is a
    // defined `FALSE`.
    unsafe { AttachThreadInput(GetCurrentThreadId(), tid, i32::from(attach)) != 0 }
}

/// Attaches or detaches an explicit pair of input queues and captures
/// the immediate `GetLastError` value. `AttachThreadInput` takes both
/// thread ids as parameters; the caller need not be either thread.
/// The returned BOOL is raw OS evidence only — callers must still
/// test the resulting behavior because success is not a proof that an
/// implicit parent/owner attachment stayed detached.
pub(crate) fn attach_thread_input_pair(
    id_attach: u32,
    id_attach_to: u32,
    attach: bool,
) -> (bool, u32) {
    // SAFETY: thread ids are opaque OS identifiers supplied by the
    // caller. `SetLastError(0)` makes the post-call error readout
    // meaningful when the API returns FALSE.
    unsafe {
        windows_sys::Win32::Foundation::SetLastError(0);
        let ok = AttachThreadInput(id_attach, id_attach_to, i32::from(attach)) != 0;
        (ok, windows_sys::Win32::Foundation::GetLastError())
    }
}

/// This thread's focused window (0 = none).
pub(crate) fn get_focus() -> u64 {
    // SAFETY: pure query.
    unsafe { GetFocus() as usize as u64 }
}

/// `ScreenToClient` for a screen point — the coordinate-transform
/// oracle's client-space leg (works on foreign-process HWNDs).
pub(crate) fn screen_to_client(hwnd: u64, x: i32, y: i32) -> Option<(i32, i32)> {
    let mut pt = POINT { x, y };
    // SAFETY: `pt` is a valid in/out param; dead handles return FALSE.
    if unsafe { ScreenToClient(hwnd as HWND, &raw mut pt) } == 0 {
        None
    } else {
        Some((pt.x, pt.y))
    }
}

/// `GetKeyState` for `vk` — the sign bit is the "currently down"
/// indicator the dock relay reads for modifier translation.
pub(crate) fn key_state_down(vk: u16) -> bool {
    // SAFETY: pure query; any i32 VK is defined.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

/// Translates `vk` to the character it would produce under the
/// current keyboard state — `ToUnicode` with a live
/// `GetKeyboardState` snapshot, matching what `WM_CHAR` would carry.
pub(crate) fn vk_to_unicode_char(vk: u16) -> Option<char> {
    let mut state = [0u8; 256];
    // SAFETY: `state` is a valid 256-byte keyboard-state buffer.
    if unsafe { GetKeyboardState(state.as_mut_ptr()) } == 0 {
        return None;
    }
    let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) };
    let mut buf = [0u16; 8];
    // SAFETY: buffers are valid; `ToUnicode` returns the units
    // written (negative = dead-key pending).
    let n = unsafe {
        ToUnicode(
            u32::from(vk),
            scan,
            state.as_ptr(),
            buf.as_mut_ptr(),
            i32::try_from(buf.len()).unwrap_or(i32::MAX),
            0,
        )
    };
    if n <= 0 {
        return None;
    }
    char::from_u32(u32::from(buf[0]))
}

/// C4: compare only this host and its own already identified fixture
/// children. No arbitrary process, memory read or mutation.
#[derive(Clone, Copy, Default)]
pub(super) struct Usage {
    pub(super) cpu_100ns: u64,
    pub(super) private: u64,
    pub(super) working: u64,
    pub(super) handles: u64,
}

pub(super) fn usage(children: &[u32]) -> Result<Usage, String> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessHandleCount, GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION,
    };

    let observed = fixture_runners()?;
    if children.iter().any(|id| *id == 0 || !observed.contains(id)) {
        return Err("fixture child absent from process snapshot".to_owned());
    }
    let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    let mut total = Usage::default();
    for pid in std::iter::once(std::process::id()).chain(children.iter().copied()) {
        let mut count = 0u32;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let mut created = FILETIME::default();
        let mut exited = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: query-only process handle. All out parameters are live
        // with a matching declared size. Close the handle on every path.
        let ok = unsafe {
            let handle = OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid);
            if handle.is_null() {
                return Err(last_error("OpenProcess(query)"));
            }
            let read = GetProcessTimes(
                handle,
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            ) != 0
                && GetProcessHandleCount(handle, &raw mut count) != 0
                && K32GetProcessMemoryInfo(handle, (&raw mut counters).cast(), counters.cb) != 0;
            CloseHandle(handle) != 0 && read
        };
        if !ok {
            return Err(format!(
                "process counters unavailable for fixture tree member {pid}"
            ));
        }
        total.cpu_100ns += ticks(kernel) + ticks(user);
        total.private += counters.PrivateUsage as u64;
        total.working += counters.WorkingSetSize as u64;
        total.handles += u64::from(count);
    }
    Ok(total)
}
