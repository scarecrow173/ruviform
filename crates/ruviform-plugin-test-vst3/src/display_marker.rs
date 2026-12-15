//! RF#1242: optical token for the dedicated test editor. No production ABI,
//! log file, GPU-side clock, wall time or title is used to timestamp paint.
use std::cell::Cell;
use std::sync::atomic::{AtomicU16, Ordering};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, InvalidateRect, ReleaseDC,
    SetDIBitsToDevice,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    KillTimer, SetTimer, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_PAINT, WM_TIMER,
};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
}

const TIMER: usize = 0x1242;
static PATCH: RECT = RECT {
    left: 8,
    top: 8,
    right: 136,
    bottom: 24,
};
static GENERATION: AtomicU16 = AtomicU16::new(0);

use super::display_token::State;

// One test editor per dedicated L1 child. Popups and other windows never
// inherit the optical token; close retires its generation even on HWND reuse.
thread_local! {
    static FUNCTIONAL: Cell<bool> = const { Cell::new(false) };
    static EDITOR: Cell<State> = const { Cell::new(State {
        window: 0, generation: 0, seq: 0, kind: 0, event: 0
    }) };
}

pub(super) fn install(hwnd: HWND) -> bool {
    if std::env::var("RVF_C4_MARKER").as_deref() != Ok("1")
        || !std::env::current_exe().is_ok_and(|path| {
            path.file_stem() == Some(std::ffi::OsStr::new("ruviform-plugin-test-vst3-l1-runner"))
        })
    {
        return false;
    }
    let Ok(prior) =
        GENERATION.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
    else {
        return false;
    };
    FUNCTIONAL.set(std::env::var("RVF_FUNCTIONAL_MARKER").as_deref() == Ok("1"));
    EDITOR.set(State {
        window: hwnd as usize,
        generation: prior + 1,
        ..State::default()
    });
    // SAFETY: this fixture owns the fresh editor HWND. No DLL callback
    // pointer is registered; plain WM_TIMER is delivered to the subclass.
    let installed = unsafe { SetTimer(hwnd, TIMER, 16, None) != 0 };
    if !installed {
        EDITOR.set(State::default());
    }
    installed
}

pub(super) fn wire_key(window: usize) {
    input(window, 1);
}

fn input(window: usize, kind: u8) {
    let mut value = EDITOR.get();
    if value.window != window || window == 0 {
        return;
    }
    value.kind = kind;
    value.event = value.event.saturating_add(1);
    EDITOR.set(value);
}

pub(super) fn message(hwnd: HWND, msg: u32, wparam: usize) {
    let mut value = EDITOR.get();
    if value.window != hwnd as usize || hwnd.is_null() {
        return;
    }
    match msg {
        WM_KEYDOWN => input(hwnd as usize, 2),
        WM_LBUTTONDOWN => input(hwnd as usize, 3),
        // Only the functional fixture marks a held motion or release. C4
        // continues to count its original down-only stimuli.
        WM_MOUSEMOVE if FUNCTIONAL.get() && wparam == 1 => input(hwnd as usize, 3),
        WM_LBUTTONUP if FUNCTIONAL.get() => input(hwnd as usize, 3),
        WM_TIMER if wparam == TIMER => {
            // SAFETY: matched, current HWND and a static client rectangle.
            unsafe {
                InvalidateRect(hwnd, &raw const PATCH, 0);
            }
        }
        WM_DESTROY => {
            EDITOR.set(State::default());
            // SAFETY: the timer belongs to this window.
            unsafe {
                KillTimer(hwnd, TIMER);
            }
        }
        WM_PAINT => {
            value.seq = value.seq.saturating_add(1);
            EDITOR.set(value);
            paint(hwnd, value);
        }
        _ => {}
    }
}

fn paint(hwnd: HWND, state: State) {
    let mut qpc = 0_i64;
    // SAFETY: writable LARGE_INTEGER on the calling thread.
    if unsafe { QueryPerformanceCounter(&raw mut qpc) } == 0 || qpc <= 0 {
        return;
    }
    let pixels = state.pixels(std::process::id(), qpc);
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
    // SAFETY: matched UI-thread HWND, the complete top-down BGRX bitmap
    // stays live for the synchronous copy, and the DC is released once.
    unsafe {
        let dc = GetDC(hwnd);
        if !dc.is_null() {
            SetDIBitsToDevice(
                dc,
                PATCH.left,
                PATCH.top,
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
