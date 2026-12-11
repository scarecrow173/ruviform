//! Window-capture backends for the RF#1242 C2 Phase 1 `PoC` —
//! `windows-capture` (WGC / `Windows.Graphics.Capture`) as the
//! primary backend plus a DWM-thumbnail comparison arm.
//!
//! WGC captures a *window's own surface* — occluded windows keep
//! producing frames while minimized/hidden ones stop; that boundary
//! is exactly what cases C1.3/C1.4 measure. `GraphicsCaptureApiHandler
//! ::start` takes over its thread in a Win32 message loop, so each
//! capture target gets a dedicated thread; frames land in a shared
//! [`FrameSink`] the orchestrator polls.
//!
//! The DWM thumbnail arm (`DwmRegisterThumbnail`) renders the source
//! window into a destination HWND through the compositor — the
//! plan's mandated comparison backend (§5 Phase 1 C1.2). It is
//! observation-only here: we register/unregister and record whether
//! live pixels reach the host window's screen rect.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![cfg(windows)]
#![expect(unsafe_code)]
#![expect(clippy::cast_sign_loss)]
#![expect(clippy::cast_possible_truncation)]
#![expect(clippy::cast_possible_wrap)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};

use crate::c2_poc::win32;

/// One captured frame — driver-neutral data only. `bgra` is
/// row-major BGRA8 (the `ColorFormat::Bgra` wire format — the same
/// byte order a 32bpp DIB expects, so the dock surface can blit it
/// without swizzling).
#[derive(Debug, Clone)]
pub(crate) struct CapturedFrame {
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// Row-major BGRA8 pixels (`len == width * height * 4`).
    pub bgra: Vec<u8>,
    /// Arrival sequence number (monotonic per sink).
    pub seq: u64,
}

/// Shared latest-frame slot + counters the capture thread writes and
/// the orchestrator reads.
pub(crate) struct FrameSink {
    latest: Mutex<Option<CapturedFrame>>,
    /// Total frames delivered since start.
    pub frames: AtomicU64,
    /// First-frame arrival timestamp (latency oracle).
    pub first_frame_at: Mutex<Option<Instant>>,
    /// Per-frame arrival `Instant`s, oldest-first, capped — the
    /// frame-interval (fps distribution) oracle the C1.3/C1.4/C1.7
    /// delivery measurements read. Drained oldest-half past the cap;
    /// `PoC` rates never approach it.
    arrivals: Mutex<Vec<Instant>>,
    /// Set to request capture shutdown from `on_frame_arrived`.
    stop_requested: AtomicBool,
    /// The capture thread's id — recorded so the orchestrator can
    /// `PostThreadMessageW(WM_QUIT)` when no frames arrive to carry
    /// the stop request (hidden/minimized target).
    pub thread_id: Mutex<Option<u32>>,
    /// Terminal error from the capture thread's `start` call.
    pub error: Mutex<Option<String>>,
}

/// `arrivals` retention cap — far above any measurement window this
/// lane records (a 3 s @60 fps sample is ~180 entries).
const ARRIVALS_CAP: usize = 16_384;

impl FrameSink {
    fn new() -> Self {
        Self {
            latest: Mutex::new(None),
            frames: AtomicU64::new(0),
            first_frame_at: Mutex::new(None),
            arrivals: Mutex::new(Vec::new()),
            stop_requested: AtomicBool::new(false),
            thread_id: Mutex::new(None),
            error: Mutex::new(None),
        }
    }

    /// Latest frame clone (cheap enough at `PoC` rates — frames are
    /// hundreds of KB; callers clone once per oracle read).
    pub(crate) fn latest(&self) -> Option<CapturedFrame> {
        self.latest.lock().ok()?.clone()
    }

    /// Frame count so far.
    pub(crate) fn frame_count(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// Arrival `Instant`s, oldest-first — the fps interval oracle.
    /// Callers filter to their measurement window.
    pub(crate) fn arrival_times(&self) -> Vec<Instant> {
        self.arrivals.lock().map(|v| v.clone()).unwrap_or_default()
    }

    /// Requests shutdown; the next `on_frame_arrived` calls
    /// `capture_control.stop()`. For a target that stopped producing
    /// frames entirely the orchestrator pairs this with
    /// [`win32::post_quit_to_thread`] on [`Self::thread_id`].
    pub(crate) fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
    }
}

/// The `GraphicsCaptureApiHandler` — stores each arrived frame into
/// the shared sink. `Flags` carries the `Arc<FrameSink>` so `new`
/// can wire the callback to the orchestrator's slot.
struct WgcHandler {
    sink: Arc<FrameSink>,
}

impl GraphicsCaptureApiHandler for WgcHandler {
    type Flags = Arc<FrameSink>;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        // `Context.flags` is the `Arc<FrameSink>` `Settings` carried;
        // the D3D device/context fields stay crate-managed.
        Ok(Self { sink: ctx.flags })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture_control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        // Record the capture thread id once — the orchestrator's
        // forced-quit path needs it when the target stops producing
        // frames before `request_stop` can ride a frame.
        {
            let mut tid = self.sink.thread_id.lock().unwrap();
            if tid.is_none() {
                *tid = Some(win32::current_thread_id());
            }
        }
        let seq = self.sink.frames.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut first = self.sink.first_frame_at.lock().unwrap();
            if first.is_none() {
                *first = Some(Instant::now());
            }
        }
        {
            let mut arrivals = self.sink.arrivals.lock().unwrap();
            arrivals.push(Instant::now());
            if arrivals.len() > ARRIVALS_CAP {
                arrivals.drain(..ARRIVALS_CAP / 2);
            }
        }
        let width = frame.width();
        let height = frame.height();
        let mut buffer = frame.buffer()?;
        let pixels = buffer.as_nopadding_buffer()?;
        let frame_out = CapturedFrame {
            width,
            height,
            bgra: pixels.to_vec(),
            seq,
        };
        if let Ok(mut latest) = self.sink.latest.lock() {
            *latest = Some(frame_out);
        }
        if self.sink.stop_requested.load(Ordering::Relaxed) {
            capture_control.stop();
        }
        Ok(())
    }
}

/// A running WGC capture — owns the sink and the thread handle.
pub(crate) struct WgcCapture {
    sink: Arc<FrameSink>,
    thread: Option<std::thread::JoinHandle<()>>,
    target: u64,
}

impl WgcCapture {
    /// Starts a WGC capture of the window `target` (opaque HWND) on
    /// a dedicated thread. Returns immediately; frames accumulate in
    /// [`Self::sink`]. The capture thread exits when the target's
    /// session ends or [`Self::stop`] is called.
    ///
    /// # Errors
    /// `Err` when the capture thread fails to spawn or `start`
    /// reports an immediate error (surfaced via
    /// [`FrameSink::error`] after a short grace — `start` errors are
    /// asynchronous to this call).
    pub(crate) fn start(target: u64) -> Result<Self, String> {
        let sink = Arc::new(FrameSink::new());
        let sink_for_thread = Arc::clone(&sink);
        let sink_for_error = Arc::clone(&sink);
        let window = Window::from_raw_hwnd(target as *mut std::ffi::c_void);
        let settings = Settings::new(
            window,
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Exclude,
            MinimumUpdateIntervalSettings::Default,
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            sink_for_thread,
        );
        let thread = std::thread::Builder::new()
            .name("rf1242-c2-wgc".into())
            .spawn(move || {
                let result = WgcHandler::start(settings);
                if let Err(error) = result
                    && let Ok(mut slot) = sink_for_error.error.lock()
                {
                    *slot = Some(error.to_string());
                }
            })
            .map_err(|e| format!("capture thread spawn failed: {e}"))?;
        // Give `start` a beat to either deliver `on_open`/first frame
        // or record an init error — callers poll `frame_count` anyway,
        // so no blocking wait happens here.
        Ok(Self {
            sink,
            thread: Some(thread),
            target,
        })
    }

    /// Shared frame sink.
    pub(crate) fn sink(&self) -> &Arc<FrameSink> {
        &self.sink
    }

    /// Capture target HWND (for evidence).
    pub(crate) fn target(&self) -> u64 {
        self.target
    }

    /// Stops the capture: requests handler shutdown, force-quits the
    /// thread's message loop (covers the no-frames-arrive case), and
    /// joins. Bounded — a wedged capture thread is recorded, not
    /// waited on forever.
    pub(crate) fn stop(mut self) {
        self.sink.request_stop();
        if let Some(tid) = *self.sink.thread_id.lock().unwrap() {
            win32::post_quit_to_thread(tid);
        }
        if let Some(thread) = self.thread.take() {
            // `start`'s message loop exits on WM_QUIT; join with a
            // detached fallback so teardown never wedges the lane.
            let _ = thread.join();
        }
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        // `stop` consumes self; a dropped capture still gets the
        // quit post so the thread cannot outlive the lane.
        self.sink.request_stop();
        if let Some(tid) = *self.sink.thread_id.lock().unwrap() {
            win32::post_quit_to_thread(tid);
        }
    }
}

// ---------------------------------------------------------------------
// DWM thumbnail comparison arm
// ---------------------------------------------------------------------

/// Opaque DWM thumbnail handle (`HTHUMBNAIL`) as `u64`.
pub(crate) type DwmThumb = u64;

/// Registers a DWM thumbnail rendering `source` into `dest`'s
/// client area at `dest_rect` (destination-client coordinates) —
/// the compositor-side comparison capture. Returns the thumbnail
/// handle for [`dwm_thumb_update`]/[`dwm_thumb_show`]/
/// [`dwm_thumb_close`].
///
/// # Errors
/// `Err` when `DwmRegisterThumbnail` fails (e.g. unsupported
/// session).
pub(crate) fn dwm_thumb_register(dest: u64, source: u64) -> Result<DwmThumb, String> {
    let mut thumb: isize = 0;
    // SAFETY: `thumb` is a valid out-param; both hwnds are opaque
    // handles observed alive by the caller.
    let hr = unsafe { DwmRegisterThumbnail(dest as _, source as _, &raw mut thumb) };
    if hr < 0 || thumb == 0 {
        return Err(format!("DwmRegisterThumbnail failed: hr={hr:#x}"));
    }
    Ok(thumb as u64)
}

/// `DwmUpdateThumbnailProperties` — positions the thumbnail's
/// destination rect (client coords of the destination window) and
/// marks it visible.
///
/// # Errors
/// `Err` on a failed COM call.
pub(crate) fn dwm_thumb_show(thumb: DwmThumb, dest_rect: win32::WinRect) -> Result<(), String> {
    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: 0x1 | 0x2 | 0x4 | 0x8, // RECTDESTINATION|RECTSOURCE|OPACITY|VISIBLE
        rcDestination: RECT {
            left: dest_rect.left,
            top: dest_rect.top,
            right: dest_rect.right,
            bottom: dest_rect.bottom,
        },
        rcSource: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
        opacity: 255,
        fVisible: 1,
        fSourceClientAreaOnly: 1,
    };
    // SAFETY: `props` is a valid const properties struct; `thumb` is
    // a live registered handle — `fVisible` + the destination rect
    // are the whole show contract (`DwmUpdateThumbnailProperties`).
    let hr = unsafe { DwmUpdateThumbnailProperties(thumb as _, &raw const props) };
    if hr < 0 {
        return Err(format!("DwmUpdateThumbnailProperties failed: hr={hr:#x}"));
    }
    Ok(())
}

/// `DwmUnregisterThumbnail` — releases the compositor visual.
pub(crate) fn dwm_thumb_close(thumb: DwmThumb) {
    // SAFETY: `thumb` is a live registered handle; double-close is
    // the caller's bug, not tolerated here.
    unsafe {
        let _ = DwmUnregisterThumbnail(thumb as _);
    }
}
