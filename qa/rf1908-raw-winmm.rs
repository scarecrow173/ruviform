//! QA-only raw WinMM open/close diagnostic. No MIDI data is sent.
#![cfg(windows)]
use windows_sys::Win32::Media::Audio::{
    self, CALLBACK_FUNCTION, HMIDIOUT, MIDI_IO_STATUS, MIDIOUTCAPSW,
};

extern "system" fn noop(_: HMIDIOUT, _: u32, _: usize, _: usize, _: usize) {}

#[test]
#[expect(unsafe_code, reason = "independent native WinMM open capability oracle")]
fn raw_gs_wavetable_open_flags() {
    // SAFETY: this query takes no inputs.
    let count = unsafe { Audio::midiOutGetNumDevs() };
    let mut found = false;
    for index in 0..count {
        let mut caps = MIDIOUTCAPSW::default();
        // SAFETY: writable exact-sized output structure.
        let caps_rc = unsafe {
            Audio::midiOutGetDevCapsW(
                usize::try_from(index).unwrap(),
                &raw mut caps,
                u32::try_from(size_of::<MIDIOUTCAPSW>()).unwrap(),
            )
        };
        if caps_rc != 0 {
            eprintln!("raw WinMM caps index={index} rc={caps_rc}");
            continue;
        }
        let units = caps.szPname;
        let end = units.iter().position(|&v| v == 0).unwrap_or(units.len());
        let name = String::from_utf16_lossy(&units[..end]);
        if !name.to_ascii_lowercase().contains("gs wavetable") {
            continue;
        }
        found = true;
        for flags in [0, CALLBACK_FUNCTION, CALLBACK_FUNCTION | MIDI_IO_STATUS] {
            let mut handle = std::ptr::null_mut();
            let callback = if flags == 0 {
                0
            } else {
                noop as extern "system" fn(HMIDIOUT, u32, usize, usize, usize) as usize
            };
            // SAFETY: live output pointer, valid no-op callback if
            // requested, no instance state; no MIDI packets submitted.
            let rc = unsafe {
                Audio::midiOutOpen(&raw mut handle, index, callback, 0, flags)
            };
            eprintln!("raw WinMM index={index} name={name:?} flags={flags:#x} open_rc={rc}");
            if rc == 0 {
                assert!(!handle.is_null());
                // SAFETY: successful native open, closed once.
                let close_rc = unsafe { Audio::midiOutClose(handle) };
                eprintln!("raw WinMM flags={flags:#x} close_rc={close_rc}");
                assert_eq!(close_rc, 0);
            }
        }
    }
    if !found {
        eprintln!("raw WinMM NotRun: no GS Wavetable output enumerated");
    }
}
