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
const MK_LBUTTON: usize = 0x0001;
static PATCH: RECT = RECT {
    left: 8,
    top: 8,
    right: 136,
    bottom: 24,
};
static GENERATION: AtomicU16 = AtomicU16::new(0);

use super::display_token::State;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PointerPosition {
    x: i16,
    y: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct InputClassification {
    kind: Option<u8>,
    position: Option<PointerPosition>,
}

// One test editor per dedicated L1 child. Popups and other windows never
// inherit the optical token; close retires its generation even on HWND reuse.
thread_local! {
    static FUNCTIONAL: Cell<bool> = const { Cell::new(false) };
    static POINTER: Cell<Option<PointerPosition>> = const { Cell::new(None) };
    static EDITOR: Cell<State> = const { Cell::new(State {
        window: 0, generation: 0, seq: 0, kind: 0, event: 0
    }) };
}

pub(super) fn install(hwnd: HWND) -> bool {
    if std::env::var("RVF_C4_MARKER").as_deref() != Ok("1")
        || !std::env::current_exe().is_ok_and(|path| {
            matches!(
                path.file_stem(),
                Some(stem)
                    if stem == std::ffi::OsStr::new("ruviform-plugin-test-vst3-l1-runner")
                        || stem == std::ffi::OsStr::new("ruviform-plugin-vst3-artifact-runner")
                        || stem == std::ffi::OsStr::new("plugin-dock-b0-l1-runner")
            )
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
    POINTER.set(None);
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

fn lparam_word(lparam: isize, shift: u32) -> i16 {
    let bits = u16::try_from((lparam.cast_unsigned() >> shift) & 0xffff).unwrap_or_default();
    i16::from_ne_bytes(bits.to_ne_bytes())
}

fn pointer_position(lparam: isize) -> PointerPosition {
    PointerPosition {
        x: lparam_word(lparam, 0),
        y: lparam_word(lparam, 16),
    }
}

fn classify_input(
    msg: u32,
    wparam: usize,
    lparam: isize,
    functional: bool,
    prior: Option<PointerPosition>,
) -> InputClassification {
    let position = matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE)
        .then(|| pointer_position(lparam));
    let kind = match msg {
        WM_KEYDOWN => Some(2),
        WM_LBUTTONDOWN => Some(3),
        // Only the functional fixture marks a held motion or release. C4
        // continues to count its original down-only stimuli.
        WM_MOUSEMOVE if functional && wparam & MK_LBUTTON != 0 && position != prior => Some(3),
        WM_LBUTTONUP if functional => Some(3),
        _ => None,
    };
    InputClassification { kind, position }
}

pub(super) fn message(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) {
    let mut value = EDITOR.get();
    if value.window != hwnd as usize || hwnd.is_null() {
        return;
    }
    let classified = classify_input(msg, wparam, lparam, FUNCTIONAL.get(), POINTER.get());
    if let Some(kind) = classified.kind {
        input(hwnd as usize, kind);
    }
    if let Some(position) = classified.position {
        POINTER.set(Some(position));
    }
    match msg {
        WM_TIMER if wparam == TIMER => {
            // SAFETY: matched, current HWND and a static client rectangle.
            unsafe {
                InvalidateRect(hwnd, &raw const PATCH, 0);
            }
        }
        WM_DESTROY => {
            EDITOR.set(State::default());
            POINTER.set(None);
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

#[cfg(test)]
mod tests {
    use super::{MK_LBUTTON, PointerPosition, classify_input};
    use windows_sys::Win32::UI::WindowsAndMessaging::{WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE};

    const MK_SHIFT: usize = 0x0004;
    const MK_CONTROL: usize = 0x0008;
    const MK_RBUTTON: usize = 0x0002;

    fn lp(x: i16, y: i16) -> isize {
        let bits = (u32::from(y.cast_unsigned()) << 16) | u32::from(x.cast_unsigned());
        isize::try_from(i32::from_ne_bytes(bits.to_ne_bytes())).unwrap_or_default()
    }

    #[test]
    fn functional_pointer_classification_counts_only_changed_positions() {
        let at_down = lp(528, 256);
        let down = classify_input(WM_LBUTTONDOWN, 0, at_down, true, None);
        assert_eq!(down.position, Some(PointerPosition { x: 528, y: 256 }));

        let same_move = classify_input(WM_MOUSEMOVE, MK_LBUTTON, at_down, true, down.position);
        assert_eq!(same_move.position, down.position);

        let changed_move = classify_input(
            WM_MOUSEMOVE,
            MK_LBUTTON,
            lp(529, 256),
            true,
            same_move.position,
        );
        let up = classify_input(WM_LBUTTONUP, 0, lp(529, 256), true, changed_move.position);

        let mut event = 0_u32;
        let mut events = Vec::new();
        for classified in [down, same_move, changed_move, up] {
            if classified.kind.is_some() {
                event += 1;
            }
            events.push(event);
        }
        assert_eq!(events, [1, 1, 2, 3]);
    }

    #[test]
    fn modifier_bits_do_not_mask_left_button_drags() {
        let down = classify_input(WM_LBUTTONDOWN, 0, lp(528, 256), true, None);
        let moved = classify_input(
            WM_MOUSEMOVE,
            MK_LBUTTON | MK_SHIFT | MK_CONTROL,
            lp(529, 256),
            true,
            down.position,
        );
        assert_eq!(moved.kind, Some(3));

        let right_button = classify_input(
            WM_MOUSEMOVE,
            MK_RBUTTON | MK_SHIFT,
            lp(530, 256),
            true,
            moved.position,
        );
        assert_eq!(right_button.kind, None);
    }

    #[test]
    fn negative_client_coordinates_round_trip_and_compare_exactly() {
        let down = classify_input(WM_LBUTTONDOWN, 0, lp(-528, -256), true, None);
        assert_eq!(down.position, Some(PointerPosition { x: -528, y: -256 }));

        let same_move = classify_input(
            WM_MOUSEMOVE,
            MK_LBUTTON,
            lp(-528, -256),
            true,
            down.position,
        );
        assert_eq!(same_move.kind, None);

        let changed_move = classify_input(
            WM_MOUSEMOVE,
            MK_LBUTTON,
            lp(-527, -256),
            true,
            same_move.position,
        );
        assert_eq!(changed_move.kind, Some(3));
        assert_eq!(
            changed_move.position,
            Some(PointerPosition { x: -527, y: -256 })
        );
    }
}
