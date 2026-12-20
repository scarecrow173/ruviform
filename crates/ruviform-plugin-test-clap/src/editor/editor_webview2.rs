//! Windows-test-only `WebView2` probe for the `test_editor` fixture.
//!
//! The module is inert unless `RUVIFORM_WV2_FLOATING_PROBE` is present.
//! When enabled, embedding the fixture's real child HWND also creates a
//! real `WebView2` controller beneath it, proves that fixed local content
//! navigates, answers script execution, and produces a PNG capture, and
//! tears that controller down with the editor GUI. It never initializes
//! COM: the export runner's UI thread already owns the STA. The bounded
//! nested message pump below services the current thread's existing Win32
//! queue while asynchronous `WebView2` callbacks complete; it does not
//! create or replace the runner pump.

use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt as _;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, COREWEBVIEW2_WEB_ERROR_STATUS,
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Environment,
};
use webview2_com::{
    CapturePreviewCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
    NavigationCompletedEventHandler,
};
use windows::Win32::Foundation::{HGLOBAL, HWND, RECT};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
use windows::core::{BOOL, PCWSTR};
use windows_sys::Win32::System::Com::CoGetApartmentType;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

/// Enables the probe. Presence is the opt-in, matching the fixture's
/// other evidence-only environment switches.
const ENABLE_ENV: &str = "RUVIFORM_WV2_FLOATING_PROBE";
/// Optional browser-executable folder override. The negative lane uses
/// a nonexistent path so the real `WebView2` loader must report failure.
const BROWSER_FOLDER_ENV: &str = "RUVIFORM_WV2_BROWSER_FOLDER";
/// Optional parent directory for per-open user-data folders.
const USER_DATA_ROOT_ENV: &str = "RUVIFORM_WV2_USER_DATA_ROOT";
/// Optional detailed diagnostic rows; the strict owner-affinity schema
/// remains the oracle and deliberately carries no free-form reason text.
const DETAIL_LOG_ENV: &str = "RUVIFORM_WV2_DETAIL_LOG";
/// Wire-instance tag used by the fixture-side owner rows.
const INSTANCE_ENV: &str = "RUVIFORM_WV2_PROBE_INSTANCE";
/// Previous rf#1379 lanes already use this instance tag; accepting it as
/// a fallback keeps combined CLAP fixture lanes unambiguous.
const RF1379_INSTANCE_ENV: &str = "RUVIFORM_RF1379_PROBE_INSTANCE";

/// The whole synchronous create/readiness validation must fit in this
/// bounded wait. Each asynchronous stage also uses this bound.
const STAGE_TIMEOUT: Duration = Duration::from_secs(5);

/// Fixed local content: no network, host file, or external server is
/// involved. The token is intentionally unique and stable across reopen
/// generations so generation cardinality comes only from callback rows.
const FIXED_TOKEN: &str = "rvf-webview2-local-content";
const FIXED_HTML: &str = concat!(
    "<!doctype html><html><head><meta charset=\"utf-8\">",
    "<title>rvf-webview2-fixed</title></head>",
    "<body style=\"margin:0;background:#123456;color:white\">",
    "<div id=\"rvf-fixed\">rvf-webview2-local-content</div>",
    "</body></html>"
);
const RESPONSE_SCRIPT: &str = "document.getElementById('rvf-fixed').textContent";
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// A stage-labeled probe error. It is type-erased into `PluginError` by
/// the caller; the detail log carries the readable stage when requested.
#[derive(Debug)]
pub(super) struct ProbeError {
    stage: &'static str,
    message: String,
}

impl ProbeError {
    fn new(stage: &'static str, message: impl Into<String>) -> Self {
        Self {
            stage,
            message: message.into(),
        }
    }
}

impl Display for ProbeError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.stage, self.message)
    }
}

impl Error for ProbeError {}

/// Live `WebView2` objects owned by one embedded editor generation. All
/// objects are created, used, closed and released on the runner's UI
/// thread because `GuiState` itself never leaves that thread.
pub(super) struct WebView2Probe {
    // Field order is teardown order after `Drop::drop`: release the
    // content interface first, then the controller, then the environment.
    webview: ICoreWebView2,
    controller: ICoreWebView2Controller,
    _environment: ICoreWebView2Environment,
}

impl std::fmt::Debug for WebView2Probe {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("WebView2Probe(..)")
    }
}

impl WebView2Probe {
    /// Resize the embedded `WebView2` controller with its fixture child.
    pub(super) fn resize(&self, width: i32, height: i32) {
        let bounds = RECT {
            left: 0,
            top: 0,
            right: width.max(1),
            bottom: height.max(1),
        };
        // SAFETY: the controller is live and this method runs only from
        // the GUI owner thread through the fixture's gui verbs.
        unsafe {
            let _ = self.controller.SetBounds(bounds);
        }
    }
}

impl Drop for WebView2Probe {
    fn drop(&mut self) {
        // SAFETY: `Close` is called on the controller's owning UI thread.
        // Releasing the interfaces below is still the correct symmetric
        // cleanup even if the runtime has already partially closed.
        if unsafe { self.controller.Close() }.is_ok() {
            record_owner_event("webview2.close");
        } else {
            record_owner_event("webview2.failure");
        }
    }
}

/// Whether this opt-in fixture path is active.
pub(super) fn enabled() -> bool {
    std::env::var_os(ENABLE_ENV).is_some()
}

/// Creates and fully validates one `WebView2` controller under `parent`.
/// A failure anywhere rolls the embed operation back by returning Err;
/// the caller destroys the fixture child it just created.
pub(super) fn create(parent: usize, generation: u32) -> Result<WebView2Probe, ProbeError> {
    create_inner(parent, generation).inspect_err(|error| {
        record_owner_event("webview2.failure");
        record_detail("failure", generation, &error.to_string());
    })
}

fn create_inner(parent: usize, generation: u32) -> Result<WebView2Probe, ProbeError> {
    let environment = create_environment(generation)?;
    let controller = create_controller(&environment, parent, generation)?;

    // SAFETY: the controller is live and this is its owning UI thread.
    let webview = unsafe { controller.CoreWebView2() }
        .map_err(|error| ProbeError::new("webview", format!("CoreWebView2: {error}")))?;
    let probe = WebView2Probe {
        webview,
        controller,
        _environment: environment,
    };
    configure_controller(&probe.controller, parent)?;
    navigate_fixed_content(&probe.webview, generation)?;
    execute_response_probe(&probe.webview, generation)?;
    capture_render_probe(&probe.webview, generation)?;
    record_detail("ready", generation, "display-response-capture-ok");
    Ok(probe)
}

/// Creates the environment asynchronously and waits through the bounded
/// existing-thread pump. `browserexecutablefolder` is optional negative-
/// lane input; `userdatafolder` is always explicit and per generation so
/// reopen cannot depend on ambient runner-profile state.
fn create_environment(generation: u32) -> Result<ICoreWebView2Environment, ProbeError> {
    let user_data = user_data_dir(generation);
    std::fs::create_dir_all(&user_data).map_err(|error| {
        ProbeError::new(
            "environment",
            format!("create user-data dir {}: {error}", user_data.display()),
        )
    })?;
    let user_data_wide = wide_os_string(user_data.as_os_str());
    let browser_wide = std::env::var_os(BROWSER_FOLDER_ENV)
        .as_deref()
        .map(wide_os_string);
    let browser = browser_wide
        .as_ref()
        .map_or_else(PCWSTR::null, |value| PCWSTR(value.as_ptr()));
    let user_data = PCWSTR(user_data_wide.as_ptr());

    let (tx, rx) = mpsc::channel();
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |error_code, environment| {
            record_owner_event("webview2.environment");
            let result = match error_code {
                Ok(()) => environment
                    .ok_or_else(|| "environment completion returned no object".to_owned()),
                Err(error) => Err(format!(
                    "environment completion HRESULT 0x{:08x}",
                    error.code().0.cast_unsigned()
                )),
            };
            let _ = tx.send(result);
            Ok(())
        },
    ));
    // SAFETY: all wide strings outlive this synchronous create call. The
    // handler object is kept alive by `handler` until after completion;
    // no COM apartment is initialized here.
    let start =
        unsafe { CreateCoreWebView2EnvironmentWithOptions(browser, user_data, None, &handler) };
    if let Err(error) = start {
        record_owner_event("webview2.environment");
        return Err(ProbeError::new(
            "environment",
            format!("environment create start: {error}"),
        ));
    }
    pump_until(&rx, STAGE_TIMEOUT, "environment")?
        .map_err(|message| ProbeError::new("environment", message))
}

/// Creates the real controller with the fixture child HWND as its
/// parent. The completion callback itself supplies the owner-affinity
/// evidence row, so a cross-thread completion cannot masquerade as an
/// owner-thread observation.
fn create_controller(
    environment: &ICoreWebView2Environment,
    parent: usize,
    generation: u32,
) -> Result<ICoreWebView2Controller, ProbeError> {
    let (tx, rx) = mpsc::channel();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |error_code, controller| {
            record_owner_event("webview2.controller");
            let result = match error_code {
                Ok(()) => {
                    controller.ok_or_else(|| "controller completion returned no object".to_owned())
                }
                Err(error) => Err(format!(
                    "controller completion HRESULT 0x{:08x}",
                    error.code().0.cast_unsigned()
                )),
            };
            let _ = tx.send(result);
            Ok(())
        },
    ));
    let parent_hwnd = HWND(parent as *mut core::ffi::c_void);
    // SAFETY: `parent_hwnd` is the live fixture child HWND supplied by
    // `set_parent` on the same thread. The handler outlives completion.
    let start = unsafe { environment.CreateCoreWebView2Controller(parent_hwnd, &handler) };
    if let Err(error) = start {
        record_owner_event("webview2.controller");
        return Err(ProbeError::new(
            "controller",
            format!("controller create start: {error}"),
        ));
    }
    let controller = pump_until(&rx, STAGE_TIMEOUT, "controller")?
        .map_err(|message| ProbeError::new("controller", message))?;
    record_detail("controller", generation, "created");
    Ok(controller)
}

/// Sizes and marks the controller visible, then reads both facts back.
/// This catches a controller object that exists but has no nonzero
/// visible surface, which environment creation alone cannot detect.
fn configure_controller(
    controller: &ICoreWebView2Controller,
    parent: usize,
) -> Result<(), ProbeError> {
    let mut client = windows_sys::Win32::Foundation::RECT::default();
    // SAFETY: `client` is valid stack storage and `parent` is the live
    // fixture child HWND on this thread.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(
            parent as windows_sys::Win32::Foundation::HWND,
            &raw mut client,
        );
    }
    let width = (client.right - client.left).max(1);
    let height = (client.bottom - client.top).max(1);
    let bounds = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    // SAFETY: the controller is live and owned by this thread.
    unsafe {
        controller
            .SetBounds(bounds)
            .and_then(|()| controller.SetIsVisible(true))
    }
    .map_err(|error| ProbeError::new("configure", format!("bounds/visibility: {error}")))?;

    let mut read_bounds = RECT::default();
    let mut visible = BOOL::default();
    // SAFETY: both output pointers are valid stack storage.
    unsafe {
        controller
            .Bounds(&raw mut read_bounds)
            .and_then(|()| controller.IsVisible(&raw mut visible))
    }
    .map_err(|error| ProbeError::new("configure", format!("readback: {error}")))?;
    if !visible.as_bool()
        || read_bounds.right <= read_bounds.left
        || read_bounds.bottom <= read_bounds.top
    {
        return Err(ProbeError::new(
            "configure",
            format!(
                "controller not visibly bounded: visible={} bounds={},{},{},{}",
                visible.as_bool(),
                read_bounds.left,
                read_bounds.top,
                read_bounds.right,
                read_bounds.bottom
            ),
        ));
    }
    Ok(())
}

/// Navigates to the fixed local HTML string and waits for the real
/// navigation-complete event. Success is read from `WebView2`'s event
/// arguments rather than inferred from callback arrival.
fn navigate_fixed_content(webview: &ICoreWebView2, generation: u32) -> Result<(), ProbeError> {
    let (tx, rx) = mpsc::channel();
    let handler = NavigationCompletedEventHandler::create(Box::new(move |_webview, args| {
        record_owner_event("webview2.navigation");
        let result = navigation_result(args);
        let _ = tx.send(result);
        Ok(())
    }));
    let mut token = 0_i64;
    // SAFETY: `token` is valid stack storage and the handler is live for
    // the registration call. The handler itself remains alive in this
    // frame until the event is removed.
    unsafe { webview.add_NavigationCompleted(&handler, &raw mut token) }.map_err(|error| {
        ProbeError::new("navigation", format!("add completion handler: {error}"))
    })?;
    let html = wide_str(FIXED_HTML);
    // SAFETY: `html` outlives the synchronous NavigateToString call; the
    // HTML is a fixed local string, not network input.
    let start = unsafe { webview.NavigateToString(PCWSTR(html.as_ptr())) };
    if let Err(error) = start {
        record_owner_event("webview2.navigation");
        return Err(ProbeError::new(
            "navigation",
            format!("navigate start: {error}"),
        ));
    }
    let result = pump_until(&rx, STAGE_TIMEOUT, "navigation")?;
    // Best-effort unregistration after the generation's one navigation.
    // SAFETY: the token came from the successful registration above.
    unsafe {
        let _ = webview.remove_NavigationCompleted(token);
    }
    result.map_err(|message| ProbeError::new("navigation", message))?;
    record_detail("navigation", generation, "fixed-content-success");
    Ok(())
}

fn navigation_result(
    args: Option<
        webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2NavigationCompletedEventArgs,
    >,
) -> Result<(), String> {
    let Some(args) = args else {
        return Err("navigation event returned no args".to_owned());
    };
    let mut success = BOOL::default();
    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
    // SAFETY: both output pointers are valid stack storage.
    unsafe {
        if let Err(error) = args
            .IsSuccess(&raw mut success)
            .and_then(|()| args.WebErrorStatus(&raw mut status))
        {
            return Err(format!("navigation args query: {error}"));
        }
    }
    if success.as_bool() {
        Ok(())
    } else {
        Err(format!(
            "navigation unsuccessful, web error status {}",
            status.0
        ))
    }
}

/// Executes one bounded script against the loaded DOM. Receiving the
/// exact fixed token through `WebView2`'s async completion is the
/// response oracle: the browser process is alive and the document is
/// the content this fixture navigated to.
fn execute_response_probe(webview: &ICoreWebView2, generation: u32) -> Result<(), ProbeError> {
    let (tx, rx) = mpsc::channel();
    let handler =
        ExecuteScriptCompletedHandler::create(Box::new(move |error_code, result_json| {
            record_owner_event("webview2.script");
            let result = match error_code {
                Ok(()) => Ok(result_json),
                Err(error) => Err(format!(
                    "script completion HRESULT 0x{:08x}",
                    error.code().0.cast_unsigned()
                )),
            };
            let _ = tx.send(result);
            Ok(())
        }));
    let script = wide_str(RESPONSE_SCRIPT);
    // SAFETY: `script` outlives this synchronous ExecuteScript call and
    // the handler remains alive until completion.
    let start = unsafe { webview.ExecuteScript(PCWSTR(script.as_ptr()), &handler) };
    if let Err(error) = start {
        record_owner_event("webview2.script");
        return Err(ProbeError::new("script", format!("script start: {error}")));
    }
    let result = pump_until(&rx, STAGE_TIMEOUT, "script")?
        .map_err(|message| ProbeError::new("script", message))?;
    let expected = format!("\"{FIXED_TOKEN}\"");
    if result != expected {
        return Err(ProbeError::new(
            "script",
            format!("unexpected response {result:?}, expected {expected:?}"),
        ));
    }
    record_detail("script", generation, "fixed-token-response");
    Ok(())
}

/// Captures the composited `WebView` contents as PNG into an in-memory
/// COM stream and validates the decoded pixels for the fixed background
/// and bright text. This is stronger than navigation/script success
/// alone: the fixed content must reach `WebView2`'s rendering surface.
fn capture_render_probe(webview: &ICoreWebView2, generation: u32) -> Result<(), ProbeError> {
    // SAFETY: a null HGLOBAL asks COM to allocate the backing memory;
    // `true` makes the returned stream own that allocation.
    let stream = unsafe { CreateStreamOnHGlobal(HGLOBAL::default(), true) }
        .map_err(|error| ProbeError::new("capture", format!("memory stream: {error}")))?;
    let (tx, rx) = mpsc::channel();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |error_code| {
        record_owner_event("webview2.capture");
        let result = match error_code {
            Ok(()) => Ok(()),
            Err(error) => Err(format!(
                "capture completion HRESULT 0x{:08x}",
                error.code().0.cast_unsigned()
            )),
        };
        let _ = tx.send(result);
        Ok(())
    }));
    // SAFETY: `stream` and `handler` outlive the synchronous start and
    // completion is bounded by `pump_until` before either is dropped.
    let start = unsafe {
        webview.CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &handler,
        )
    };
    if let Err(error) = start {
        record_owner_event("webview2.capture");
        return Err(ProbeError::new(
            "capture",
            format!("capture start: {error}"),
        ));
    }
    pump_until(&rx, STAGE_TIMEOUT, "capture")?
        .map_err(|message| ProbeError::new("capture", message))?;
    let bytes = read_stream(&stream)?;
    if bytes.len() <= PNG_SIGNATURE.len() || !bytes.starts_with(&PNG_SIGNATURE) {
        return Err(ProbeError::new(
            "capture",
            format!("invalid PNG capture, {} bytes", bytes.len()),
        ));
    }
    let pixel_evidence =
        validate_rendered_png(&bytes).map_err(|message| ProbeError::new("capture", message))?;
    record_detail(
        "capture",
        generation,
        &format!("png-{}-bytes-{pixel_evidence}", bytes.len()),
    );
    Ok(())
}

/// Decodes the captured PNG and requires the fixed content's rendered
/// pixel evidence: the page's exact dark background over most of the
/// surface plus bright text pixels. This distinguishes a composited
/// fixed-content surface from a transparent, black, or uniform capture
/// much more strongly than a PNG signature alone.
fn validate_rendered_png(bytes: &[u8]) -> Result<String, String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("PNG decode start: {error}"))?;
    let buffer_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG output size unavailable".to_owned())?;
    let mut frame = vec![0_u8; buffer_size];
    let info = reader
        .next_frame(&mut frame)
        .map_err(|error| format!("PNG frame decode: {error}"))?;
    if info.bit_depth != png::BitDepth::Eight {
        return Err(format!("unexpected PNG bit depth {:?}", info.bit_depth));
    }
    if !matches!(info.color_type, png::ColorType::Rgb | png::ColorType::Rgba) {
        return Err(format!("unexpected PNG color type {:?}", info.color_type));
    }
    if info.width < 100 || info.height < 100 {
        return Err(format!(
            "captured surface too small: {}x{}",
            info.width, info.height
        ));
    }
    let channels = info.color_type.samples();
    let pixels = &frame[..info.buffer_size()];
    let pixel_count = usize::try_from(info.width)
        .ok()
        .and_then(|width| width.checked_mul(usize::try_from(info.height).ok()?))
        .ok_or_else(|| "captured dimensions overflow".to_owned())?;
    let mut background = 0_usize;
    let mut bright_text = 0_usize;
    let mut opaque = 0_usize;
    for pixel in pixels.chunks_exact(channels) {
        let (red, green, blue) = (pixel[0], pixel[1], pixel[2]);
        let alpha = if channels == 4 { pixel[3] } else { u8::MAX };
        if alpha > 0 {
            opaque += 1;
        }
        if red.abs_diff(0x12) <= 2 && green.abs_diff(0x34) <= 2 && blue.abs_diff(0x56) <= 2 {
            background += 1;
        }
        if alpha > 0 && red > 230 && green > 230 && blue > 230 {
            bright_text += 1;
        }
    }
    if opaque * 100 / pixel_count.max(1) < 95 {
        return Err(format!(
            "capture is not opaque: opaque={opaque} pixels={pixel_count}"
        ));
    }
    if background * 2 < pixel_count {
        return Err(format!(
            "fixed background covers too little of the capture: background={background} pixels={pixel_count}"
        ));
    }
    if bright_text == 0 {
        return Err("fixed content produced no bright text pixels".to_owned());
    }
    Ok(format!(
        "{}x{}-bg{}-text{}",
        info.width, info.height, background, bright_text
    ))
}

/// Reads back a bounded in-memory stream after capture completion.
fn read_stream(stream: &IStream) -> Result<Vec<u8>, ProbeError> {
    // SAFETY: the stream is live; the seek uses the COM-defined origin.
    unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }
        .map_err(|error| ProbeError::new("capture", format!("stream seek: {error}")))?;
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let mut read = 0_u32;
        // SAFETY: `chunk` is valid writable memory for `chunk.len()` and
        // `read` is a valid out-pointer.
        let hresult = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast(),
                u32::try_from(chunk.len()).unwrap_or(u32::MAX),
                Some(&raw mut read),
            )
        };
        if hresult.is_err() {
            return Err(ProbeError::new(
                "capture",
                format!("stream read HRESULT 0x{:08x}", hresult.0.cast_unsigned()),
            ));
        }
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read as usize]);
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(ProbeError::new(
                "capture",
                "PNG capture exceeds 8 MiB bound",
            ));
        }
    }
    Ok(bytes)
}

/// Boundedly services this thread's existing Win32 queue while waiting
/// for one `WebView2` callback result. `PeekMessage` plus a one-millisecond
/// sleep keeps the timeout live even when no further message is posted;
/// every removed message receives the ordinary translate/dispatch pair,
/// so this nests in the runner pump instead of starving or replacing it.
fn pump_until<T>(
    receiver: &Receiver<T>,
    timeout: Duration,
    stage: &'static str,
) -> Result<T, ProbeError> {
    let deadline = Instant::now() + timeout;
    loop {
        match receiver.try_recv() {
            Ok(result) => return Ok(result),
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(ProbeError::new(stage, "completion channel disconnected"));
            }
        }
        if Instant::now() >= deadline {
            return Err(ProbeError::new(
                stage,
                format!("timed out after {} ms", timeout.as_millis()),
            ));
        }
        let mut msg = MSG::default();
        // SAFETY: `msg` is valid stack storage, the null HWND pumps this
        // thread's queue, and PM_REMOVE dispatches each queued message once.
        let removed = unsafe { PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) };
        if removed == 0 {
            std::thread::sleep(Duration::from_millis(1));
        } else {
            // SAFETY: `msg` is the message removed above; this is the
            // standard translate/dispatch pump shape.
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
        }
    }
}

/// Per-generation explicit `WebView2` user-data folder. A generation-
/// scoped child avoids sharing browser-profile locks across close/reopen
/// while staying entirely under the test-provided root or `%TEMP%`.
/// This is plugin runtime profile state rather than test fixture output, and
/// it already has the dedicated `USER_DATA_ROOT_ENV` override, so the
/// test-fixture override intentionally does not apply here.
fn user_data_dir(generation: u32) -> PathBuf {
    let root = std::env::var_os(USER_DATA_ROOT_ENV).map_or_else(
        || std::env::temp_dir().join(format!("rvf-wv2-{}", std::process::id())),
        PathBuf::from,
    );
    root.join(format!("generation-{generation}"))
}

fn wide_str(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os_string(text: &std::ffi::OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Writes one owner-affinity row using exactly the strict schema the
/// export test parses. The event name is the only `WebView2`-specific
/// part; pid/tid/apartment remain the independent thread evidence.
fn record_owner_event(event: &str) {
    let Some(path) = std::env::var_os("RUVIFORM_OWNER_AFFINITY_LOG").map(PathBuf::from) else {
        return;
    };
    let instance = std::env::var(INSTANCE_ENV)
        .ok()
        .or_else(|| std::env::var(RF1379_INSTANCE_ENV).ok())
        .and_then(|value| value.parse::<u32>().ok())
        .map_or_else(|| "-".to_owned(), |value| value.to_string());
    let mut apartment = -1;
    let mut qualifier = -1;
    // SAFETY: both output pointers are valid stack slots. The query is
    // thread-local, initializes no COM apartment, and failure remains
    // visible through the -1 sentinels and returned HRESULT.
    let hresult = unsafe { CoGetApartmentType(&raw mut apartment, &raw mut qualifier) };
    // SAFETY: reads only the calling thread's Win32 id.
    let tid = unsafe { GetCurrentThreadId() };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "rvf-owner-affinity-v1 event={event} instance={instance} pid={} tid={tid} apartment={apartment} qualifier={qualifier} apt_hresult=0x{:08x}",
            std::process::id(),
            hresult.cast_unsigned()
        );
    }
}

/// Writes a whitespace-safe diagnostic row outside the oracle schema.
fn record_detail(event: &str, generation: u32, detail: &str) {
    let Some(path) = std::env::var_os(DETAIL_LOG_ENV).map(PathBuf::from) else {
        return;
    };
    let detail: String = detail
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .chars()
        .take(180)
        .collect();
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "rvf-wv2-detail-v1 event={event} generation={generation} pid={} detail={detail}",
            std::process::id()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bounded waiter must report timeout even when no further
    /// window message arrives; this is the negative half of the async
    /// failure detection contract and initializes no COM apartment.
    #[test]
    fn pump_until_reports_quiet_timeout() {
        let (_tx, rx) = mpsc::channel::<()>();
        let started = Instant::now();
        let error = pump_until(&rx, Duration::from_millis(20), "timeout-test")
            .expect_err("a never-completing operation must time out");
        assert!(
            error.message.contains("timed out"),
            "unexpected timeout error: {error}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "quiet timeout must be bounded"
        );
    }

    /// A completion error is propagated rather than treated as success.
    #[test]
    fn pump_until_propagates_completion_error() {
        let (tx, rx) = mpsc::channel();
        tx.send(Err::<(), _>("callback failed".to_owned())).unwrap();
        let result = pump_until(&rx, Duration::from_millis(20), "error-test").unwrap();
        assert_eq!(result, Err("callback failed".to_owned()));
    }
}
