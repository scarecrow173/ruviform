//! Test-cdylib only. A live test pre-creates the log *after* Scan/Create
//! handshake, before Initialize; dormant probe instances are not owners.
//! No production runner, RTC path, loader hook or ordinary test uses this.
use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::ptr;
use std::sync::Once;
use std::thread;
use windows_sys::Win32::System::Com::{CoGetApartmentType, CreateBindCtx};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::core::GUID;

#[repr(C)]
struct UnknownPrefix {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

fn observe(mut out: File, phase: &str) {
    let (mut kind, mut qualifier) = (-1, 0);
    // SAFETY: valid stack slots for the current thread's apartment facts.
    let hr = unsafe { CoGetApartmentType(&raw mut kind, &raw mut qualifier) };
    let mut obj = ptr::null_mut();
    // Exercise a real OS COM object; do not initialize COM in the fixture
    // to manufacture the apartment it is meant to observe independently.
    // SAFETY: reserved = 0; obj is a valid out slot.
    let object_hr = if hr >= 0 {
        unsafe { CreateBindCtx(0, &raw mut obj) }
    } else {
        hr
    };
    let owns = object_hr >= 0 && !obj.is_null();
    if owns {
        // SAFETY: IBindCtx derives from IUnknown. The creator returned an
        // owned interface reference. Its first three slots have this ABI.
        unsafe {
            let vtable = *obj.cast::<*const UnknownPrefix>();
            ((*vtable).release)(obj);
        }
    }
    // SAFETY: returns a scalar for the current thread; no pointer argument.
    let tid = unsafe { GetCurrentThreadId() };
    // No panic/exception may cross the tested plugin ABI on a logging error.
    let row = format!("{} {tid} {phase} {hr} {kind} {owns}\n", std::process::id());
    let _ = out.write_all(row.as_bytes());
}

pub(crate) fn record(phase: &'static str) -> bool {
    let Some(path) = std::env::var_os("RUVIFORM_TEST_OWNER_STA_LOG") else {
        return false;
    };
    let Ok(out) = OpenOptions::new().append(true).open(path) else {
        return false;
    };
    // Actual distinct native thread negative control. Join only when the
    // fixture explicitly opted in, on a non-RT callback.
    static NEGATIVE: Once = Once::new();
    NEGATIVE.call_once(|| {
        if let Ok(copy) = out.try_clone() {
            if let Ok(worker) = thread::Builder::new().spawn(move || observe(copy, "wrong-thread"))
            {
                let _ = worker.join();
            }
        }
    });
    observe(out, phase);
    true
}

pub(crate) fn reject_init() -> bool {
    std::env::var_os("RUVIFORM_TEST_OWNER_STA_REJECT_INIT").is_some()
}
