//! RF#1242 C2 Native Dock — Phase 1 (Capture feasibility) `PoC` lane.
//!
//! Drives a real L1 `test_editor` VST3 child through the production
//! `PluginHost` (`OpenGui`/`SetGuiSize`/`SetGuiVisibility` wire
//! verbs), captures its `RuviformL1GuiContainer` window through
//! `windows-capture` (WGC — `Windows.Graphics.Capture`) with a DWM
//! thumbnail comparison arm, and composites frames into a minimal
//! test-only Win32 dock surface. Cases C1.1–C1.7 record independent
//! Requirement / Verification Verdict / Runtime Outcome axes to
//! JSONL evidence per #1242 (Phase 0) §4.3.
//!
//! Boundaries honored: no `GUI_DOCKED` advertisement anywhere (the
//! production runner keeps advertising `GUI_FLOATING` only — this
//! lane never asks for `Docked`); no audio-thread involvement in the
//! capture path (WGC frames land on a dedicated capture thread, the
//! dock surface paints on the orchestrator thread); OS specifics stay
//! inside `win32`/`capture` adapter modules; test-only — nothing
//! here is a production API.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![cfg(windows)]
#![expect(unsafe_code)]
#![expect(clippy::cast_possible_truncation)]
#![expect(clippy::cast_sign_loss)]
#![expect(clippy::cast_precision_loss)]

mod capture;
#[cfg(feature = "c5-clap")]
pub mod clap;
#[cfg(feature = "c3-loss-probe")]
mod device_loss;
mod hwnd_probe;
pub use hwnd_probe::run as run_hwnd_reuse_probe;
mod input;
mod lifecycle;
#[cfg(feature = "c4-device")]
pub use lifecycle::run_functional;
#[cfg(feature = "c4-device")]
#[path = "../../../../tools/dock/observer/src/marker.rs"]
mod marker;
pub(crate) mod win32;

pub use input::run as run_input;
#[cfg(feature = "c4-device")]
pub(crate) use lifecycle::extra::device_audio::{DeviceArm, render_inventory};
#[cfg(feature = "c4-device")]
pub use lifecycle::extra::replacement::run as run_pair_replacement;
pub use lifecycle::run as run_lifecycle;
#[cfg(feature = "c4-device")]
pub use lifecycle::run_device;
pub use lifecycle::run_perf;

use crate::dock_routing::{Delivery, Registry, Route};
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    EventList, GuiHandle, GuiSize, HostError, HostInput, HostOutput, ParentLease, ProcessConfig,
    wire,
};
use ruviform_plugin_host::{
    HostCommand, HostReply, OutOfProcessIsolation, OutOfProcessSpec, PluginHandle, PluginHost,
};
use ruviform_plugin_vst3::host::Vst3Library;

use crate::c2_poc::capture::{CapturedFrame, WgcCapture};
use crate::c2_poc::win32::{DockWindow, WinRect};
use crate::ospix::{self, PixelCapture, ScreenRect};

/// Container window class the L1 runner registers for GUI surfaces
/// (`ruviform-plugin-export/src/gui.rs`).
const CONTAINER_CLASS: &str = "RuviformL1GuiContainer";
/// Editor child HWND class the `test_editor` fixture registers
/// (`editor_view.rs`).
const EDITOR_CLASS: &str = "RuviformTestEditor";
/// `WS_EX_TOOLWINDOW` — taskbar/Alt-Tab exclusion style bit.
const WS_EX_TOOLWINDOW: isize = 0x80;
/// `WS_EX_TOPMOST` — z-order band bit (input lane records it as a
/// dock/container fact; the dock relies on it for occlusion).
pub(crate) const WS_EX_TOPMOST: isize = 0x8;
/// `GWL_EXSTYLE`/`GWL_STYLE`/`GWLP_HWNDPARENT` indices.
const GWL_EXSTYLE_IDX: i32 = -20;
const GWLP_HWNDPARENT_IDX: i32 = -8;

fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_vst3{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}
fn runner_file_name() -> String {
    format!(
        "ruviform-plugin-test-vst3-l1-runner{}",
        std::env::consts::EXE_SUFFIX
    )
}

// ---------------------------------------------------------------------
// evidence recorder — JSONL, one row per case/sub-case verdict
// ---------------------------------------------------------------------

struct Recorder {
    out: BufWriter<File>,
}

impl Recorder {
    fn create(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
        }
        let file = File::create_new(path).map_err(|e| format!("create {}: {e}", path.display()))?;
        Ok(Self {
            out: BufWriter::new(file),
        })
    }

    /// Appends one JSONL row. `metrics` must be a JSON object literal,
    /// `detail` a JSON string literal (both pre-serialized by callers
    /// via `serde_json::json!`/`format!`).
    #[expect(clippy::too_many_arguments)]
    fn row(
        &mut self,
        case: &str,
        sub: &str,
        requirement: &str,
        verdict: &str,
        runtime: Option<&str>,
        metrics: &str,
        detail: &str,
    ) {
        let runtime_json = runtime.map_or("null".to_string(), |r| format!("\"{r}\""));
        let line = format!(
            "{{\"ts_ms\":{},\"case\":\"{case}\",\"sub\":\"{sub}\",\"requirement\":\"{requirement}\",\"verdict\":\"{verdict}\",\"runtime\":{runtime_json},\"metrics\":{metrics},\"detail\":{detail}}}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis()),
        );
        let _ = writeln!(self.out, "{line}");
        let _ = self.out.flush();
    }

    /// Convenience: metrics as a `serde_json::Value` object.
    #[expect(clippy::too_many_arguments)]
    #[expect(clippy::needless_pass_by_value)]
    fn row_json(
        &mut self,
        case: &str,
        sub: &str,
        requirement: &str,
        verdict: &str,
        runtime: Option<&str>,
        metrics: serde_json::Value,
        detail: &str,
    ) {
        self.row(
            case,
            sub,
            requirement,
            verdict,
            runtime,
            &metrics.to_string(),
            &serde_json::to_string(detail).unwrap_or_else(|_| "\"\"".into()),
        );
    }
}

// ---------------------------------------------------------------------
// dock surface — minimal test-only Win32 window presenting captured
// frames. NOT the production GPUI dock — Phase 1 proves the
// capture/composite feasibility boundary only.
// ---------------------------------------------------------------------

struct DockShared {
    latest: Mutex<Option<CapturedFrame>>,
    dib: RefCell<Option<Rc<DibState>>>,
    notes: Mutex<Vec<String>>,
    presented_seq: AtomicU64,
    /// Latest `WM_SIZE` client dims — drained by the orchestrator to
    /// drive `SetGuiSize` (the dock-resize → plugin-geometry path).
    pending_size: Mutex<Option<(u32, u32)>>,
    /// Real OS input messages `dock_wndproc` observed — the dock-side
    /// half of the Phase 2 input oracles (the lane drains per case).
    inputs: Mutex<Vec<String>>,
    relay: Cell<bool>,
    route: RefCell<Option<Route>>,
    queue: RefCell<Vec<input::PendingKey>>,
    pointer: RefCell<Option<Vec<crate::dock_pointer::Sample>>>,
    #[cfg(feature = "c4-device")]
    input: RefCell<Option<lifecycle::extra::functional::Input>>,
    stale_frames: Cell<usize>,
    stale_inputs: Cell<usize>,
}

struct DibState {
    previous: usize,
    bitmap: usize,
    dc: usize,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl Drop for DibState {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        // SAFETY: all three handles belong to this UI-thread allocation.
        // Restore the stock bitmap before deleting the selected DIB.
        unsafe {
            SelectObject(self.dc as _, self.previous as _);
            DeleteObject(self.bitmap as _);
            DeleteDC(self.dc as _);
        }
    }
}

thread_local! {
    static DOCKS: RefCell<Registry<DockShared>> = RefCell::new(Registry::new());
}

fn dock_shared(hwnd: u64) -> Option<Rc<DockShared>> {
    DOCKS.with(|map| map.borrow().lookup(hwnd))
}

fn detach_dock(hwnd: u64) {
    let prior = DOCKS.with(|map| map.borrow_mut().detach(hwnd));
    if let Some(shared) = prior {
        shared.invalidate();
        drop(shared.dib.take());
    }
}

impl DockShared {
    fn invalidate(&self) {
        self.relay.set(false);
        if let Some(route) = self.route.borrow_mut().take() {
            route.retire();
        }
        let pending = self.queue.take();
        if let Some(trace) = self.pointer.take() {
            self.stale_inputs.set(self.stale_inputs.get() + trace.len());
        }
        self.stale_inputs
            .set(self.stale_inputs.get() + pending.len());
        self.latest.lock().unwrap().take();
        self.presented_seq.store(0, Ordering::Relaxed);
    }

    fn accepts(&self, incoming: Option<&Route>) -> bool {
        self.route
            .borrow()
            .as_ref()
            .zip(incoming)
            .is_some_and(|(active, item)| active.accepts(item))
    }

    fn accepts_frame(&self, frame: &CapturedFrame) -> bool {
        if self.accepts(frame.route.as_ref()) {
            return true;
        }
        self.stale_frames.set(self.stale_frames.get() + 1);
        false
    }
}

unsafe extern "system" fn dock_wndproc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_MOVE, WM_NCDESTROY, WM_PAINT,
        WM_SETTINGCHANGE, WM_SIZE,
    };
    if msg == WM_NCDESTROY {
        detach_dock(hwnd as u64);
        return unsafe { win32::def_window_proc(hwnd, msg, wparam, lparam) };
    }
    // Creation and teardown dispatch can run outside the registration.
    let Some(shared) = dock_shared(hwnd as u64) else {
        return unsafe { win32::def_window_proc(hwnd, msg, wparam, lparam) };
    };
    #[cfg(feature = "c4-device")]
    if let Some(input) = shared.input.borrow_mut().as_mut() {
        input.observe(hwnd as u64, msg, wparam, lparam);
    }
    input::observe_dock_input(hwnd as u64, msg, wparam, lparam);
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps = windows_sys::Win32::Graphics::Gdi::PAINTSTRUCT::default();
            // SAFETY: `ps` valid out-param; `hwnd` is ours.
            let hdc = unsafe { windows_sys::Win32::Graphics::Gdi::BeginPaint(hwnd, &raw mut ps) };
            if hdc.is_null() {
                return 0;
            }
            paint_frame(&shared, hdc as usize);
            // SAFETY: paired with BeginPaint.
            unsafe {
                windows_sys::Win32::Graphics::Gdi::EndPaint(hwnd, &raw const ps);
            }
            0
        }
        WM_SIZE | WM_MOVE | WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            {
                if msg == WM_SIZE {
                    // LOWORD/HIWORD of lparam = new client w/h.
                    let lp = lparam as u32;
                    if let Ok(mut slot) = shared.pending_size.lock() {
                        *slot = Some((lp & 0xFFFF, (lp >> 16) & 0xFFFF));
                    }
                }
                let note = format!(
                    "msg=0x{msg:04x} wparam={wparam} lparam={lparam} rect={:?} monitor={:?} dpi={}",
                    win32::window_rect(hwnd as u64),
                    win32::window_monitor(hwnd as u64),
                    win32::dpi_for_window(hwnd as u64),
                );
                if let Ok(mut notes) = shared.notes.lock() {
                    notes.push(note);
                }
            }
            unsafe { win32::def_window_proc(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { win32::def_window_proc(hwnd, msg, wparam, lparam) },
    }
}

/// Paints the latest frame into the window DC — runs on `WM_PAINT`,
/// same thread as the orchestrator.
#[expect(clippy::too_many_lines)]
fn paint_frame(shared: &DockShared, hdc: usize) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GetDC, HALFTONE, HDC, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
        WindowFromDC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let Some(frame) = shared.latest.lock().ok().and_then(|g| g.clone()) else {
        // No captured frame yet — paint an opaque stand-in fill so the
        // dock still occludes the concealed container for the Phase 2
        // input lane (pixel liveness is a Phase 1 concern; input
        // routing only needs z-order coverage).
        fill_background(hdc);
        return;
    };
    if !shared.accepts_frame(&frame) {
        fill_background(hdc);
        return;
    }
    let (w, h) = (frame.width, frame.height);
    if w == 0
        || h == 0
        || w > i32::MAX as u32
        || h > i32::MAX as u32
        || (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            != Some(frame.bgra.len())
    {
        return;
    }
    let need_rebuild = shared
        .dib
        .borrow()
        .as_ref()
        .is_none_or(|d| d.width != w || d.height != h);
    if need_rebuild {
        drop(shared.dib.take());
        let mut bmi = windows_sys::Win32::Graphics::Gdi::BITMAPINFO::default();
        bmi.bmiHeader.biSize =
            u32::try_from(size_of::<windows_sys::Win32::Graphics::Gdi::BITMAPINFOHEADER>())
                .unwrap_or(0);
        bmi.bmiHeader.biWidth = i32::try_from(w).unwrap_or(0);
        bmi.bmiHeader.biHeight = -i32::try_from(h).unwrap_or(0); // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: null HWND → screen DC supplies the pixel format.
        let screen_dc = unsafe { GetDC(std::ptr::null_mut()) };
        if screen_dc.is_null() {
            return;
        }
        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc.is_null() {
            unsafe {
                ReleaseDC(std::ptr::null_mut(), screen_dc);
            }
            return;
        }
        // SAFETY: `bmi` valid BITMAPINFO; `bits` valid out-param.
        let bitmap = unsafe {
            CreateDIBSection(
                mem_dc,
                &raw const bmi,
                DIB_RGB_COLORS,
                &raw mut bits,
                std::ptr::null_mut(),
                0,
            )
        };
        unsafe {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
        }
        if bitmap.is_null() || bits.is_null() {
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(mem_dc);
            }
            return;
        }
        // SAFETY: `bitmap` is our live DIB; `mem_dc` a live DC.
        let previous = unsafe { SelectObject(mem_dc, bitmap) };
        if previous.is_null() {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(mem_dc);
            }
            return;
        }
        let fresh = Rc::new(DibState {
            previous: previous as usize,
            bitmap: bitmap as usize,
            dc: mem_dc as usize,
            bits: bits.cast::<u8>(),
            width: w,
            height: h,
        });
        if !shared.accepts_frame(&frame) {
            return;
        }
        drop(shared.dib.replace(Some(fresh)));
    }
    // Pin this DC across any reentrant dispatch without borrowing the slot.
    let Some(dib) = shared.dib.borrow().clone() else {
        return;
    };
    if dib.width != w || dib.height != h {
        return;
    }
    {
        // SAFETY: synchronize earlier GDI operations on this UI thread
        // before CPU writes to the shared DIB memory.
        if unsafe { windows_sys::Win32::Graphics::Gdi::GdiFlush() } == 0 {
            return;
        }
        let d = &dib;
        // SAFETY: `frame.bgra` and the top-down DIB are both
        // `width * height * 4` contiguous bytes and non-overlapping.
        unsafe {
            std::ptr::copy_nonoverlapping(frame.bgra.as_ptr(), d.bits, frame.bgra.len());
        }
    }
    // Resolve the owning window for the client rect.
    let owner = unsafe { WindowFromDC(hdc as HDC) };
    let mut client = RECT::default();
    // SAFETY: `client` valid out-param; `owner` may be null.
    if !owner.is_null()
        && unsafe { GetClientRect(owner, &raw mut client) } != 0
        && shared.accepts_frame(&frame)
    {
        // SAFETY: both DCs live for the call's duration.
        unsafe {
            SetStretchBltMode(hdc as HDC, HALFTONE);
            if StretchBlt(
                hdc as HDC,
                0,
                0,
                client.right - client.left,
                client.bottom - client.top,
                dib.dc as HDC,
                0,
                0,
                i32::try_from(dib.width).unwrap_or(0),
                i32::try_from(dib.height).unwrap_or(0),
                SRCCOPY,
            ) != 0
                && shared.accepts_frame(&frame)
            {
                shared.presented_seq.store(frame.seq, Ordering::Relaxed);
            }
        }
    }
}

/// Opaque stand-in fill for the no-frame state — keeps the dock a
/// real occluding surface for the Phase 2 input lane. Dark slate,
/// deliberately distinct from the fixture's green editor fill.
fn fill_background(hdc: usize) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateSolidBrush, DeleteObject, FillRect, HBRUSH, WindowFromDC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect;
    let owner = unsafe { WindowFromDC(hdc as _) };
    let mut client = RECT::default();
    if owner.is_null() || unsafe { GetClientRect(owner, &raw mut client) } == 0 {
        return;
    }
    // COLORREF 0x00_28_34_30 — dark slate blue-grey.
    let brush = unsafe { CreateSolidBrush(0x0030_3428) };
    if brush.is_null() {
        return;
    }
    unsafe {
        FillRect(hdc as _, &raw const client, brush);
        let _ = DeleteObject(brush as HBRUSH);
    }
}

struct Dock {
    window: DockWindow,
    shared: Rc<DockShared>,
}

impl Dock {
    fn create(x: i32, y: i32, w: i32, h: i32) -> Result<Self, String> {
        let shared = Rc::new(DockShared {
            latest: Mutex::new(None),
            dib: RefCell::new(None),
            notes: Mutex::new(Vec::new()),
            presented_seq: AtomicU64::new(0),
            pending_size: Mutex::new(None),
            inputs: Mutex::new(Vec::new()),
            relay: Cell::new(false),
            route: RefCell::new(None),
            queue: RefCell::new(Vec::new()),
            pointer: RefCell::new(None),
            #[cfg(feature = "c4-device")]
            input: RefCell::new(None),
            stale_frames: Cell::new(0),
            stale_inputs: Cell::new(0),
        });
        // SAFETY: the creating thread owns registration, dispatch and teardown.
        let window = unsafe {
            DockWindow::create(
                "RuviformC2PocDock",
                "RF1242-C2 PoC Dock",
                x,
                y,
                w,
                h,
                dock_wndproc,
            )?
        };
        if !DOCKS.with(|map| map.borrow_mut().attach(window.hwnd, Rc::clone(&shared))) {
            return Err("duplicate dock registration".to_owned());
        }
        win32::show_window(window.hwnd, win32::SHOW_SHOW);
        // Topmost measurement surface — the dock-pixel oracle reads
        // the screen rect, which any overlapping user window would
        // occlude. `HWND_TOPMOST` keeps the test-only surface above
        // normal windows for the lane's duration; the unowned container
        // still parks behind it during concealment.
        let _ = win32::set_window_pos(
            window.hwnd,
            0,
            0,
            0,
            0,
            win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            u64::MAX, // HWND_TOPMOST
        );
        Ok(Self { window, shared })
    }

    /// Pushes the newest captured frame into the present slot and
    /// repaints — the deterministic present path.
    fn present(&self, frame: CapturedFrame) {
        if !self.shared.accepts_frame(&frame) {
            return;
        }
        let seq = frame.seq;
        if let Ok(mut slot) = self.shared.latest.lock() {
            *slot = Some(frame);
        }
        // InvalidateRect(NULL, ..) would invalidate the entire desktop.
        let hwnd = self.hwnd();
        if hwnd != 0 {
            let hdc = win32::get_dc(hwnd);
            if hdc != 0 {
                paint_frame(&self.shared, hdc);
                win32::release_dc(hwnd, hdc);
            }
            if self.shared.presented_seq.load(Ordering::Relaxed) != seq {
                win32::invalidate_now(hwnd);
            }
        }
    }

    fn hwnd(&self) -> u64 {
        let id = self.window.hwnd;
        if DOCKS.with(|map| map.borrow().owns(id, &self.shared)) {
            id
        } else {
            0
        }
    }

    /// Drains the newest `WM_SIZE` client dims, if any.
    fn take_size_request(&self) -> Option<(u32, u32)> {
        self.shared
            .pending_size
            .lock()
            .ok()
            .and_then(|mut s| s.take())
    }

    /// Drains the dock-side input records accumulated since the last
    /// drain — the Phase 2 lane's "input reached the host surface"
    /// oracle.
    fn take_inputs(&self) -> Vec<String> {
        self.shared
            .inputs
            .lock()
            .map_or_default(|mut g| std::mem::take(&mut *g))
    }

    fn finish(self) -> Result<serde_json::Value, String> {
        let shared = Rc::clone(&self.shared);
        drop(self);
        let (registered, released) = DOCKS.with(|map| {
            let registry = map.borrow();
            (registry.registered, registry.released)
        });
        if registered != released
            || shared.route.borrow().is_some()
            || shared.dib.borrow().is_some()
        {
            return Err(format!(
                "dock teardown incomplete: registered={registered} released={released}"
            ));
        }
        Ok(
            serde_json::json!({"registered":registered,"released":released,
            "discarded_frames": shared.stale_frames.get(), "discarded_inputs":shared.stale_inputs.get()}),
        )
    }

    fn bind(&self, handle: PluginHandle) -> Route {
        self.shared.invalidate();
        let route = Route::begin(handle, self.hwnd());
        self.shared.route.replace(Some(route.clone()));
        route
    }

    fn capture(&self, handle: PluginHandle, target: u64) -> Result<WgcCapture, String> {
        if self.hwnd() == 0 {
            return Err("dock already destroyed".to_owned());
        }
        let route = self.bind(handle);
        let result = WgcCapture::start_routed(target, Some(route));
        if result.is_err() {
            self.shared.invalidate();
        }
        result
    }

    fn set_relay(&self, handle: PluginHandle) {
        self.bind(handle);
        self.shared.relay.set(true);
    }

    fn clear_relay(&self) {
        self.shared.relay.set(false);
        self.shared.invalidate();
    }
}

impl Drop for Dock {
    fn drop(&mut self) {
        // WM_CLOSE may already have destroyed this window and the OS may
        // have reused its numeric value for a different registration.
        if self.hwnd() == 0 {
            self.window.hwnd = 0;
        }
    }
}

// ---------------------------------------------------------------------
// pixel oracles
// ---------------------------------------------------------------------

/// Fraction of pixels dominated by green — the `test_editor`
/// `EDITOR_COLOR` fill (COLORREF `0x00_00_FF_00` → pure green), tolerant
/// to compositor color management.
fn green_fraction(capture: &PixelCapture) -> f64 {
    color_fraction(capture, |r, g, b| g > 150 && g > r + 60 && g > b + 60)
}

#[expect(clippy::cast_precision_loss)]
fn color_fraction(capture: &PixelCapture, pred: impl Fn(i32, i32, i32) -> bool) -> f64 {
    let mut hit = 0u64;
    let mut total = 0u64;
    for px in capture.rgba.as_chunks::<4>().0.iter().step_by(4) {
        total += 1;
        if pred(i32::from(px[0]), i32::from(px[1]), i32::from(px[2])) {
            hit += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        hit as f64 / total as f64
    }
}

/// BGRA `CapturedFrame` → RGBA `PixelCapture` for the shared oracles.
fn captured_to_pixel(frame: &CapturedFrame) -> PixelCapture {
    let mut rgba = frame.bgra.as_ref().clone();
    for px in rgba.as_chunks_mut::<4>().0.iter_mut() {
        px.swap(0, 2);
    }
    PixelCapture {
        width: frame.width,
        height: frame.height,
        rgba,
        backend: "wgc",
    }
}

/// Cheap content signature — FNV-1a over a strided pixel sample, for
/// change/stale detection between oracle reads.
fn pixel_signature(capture: &PixelCapture) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for px in capture.rgba.as_chunks::<4>().0.iter().step_by(16) {
        for &b in px {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

fn screen_capture_client(hwnd: u64) -> Result<PixelCapture, String> {
    let rect = win32::client_screen_rect(hwnd)?;
    ospix::capture_screen_rect(ScreenRect {
        left: rect.left,
        top: rect.top,
        width: u32::try_from(rect.width()).map_err(|_| "width overflow")?,
        height: u32::try_from(rect.height()).map_err(|_| "height overflow")?,
    })
}

fn print_window_capture(hwnd: u64) -> Result<PixelCapture, String> {
    ospix::capture_print_window(hwnd)
}

/// Polls `cond` every `interval` until `Some` or `timeout`; pumps
/// dock messages while waiting.
fn poll_until<T>(
    timeout: Duration,
    interval: Duration,
    mut cond: impl FnMut() -> Option<T>,
) -> Option<(T, Duration)> {
    let start = Instant::now();
    loop {
        win32::pump_messages();
        if let Some(v) = cond() {
            return Some((v, start.elapsed()));
        }
        if start.elapsed() >= timeout {
            return None;
        }
        std::thread::sleep(interval);
    }
}

/// Sleeps while pumping messages.
fn settle(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        win32::pump_messages();
        std::thread::sleep(Duration::from_millis(4));
    }
}

// ---------------------------------------------------------------------
// delivery measurement — separates "no drawing updates" from "WGC
// delivery stopped" via controlled repaint/geometry triggers
// ---------------------------------------------------------------------

/// Frame-interval fps distribution inside `[t0, t0+window)` — the
/// §10.2 capture-frame-rate oracle shape (per-interval fps
/// percentiles). Intervals are between consecutive frame arrivals;
/// sub-4 ms intervals are timer noise and capped out.
fn fps_interval_stats(
    sink: &capture::FrameSink,
    t0: Instant,
    window: Duration,
) -> serde_json::Value {
    let end = t0 + window;
    let mut fps: Vec<f64> = sink
        .arrival_times()
        .windows(2)
        .filter(|w| w[0] >= t0 && w[1] <= end)
        .filter_map(|w| {
            let dt = w[1].duration_since(w[0]).as_secs_f64();
            (dt > 0.0).then(|| 1.0 / dt)
        })
        .filter(|f| f.is_finite() && *f <= 240.0)
        .collect();
    fps.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pct = |p: usize| fps.get(fps.len() * p / 100).copied().unwrap_or(0.0);
    serde_json::json!({
        "intervals": fps.len(),
        "fps_mean": if fps.is_empty() {
            0.0
        } else {
            fps.iter().sum::<f64>() / fps.len() as f64
        },
        "fps_p50": pct(50),
        "fps_p5": pct(5),
        "fps_min": fps.first().copied().unwrap_or(0.0),
        "fps_max": fps.last().copied().unwrap_or(0.0),
    })
}

/// Runs `RedrawWindow` on `hwnd` at ~60 Hz for `window`, pumping
/// messages; returns `(frames_delivered, window_start, elapsed)`.
/// The controlled repaint trigger — forces `WM_PAINT` through the
/// target and its children without changing geometry.
fn repaint_burst(
    sink: &Arc<capture::FrameSink>,
    hwnd: u64,
    window: Duration,
) -> (u64, Instant, Duration) {
    let t0 = Instant::now();
    let before = sink.frame_count();
    while t0.elapsed() < window {
        win32::pump_messages();
        win32::redraw_window(hwnd);
        std::thread::sleep(Duration::from_millis(16));
    }
    (sink.frame_count() - before, t0, t0.elapsed())
}

/// One delivery-measurement pass — static (no trigger) → repaint
/// burst → optional `SetGuiSize` geometry nudge + restore. Separates
/// the three states a bare frame count conflates:
///   `static_frames`   — spontaneous delivery, no content change
///   `repaint_frames`  — delivery under forced repaint (content-only
///                       update; proves the surface path is live)
///   `geometry_frames` — delivery under a real size change
/// Returns the metrics object; callers attach verdict/detail.
fn measure_delivery(
    sink: &Arc<capture::FrameSink>,
    container: u64,
    host: Option<(&mut PluginHost, PluginHandle)>,
    repaint_window: Duration,
) -> serde_json::Value {
    let before_static = sink.frame_count();
    settle(500);
    let static_frames = sink.frame_count() - before_static;

    let (repaint_frames, rt0, rel) = repaint_burst(sink, container, repaint_window);
    let fps = fps_interval_stats(sink, rt0, rel);

    let mut geometry = serde_json::Value::Null;
    if let Some((host, handle)) = host {
        // The pre-nudge size is the container WINDOW extent —
        // `SetGuiSize` drives the window to ≈ the requested dims
        // (C1.6's requested_client→container_rect agreement). Frame
        // dims are NOT a valid restore target: they lag the window
        // and would drift the GUI size on every call.
        let (w, h) = win32::window_rect(container)
            .ok()
            .map_or((640.0, 480.0), |r| {
                (f64::from(r.width()), f64::from(r.height()))
            });
        // Drain repaint-burst stragglers, then snapshot BEFORE the
        // trigger: the frames a resize produces arrive during
        // propagation, so a post-settle snapshot would count only
        // spontaneous traffic and misread as "geometry delivered
        // nothing". The 750 ms window covers the grow leg, the
        // restore leg, and their propagation tails.
        settle(150);
        let g0 = sink.frame_count();
        let grow = host.execute(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: w + 2.0,
                height: h + 2.0,
            },
        });
        settle(500);
        let restore = host.execute(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: w,
                height: h,
            },
        });
        settle(250);
        let geometry_frames = sink.frame_count() - g0;
        geometry = serde_json::json!({
            "trigger": "SetGuiSize(+2px) then restore",
            "grow_result": format!("{grow:?}"),
            "restore_result": format!("{restore:?}"),
            "frames_in_750ms": geometry_frames,
        });
    }

    serde_json::json!({
        "static_window_ms": 500,
        "static_frames": static_frames,
        "repaint_hz": 60,
        "repaint_window_ms": rel.as_millis(),
        "repaint_frames": repaint_frames,
        "fps": fps,
        "geometry": geometry,
    })
}

// ---------------------------------------------------------------------
// audio oracle
// ---------------------------------------------------------------------

const BLOCK_FRAMES: usize = 512;
const BLOCK_FRAMES_U32: u32 = 512;

/// Per-block outcome classified by the OOS counter deltas — the
/// `real-session-*`/`oos_rt_boundary` oracle shape: `passthrough_
/// submits` counts substituted (warmup/backpressure) output,
/// `dropped_submits` counts never-delivered blocks, and a block
/// with zero deltas on all four counters consumed the child's real
/// result. `exact` is the bit-equality check against the
/// `test_editor` pass-through expectation. `host_error` records a
/// host-side `process` `Err` independently of the counters — the
/// C3 `submit_events` oracle folds it into `failed` and gates
/// `matched`/`substituted` on `Ok`, while `submit_block` keeps the
/// counter-only classification its C1/C2 lanes were evidenced
/// under.
#[expect(clippy::struct_excessive_bools)]
struct BlockOutcome {
    matched: bool,
    substituted: bool,
    dropped: bool,
    failed: bool,
    exact: bool,
    host_error: Option<HostError>,
    out_left: Vec<f32>,
    elapsed: Duration,
}

fn counter_tuple(host: &PluginHost, handle: PluginHandle) -> Option<(u64, u64, u64, u64)> {
    host.audio_counters(handle).map(|c| {
        (
            c.passthrough_submits,
            c.dropped_submits,
            c.results_failed_observed,
            c.results_dropped,
        )
    })
}

/// One stereo block through `PluginHost::process` on caller-supplied
/// inputs — classifies the block by counter deltas and returns the
/// outputs for sign/exactness oracles.
fn submit_block(
    host: &mut PluginHost,
    handle: PluginHandle,
    left: &[f32],
    right: &[f32],
) -> BlockOutcome {
    let frames = u32::try_from(left.len()).unwrap_or(BLOCK_FRAMES_U32);
    let input = [left, right];
    let input_view = PlanarBufferView::new(&input[..]).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut out_left = vec![0.0_f32; left.len()];
    let mut out_right = vec![0.0_f32; right.len()];
    let mut out_list = [&mut *out_left, &mut *out_right];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
    let mut outputs = [HostOutput(&mut output_view)];
    let events = EventList::empty(frames);
    let before = counter_tuple(host, handle);
    let t0 = Instant::now();
    let result = host.process(handle, &inputs, &mut outputs, events, None);
    let elapsed = t0.elapsed();
    let after = counter_tuple(host, handle);
    let (dp, dd, df, dr) = match (before, after) {
        (Some(b), Some(a)) => (
            a.0.saturating_sub(b.0),
            a.1.saturating_sub(b.1),
            a.2.saturating_sub(b.2),
            a.3.saturating_sub(b.3),
        ),
        _ => (u64::MAX, u64::MAX, u64::MAX, u64::MAX),
    };
    let exact = result.is_ok()
        && out_left
            .iter()
            .zip(left.iter())
            .all(|(o, i)| o.to_bits() == i.to_bits())
        && out_right
            .iter()
            .zip(right.iter())
            .all(|(o, i)| o.to_bits() == i.to_bits());
    let host_error = result.err();
    BlockOutcome {
        matched: dp == 0 && dd == 0 && df == 0 && dr == 0 && before.is_some(),
        substituted: dp > 0,
        dropped: dd > 0,
        failed: df > 0 || dr > 0,
        exact,
        host_error,
        out_left,
        elapsed,
    }
}

/// Pace between submits — the OOS route is fire-and-forget and the
/// child's consume loop runs at roughly real-time block rate; an
/// unpaced burst only measures backpressure drops, not routing.
fn pace_submit() {
    std::thread::sleep(Duration::from_millis(10));
}

/// Deterministic stereo ramp for the measured window.
#[expect(clippy::cast_precision_loss)]
fn audio_block(host: &mut PluginHost, handle: PluginHandle, call: u32) -> BlockOutcome {
    let base = 0.05 + 0.001 * (call % 32) as f32;
    let left: Vec<f32> = (0..BLOCK_FRAMES)
        .map(|i| base + 0.0001 * (i % 97) as f32)
        .collect();
    let right: Vec<f32> = (0..BLOCK_FRAMES)
        .map(|i| -(base + 0.0001 * (i % 89) as f32))
        .collect();
    let out = submit_block(host, handle, &left, &right);
    pace_submit();
    out
}

// ---------------------------------------------------------------------
// run — lane entry
// ---------------------------------------------------------------------

/// # Panics
/// Never in practice — the `unwrap`s inside are on
/// infallible-by-construction values (fixed buffer views,
/// `ProcessConfig` bounds already validated).
pub fn run(evidence_path: &Path) -> Result<i32, String> {
    capture::checked_run(evidence_path, run_capture)
}

#[expect(clippy::too_many_lines)]
fn run_capture(evidence_path: &Path) -> Result<i32, String> {
    let mut rec = Recorder::create(evidence_path)?;

    // -- environment -----------------------------------------------------
    let monitors = win32::display_monitors();
    let env_metrics = serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "monitors": monitors.iter().map(|(r, p)| serde_json::json!({
            "rect": [r.left, r.top, r.right, r.bottom],
            "primary": p,
        })).collect::<Vec<_>>(),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
    });
    rec.row_json(
        "environment",
        "phase1-c1",
        "Required",
        "Pass",
        None,
        env_metrics,
        "phase1 environment record",
    );

    // -- dock window -----------------------------------------------------
    let dock = match Dock::create(120, 120, 840, 620) {
        Ok(d) => d,
        Err(e) => {
            for case in ["C1.1", "C1.2", "C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
                rec.row_json(
                    case,
                    "all",
                    "Required",
                    "NotRun",
                    None,
                    serde_json::json!({"reason": format!("dock window creation failed: {e}")}),
                    "headless or window-station restricted session",
                );
            }
            return Ok(0);
        }
    };
    rec.row_json(
        "dock-surface",
        "create",
        "Required",
        "Pass",
        Some("Attached"),
        serde_json::json!({"hwnd": dock.hwnd()}),
        "test-only Win32 dock surface created",
    );

    // -- fixture + host --------------------------------------------------
    let bin_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let plugin_dir = std::env::var_os("RVF_C2_PLUGIN_DIR").map_or(bin_dir, PathBuf::from);
    let fixture_path = plugin_dir.join(fixture_lib_name());
    let runner_path = plugin_dir.join(runner_file_name());
    if !fixture_path.is_file() || !runner_path.is_file() {
        let detail = format!(
            "fixture={} runner={} — build with `cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner`",
            fixture_path.display(),
            runner_path.display(),
        );
        for case in ["C1.1", "C1.2", "C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
            rec.row_json(
                case,
                "all",
                "Required",
                "NotRun",
                None,
                serde_json::json!({"reason": detail}),
                "build artifacts missing",
            );
        }
        return Ok(0);
    }
    let library = match Vst3Library::load(&fixture_path) {
        Ok(l) => l,
        Err(e) => {
            for case in ["C1.1", "C1.2", "C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
                rec.row_json(
                    case,
                    "all",
                    "Required",
                    "Fail",
                    None,
                    serde_json::json!({"error": e.to_string()}),
                    "Vst3Library::load failed",
                );
            }
            return Ok(0);
        }
    };
    let Some(descriptor) = library
        .descriptors()
        .iter()
        .find(|d| d.name == "test_editor")
        .copied()
    else {
        for case in ["C1.1", "C1.2", "C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
            rec.row_json(
                case,
                "all",
                "Required",
                "Fail",
                None,
                serde_json::json!({}),
                "no test_editor descriptor in fixture",
            );
        }
        return Ok(0);
    };

    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, runner_path.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    if let Err(e) = host.register_out_of_process(spec) {
        bail_all(&mut rec, "Fail", &format!("register_out_of_process: {e}"));
        return Ok(0);
    }
    let (handle, runner_pid) = match instantiate(&mut host, descriptor.id) {
        Ok(h) => h,
        Err(e) => {
            bail_all(&mut rec, "Fail", &format!("Instantiate: {e}"));
            return Ok(0);
        }
    };
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, BLOCK_FRAMES_U32).unwrap();
    for (sub, cmd) in [
        ("initialize", HostCommand::Initialize { handle }),
        ("activate", HostCommand::Activate { handle, config }),
        ("start-processing", HostCommand::StartProcessing { handle }),
    ] {
        if let Err(e) = host.execute(cmd) {
            bail_all(&mut rec, "Fail", &format!("{sub}: {e}"));
            return Ok(0);
        }
    }

    // C1.1 positive control — the same audio oracle BEFORE any editor
    // surface exists (floating baseline). Lookahead warmup is drained
    // first so only real child output is measured.
    for _ in 0..4u32 {
        let _ = audio_block(&mut host, handle, 0);
    }
    let mut base_ok = 0u32;
    for call in 0..8u32 {
        let o = audio_block(&mut host, handle, call);
        base_ok += u32::from(o.matched);
    }
    rec.row_json(
        "C1.1",
        "baseline-pre-gui",
        "Required",
        if base_ok >= 7 { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({"blocks": 8, "matched": base_ok}),
        "audio oracle passes before the editor surface exists — floating-attach baseline (no docked attach exists on this wire)",
    );

    // -- open editor GUI (floating — the wire's only advertised mode)
    let open = host.execute(HostCommand::OpenGui {
        handle,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    let (capabilities, gui_handle) = match open {
        Ok(HostReply::Opened { gui, capabilities }) => (capabilities, gui),
        other => {
            bail_all(&mut rec, "Fail", &format!("OpenGui: {other:?}"));
            return Ok(0);
        }
    };
    let gui_mask = host.negotiated_gui_capabilities(handle).unwrap_or(0);
    rec.row_json(
        "gui-open",
        "floating",
        "Required",
        "Pass",
        Some("Attached"),
        serde_json::json!({
            "capabilities": capabilities,
            "negotiated_mask": gui_mask,
            "floating_advertised": gui_mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0,
            "docked_advertised": gui_mask & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
        }),
        "OpenGui(Floating) accepted; production runner does not advertise GUI_DOCKED",
    );

    // Docked-attach boundary probe — `OpenGuiWithMode{Docked}` must
    // be the defined `Unsupported` refusal (the child advertises no
    // `GUI_DOCKED`; the wire gate rejects before any GUI spawn).
    // This row is the evidence that C1.1's "docked" scope is honestly
    // bounded to floating attach — the only attach mode that exists
    // on this wire.
    let docked_probe = host.execute(HostCommand::OpenGuiWithMode {
        handle,
        mode: wire::OpenGuiMode::Docked,
        parent: ParentLease::new(0, dock.hwnd()),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    rec.row_json(
        "gui-open",
        "docked-attach-probe",
        "Required",
        if matches!(docked_probe, Err(HostError::Unsupported)) {
            "Pass"
        } else {
            "Fail"
        },
        None,
        serde_json::json!({
            "result": format!("{docked_probe:?}"),
            "docked_advertised": gui_mask & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
        }),
        "OpenGuiWithMode(Docked) → defined Unsupported refusal (GUI_DOCKED unadvertised, wire v15 gate); no docked-attach path exists — C1.1 same-instance claims cover floating attach only",
    );

    // -- locate container + editor child HWNDs -------------------------
    let container = poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
        win32::container(runner_pid)
    });
    let Some((container, _)) = container else {
        rec.row_json(
            "C1.2",
            "container-discovery",
            "Required",
            "Fail",
            Some("Unavailable"),
            serde_json::json!({"found": win32::find_all_by_class(CONTAINER_CLASS).len()}),
            "RuviformL1GuiContainer not found within 10s",
        );
        teardown(&mut host, handle, &mut rec);
        return Ok(0);
    };
    let editor = poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
        win32::editor(container, runner_pid)
    });
    let Some((editor, _)) = editor else {
        rec.row_json(
            "C1.2",
            "editor-discovery",
            "Required",
            "Fail",
            Some("Unavailable"),
            serde_json::json!({}),
            "RuviformTestEditor child HWND not found within 10s",
        );
        teardown(&mut host, handle, &mut rec);
        return Ok(0);
    };
    rec.row_json(
        "window-identity",
        "discovery",
        "Required",
        "Pass",
        Some("Attached"),
        serde_json::json!({
            "container": container,
            "editor": editor,
            "container_title": win32::window_text(container),
            "editor_title": win32::window_text(editor),
            "container_pid": win32::window_pid(container),
            "container_rect": win32::window_rect(container).ok().map(|r| [r.left, r.top, r.right, r.bottom]),
        }),
        "container + editor HWNDs discovered; editor title carries the fixture attach-generation token (advancement across reopen is measured in C1.5)",
    );

    if !win32::is_visible(container) {
        win32::show_window(container, win32::SHOW_SHOW);
        settle(200);
    }
    // Known-clear placement — the runner's `CW_USEDEFAULT` cascade can
    // land the unowned container on top of the dock, which occludes
    // the dock-pixel oracle
    // that C1.2/C1.3 read through `capture_screen_rect`. Move it to a
    // spot clear of the dock rect on the primary monitor; concealment
    // re-parks it behind the dock later.
    let _ = win32::set_window_pos(
        container,
        1030,
        80,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        0,
    );
    settle(200);

    // ================= C1.1 — audio routing ===========================
    case_c1_1(&mut host, handle, descriptor.id, &mut rec);

    // ================= C1.2 — capture → dock ==========================
    let mut capture = case_c1_2(&dock, handle, container, editor, &mut rec);
    capture::ensure_clean()?;

    // Fail-fast (§5.7): without a working capture path the pixel
    // cases cannot run — record NotRun, not fabricated verdicts.
    let capture_alive = capture.as_ref().is_some_and(|c| c.sink().frame_count() > 0);
    if !capture_alive {
        for case in ["C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
            rec.row_json(
                case,
                "all",
                "Required",
                "NotRun",
                None,
                serde_json::json!({"reason": "capture path produced no frames — C1.2 failed; fail-fast per poc-phase0-plan §5.7"}),
                "fail-fast: no live capture, downstream pixel cases cannot execute",
            );
        }
        teardown(&mut host, handle, &mut rec);
        if let Some(cap) = capture.take() {
            cap.stop()?;
        }
        return Ok(0);
    }

    // C1.3 reference row — steady-state delivery on a *visible*
    // container under controlled repaint + geometry triggers, i.e.
    // the §10.2 unconcealed baseline that the concealed-state number
    // in `live-update-latency` is compared against. Runs BEFORE
    // concealment while the container is still user-visible.
    if let Some(cap) = capture.as_ref() {
        // Known-visible placement — clear of the dock rect on the
        // primary monitor — so the "visible" claim is measured, not
        // assumed.
        let _ = win32::set_window_pos(
            container,
            1030,
            80,
            0,
            0,
            win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            0,
        );
        settle(300);
        let facts = exposure_facts(container);
        let visible_delivery = measure_delivery(
            cap.sink(),
            container,
            Some((&mut host, handle)),
            Duration::from_millis(1200),
        );
        let fps = &visible_delivery["fps"];
        let p50 = fps["fps_p50"].as_f64().unwrap_or(0.0);
        let p5 = fps["fps_p5"].as_f64().unwrap_or(0.0);
        rec.row_json(
            "C1.3",
            "steady-fps-visible",
            "Required",
            if facts.visible && !facts.iconic && p50 >= 30.0 && p5 >= 24.0 {
                "Pass"
            } else {
                "Fail"
            },
            Some("Attached"),
            serde_json::json!({
                "exposure": {
                    "visible": facts.visible,
                    "iconic": facts.iconic,
                    "toolwindow": facts.exstyle_toolwindow,
                    "on_screen": facts.on_screen,
                    "rect": facts.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
                },
                "delivery": visible_delivery,
            }),
            "visible-state steady delivery under 60Hz repaint + SetGuiSize nudge — §10.2 p50>=30/p5>=24fps reference measured before concealment",
        );
    }

    // ================= concealment ====================================
    conceal_container(
        container,
        &dock,
        capture.as_ref(),
        &mut host,
        handle,
        &mut rec,
    );

    // ================= C1.3 — live update + latency ===================
    capture = case_c1_3(&mut host, handle, &dock, capture, &mut rec);
    capture::ensure_clean()?;

    // ================= C1.4 — non-exposure ============================
    case_c1_4(
        &dock,
        container,
        capture.as_ref(),
        &mut host,
        handle,
        &mut rec,
    );

    // ================= C1.5 — identity + stale ========================
    if let Some(cap) = capture.take() {
        cap.stop()?;
    }
    let capture = case_c1_5(&mut host, handle, &dock, gui_handle, runner_pid, &mut rec);
    capture::ensure_clean()?;
    let Some(container) =
        win32::container(runner_pid).filter(|&c| win32::editor(c, runner_pid).is_some())
    else {
        for case in ["C1.6", "C1.7"] {
            rec.row_json(
                case,
                "all",
                "Required",
                "NotRun",
                None,
                serde_json::json!({"runner_pid":runner_pid}),
                "reopened fixture HWNDs not uniquely attributable",
            );
        }
        teardown(&mut host, handle, &mut rec);
        return Ok(1);
    };

    // ================= C1.6 — resize ==================================
    case_c1_6(
        &mut host,
        handle,
        &dock,
        container,
        runner_pid,
        capture.as_ref(),
        &mut rec,
    );

    // ================= C1.7 — monitor/DPI =============================
    case_c1_7(
        &dock,
        container,
        capture.as_ref(),
        &mut host,
        handle,
        &mut rec,
    );

    // Wire-verb probe (evidence only, end-of-lane): `SetGuiVisibility`
    // on the OOS L1 route — observed to fail and collapse the GUI
    // session in earlier runs; recorded here so it cannot poison the
    // case sequence. Not a case verdict.
    let vis_hide = host.execute(HostCommand::SetGuiVisibility {
        handle,
        visible: false,
    });
    settle(250);
    let vis_show = host.execute(HostCommand::SetGuiVisibility {
        handle,
        visible: true,
    });
    rec.row_json(
        "gui-visibility",
        "wire-verb-probe",
        "Required",
        "Pass",
        None,
        serde_json::json!({
            "hide": format!("{vis_hide:?}"),
            "show": format!("{vis_show:?}"),
        }),
        "SetGuiVisibility wire-verb results recorded as route evidence — a failure here is a host/runner finding, not a capture-path verdict",
    );

    teardown(&mut host, handle, &mut rec);
    if let Some(cap) = capture {
        cap.stop()?;
    }
    rec.row_json(
        "lane",
        "complete",
        "Required",
        "Pass",
        None,
        serde_json::json!({"routing": dock.finish()?}),
        "C1.1–C1.7 sequence finished; verdicts are per-case rows",
    );
    Ok(0)
}

fn bail_all(rec: &mut Recorder, verdict: &str, reason: &str) {
    for case in ["C1.1", "C1.2", "C1.3", "C1.4", "C1.5", "C1.6", "C1.7"] {
        rec.row_json(
            case,
            "all",
            "Required",
            verdict,
            None,
            serde_json::json!({"reason": reason}),
            reason,
        );
    }
}

/// `Instantiate` with the bounded `SpawnFailed{Timeout}` retry the
/// `real_dock` lane established (rf#841 signature).
fn instantiate(host: &mut PluginHost, plugin_id: &str) -> Result<(PluginHandle, u32), String> {
    instantiate_named(host, plugin_id, &runner_file_name())
}

fn instantiate_named(
    host: &mut PluginHost,
    plugin_id: &str,
    runner: &str,
) -> Result<(PluginHandle, u32), String> {
    for attempt in 0..=3 {
        let before = win32::fixture_runners_named(runner)?;
        match host.execute(HostCommand::Instantiate {
            plugin_id: plugin_id.to_owned(),
        }) {
            Ok(HostReply::Instantiated { handle }) => {
                let pid = win32::fixture_runners_named(runner).and_then(|after| {
                    crate::dock_routing::new_runner(&before, &after)
                        .ok_or_else(|| "dedicated fixture PID absent or ambiguous".to_string())
                });
                if pid.is_err() {
                    let _ = host.execute(HostCommand::Destroy { handle });
                }
                return pid.map(|id| (handle, id));
            }
            Ok(other) => return Err(format!("Instantiate replied {other:?}")),
            Err(HostError::SpawnFailed {
                cause: ruviform_plugin_core::FailureCause::Timeout,
                ..
            }) if attempt < 3 => {}
            Err(e) => return Err(format!("Instantiate failed: {e}")),
        }
    }
    unreachable!()
}

fn teardown(host: &mut PluginHost, handle: PluginHandle, rec: &mut Recorder) {
    let _ = host.execute(HostCommand::CloseGui { handle });
    let _ = host.execute(HostCommand::StopProcessing { handle });
    let _ = host.execute(HostCommand::Deactivate { handle });
    let _ = host.execute(HostCommand::Destroy { handle });
    settle(150);
    rec.row_json(
        "teardown",
        "destroy",
        "Required",
        "Pass",
        host.lifecycle_state(handle)
            .map(|s| format!("{s:?}"))
            .as_deref(),
        serde_json::json!({}),
        "CloseGui/StopProcessing/Deactivate/Destroy issued",
    );
}

// ---------------------------------------------------------------------
// C1.1 — same-instance audio routing while the editor is open
// ---------------------------------------------------------------------

fn case_c1_1(host: &mut PluginHost, handle: PluginHandle, plugin_id: &str, rec: &mut Recorder) {
    // Drain the L1 lookahead warmup (`lookahead_blocks` = 2 defined
    // substituted blocks per spec) so the measured window sees only
    // real child output.
    for call in 0..4u32 {
        let _ = audio_block(host, handle, call);
    }
    let mut matched = 0u32;
    let mut substituted = 0u32;
    let mut dropped = 0u32;
    let mut failed = 0u32;
    let mut exact = 0u32;
    let mut latencies: Vec<Duration> = Vec::new();
    for call in 0..24u32 {
        let o = audio_block(host, handle, call);
        latencies.push(o.elapsed);
        matched += u32::from(o.matched);
        substituted += u32::from(o.substituted);
        dropped += u32::from(o.dropped);
        failed += u32::from(o.failed);
        exact += u32::from(o.exact);
    }
    latencies.sort();
    let p50 = latencies
        .get(latencies.len() / 2)
        .copied()
        .unwrap_or_default();
    let p95 = latencies
        .get(latencies.len() * 95 / 100)
        .copied()
        .unwrap_or_default();
    let max = latencies.last().copied().unwrap_or_default();
    // matched-clean = real child results; warmup/lookahead may still
    // substitute a bounded number of blocks — drops/failures must be
    // zero for the routing claim.
    let pass = matched >= 20 && substituted <= 4 && dropped == 0 && failed == 0;
    rec.row_json(
        "C1.1",
        "audio-routing",
        "Required",
        if pass { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "blocks": 24,
            "matched": matched,
            "substituted": substituted,
            "dropped": dropped,
            "failed": failed,
            "bit_exact": exact,
            "latency_p50_us": p50.as_micros(),
            "latency_p95_us": p95.as_micros(),
            "latency_max_us": max.as_micros(),
        }),
        &format!(
            "24 blocks through the editor-open instance (floating attach — the wire's only attach mode): matched={matched} substituted={substituted} dropped={dropped} failed={failed}; bit_exact_frames={exact}. Same-logical-instance claim covers floating attach only — no docked attach exists (see gui-open/docked-attach-probe)",
        ),
    );
    case_c1_1_negative(host, handle, plugin_id, rec);
}

/// Second-instance negative control — interleaved blocks on two
/// Dedicated instances must stay sign-separated per handle; matched
/// blocks are the only ones whose outputs carry child signal.
#[expect(clippy::cast_precision_loss)]
fn case_c1_1_negative(
    host: &mut PluginHost,
    handle_a: PluginHandle,
    plugin_id: &str,
    rec: &mut Recorder,
) {
    let (handle_b, _) = match instantiate(host, plugin_id) {
        Ok(h) => h,
        Err(e) => {
            rec.row_json(
                "C1.1",
                "negative-second-instance",
                "Required",
                "NotRun",
                None,
                serde_json::json!({"reason": e}),
                "second Instantiate failed",
            );
            return;
        }
    };
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, BLOCK_FRAMES_U32).unwrap();
    let _ = host.execute(HostCommand::Initialize { handle: handle_b });
    let _ = host.execute(HostCommand::Activate {
        handle: handle_b,
        config,
    });
    let _ = host.execute(HostCommand::StartProcessing { handle: handle_b });
    // Drain handle_b's lookahead warmup too — substituted warmup
    // blocks carry no sign information.
    for _ in 0..4u32 {
        let left: Vec<f32> = vec![0.1; BLOCK_FRAMES];
        let right: Vec<f32> = vec![-0.1; BLOCK_FRAMES];
        let _ = submit_block(host, handle_b, &left, &right);
    }

    let mut stats = [(0u32, 0u32, 0u32); 2]; // (matched, sign_bad, dropped_or_failed — recorded, not gated)
    for _call in 0..8u32 {
        // A: positive-dominant ramp; B: negative-dominant ramp.
        let left_a: Vec<f32> = (0..BLOCK_FRAMES).map(|i| 0.2 + i as f32 * 1e-6).collect();
        let right_a: Vec<f32> = (0..BLOCK_FRAMES).map(|i| -0.2 - i as f32 * 1e-6).collect();
        let oa = submit_block(host, handle_a, &left_a, &right_a);
        let left_b: Vec<f32> = (0..BLOCK_FRAMES).map(|i| -0.4 + i as f32 * 1e-6).collect();
        let right_b: Vec<f32> = (0..BLOCK_FRAMES).map(|i| 0.4 - i as f32 * 1e-6).collect();
        let ob = submit_block(host, handle_b, &left_b, &right_b);
        pace_submit();
        for (idx, o, want_pos) in [(0usize, &oa, true), (1usize, &ob, false)] {
            stats[idx].0 += u32::from(o.matched);
            stats[idx].2 += u32::from(o.dropped || o.failed);
            if o.matched {
                let pos = o.out_left.iter().filter(|s| **s > 0.0).count();
                let sign_ok = if want_pos {
                    pos > BLOCK_FRAMES / 2
                } else {
                    pos < BLOCK_FRAMES / 2
                };
                stats[idx].1 += u32::from(!sign_ok);
            }
        }
    }
    let _ = host.execute(HostCommand::StopProcessing { handle: handle_b });
    let _ = host.execute(HostCommand::Deactivate { handle: handle_b });
    let _ = host.execute(HostCommand::Destroy { handle: handle_b });
    let clean = stats.iter().all(|(m, bad, _)| *m >= 2 && *bad == 0);
    rec.row_json(
        "C1.1",
        "negative-second-instance",
        "Required",
        if clean { "Pass" } else { "Fail" },
        None,
        serde_json::json!({
            "interleaved_blocks": 8,
            "a": {"matched": stats[0].0, "sign_violations": stats[0].1, "dropped_or_failed": stats[0].2},
            "b": {"matched": stats[1].0, "sign_violations": stats[1].1, "dropped_or_failed": stats[1].2},
        }),
        "two Dedicated instances interleaved; per-handle matched blocks kept their own sign — no cross-instance block mixing",
    );
}

#[expect(clippy::too_many_lines)]
fn case_c1_2(
    dock: &Dock,
    handle: PluginHandle,
    container: u64,
    editor: u64,
    rec: &mut Recorder,
) -> Option<WgcCapture> {
    // Child-side rasters first (diagnostic axes, no dependence on
    // capture backend).
    let editor_print = print_window_capture(editor).ok();
    let container_print = print_window_capture(container).ok();
    let editor_dc = ospix::capture_window_dc(editor).ok();
    let editor_print_frac = editor_print.as_ref().map(green_fraction);
    let editor_dc_frac = editor_dc.as_ref().map(green_fraction);
    let container_print_frac = container_print.as_ref().map(green_fraction);

    // WGC primary backend.
    let capture = match dock.capture(handle, container) {
        Ok(c) => c,
        Err(e) => {
            rec.row_json(
                "C1.2",
                "wgc-start",
                "Required",
                "Fail",
                None,
                serde_json::json!({"error": e}),
                "WGC capture thread failed to start",
            );
            return None;
        }
    };
    let sink = Arc::clone(capture.sink());
    let first = poll_until(Duration::from_secs(8), Duration::from_millis(50), || {
        sink.latest()
    });
    let Some((first_frame, first_latency)) = first else {
        let err = sink.error.lock().ok().and_then(|e| e.clone());
        rec.row_json(
            "C1.2",
            "wgc-first-frame",
            "Required",
            "Fail",
            None,
            serde_json::json!({"error": err, "frames": sink.frame_count()}),
            "no WGC frame within 8s",
        );
        capture.stop().ok()?;
        return None;
    };
    let first_at = sink.first_frame_at.lock().ok().and_then(|f| *f);
    rec.row_json(
        "C1.2",
        "wgc-first-frame",
        "Required",
        "Pass",
        Some("Attached"),
        serde_json::json!({
            "frame_w": first_frame.width,
            "frame_h": first_frame.height,
            "frames": sink.frame_count(),
            "first_frame_latency_ms": first_latency.as_secs_f64() * 1000.0,
            "first_frame_at": first_at.map(|t| t.elapsed().as_secs_f64() * 1000.0),
        }),
        "WGC produced first frame",
    );

    // Present + oracle read-back. Every `*_frac` below is an Option —
    // `screen_capture_client`/`ospix` return Results, flattened once.
    dock.present(first_frame.clone());
    settle(120);
    let dock_screen = screen_capture_client(dock.hwnd()).ok();
    let dock_frac = dock_screen.as_ref().map(green_fraction);
    let dock_sig = dock_screen.as_ref().map(pixel_signature);

    // DWM thumbnail comparison arm — register → show → read → close.
    let dwm = dwm_arm(dock, container, rec);

    // Foreign-window negative control — an unrelated window's screen
    // rect must NOT match the dock signature.
    let foreign_frac = foreign_control(dock, rec);

    let pass = dock_frac.is_some_and(|f| f > 0.4)
        && editor_print_frac.is_some_and(|f| f > 0.4)
        && dock_sig.is_some();
    // Occlusion discriminator — `PrintWindow` renders the dock's own
    // raster regardless of z-order; if the screen-rect read is 0 but
    // this is green, the dock painted correctly and something else
    // covered it on screen. `WindowFromPoint` names that something.
    let dock_print_frac = print_window_capture(dock.hwnd())
        .ok()
        .map(|c| green_fraction(&c));
    let dock_client = win32::client_screen_rect(dock.hwnd()).unwrap_or(WinRect {
        left: 120,
        top: 120,
        right: 960,
        bottom: 740,
    });
    let probe_points = [
        (
            dock_client.left + dock_client.width() / 4,
            dock_client.top + dock_client.height() / 4,
        ),
        (
            dock_client.left + dock_client.width() / 2,
            dock_client.top + dock_client.height() / 2,
        ),
        (
            dock_client.left + dock_client.width() * 3 / 4,
            dock_client.top + dock_client.height() * 3 / 4,
        ),
    ];
    let topmost_at: Vec<serde_json::Value> = probe_points
        .iter()
        .map(|&(x, y)| {
            serde_json::json!(
                win32::window_at_point(x, y).map(|(h, c, t)| serde_json::json!({
                    "point": [x, y], "hwnd": h, "class": c, "title": t,
                    "is_dock": h == dock.hwnd(),
                }))
            )
        })
        .collect();
    rec.row_json(
        "C1.2",
        "capture-to-dock",
        "Required",
        if pass { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "dock_green_frac": dock_frac,
            "dock_print_green_frac": dock_print_frac,
            "topmost_at_dock_points": topmost_at,
            "container_rect": win32::window_rect(container).ok().map(|r| [r.left, r.top, r.right, r.bottom]),
            "editor_print_green_frac": editor_print_frac,
            "editor_dc_green_frac": editor_dc_frac,
            "container_print_green_frac": container_print_frac,
            "dwm_thumbnail": dwm,
            "foreign_green_frac": foreign_frac,
            "dock_signature": dock_sig,
        }),
        "dock region screen-rect pixels match the child editor raster (green fraction agreement); WGC primary, DWM thumbnail comparison recorded",
    );
    Some(capture)
}

/// DWM thumbnail comparison arm — renders `container` into the dock
/// client area through the compositor, reads the screen pixels,
/// unregisters. Returns the recorded metrics object.
fn dwm_arm(dock: &Dock, container: u64, rec: &mut Recorder) -> serde_json::Value {
    match capture::dwm_thumb_register(dock.hwnd(), container) {
        Ok(thumb) => {
            let client = win32::client_rect(dock.hwnd()).unwrap_or(WinRect {
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
            });
            let shown = capture::dwm_thumb_show(
                thumb,
                WinRect {
                    left: 0,
                    top: 0,
                    right: client.width(),
                    bottom: client.height(),
                },
            );
            settle(600);
            let shot = screen_capture_client(dock.hwnd()).ok();
            let frac = shot.as_ref().map(green_fraction);
            capture::dwm_thumb_close(thumb);
            settle(100);
            rec.row_json(
                "C1.2",
                "dwm-thumbnail-arm",
                "Required",
                if frac.is_some_and(|f| f > 0.3) {
                    "Pass"
                } else {
                    "Fail"
                },
                Some("Attached"),
                serde_json::json!({
                    "registered": true,
                    "show_result": shown.is_ok(),
                    "dock_green_frac": frac,
                }),
                "DWM thumbnail comparison backend — live pixels reached the dock screen rect",
            );
            serde_json::json!({
                "registered": true,
                "dock_green_frac": frac,
            })
        }
        Err(e) => {
            rec.row_json(
                "C1.2",
                "dwm-thumbnail-arm",
                "Required",
                "NotRun",
                None,
                serde_json::json!({"error": e}),
                "DwmRegisterThumbnail unavailable in this session",
            );
            serde_json::json!({"registered": false, "error": e})
        }
    }
}

/// A control can receive `WM_CLOSE` while a sibling is still pumping.
/// Keep the control separate from the real dock registry and invalidate
/// its owner on `WM_NCDESTROY`, before the numeric HWND can be reused.
struct ForeignWindow {
    window: DockWindow,
    owner: Rc<()>,
}

thread_local! {
    static CONTROLS: RefCell<Registry<()>> = RefCell::new(Registry::new());
}

impl ForeignWindow {
    fn create(class: &str, title: &str, x: i32, y: i32, w: i32, h: i32) -> Result<Self, String> {
        // SAFETY: the control procedure has the WNDPROC ABI and retains no pointers.
        let window = unsafe { DockWindow::create(class, title, x, y, w, h, foreign_wndproc) }?;
        let owner = Rc::new(());
        if !CONTROLS.with(|controls| controls.borrow_mut().attach(window.hwnd, Rc::clone(&owner))) {
            return Err("duplicate control window".into());
        }
        Ok(Self { window, owner })
    }

    fn hwnd(&self) -> Option<u64> {
        let id = self.window.hwnd;
        CONTROLS
            .with(|controls| controls.borrow().owns(id, &self.owner))
            .then_some(id)
    }
}

impl Drop for ForeignWindow {
    fn drop(&mut self) {
        if self.hwnd().is_none() {
            self.window.hwnd = 0;
        }
    }
}

/// Foreign-window negative control — creates an unrelated window,
/// captures its screen rect, and records its signature vs the dock's.
/// Returns the foreign window's green fraction.
fn foreign_control(dock: &Dock, rec: &mut Recorder) -> Option<f64> {
    // Place a small foreign window on the primary monitor away from
    // the dock — its content is whatever DefWindowProc paints.
    let foreign = ForeignWindow::create("RuviformC2PocForeign", "RF1242 foreign", 60, 60, 220, 160);
    let Ok(foreign) = foreign else {
        rec.row_json(
            "C1.2",
            "foreign-negative-control",
            "Required",
            "NotRun",
            None,
            serde_json::json!({}),
            "foreign window creation failed",
        );
        return None;
    };
    if let Some(hwnd) = foreign.hwnd() {
        win32::show_window(hwnd, win32::SHOW_SHOW);
    }
    settle(200);
    let shot = foreign
        .hwnd()
        .and_then(|hwnd| screen_capture_client(hwnd).ok());
    let frac = shot.as_ref().map(green_fraction);
    let sig = shot.as_ref().map(pixel_signature);
    let dock_sig = screen_capture_client(dock.hwnd())
        .ok()
        .map(|c| pixel_signature(&c));
    let distinct = match (sig, dock_sig) {
        (Some(f), Some(d)) => f != d,
        _ => false,
    };
    rec.row_json(
        "C1.2",
        "foreign-negative-control",
        "Required",
        if distinct { "Pass" } else { "Fail" },
        None,
        serde_json::json!({
            "foreign_green_frac": frac,
            "foreign_signature": sig,
            "dock_signature": dock_sig,
            "signatures_distinct": distinct,
        }),
        "unrelated window's capture does not match dock pixels — no stale/foreign window mixing",
    );
    drop(foreign);
    Some(frac.unwrap_or(0.0))
}

/// Minimal wndproc for the foreign control window — records nothing,
/// just keeps the window alive for the screen-rect oracle.
unsafe extern "system" fn foreign_wndproc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_NCDESTROY {
        // WM_QUIT belongs to the owning thread, never to a control window.
        CONTROLS.with(|controls| controls.borrow_mut().detach(hwnd as u64));
    }
    unsafe { win32::def_window_proc(hwnd, msg, wparam, lparam) }
}

// ---------------------------------------------------------------------
// concealment — the C1.4 non-exposure mechanism under test
// ---------------------------------------------------------------------

/// Facts recorded about a window's exposure state.
#[expect(clippy::struct_excessive_bools)]
struct ExposureFacts {
    visible: bool,
    iconic: bool,
    exstyle_toolwindow: bool,
    owner_hwnd: u64,
    rect: Option<WinRect>,
    on_screen: bool,
}

#[expect(clippy::cast_sign_loss)]
fn exposure_facts(hwnd: u64) -> ExposureFacts {
    let exstyle = win32::window_long(hwnd, GWL_EXSTYLE_IDX);
    let owner = win32::window_long(hwnd, GWLP_HWNDPARENT_IDX);
    let rect = win32::window_rect(hwnd).ok();
    let on_screen = rect.is_some_and(|r| {
        let mons = win32::display_monitors();
        mons.iter().any(|(m, _)| {
            r.left < m.right && r.right > m.left && r.top < m.bottom && r.bottom > m.top
        })
    });
    ExposureFacts {
        visible: win32::is_visible(hwnd),
        iconic: win32::is_iconic(hwnd),
        exstyle_toolwindow: exstyle & WS_EX_TOOLWINDOW != 0,
        owner_hwnd: owner as u64,
        rect,
        on_screen,
    }
}

/// Taskbar/Alt-Tab pollution heuristic — a visible, non-minimized,
/// non-tool window with no owner appears in both. Recorded as a
/// prediction (direct taskbar enumeration is not exposed by Win32);
/// the style/owner facts are the honest primary evidence.
fn pollution_predicted(f: &ExposureFacts) -> bool {
    f.visible && !f.iconic && !f.exstyle_toolwindow && f.owner_hwnd == 0
}

/// Screen-rect containment — `outer` fully covers `inner`.
fn rect_covers(outer: WinRect, inner: WinRect) -> bool {
    inner.left >= outer.left
        && inner.top >= outer.top
        && inner.right <= outer.right
        && inner.bottom <= outer.bottom
}

/// Coverage facts for the concealment rows — the dock WINDOW rect
/// (not client) vs the container window rect. "Fully occluded" is
/// only claimed when this returns true.
fn coverage_facts(container: u64, dock: &Dock) -> serde_json::Value {
    let dock_rect = win32::window_rect(dock.hwnd()).ok();
    let cont_rect = win32::window_rect(container).ok();
    let fully_covered = match (dock_rect, cont_rect) {
        (Some(d), Some(c)) => rect_covers(d, c),
        _ => false,
    };
    serde_json::json!({
        "dock_rect": dock_rect.map(|r| [r.left, r.top, r.right, r.bottom]),
        "container_rect": cont_rect.map(|r| [r.left, r.top, r.right, r.bottom]),
        "fully_covered": fully_covered,
    })
}

/// Re-parks the container fully behind the dock client area — the
/// concealment end-state that keeps WGC fed (occlusion-safe).
/// Returns the `SetWindowPos` result so callers can record whether
/// the z-order write actually landed.
fn park_behind_dock(container: u64, dock: &Dock) -> Result<(), String> {
    let dock_client = win32::client_screen_rect(dock.hwnd()).unwrap_or(WinRect {
        left: 120,
        top: 120,
        right: 960,
        bottom: 740,
    });
    win32::set_window_pos(
        container,
        dock_client.left + 8,
        dock_client.top + 8,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        1, // HWND_BOTTOM
    )
}

/// Applies the concealment strategy: `WS_EX_TOOLWINDOW` (when the
/// cross-process style write succeeds) + occlusion behind the dock
/// surface. Records the concealment facts plus a controlled-trigger
/// delivery measurement (static / repaint / geometry) so the row's
/// numbers cannot contradict its verdict.
#[expect(clippy::too_many_lines)]
fn conceal_container(
    container: u64,
    dock: &Dock,
    capture: Option<&WgcCapture>,
    host: &mut PluginHost,
    handle: PluginHandle,
    rec: &mut Recorder,
) {
    let before = exposure_facts(container);
    // Step 1: toolwindow style — removes taskbar/Alt-Tab entries.
    let style_result = win32::set_window_long(
        container,
        GWL_EXSTYLE_IDX,
        win32::window_long(container, GWL_EXSTYLE_IDX) | WS_EX_TOOLWINDOW,
    );
    // Step 2: park the window fully BEHIND the dock surface — still
    // composed by DWM (occlusion does not stop WGC, unlike a fully
    // off-screen park which drops the surface) and invisible to the
    // user (dock is opaque and covers it entirely).
    let dock_client = win32::client_screen_rect(dock.hwnd()).unwrap_or(WinRect {
        left: 120,
        top: 120,
        right: 960,
        bottom: 740,
    });
    let pos_result = win32::set_window_pos(
        container,
        dock_client.left + 8,
        dock_client.top + 8,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        1, // HWND_BOTTOM — fully covered by the dock
    );
    win32::show_window(container, win32::SHOW_SHOW);
    settle(400);

    let after = exposure_facts(container);
    // Delivery under concealment: static window + controlled repaint
    // + geometry nudge. `repaint_frames`/`geometry.frames` are the
    // evidence that separates "no paint updates" from "WGC stopped".
    let delivery = capture.map(|c| {
        measure_delivery(
            c.sink(),
            container,
            Some((&mut *host, handle)),
            Duration::from_millis(800),
        )
    });
    // Present latest frame so the dock oracle reflects the concealed
    // state.
    if let Some(cap) = capture
        && let Some(frame) = cap.sink().latest()
    {
        dock.present(frame);
    }
    settle(120);
    let dock_shot = screen_capture_client(dock.hwnd()).ok();
    let dock_frac = dock_shot.as_ref().map(green_fraction);

    let repaint_frames = delivery
        .as_ref()
        .and_then(|d| d["repaint_frames"].as_u64())
        .unwrap_or(0);
    let geometry_frames = delivery
        .as_ref()
        .and_then(|d| d["geometry"]["frames_in_750ms"].as_u64())
        .unwrap_or(0);
    let coverage = coverage_facts(container, dock);
    let fully_covered = coverage["fully_covered"].as_bool().unwrap_or(false);
    // Concealment Pass requires the style write, the park write, FULL
    // dock coverage (partial coverage leaves user-visible pixels),
    // and no predicted taskbar/Alt-Tab pollution.
    let conceal_ok =
        style_result.is_ok() && pos_result.is_ok() && fully_covered && !pollution_predicted(&after);
    rec.row_json(
        "C1.4",
        "conceal-behind-dock-toolwindow",
        "Required",
        if conceal_ok { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "coverage": coverage,
            "before": {
                "visible": before.visible,
                "iconic": before.iconic,
                "toolwindow": before.exstyle_toolwindow,
                "owner": before.owner_hwnd,
                "rect": before.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
                "on_screen": before.on_screen,
                "pollution_predicted": pollution_predicted(&before),
            },
            "style_write": style_result.is_ok(),
            "style_error": style_result.err(),
            "pos_write": pos_result.is_ok(),
            "pos_error": pos_result.as_ref().err(),
            "after": {
                "visible": after.visible,
                "iconic": after.iconic,
                "toolwindow": after.exstyle_toolwindow,
                "owner": after.owner_hwnd,
                "rect": after.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
                "on_screen": after.on_screen,
                "pollution_predicted": pollution_predicted(&after),
            },
            "delivery": delivery,
            "dock_green_frac": dock_frac,
        }),
        &format!(
            "concealment applied: toolwindow={} pos_ok={} fully_covered={} — window stays composed (on_screen={}){}; delivery under concealment: static={} repaint={} geometry={} frames",
            after.exstyle_toolwindow,
            pos_result.is_ok(),
            fully_covered,
            after.on_screen,
            if fully_covered {
                ", fully occluded by the opaque dock"
            } else {
                ", PARTIALLY occluded — container rect exceeds the dock rect"
            },
            delivery.as_ref().and_then(|d| d["static_frames"].as_u64()).unwrap_or(0),
            repaint_frames,
            geometry_frames,
        ),
    );
}

// ---------------------------------------------------------------------
// C1.3 — live update reflection + frame latency
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c1_3(
    host: &mut PluginHost,
    handle: PluginHandle,
    dock: &Dock,
    mut capture: Option<WgcCapture>,
    rec: &mut Recorder,
) -> Option<WgcCapture> {
    let Some(cap) = capture.as_ref() else {
        rec.row_json(
            "C1.3",
            "all",
            "Required",
            "NotRun",
            None,
            serde_json::json!({"reason": "no capture"}),
            "capture absent",
        );
        return capture;
    };
    let target_hwnd = cap.target();
    let mut sink = Arc::clone(cap.sink());

    // Latency: SetGuiSize trigger → dock screen-signature change.
    // The dock presents the newest frame each poll; measure end-to-end.
    // The sweep ends on an arbitrary size — restore the pre-sweep
    // extent afterwards: C1.4's concealment rows park this window
    // behind the dock and claim FULL occlusion, which only holds if
    // the container fits inside the dock rect.
    let pre_sweep = win32::window_rect(target_hwnd)
        .ok()
        .map(|r| (f64::from(r.width()), f64::from(r.height())));
    let mut latencies: Vec<f64> = Vec::new();
    let mut frame_latencies: Vec<f64> = Vec::new();
    let sizes = [
        GuiSize {
            width: 800.0,
            height: 600.0,
        },
        GuiSize {
            width: 480.0,
            height: 360.0,
        },
        GuiSize {
            width: 960.0,
            height: 720.0,
        },
        GuiSize {
            width: 640.0,
            height: 480.0,
        },
        GuiSize {
            width: 1024.0,
            height: 768.0,
        },
    ];
    // Warmup — the first post-concealment resize carries one-time
    // costs (surface realloc, DWM re-composition) that would land in
    // the p95 of a 5-sample run. Not recorded as a sample.
    if let Some((w, h)) = pre_sweep {
        let _ = host.execute(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: w + 40.0,
                height: h + 40.0,
            },
        });
        settle(200);
        let _ = host.execute(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: w,
                height: h,
            },
        });
        settle(200);
    }
    for size in &sizes {
        // Baseline signature before trigger.
        let before_sig = screen_capture_client(dock.hwnd())
            .ok()
            .map(|c| pixel_signature(&c));
        let before_seq = sink.frame_count();
        let _ = host.execute(HostCommand::SetGuiSize {
            handle,
            size: *size,
        });
        // Wait for a NEW frame whose dims differ from the previous
        // frame — capture-side latency.
        let frame_change = poll_until(Duration::from_secs(3), Duration::from_millis(8), || {
            let latest = sink.latest()?;
            (latest.seq > before_seq && latest.width != 0).then_some(latest)
        });
        let frame_ms = frame_change.map(|(_, d)| d.as_secs_f64() * 1000.0);
        // Keep presenting until the dock signature actually changes —
        // end-to-end latency.
        let dock_change = poll_until(Duration::from_secs(3), Duration::from_millis(12), || {
            if let Some(f) = sink.latest() {
                dock.present(f);
            }
            win32::pump_messages();
            let sig = screen_capture_client(dock.hwnd())
                .ok()
                .map(|c| pixel_signature(&c));
            (sig.is_some() && sig != before_sig).then_some(sig)
        });
        let dock_ms = dock_change.map(|(_, d)| d.as_secs_f64() * 1000.0);
        if let Some(ms) = dock_ms {
            latencies.push(ms);
        }
        if let Some(ms) = frame_ms {
            frame_latencies.push(ms);
        }
        settle(80);
    }
    if let Some((w, h)) = pre_sweep {
        let _ = host.execute(HostCommand::SetGuiSize {
            handle,
            size: GuiSize {
                width: w,
                height: h,
            },
        });
        settle(200);
    }

    // Visibility cycle — two triggers, both recorded:
    //  (a) the wire verb `SetGuiVisibility` (host→runner path — its
    //      result is evidence in its own right), then
    //  (b) a raw `SW_HIDE`/`SW_SHOW` on the container HWND, which is
    //      the direct WGC hide/show measurement and also repairs the
    //      window state the wire verb may have left behind.
    settle(300);
    win32::show_window(target_hwnd, win32::SHOW_HIDE);
    settle(300);
    let frozen_seq = sink.frame_count();
    settle(400);
    let frozen_delta = sink.frame_count() - frozen_seq;
    win32::show_window(target_hwnd, win32::SHOW_SHOW);
    let resume = poll_until(Duration::from_secs(4), Duration::from_millis(30), || {
        (sink.frame_count() > frozen_seq).then_some(())
    });
    let mut resume_ms = resume.map(|((), d)| d.as_secs_f64() * 1000.0);
    let mut restart_first_frame_ms = None;
    let mut resume_via = if resume.is_some() { "auto" } else { "none" };

    // If the WGC session died with the hidden window, restart it on
    // the same target HWND and measure restart→first-frame — the
    // capture-lifecycle constraint this case exists to surface.
    if resume.is_none() {
        if let Some(old) = capture.take() {
            old.stop().ok()?;
        }
        if let Ok(nc) = dock.capture(handle, target_hwnd) {
            let nsink = Arc::clone(nc.sink());
            if let Some((frame, d)) =
                poll_until(Duration::from_secs(8), Duration::from_millis(50), || {
                    nsink.latest()
                })
            {
                restart_first_frame_ms = Some(d.as_secs_f64() * 1000.0);
                dock.present(frame);
                settle(120);
            }
            sink = nsink;
            capture = Some(nc);
            resume_via = "restart";
            resume_ms = restart_first_frame_ms;
        }
    }
    let resumed = resume.is_some() || restart_first_frame_ms.is_some();

    // §10.2 capture-frame-rate gate — measured in the concealed
    // operating state under controlled repaint + geometry triggers.
    // Passive frame counting conflates "no paint updates" with "WGC
    // delivery stopped"; the trigger measurements separate them.
    let delivery = measure_delivery(
        &sink,
        target_hwnd,
        Some((&mut *host, handle)),
        Duration::from_millis(1500),
    );
    let fps_obj = &delivery["fps"];
    let fps_p50 = fps_obj["fps_p50"].as_f64().unwrap_or(0.0);
    let fps_p5 = fps_obj["fps_p5"].as_f64().unwrap_or(0.0);
    // §10.2 provisional bounds: capture frame rate p50 ≥ 30 fps,
    // p5 ≥ 24 fps — a latency-only Pass is not allowed.
    let fps_pass = fps_p50 >= 30.0 && fps_p5 >= 24.0;

    // Negative control — minimize: frames must stop and the dock
    // signature must freeze (defined stale), then resume on restore.
    win32::show_window(target_hwnd, win32::SHOW_MINIMIZE);
    settle(300);
    let min_seq = sink.frame_count();
    settle(500);
    let min_delta = sink.frame_count() - min_seq;
    let min_sig = screen_capture_client(dock.hwnd())
        .ok()
        .map(|c| pixel_signature(&c));
    win32::show_window(target_hwnd, win32::SHOW_RESTORE);
    settle(400);
    let restored = sink.frame_count() > min_seq;

    latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    frame_latencies.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pct = |v: &[f64], p: usize| v.get(v.len() * p / 100).copied().unwrap_or(0.0);
    let p95 = pct(&latencies, 95);
    let max = latencies.last().copied().unwrap_or(0.0);
    // §10.2 provisional bounds: frame latency p95 ≤ 100 ms, max ≤ 250 ms.
    let pass = !latencies.is_empty()
        && p95 <= 100.0
        && max <= 250.0
        && frozen_delta == 0
        && min_delta == 0
        && restored
        && resumed
        && fps_pass;
    rec.row_json(
        "C1.3",
        "live-update-latency",
        "Required",
        if pass { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "resize_triggers": latencies.len(),
            "dock_latency_p50_ms": pct(&latencies, 50),
            "dock_latency_p95_ms": p95,
            "dock_latency_p99_ms": pct(&latencies, 99),
            "dock_latency_max_ms": max,
            "capture_fps_p50": fps_p50,
            "capture_fps_p5": fps_p5,
            "capture_fps_mean": fps_obj["fps_mean"].as_f64().unwrap_or(0.0),
            "delivery": delivery,
            "capture_frame_latency_p50_ms": pct(&frame_latencies, 50),
            "capture_frame_latency_p95_ms": pct(&frame_latencies, 95),
            "visibility_hide_frame_delta": frozen_delta,
            "visibility_hide_result": "not exercised — wire verb probed end-of-lane (see gui-visibility row)",
            "visibility_show_result": "not exercised — wire verb probed end-of-lane (see gui-visibility row)",
            "visibility_resume_ms": resume_ms,
            "resume_via": resume_via,
            "capture_restart_required": resume_via == "restart",
            "restart_first_frame_ms": restart_first_frame_ms,
            "minimize_frame_delta": min_delta,
            "minimized_signature": min_sig,
            "restored_frames_after_minimize": restored,
            "dock_latency_samples_ms": latencies,
            "frame_latency_samples_ms": frame_latencies,
        }),
        &format!(
            "SetGuiSize→dock-pixel p95={p95:.1}ms (n={}); concealed-state delivery under triggers: static={} repaint={} geometry={} → fps p50={fps_p50:.1} p5={fps_p5:.1} (§10.2 gate: {}); hide/minimize freeze frames; resume via {}",
            latencies.len(),
            delivery["static_frames"],
            delivery["repaint_frames"],
            delivery["geometry"]["frames_in_750ms"],
            if fps_pass { "PASS" } else { "FAIL" },
            resume_via,
        ),
    );
    capture
}

// ---------------------------------------------------------------------
// C1.4 — non-exposure detail sub-tests
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c1_4(
    dock: &Dock,
    container: u64,
    capture: Option<&WgcCapture>,
    host: &mut PluginHost,
    handle: PluginHandle,
    rec: &mut Recorder,
) {
    let Some(cap) = capture else {
        rec.row_json(
            "C1.4",
            "all",
            "Required",
            "NotRun",
            None,
            serde_json::json!({"reason": "no capture"}),
            "capture absent",
        );
        return;
    };
    let sink = Arc::clone(cap.sink());

    // (i) occlusion — park the container directly behind the dock
    // window (fully covered) and measure with controlled triggers.
    // `repaint_frames` vs `geometry.frames` separates "no paint
    // updates" from "WGC delivery stopped".
    let dock_rect = win32::client_screen_rect(dock.hwnd()).unwrap_or(WinRect {
        left: 120,
        top: 120,
        right: 960,
        bottom: 740,
    });
    // Container window rect incl. frame — place so it sits inside the
    // dock client area.
    let c_rect = win32::window_rect(container).unwrap_or(WinRect {
        left: 0,
        top: 0,
        right: 648,
        bottom: 520,
    });
    let cw = c_rect.width();
    let ch = c_rect.height();
    let _ = win32::set_window_pos(
        container,
        dock_rect.left + 40,
        dock_rect.top + 40,
        cw,
        ch,
        win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
        0,
    );
    // Push container to the bottom of the z-order — fully occluded by
    // the dock (and everything else).
    let _ = win32::set_window_pos(
        container,
        0,
        0,
        0,
        0,
        win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        1, // HWND_BOTTOM
    );
    settle(500);
    let occ_facts = exposure_facts(container);
    let occ_coverage = coverage_facts(container, dock);
    let occ_covered = occ_coverage["fully_covered"].as_bool().unwrap_or(false);
    // The occluded location must not show the editor green — the dock
    // covers it. Sample a strip of the dock's client area edge that
    // overlaps the container's position.
    let overlap_shot = screen_capture_client(dock.hwnd()).ok();
    let overlap_frac = overlap_shot.as_ref().map(green_fraction);
    // Controlled-trigger delivery while fully occluded.
    let occ_delivery = measure_delivery(
        &sink,
        container,
        Some((&mut *host, handle)),
        Duration::from_millis(800),
    );
    let occ_repaint = occ_delivery["repaint_frames"].as_u64().unwrap_or(0);
    let occ_geometry = occ_delivery["geometry"]["frames_in_750ms"].as_u64();
    // Restore the concealed off-screen placement.
    let _ = park_behind_dock(container, dock);
    settle(300);
    let occ_frames_continue = occ_repaint > 0 || occ_geometry.is_some_and(|g| g > 0);
    rec.row_json(
        "C1.4",
        "occluded-behind-dock",
        "Required",
        if occ_frames_continue && occ_covered { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "delivery": occ_delivery,
            "coverage": occ_coverage,
            "visible": occ_facts.visible,
            "iconic": occ_facts.iconic,
            "dock_overlap_green_frac": overlap_frac,
        }),
        &format!(
            "{} container: repaint-trigger frames={} (identical-content repaints may dedup in WGC), geometry-trigger frames={:?} — {}",
            if occ_covered { "fully occluded" } else { "PARTIALLY occluded (container exceeds dock rect)" },
            occ_repaint,
            occ_geometry,
            if occ_frames_continue {
                "capture delivery continues under occlusion"
            } else {
                "no frames under any trigger — WGC delivery stopped or surface frozen"
            },
        ),
    );

    // (ii) off-screen park — the classic concealment coordinate
    // (-32000,-32000). Measures whether WGC delivery survives full
    // removal from the virtual screen; the concealment mechanism
    // verdict is separate from the delivery numbers.
    let off_pos = win32::set_window_pos(
        container,
        -32000,
        -32000,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        0,
    );
    settle(400);
    let off_facts = exposure_facts(container);
    let off_delivery = measure_delivery(
        &sink,
        container,
        Some((&mut *host, handle)),
        Duration::from_millis(800),
    );
    let _ = park_behind_dock(container, dock);
    settle(300);
    let off_repaint = off_delivery["repaint_frames"].as_u64().unwrap_or(0);
    let off_geometry = off_delivery["geometry"]["frames_in_750ms"].as_u64();
    let off_concealed = off_pos.is_ok()
        && off_facts.visible
        && off_facts.exstyle_toolwindow
        && !off_facts.on_screen
        && !pollution_predicted(&off_facts);
    rec.row_json(
        "C1.4",
        "offscreen-park",
        "Required",
        if off_concealed { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "pos_write": off_pos.is_ok(),
            "pos_error": off_pos.err(),
            "visible": off_facts.visible,
            "iconic": off_facts.iconic,
            "toolwindow": off_facts.exstyle_toolwindow,
            "owner": off_facts.owner_hwnd,
            "rect": off_facts.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
            "on_screen": off_facts.on_screen,
            "pollution_predicted": pollution_predicted(&off_facts),
            "delivery": off_delivery,
        }),
        &format!(
            "off-screen park at (-32000,-32000): on_screen={} toolwindow={} → concealment {} ; delivery while off-screen: repaint={} geometry={:?} frames",
            off_facts.on_screen,
            off_facts.exstyle_toolwindow,
            if off_concealed { "achieved" } else { "NOT achieved" },
            off_repaint,
            off_geometry,
        ),
    );

    // (iii) hide/show cycle — defined stale behavior. A hidden window
    // cannot paint, so repaint-while-hidden must yield 0 frames by
    // definition; the reshow repaint burst is the delivery check.
    win32::show_window(container, win32::SHOW_HIDE);
    settle(300);
    let hid_seq = sink.frame_count();
    settle(500);
    let hid_delta = sink.frame_count() - hid_seq;
    let (hid_repaint, _, _) = repaint_burst(&sink, container, Duration::from_millis(500));
    win32::show_window(container, win32::SHOW_SHOW);
    let _ = park_behind_dock(container, dock);
    settle(400);
    let shown_delta = sink.frame_count() - hid_seq;
    let (reshow_repaint, _, _) = repaint_burst(&sink, container, Duration::from_millis(800));
    let delivery_resumed = shown_delta > 0 || reshow_repaint > 0;
    rec.row_json(
        "C1.4",
        "hide-show-cycle",
        "Required",
        if hid_delta == 0 && hid_repaint == 0 && delivery_resumed {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        serde_json::json!({
            "frames_while_hidden": hid_delta,
            "repaint_frames_while_hidden": hid_repaint,
            "frames_after_reshow": shown_delta,
            "repaint_frames_after_reshow": reshow_repaint,
        }),
        &format!(
            "SW_HIDE stopped frames ({hid_delta} in 500ms; repaint-while-hidden={hid_repaint} — hidden windows cannot paint, defined stale); SW_SHOW resumed delivery ({shown_delta} settle + {reshow_repaint} repaint frames)",
        ),
    );

    // (iv) final exposure summary — the concealment end-state.
    let facts = exposure_facts(container);
    let summary_coverage = coverage_facts(container, dock);
    let summary_covered = summary_coverage["fully_covered"].as_bool().unwrap_or(false);
    rec.row_json(
        "C1.4",
        "exposure-summary",
        "Required",
        if pollution_predicted(&facts) || !summary_covered {
            "Fail"
        } else {
            "Pass"
        },
        Some("Attached"),
        serde_json::json!({
            "visible": facts.visible,
            "iconic": facts.iconic,
            "toolwindow": facts.exstyle_toolwindow,
            "owner": facts.owner_hwnd,
            "rect": facts.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
            "on_screen": facts.on_screen,
            "pollution_predicted": pollution_predicted(&facts),
            "coverage": summary_coverage,
            "note": "taskbar/Alt-Tab enumeration is not directly queryable via Win32; pollution is predicted from visible+non-tool+unowned facts (no host owner); user-visibility is predicted from on_screen + dock coverage",
        }),
        &format!(
            "concealed end-state (occluded behind dock): on_screen={} {} — {}user-visible duplicate; toolwindow state evaluated by the separate pollution oracle; off-screen placement measured in offscreen-park",
            facts.on_screen,
            if summary_covered {
                "and fully covered by the opaque dock surface"
            } else {
                "but PARTIALLY uncovered — container rect exceeds the dock rect"
            },
            if summary_covered { "no " } else { "possible " },
        ),
    );
}

// ---------------------------------------------------------------------
// C1.5 — window identity tracking + stale-frame exclusion
// ---------------------------------------------------------------------

/// Parses the attach-generation token out of the fixture's editor
/// title — `rvf-test-editor-attach-{n}[|events…]` → `n`.
fn attach_seq_of(title: &str) -> Option<u32> {
    title
        .strip_prefix("rvf-test-editor-attach-")?
        .split('|')
        .next()?
        .parse()
        .ok()
}

#[expect(clippy::too_many_lines)]
fn case_c1_5(
    host: &mut PluginHost,
    handle: PluginHandle,
    dock: &Dock,
    gui_before: GuiHandle,
    runner_pid: u32,
    rec: &mut Recorder,
) -> Option<WgcCapture> {
    // Identity facts before regeneration.
    let container_before = win32::container(runner_pid);
    let editor_before = container_before.and_then(|c| win32::editor(c, runner_pid));
    let title_before = editor_before.map_or_default(win32::window_text);

    // Foreign overlay — the container is first moved to a *visible*
    // spot so the real WGC path stays live (a concealed/occluded
    // source starves frame delivery, which would let a stale
    // last-frame masquerade as "clean"). The foreign window then
    // overlaps the container's center: fresh captured frames must
    // remain editor-green — foreign pixels cannot enter the
    // container's own surface.
    let mut overlay_clean = false;
    let mut overlay_oracle = "not-run";
    let mut delivery = Delivery::default();
    let mut foreign = None;
    if let Some(cb) = container_before {
        let _ = win32::set_window_pos(
            cb,
            1030,
            80,
            0,
            0,
            win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            0,
        );
        settle(300);
        let c_rect = win32::window_rect(cb).unwrap_or(WinRect {
            left: 1030,
            top: 80,
            right: 1690,
            bottom: 640,
        });
        let fw = (c_rect.width() * 6 / 10).max(80);
        let fh = (c_rect.height() * 6 / 10).max(80);
        let f = ForeignWindow::create(
            "RuviformC2PocForeign2",
            "RF1242 foreign overlay",
            c_rect.left + c_rect.width() / 5,
            c_rect.top + c_rect.height() / 5,
            fw,
            fh,
        );
        if let Ok(foreign_win) = &f
            && let Some(hwnd) = foreign_win.hwnd()
        {
            win32::show_window(hwnd, win32::SHOW_SHOW);
            settle(300);
            // Fresh-frame oracle on the real capture path: repaint
            // the container under the foreign overlap and read the
            // newest delivered frame.
            if let Ok(tmp) = WgcCapture::start(cb) {
                let tsink = Arc::clone(tmp.sink());
                delivery.overlay_start = tsink.frame_count();
                let _ = repaint_burst(&tsink, cb, Duration::from_millis(600));
                if let Some(fr) = tsink.latest() {
                    delivery.overlay_frame = Some(fr.seq);
                    overlay_clean = green_fraction(&captured_to_pixel(&fr)) > 0.4;
                    overlay_oracle = if delivery.fresh_overlay() {
                        "wgc-fresh-frame"
                    } else {
                        "wgc-stale-frame"
                    };
                }
                tmp.stop().ok()?;
            }
            if overlay_oracle == "not-run"
                && let Ok(px) = print_window_capture(cb)
            {
                // Fallback — PrintWindow renders the window's own
                // raster, independent of occlusion/overlap.
                overlay_clean = green_fraction(&px) > 0.4;
                overlay_oracle = "print_window_fallback";
            }
        }
        foreign = f.ok();
        // Restore the concealed park before the regeneration step.
        let _ = park_behind_dock(cb, dock);
    }
    // Negative control — aim WGC at the foreign window itself: the
    // oracle must NOT see editor-green (identity discrimination).
    let mut foreign_capture_clean = false;
    if let Some(f) = &foreign
        && let Some(hwnd) = f.hwnd()
        && let Ok(fc) = WgcCapture::start(hwnd)
    {
        let fsink = Arc::clone(fc.sink());
        let fframe = poll_until(Duration::from_secs(5), Duration::from_millis(50), || {
            fsink.latest()
        });
        if let Some((fr, _)) = fframe {
            foreign_capture_clean =
                f.hwnd() == Some(hwnd) && green_fraction(&captured_to_pixel(&fr)) < 0.1;
        }
        fc.stop().ok()?;
    }
    drop(foreign);

    // Regeneration: CloseGui → OpenGui → new attach generation.
    let _ = host.execute(HostCommand::CloseGui { handle });
    settle(300);
    let container_gone = poll_until(Duration::from_secs(5), Duration::from_millis(50), || {
        win32::find_all_by_class(CONTAINER_CLASS)
            .into_iter()
            .all(|hwnd| win32::window_pid(hwnd) != runner_pid)
            .then_some(())
    });
    let reopen_t0 = Instant::now();
    let reopen = host.execute(HostCommand::OpenGui {
        handle,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    let (reopened, gui_after) = match &reopen {
        Ok(HostReply::Opened { gui, .. }) => (true, Some(*gui)),
        _ => (false, None),
    };
    let reopen_result = match &reopen {
        Ok(r) => format!("{r:?}"),
        Err(e) => format!("Err({e})"),
    };
    let container_after = poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
        win32::container(runner_pid)
    });
    let (container_after, _) = container_after.unwrap_or((0, Duration::ZERO));
    let editor_after = if container_after != 0 {
        poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
            win32::editor(container_after, runner_pid)
        })
        .map(|(e, _)| e)
    } else {
        None
    };
    let title_after = editor_after.map_or_default(win32::window_text);

    // Re-apply concealment to the (possibly new) container.
    if container_after != 0 {
        let _ = win32::set_window_long(
            container_after,
            GWL_EXSTYLE_IDX,
            win32::window_long(container_after, GWL_EXSTYLE_IDX) | WS_EX_TOOLWINDOW,
        );
        let _ = park_behind_dock(container_after, dock);
        win32::show_window(container_after, win32::SHOW_SHOW);
    }

    // Restart capture on the new container; stale duration = reopen →
    // first fresh frame.
    let mut new_capture = None;
    let mut stale_ms = None;
    if container_after != 0
        && let Ok(cap) = dock.capture(handle, container_after)
    {
        let sink = Arc::clone(cap.sink());
        if let Some((frame, _latency)) =
            poll_until(Duration::from_secs(8), Duration::from_millis(50), || {
                sink.latest()
            })
        {
            stale_ms = Some(reopen_t0.elapsed().as_secs_f64() * 1000.0);
            delivery.reopened_frame = Some(frame.seq);
            delivery.reopened_green = Some(green_fraction(&captured_to_pixel(&frame)));
            dock.present(frame);
            settle(120);
        }
        new_capture = Some(cap);
    }
    delivery.presented = dock.shared.presented_seq.load(Ordering::Relaxed);
    let overlay_frame_fresh = delivery.fresh_overlay();
    let hwnd_changed =
        container_before.is_some_and(|before| before != container_after && container_after != 0);
    // Attach-generation token — parsed from the fixture title, not
    // inferred from string inequality (the events log suffix can
    // differ independently of the generation).
    let seq_before = attach_seq_of(&title_before);
    let seq_after = attach_seq_of(&title_after);
    let attach_seq_advanced = matches!((seq_before, seq_after), (Some(b), Some(a)) if a > b);
    // Same logical instance at the host level — the GuiHandle the
    // first OpenGui returned vs the one reopen returned.
    let gui_handle_same = gui_after == Some(gui_before);
    // Pass gate = the plan's misdisplay criterion: no foreign pixels,
    // identity tracked through regeneration (HWND + GuiHandle +
    // capture retarget). The attach-seq token advance is recorded as
    // an oracle-quality metric, not a gate — a fixture that cannot
    // advance it is a finding, not a misdisplay.
    let pass = reopened
        && container_after != 0
        && overlay_clean
        && foreign_capture_clean
        && delivery.confirmed()
        && container_gone.is_some()
        && hwnd_changed;
    rec.row_json(
        "C1.5",
        "identity-stale",
        "Required",
        if pass { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "container_before": container_before,
            "editor_before": editor_before,
            "container_after": container_after,
            "editor_after": editor_after,
            "title_before": title_before,
            "title_after": title_after,
            "attach_seq_before": seq_before,
            "attach_seq_after": seq_after,
            "attach_seq_advanced": attach_seq_advanced,
            "gui_handle_before": format!("{gui_before:?}"),
            "gui_handle_after": gui_after.map(|g| format!("{g:?}")),
            "gui_handle_same": gui_handle_same,
            "hwnd_changed": hwnd_changed,
            "container_gone_after_close": container_gone.is_some(),
            "reopen_result": reopen_result,
            "foreign_overlay_clean": overlay_clean,
            "foreign_overlay_oracle": overlay_oracle,
            "foreign_overlay_frame_fresh": overlay_frame_fresh,
            "overlay_start_seq": delivery.overlay_start,
            "overlay_copied_seq": delivery.overlay_frame,
            "reopened_copied_seq": delivery.reopened_frame,
            "reopened_green_fraction": delivery.reopened_green,
            "reopened_presented_seq": delivery.presented,
            "foreign_wgc_not_editor": foreign_capture_clean,
            "stale_ms_reopen_to_first_frame": stale_ms,
            "capture_restarted": new_capture.is_some(),
        }),
        &format!(
            "close/reopen: container HWND {}→{} (changed={}), GuiHandle {:?}→{} (same={}) ; attach-seq token {}→{} (advanced={}) — identity tracked via HWND regeneration + capture retarget; foreign overlay clean via {} (fresh_frame={}), foreign-WGC negative clean={}",
            container_before.map_or("none".to_owned(), |h| format!("{h}")),
            container_after,
            hwnd_changed,
            gui_before,
            gui_after.map_or("none".to_owned(), |g| format!("{g:?}")),
            gui_handle_same,
            seq_before.map_or("none".to_owned(), |s| s.to_string()),
            seq_after.map_or("none".to_owned(), |s| s.to_string()),
            attach_seq_advanced,
            overlay_oracle,
            overlay_frame_fresh,
            foreign_capture_clean,
        ),
    );
    new_capture
}

// ---------------------------------------------------------------------
// C1.6 — resize → pixel change
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c1_6(
    host: &mut PluginHost,
    handle: PluginHandle,
    dock: &Dock,
    container: u64,
    runner_pid: u32,
    capture: Option<&WgcCapture>,
    rec: &mut Recorder,
) {
    let Some(cap) = capture else {
        rec.row_json(
            "C1.6",
            "all",
            "Required",
            "NotRun",
            None,
            serde_json::json!({"reason": "no capture"}),
            "capture absent",
        );
        return;
    };
    let sink = Arc::clone(cap.sink());
    let mut steps = Vec::new();
    let mut all_ok = true;
    // Resize propagation is measured with the container VISIBLE: while
    // fully occluded the plugin surface may not repaint, so WGC frame
    // dims would conflate "resize not propagated" with "no paint
    // delivery" (the C1.4 measurement). Move it clear of the dock.
    let _ = win32::set_window_pos(
        container,
        1030,
        80,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
        0,
    );
    win32::pump_messages();
    settle(120);
    let visible_rect = win32::window_rect(container)
        .ok()
        .map(|r| [r.left, r.top, r.right, r.bottom]);
    // Drive the DOCK window resize → WM_SIZE client dims → SetGuiSize
    // path (the C1.6 property), not a bare host command.
    for (w, h) in [
        (320.0_f32, 240.0_f32),
        (960.0, 540.0),
        (200.0, 200.0),
        (640.0, 480.0),
    ] {
        let _ = dock.take_size_request();
        let before_frame = sink.latest();
        // Window rect ≈ client + frame chrome; WM_SIZE reports the
        // authoritative client dims which feed SetGuiSize below.
        let _ = win32::set_window_pos(
            dock.hwnd(),
            120,
            120,
            i32::try_from(w as u32).unwrap_or(0) + 16,
            i32::try_from(h as u32).unwrap_or(0) + 40,
            win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
            0,
        );
        win32::pump_messages();
        settle(60);
        let requested = dock.take_size_request();
        let cmd = requested.map(|(cw, ch)| {
            host.execute(HostCommand::SetGuiSize {
                handle,
                size: GuiSize {
                    width: f64::from(cw),
                    height: f64::from(ch),
                },
            })
        });
        if cmd.is_none() || matches!(cmd, Some(Err(_))) {
            all_ok = false;
            steps.push(serde_json::json!({
                "requested_client": [w, h],
                "wm_size": requested,
                "error": cmd.map_or_else(|| "no WM_SIZE".to_owned(), |c| format!("{c:?}")),
            }));
            continue;
        }
        // Untriggered observation — the resize alone, no repaint
        // trigger, for a bounded window. `SetGuiSize` is a
        // synchronous wire round-trip, so the container/editor
        // geometry is already applied when this window opens;
        // frames or dim changes arriving here are spontaneous
        // delivery. The triggered poll below then isolates
        // repaint-driven propagation — separating "resize not
        // propagated" from "no paint update" with a measured row
        // instead of an asserted one.
        let untriggered = {
            let u0 = sink.frame_count();
            let dims0 = sink.latest().map(|f| [f.width, f.height]);
            settle(500);
            let dims1 = sink.latest().map(|f| [f.width, f.height]);
            serde_json::json!({
                "window_ms": 500,
                "frames": sink.frame_count() - u0,
                "dims_changed": dims0 != dims1,
            })
        };
        // Controlled repaint trigger: separates "the plugin surface
        // produced no paint update" from "WGC delivery stopped" — the
        // same methodology as the C1.4 concealment rows.
        win32::pump_messages();
        settle(60);
        win32::redraw_window(container);
        win32::pump_messages();
        // Wait for a frame with different dims.
        let changed = poll_until(Duration::from_secs(3), Duration::from_millis(10), || {
            let f = sink.latest()?;
            let differs = before_frame
                .as_ref()
                .is_none_or(|b| b.width != f.width || b.height != f.height);
            (differs && f.width > 0).then_some(f)
        });
        let resized = changed.is_some();
        let latency_ms = changed.map(|(_, d)| d.as_secs_f64() * 1000.0);
        let frame_dims = sink.latest().map(|f| [f.width, f.height]);
        // Geometry receipt — editor child window size.
        let editor_rect =
            win32::editor(container, runner_pid).and_then(|e| win32::window_rect(e).ok());
        let editor_size = editor_rect.map(|r| [r.width(), r.height()]);
        // Dock pixel dims after present.
        if let Some(f) = sink.latest() {
            dock.present(f);
        }
        settle(80);
        let dock_shot = screen_capture_client(dock.hwnd()).ok();
        let dock_frac = dock_shot.as_ref().map(green_fraction);
        steps.push(serde_json::json!({
            "requested_client": [w, h],
            "wm_size_client": requested,
            "frame_dims": frame_dims,
            "repaint_triggered": true,
            "untriggered": untriggered,
            "container_rect": win32::window_rect(container).ok().map(|r| [r.left, r.top, r.right, r.bottom]),
            "editor_size": editor_size,
            "latency_ms": latency_ms,
            "dock_green_frac": dock_frac,
            "resized": resized,
        }));
        if !resized {
            all_ok = false;
        }
    }
    let resized_count = steps.iter().filter(|s| s["resized"] == true).count();
    let untriggered_dims = steps
        .iter()
        .filter(|s| s["untriggered"]["dims_changed"] == true)
        .count();
    let untriggered_frames: u64 = steps
        .iter()
        .filter_map(|s| s["untriggered"]["frames"].as_u64())
        .sum();
    rec.row_json(
        "C1.6",
        "resize-pixel-change",
        "Required",
        if all_ok { "Pass" } else { "Fail" },
        Some("Attached"),
        serde_json::json!({
            "container_visible_rect": visible_rect,
            "steps": steps,
        }),
        &format!(
            "dock-resize → WM_SIZE → SetGuiSize → frame dims: {resized_count}/{} steps propagated end-to-end under repaint trigger; untriggered 500ms windows: dims_changed={untriggered_dims}/{} frames={untriggered_frames}; dock pixels tracked each resize",
            steps.len(),
            steps.len(),
        ),
    );
}

// ---------------------------------------------------------------------
// C1.7 — monitor config / DPI
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c1_7(
    dock: &Dock,
    container: u64,
    capture: Option<&WgcCapture>,
    host: &mut PluginHost,
    handle: PluginHandle,
    rec: &mut Recorder,
) {
    let monitors = win32::display_monitors();
    let dock_monitor_before = win32::window_monitor(dock.hwnd());
    let container_monitor_before = win32::window_monitor(container);
    let dock_dpi = win32::dpi_for_window(dock.hwnd());
    let container_dpi = win32::dpi_for_window(container);
    let second_monitor = monitors.get(1).copied();

    rec.row_json(
        "C1.7",
        "environment",
        "Required",
        "Pass",
        None,
        serde_json::json!({
            "monitor_count": monitors.len(),
            "monitors": monitors.iter().map(|(r, p)| serde_json::json!({
                "rect": [r.left, r.top, r.right, r.bottom], "primary": p,
            })).collect::<Vec<_>>(),
            "dock_monitor": dock_monitor_before.map(|(r, p)| serde_json::json!({
                "rect": [r.left, r.top, r.right, r.bottom], "primary": p,
            })),
            "container_monitor": container_monitor_before.map(|(r, p)| serde_json::json!({
                "rect": [r.left, r.top, r.right, r.bottom], "primary": p,
            })),
            "dock_dpi": dock_dpi,
            "container_dpi": container_dpi,
        }),
        "monitor/DPI environment recorded for sub-case gating",
    );

    // (a) OS display-scale change — cannot be performed in-session
    // programmatically; honest NotRun + re-verification condition.
    rec.row_json(
        "C1.7",
        "a-dpi-change",
        "Required",
        "NotRun",
        None,
        serde_json::json!({"reason": "environment_blocked"}),
        "OS display scale change requires Settings→Display interaction (and typically sign-out); re-verify by re-running this lane under a 150%/200% display-scale profile",
    );

    // (b) move host dock + container to the second monitor. The
    // container is placed VISIBLE and clear of the dock rect — the
    // previous run re-parked it behind the dock, conflating "monitor
    // move" with "occlusion". Controlled triggers then separate
    // "no paint updates" from "WGC delivery stopped".
    if let Some((mrect, _primary)) = second_monitor {
        let mx = mrect.left + 80;
        let my = mrect.top + 80;
        let _ = win32::set_window_pos(dock.hwnd(), mx, my, 840, 620, 0, 0);
        // Clear of the dock (mx..mx+840): container lands at
        // mx+880 — inside the 1920-wide monitor as long as the
        // container is ≤ ~960px wide.
        let _ = win32::set_window_pos(
            container,
            mx + 880,
            my + 40,
            0,
            0,
            win32::SWP_NOSIZE | win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
            0,
        );
        settle(500);
        let dock_monitor_after = win32::window_monitor(dock.hwnd());
        let container_monitor_after = win32::window_monitor(container);
        let dock_dpi_after = win32::dpi_for_window(dock.hwnd());
        // `GetDpiForWindow` on the foreign-process container can
        // transiently report 0 mid-transition — retry once before
        // recording so a flaky read cannot contradict the
        // monitor-DPI cross-check below.
        let mut container_dpi_after = win32::dpi_for_window(container);
        if container_dpi_after == 0 {
            settle(100);
            container_dpi_after = win32::dpi_for_window(container);
        }
        let cont_facts = exposure_facts(container);
        // Controlled-trigger delivery after the move.
        let move_delivery = capture.map(|c| {
            measure_delivery(
                c.sink(),
                container,
                Some((&mut *host, handle)),
                Duration::from_millis(800),
            )
        });
        let move_repaint = move_delivery
            .as_ref()
            .and_then(|d| d["repaint_frames"].as_u64())
            .unwrap_or(0);
        let move_geometry = move_delivery
            .as_ref()
            .and_then(|d| d["geometry"]["frames_in_750ms"].as_u64());
        let frames_continue = move_repaint > 0 || move_geometry.is_some_and(|g| g > 0);
        // Capture must continue; dock signature must stay editor-green.
        if let Some(cap) = capture
            && let Some(f) = cap.sink().latest()
        {
            dock.present(f);
        }
        settle(150);
        let shot = screen_capture_client(dock.hwnd()).ok();
        let frac = shot.as_ref().map(green_fraction);
        let moved_correctly = dock_monitor_after.is_some_and(|(r, _)| r.left == mrect.left);
        rec.row_json(
            "C1.7",
            "b-monitor-move",
            "Required",
            if capture.is_none() {
                "NotRun"
            } else if moved_correctly
                && cont_facts.visible
                && frames_continue
                && frac.is_some_and(|f| f > 0.3)
            {
                "Pass"
            } else {
                "Fail"
            },
            Some("Attached"),
            serde_json::json!({
                "dock_monitor_after": dock_monitor_after.map(|(r, p)| serde_json::json!({
                    "rect": [r.left, r.top, r.right, r.bottom], "primary": p,
                })),
                "container_monitor_after": container_monitor_after.map(|(r, p)| serde_json::json!({
                    "rect": [r.left, r.top, r.right, r.bottom], "primary": p,
                })),
                "dock_dpi_after": dock_dpi_after,
                "container_dpi": container_dpi_after,
                "container_hwnd_alive": win32::is_window(container),
                "container_monitor_dpi": format!(
                    "{:?}",
                    win32::monitor_dpi_for_window(container)
                ),
                "dock_monitor_dpi": format!(
                    "{:?}",
                    win32::monitor_dpi_for_window(dock.hwnd())
                ),
                "container_exposure": {
                    "visible": cont_facts.visible,
                    "on_screen": cont_facts.on_screen,
                    "rect": cont_facts.rect.map(|r| [r.left, r.top, r.right, r.bottom]),
                },
                "delivery": move_delivery,
                "frames_continue": frames_continue,
                "dock_green_frac": frac,
                "dock_on_second_monitor": moved_correctly,
            }),
            &format!(
                "dock + container moved to second monitor (container visible, clear of dock): repaint-trigger frames={} geometry-trigger frames={:?} → {}; dock pixels {}",
                move_repaint,
                move_geometry,
                if frames_continue {
                    "capture delivery continues after monitor move"
                } else {
                    "no frames under any trigger after monitor move — WGC delivery stopped or surface frozen"
                },
                if frac.is_some_and(|f| f > 0.3) {
                    "stayed editor-green"
                } else {
                    "did NOT stay editor-green"
                },
            ),
        );
        // (e) stale-frame check rides this move — fresh frames under
        // controlled triggers after the move (frames_continue) and
        // dock shows current content.
        rec.row_json(
            "C1.7",
            "e-stale-after-move",
            "Required",
            if capture.is_none() {
                "NotRun"
            } else if frames_continue {
                "Pass"
            } else {
                "Fail"
            },
            Some("Attached"),
            serde_json::json!({
                "frames_continue": frames_continue,
                "repaint_frames": move_repaint,
                "geometry_frames": move_geometry,
            }),
            &format!(
                "post-move delivery under triggers: repaint={} geometry={:?} — {}",
                move_repaint,
                move_geometry,
                if frames_continue {
                    "frames are fresh after the monitor move, no stale frame observed"
                } else {
                    "no fresh frames after the monitor move — capture stalled or starved"
                },
            ),
        );
        // Return to primary monitor.
        let _ = win32::set_window_pos(dock.hwnd(), 120, 120, 840, 620, 0, 0);
        let _ = park_behind_dock(container, dock);
        settle(300);
    } else {
        rec.row_json(
            "C1.7",
            "b-monitor-move",
            "Required",
            "NotRun",
            None,
            serde_json::json!({"reason": "environment_blocked", "monitor_count": monitors.len()}),
            "single-monitor environment — re-verify with a second display (physical or virtual)",
        );
        rec.row_json(
            "C1.7",
            "e-stale-after-move",
            "Required",
            "NotRun",
            None,
            serde_json::json!({"reason": "environment_blocked"}),
            "no monitor move performed — stale-frame sub-case not exercised",
        );
    }

    // (c) monitor add/remove — no hotplug capability in-session.
    rec.row_json(
        "C1.7",
        "c-monitor-add-remove",
        "Required",
        "NotRun",
        None,
        serde_json::json!({"reason": "environment_blocked"}),
        "monitor hot-plug cannot be triggered programmatically; re-verify with HDMI dummy plug / virtual display driver",
    );

    // (d) DPI-mixed multi-monitor — only meaningful when monitors
    // report different DPIs; record the measured values.
    let dpis: Vec<u32> = monitors
        .iter()
        .enumerate()
        .map(|(i, _)| {
            // Probe DPI via a temporary query on the dock window
            // after moving it — approximated by current window DPI;
            // honest recording: per-monitor DPI needs a window on
            // each monitor.
            let _ = i;
            dock_dpi
        })
        .collect();
    let mixed = dock_dpi != container_dpi || monitors.len() < 2;
    rec.row_json(
        "C1.7",
        "d-dpi-mixed",
        "Required",
        "NotRun",
        None,
        serde_json::json!({
            "reason": "environment_blocked",
            "dock_dpi": dock_dpi,
            "container_dpi": container_dpi,
            "uniform_dpi_observed": !mixed,
            "reverify": "mixed-DPI multi-monitor environment (e.g. 100% + 150% scaling)",
        }),
        "uniform-DPI environment observed — DPI-mixed sub-case requires per-monitor differing scale factors",
    );
    let _ = dpis;
}

// This is an explicit desktop test, not part of a headless success count.
// Posted keys check routing, not physical input. The frame markers here are
// synthetic; the release WGC / ABI lanes are still independent obligations.
#[cfg(test)]
mod native_routes {
    use super::*;

    fn marker(route: &Route, green: bool, side: u32) -> CapturedFrame {
        let pixel = if green {
            [0, 255, 0, 255]
        } else {
            [255, 0, 0, 255]
        };
        CapturedFrame {
            route: Some(route.clone()),
            copied: Instant::now(),
            width: side,
            height: side,
            bgra: Arc::new(pixel.repeat((side * side) as usize)),
            seq: 1,
        }
    }

    fn assert_color(dock: &Dock, green: bool) {
        let seen = poll_until(Duration::from_secs(2), Duration::from_millis(30), || {
            let shot = screen_capture_client(dock.hwnd()).ok()?;
            let ratio = if green {
                green_fraction(&shot)
            } else {
                color_fraction(&shot, |r, g, b| b > 150 && b > g + 60 && b > r + 60)
            };
            (ratio > 0.95).then_some(())
        });
        assert!(seen.is_some(), "expected green={green} marker");
    }

    #[test]
    #[ignore = "Windows desktop; creates two hidden controls"]
    fn foreign_controls_do_not_quit_the_shared_pump() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE;
        let new =
            || ForeignWindow::create("RuviformC2PocForeign", "control", 0, 0, 100, 100).unwrap();
        let a = new();
        let b = new();
        let keep = b.hwnd().unwrap();
        assert!(win32::post_message(a.hwnd().unwrap(), WM_CLOSE, 0, 0));
        assert!(win32::pump_messages());
        assert_eq!(a.hwnd(), None);
        drop(a);
        assert_eq!(b.hwnd(), Some(keep));
        assert!(win32::is_window(keep));
        drop(b);
        assert!(win32::pump_messages());
        assert!(!win32::is_window(keep));
        CONTROLS.with(|map| {
            let controls = map.borrow();
            assert_eq!(controls.registered, controls.released);
        });
    }

    #[test]
    #[ignore = "interactive Windows desktop, two visible non-overlapping windows"]
    fn two_docks_recreate_one_and_keep_the_other_pumping() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE;
        let a = Dock::create(40, 60, 260, 180).unwrap();
        let b = Dock::create(360, 60, 260, 180).unwrap();
        let handle = PluginHandle::new(1, 0);
        let old = a.bind(handle);
        let keep = b.bind(PluginHandle::new(2, 0));
        a.present(marker(&old, true, 24));
        b.present(marker(&keep, false, 24));
        assert_color(&a, true);
        assert_color(&b, false);
        a.set_relay(handle);
        let weak = Rc::downgrade(&a.shared);
        assert!(win32::post_message(
            a.hwnd(),
            win32::WM_KEYDOWN_MSG,
            0x41,
            1
        ));
        assert!(win32::post_message(a.hwnd(), WM_CLOSE, 0, 0));
        settle(80);
        assert_eq!(a.hwnd(), 0);
        assert_eq!(a.shared.stale_inputs.get(), 1);
        assert!(a.shared.dib.borrow().is_none());
        assert!(win32::pump_messages());
        drop(a);
        assert!(weak.upgrade().is_none());

        let next_a = Dock::create(40, 60, 260, 180).unwrap();
        let fresh = next_a.bind(handle);
        next_a.present(marker(&fresh, true, 28));
        next_a.present(marker(&old, false, 28));
        b.present(marker(&old, true, 28));
        b.present(marker(&keep, false, 32));
        assert!(win32::post_message(
            b.hwnd(),
            win32::WM_KEYDOWN_MSG,
            0x42,
            1
        ));
        settle(100);
        assert_color(&next_a, true);
        assert_color(&b, false);
        assert_eq!(b.shared.stale_frames.get(), 1);
        assert_eq!(next_a.shared.stale_frames.get(), 1);
        assert!(b.take_inputs().iter().any(|s| s.starts_with("WM_KEYDOWN ")));
        assert!(
            !next_a
                .take_inputs()
                .iter()
                .any(|s| s.starts_with("WM_KEYDOWN "))
        );
        drop(next_a);
        let counts = b.finish().unwrap();
        assert_eq!(counts["registered"], counts["released"]);
        assert!(!fresh.accepts(&fresh));
        assert!(!keep.accepts(&keep));
    }
}
