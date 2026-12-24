#![cfg(windows)]

use std::time::Duration;

use ruviform_ui_gpui::os_ime::{self, OsImeOutcome};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Input::Ime::ImmIsIME;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOW, WS_OVERLAPPEDWINDOW,
};

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

#[test]
fn native_foreign_ime_association_does_not_qualify_japanese_romaji() {
    let hkl = unsafe { GetKeyboardLayout(0) };
    let lang = hkl as usize & 0xffff;
    let associated = !hkl.is_null() && unsafe { ImmIsIME(hkl) != 0 };
    eprintln!("native locale HKL={:#x} LANGID={lang:#06x} ImmIsIME={associated}", hkl as usize);
    if !associated || lang == 0x0411 || lang == 0 {
        eprintln!("verdict: NotRun — no foreign active IME association on this runner");
        return;
    }

    let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "RF1994 input profile diagnostic".encode_utf16().chain(Some(0)).collect();
    let hwnd = unsafe {
        CreateWindowExW(0, class.as_ptr(), title.as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, 320, 240,
            std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null())
    };
    assert!(!hwnd.is_null(), "native probe window must exist");
    let window = Window(hwnd);
    unsafe {
        ShowWindow(window.0, SW_SHOW);
        SetFocus(window.0);
    }
    let handle = window.0 as usize as u64;
    let general = os_ime::preflight(handle);
    let typed = os_ime::preflight_typed_romaji(handle);
    eprintln!("native generic preflight={general:?}; typed preflight={typed:?}");
    assert!(!typed.effective);
    assert!(typed.checks.iter().any(|c| c.family == "ime_japanese_romaji" && !c.effective));
    let (outcome, delivery) = os_ime::drive_typed_composition_observed(
        handle, "ka", Duration::from_millis(50), 32
    );
    eprintln!("native typed drive={outcome:?} delivery={delivery:?}");
    assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
    assert!(!delivery.commit_confirmed());
    if general.effective {
        eprintln!("verdict: Pass — native generic effective was true, requested foreign Japanese profile rejected before injection");
    } else {
        eprintln!("verdict: NotRun — direct profile rejection verified but generic context/UI prerequisite unavailable");
    }
}
