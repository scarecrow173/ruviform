//! Process-isolated real-runtime `WebView2` compatibility evidence.
//!
//! This test module is `cfg(test)` only. It observes the external
//! runtime's environment-completion callback; production GUI ownership
//! remains in the parent module and no production path depends on
//! `WebView2`.

use super::*;
use webview2_com::Microsoft::Web::WebView2::Win32;
use windows_sys::Win32::Foundation::S_OK;
use windows_sys::Win32::System::Com::{APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER};
use windows_sys::Win32::UI::WindowsAndMessaging::PM_REMOVE;

/// Real-runtime environment probes are serialized inside one test
/// process even though each actual probe runs in a fresh child process.
static COM_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Queries the calling thread's apartment without initializing COM.
/// `CO_E_NOTINITIALIZED` is a meaningful observation, not a probe error.
fn query_apartment() -> (i32, APTTYPE, APTTYPEQUALIFIER) {
    let mut apartment = -1;
    let mut qualifier = -1;
    // SAFETY: both out-pointers are valid stack slots. The query is
    // thread-local and does not create or mutate an apartment.
    let hresult = unsafe {
        windows_sys::Win32::System::Com::CoGetApartmentType(&raw mut apartment, &raw mut qualifier)
    };
    (hresult, apartment, qualifier)
}

/// The fresh-thread precondition these tests can observe directly: COM
/// reports no initialization before the owner guard is constructed.
fn assert_com_uninitialized() {
    let (hresult, apartment, qualifier) = query_apartment();
    assert_eq!(
        hresult,
        windows_sys::Win32::Foundation::CO_E_NOTINITIALIZED,
        "the probe thread must start without COM initialization (apartment {apartment}, qualifier {qualifier})"
    );
}

/// Marks the re-executed probe process so only the child enters the
/// real-runtime body instead of recursively spawning itself.
const WEBVIEW2_PROBE_CHILD_ENV: &str = "RUVIFORM_WEBVIEW2_PROBE_CHILD";

/// One bounded observation captured inside `WebView2`'s environment
/// creation callback. Only plain values cross the channel; the COM
/// environment object itself is dropped inside the callback and
/// never leaves the owning thread.
#[derive(Debug)]
struct WebView2CallbackObservation {
    /// The asynchronous creation result as a raw `HRESULT` value.
    create_hresult: i32,
    /// Whether `WebView2` supplied an environment object.
    environment_present: bool,
    /// The Win32 thread id inside the callback.
    callback_tid: u32,
    /// The callback thread's `CoGetApartmentType` result.
    query_hresult: i32,
    /// The callback thread's observed COM apartment type.
    apartment: APTTYPE,
    /// The callback thread's observed COM apartment qualifier.
    qualifier: APTTYPEQUALIFIER,
}

/// Whether the loader can see a `WebView2` runtime on this machine.
/// Absence is an honest environment skip for this opt-in external
/// lane, matching rf#1736's `NotRun` treatment rather than a product
/// failure.
fn webview2_runtime_available() -> bool {
    let mut version = windows::core::PWSTR::null();
    // SAFETY: `version` is a valid out-pointer and the null browser
    // folder asks the loader for the machine's installed runtime.
    let result =
        unsafe { Win32::GetAvailableCoreWebView2BrowserVersionString(None, &raw mut version) };
    let available = result.is_ok() && !version.is_null();
    if !version.is_null() {
        let version_memory: *const std::ffi::c_void = version.as_ptr().cast();
        // SAFETY: `version` is the loader-owned CoTaskMem allocation
        // documented for this API, and it is released exactly once here.
        unsafe {
            windows::Win32::System::Com::CoTaskMemFree(Some(version_memory));
        }
    }
    available
}

/// Re-executes the probe in a fresh test process and forwards its
/// evidence. The exact-child proof is necessary because a filter or
/// harness mistake that runs zero tests must not become a false pass.
fn run_isolated_webview2_probe() {
    let output = std::process::Command::new(std::env::current_exe().expect("test executable path"))
        .args([
            "--exact",
            "gui::webview2_probe_tests::webview2_environment_completion_observes_sta_owner_thread",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(WEBVIEW2_PROBE_CHILD_ENV, "1")
        .output()
        .expect("spawn isolated WebView2 probe process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    print!("{stdout}");
    eprint!("{stderr}");
    assert!(
        output.status.success(),
        "isolated WebView2 probe process must report success"
    );
    assert!(
        stderr.contains("webview2 probe: owner tid")
            || stderr.contains("webview2 probe: runtime unavailable"),
        "isolated WebView2 probe must prove that the exact child test ran"
    );
}

/// Pumps this thread's queue until the `WebView2` completion observation
/// arrives or the bounded external wait expires. This is deliberately
/// bounded rather than an unresponsive synchronous wait.
fn pump_webview2_completion(
    observation_rx: &mpsc::Receiver<WebView2CallbackObservation>,
) -> WebView2CallbackObservation {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(observation) = observation_rx.try_recv() {
            break observation;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "WebView2 environment completion did not arrive within the bounded pump"
        );
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid stack storage, the null HWND pumps
        // this thread's queue, and PM_REMOVE dispatches each queued
        // completion exactly once.
        let removed = unsafe { PeekMessageW(&raw mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) };
        if removed == 0 {
            thread::sleep(std::time::Duration::from_millis(1));
        } else {
            // SAFETY: `msg` is the message removed above; this is
            // the standard translate/dispatch pump shape.
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
    }
}

/// Applies the probe oracle: successful creation, a returned object,
/// the same Win32 thread, and an STA-compatible apartment.
fn assert_webview2_completion(owner_tid: u32, observation: &WebView2CallbackObservation) {
    eprintln!(
        "webview2 probe: owner tid {owner_tid}, callback tid {}, create_hresult 0x{:08x}, apartment {}, qualifier {}, query_hresult 0x{:08x}",
        observation.callback_tid,
        observation.create_hresult.cast_unsigned(),
        observation.apartment,
        observation.qualifier,
        observation.query_hresult.cast_unsigned(),
    );
    assert_eq!(observation.create_hresult, S_OK);
    assert!(
        observation.environment_present,
        "successful WebView2 creation must supply an environment object"
    );
    assert_eq!(
        observation.callback_tid, owner_tid,
        "WebView2 completion must return to the STA owner thread"
    );
    assert_eq!(observation.query_hresult, S_OK);
    assert!(
        observation.apartment == APTTYPE_STA || observation.apartment == APTTYPE_MAINSTA,
        "WebView2 completion must observe an STA-compatible apartment, got {}",
        observation.apartment
    );
}

/// Runs the real-runtime probe on one fresh STA owner thread. The
/// callback itself records the thread and apartment, so the assertion
/// is independent of the creation call site.
fn run_webview2_probe_on_sta_thread() {
    assert_com_uninitialized();
    let com_sta = apartment::OwnerApartment::enter().expect("WebView2 probe thread accepts STA");
    // SAFETY: called on the thread whose id is being read.
    let owner_tid = unsafe { GetCurrentThreadId() };
    let (observation_tx, observation_rx) = mpsc::channel();
    let handler = webview2_com::CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |error_code: windows::core::Result<()>,
              environment: Option<Win32::ICoreWebView2Environment>| {
            let create_hresult = match error_code {
                Ok(()) => S_OK,
                Err(error) => error.code().0,
            };
            let environment_present = environment.is_some();
            let (query_hresult, apartment, qualifier) = query_apartment();
            // SAFETY: called on the callback thread whose id is
            // being observed.
            let callback_tid = unsafe { GetCurrentThreadId() };
            let _ = observation_tx.send(WebView2CallbackObservation {
                create_hresult,
                environment_present,
                callback_tid,
                query_hresult,
                apartment,
                qualifier,
            });
            Ok(())
        },
    ));

    unsafe { Win32::CreateCoreWebView2Environment(&handler) }
        .expect("WebView2 environment creation must start when the runtime is present");
    let observation = pump_webview2_completion(&observation_rx);
    assert_webview2_completion(owner_tid, &observation);
    drop(handler);
    drop(com_sta);
    // WebView2 may establish process COM infrastructure of its
    // own; after the owner's balance is released the OS can
    // therefore report an implicit MTA rather than the pristine
    // never-initialized state. That post-state is evidence about
    // the external runtime, not a release obligation owned by
    // `OwnerApartment` — the guard's exact-balance postcondition is
    // pinned by the non-WebView2 tests above.
    let (post_hresult, post_apartment, post_qualifier) = query_apartment();
    eprintln!(
        "webview2 probe: post-release apartment {post_apartment}, qualifier {post_qualifier}, query_hresult 0x{:08x}",
        post_hresult.cast_unsigned(),
    );
}

/// Real external `WebView2` representative compatibility probe. The
/// production owner guard initializes the thread, environment creation
/// is started there, and a bounded explicit pump dispatches the posted
/// completion. The oracle is the callback itself: it must arrive on the
/// same thread and observe the same STA-compatible apartment. No
/// controller or visible window is created, so this lane does not
/// occupy the interactive desktop with a user-visible surface. The
/// probe re-executes itself in a child test process because the
/// external runtime may establish process COM infrastructure whose
/// lifetime is not owned by this crate.
#[test]
#[ignore = "real external WebView2 runtime compatibility probe"]
fn webview2_environment_completion_observes_sta_owner_thread() {
    if std::env::var_os(WEBVIEW2_PROBE_CHILD_ENV).is_none() {
        run_isolated_webview2_probe();
        return;
    }

    let _serialize = COM_ENV_LOCK.lock().expect("COM test lock");
    if !webview2_runtime_available() {
        eprintln!(
            "webview2 probe: runtime unavailable — representative external compatibility not run"
        );
        return;
    }

    thread::spawn(run_webview2_probe_on_sta_thread)
        .join()
        .expect("WebView2 probe thread must not panic");
}
