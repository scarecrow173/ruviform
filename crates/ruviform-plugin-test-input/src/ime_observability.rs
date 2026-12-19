//! Read-only IMM32 composition/candidate/caret observability probe.
//!
//! The probe is intentionally limited to state Windows exposes through
//! documented IMM32/User32 queries. It does not infer a visible candidate
//! window, conversion choice, or application caret semantics from their
//! absence; it records exactly what the APIs reported at the measured point
//! in the drive sequence.

#![expect(unsafe_code)]

use std::mem::size_of;

use serde_json::{Value, json};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::UI::Input::Ime::{
    GCS_COMPATTR, GCS_COMPSTR, GCS_CURSORPOS, ImmGetCandidateListCountW, ImmGetCandidateWindow,
    ImmGetCompositionStringW, ImmGetCompositionWindow, ImmGetContext, ImmReleaseContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo};

fn point_json(point: POINT) -> Value {
    json!({"x": point.x, "y": point.y})
}

fn rect_json(rect: RECT) -> Value {
    json!({
        "left": rect.left,
        "top": rect.top,
        "right": rect.right,
        "bottom": rect.bottom,
    })
}

fn composition_string_facts(himc: windows_sys::Win32::UI::Input::Ime::HIMC) -> Value {
    // SAFETY: `himc` is a live input context owned by this thread. A
    // null output buffer with zero length is the documented length-query
    // form; nothing is written and no composition state is mutated.
    unsafe {
        let compstr_bytes = ImmGetCompositionStringW(himc, GCS_COMPSTR, std::ptr::null_mut(), 0);
        let cursor_pos = ImmGetCompositionStringW(himc, GCS_CURSORPOS, std::ptr::null_mut(), 0);
        let compattr_bytes = ImmGetCompositionStringW(himc, GCS_COMPATTR, std::ptr::null_mut(), 0);
        json!({
            "compstr_bytes": compstr_bytes,
            "compstr_utf16_len": (compstr_bytes >= 0).then_some(compstr_bytes / 2),
            "cursor_pos_raw": cursor_pos,
            "compattr_bytes": compattr_bytes,
        })
    }
}

/// Queries the composition/candidate geometry and thread caret facts for
/// `hwnd` without changing IME state. Must run on the thread that owns
/// `hwnd`; the probe is used from the fixture editor thread for exactly
/// that reason.
#[must_use]
pub fn measure_imm32_observability(hwnd: u64) -> Value {
    let hwnd = hwnd as HWND;
    // SAFETY: all IMM32/User32 calls target the calling thread's own
    // window and input context. Output structures are live for the full
    // call, no buffers are written except those structures, and the
    // input context is released exactly once before return.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return json!({
                "schema": "rf1803-imm32-observability/v1",
                "imm_context": false,
                "target_hwnd": hwnd as usize,
                "provenance": "read-only ImmGet/GuiThreadInfo queries on the target-owning thread",
            });
        }

        let mut composition_form = std::mem::zeroed();
        let composition_window_query =
            ImmGetCompositionWindow(himc, &raw mut composition_form) != 0;
        let composition_window = json!({
            "query": composition_window_query,
            "style": composition_form.dwStyle,
            "current_pos": point_json(composition_form.ptCurrentPos),
            "area": rect_json(composition_form.rcArea),
        });

        let mut candidate_windows = Vec::new();
        for index in 0..4u32 {
            let mut form = std::mem::zeroed();
            let query = ImmGetCandidateWindow(himc, index, &raw mut form) != 0;
            candidate_windows.push(json!({
                "index": index,
                "query": query,
                "style": form.dwStyle,
                "current_pos": point_json(form.ptCurrentPos),
                "area": rect_json(form.rcArea),
            }));
        }

        let mut candidate_list_count = 0u32;
        let candidate_list_required_bytes =
            ImmGetCandidateListCountW(himc, &raw mut candidate_list_count);
        let candidate_list = json!({
            "required_bytes": candidate_list_required_bytes,
            "list_count": candidate_list_count,
        });

        let mut thread_info = GUITHREADINFO {
            cbSize: u32::try_from(size_of::<GUITHREADINFO>()).unwrap_or(u32::MAX),
            ..Default::default()
        };
        let gui_query = GetGUIThreadInfo(0, &raw mut thread_info) != 0;
        let gui_thread = json!({
            "query": gui_query,
            "flags": thread_info.flags,
            "hwnd_active": thread_info.hwndActive as usize,
            "hwnd_focus": thread_info.hwndFocus as usize,
            "hwnd_caret": thread_info.hwndCaret as usize,
            "caret_rect": rect_json(thread_info.rcCaret),
        });

        let composition_string = composition_string_facts(himc);
        ImmReleaseContext(hwnd, himc);
        json!({
            "schema": "rf1803-imm32-observability/v1",
            "imm_context": true,
            "target_hwnd": hwnd as usize,
            "composition_string": composition_string,
            "composition_window": composition_window,
            "candidate_windows": candidate_windows,
            "candidate_list": candidate_list,
            "gui_thread": gui_thread,
            "provenance": "read-only ImmGetCompositionWindow/ImmGetCandidateWindow/ImmGetCandidateListCountW/ImmGetCompositionStringW/GetGUIThreadInfo queries on the target-owning thread after ImmSetCompositionStringW returned and before CPS_COMPLETE was notified",
        })
    }
}
