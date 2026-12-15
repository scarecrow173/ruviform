use super::{GpuiDriver, ViewMount, drain, flush_events};
use ruviform_ui::{LogicalSize, WindowDriver, WindowSpec};
use ruviform_ui_test::golden::{CapturePath, RgbaImage};
use std::fmt::{Display, Formatter};
use std::sync::Arc;

/// A framebuffer read back from the same GPUI scene used by the adapter.
/// It is not a screenshot of a desktop, compositor, native child, or plugin.
#[derive(Debug)]
pub struct OffscreenFrame {
    /// GPUI's unmodified RGBA8 readback, ready for the golden helper.
    pub image: RgbaImage,
    /// Actual device scale of the in-memory window.
    pub scale_factor: f64,
}

impl OffscreenFrame {
    /// The capture path to record in golden environment metadata.
    pub const CAPTURE_PATH: CapturePath = CapturePath::Offscreen;
    /// The driver class for a separate family of golden baselines.
    pub const DRIVER_CLASS: &str = "gpui-framebuffer-offscreen";
}

/// Reasons a genuine offscreen capture could not be made.
#[non_exhaustive]
#[derive(Debug)]
pub enum OffscreenError {
    /// The pinned GPUI has no headless renderer for this OS.
    Unsupported,
    /// Either viewport dimension was outside 1 through 2048 logical pixels.
    InvalidViewport,
    /// The supplied host has no installed view spec.
    Unmounted,
    /// Device creation, rendering, or readback failed. Never an empty golden.
    Backend(String),
}

impl Display for OffscreenError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("GPUI offscreen renderer unavailable on this OS"),
            Self::InvalidViewport => f.write_str("offscreen viewport must be 1–2048 logical px"),
            Self::Unmounted => f.write_str("no spec mounted on the supplied view host"),
            Self::Backend(reason) => write!(f, "GPUI offscreen capture: {reason}"),
        }
    }
}
impl std::error::Error for OffscreenError {}

fn error(e: impl Display) -> OffscreenError {
    OffscreenError::Backend(e.to_string())
}

/// Draws one mounted RF view at a fixed logical viewport into the pinned GPUI
/// GPU backend (wgpu on Linux, Metal on macOS), without creating an OS window.
/// Reuses the production driver/mount/renderer; no cursor, compositor, fake
/// pixels, or OS fallback. Each call creates a fresh deterministic GPUI test
/// context. Set the theme on the supplied mount; pin fonts, backend and
/// GPU across runs before promoting a Golden baseline.
///
/// Non-RT; call on the normal test/UI thread.
/// Retains no files and does not manage baselines. A flat frame can be valid
/// for a flat view: the caller's oracle determines if the measured content
/// is right for that view.
///
/// # Errors
/// Reports unsupported platforms, invalid input and any setup/readback failure
/// separately. The verified Linux backend is Vulkan, including software Vulkan.
pub fn render_offscreen(
    mount: ViewMount,
    width: u32,
    height: u32,
) -> Result<OffscreenFrame, OffscreenError> {
    if !(1..=2048).contains(&width) || !(1..=2048).contains(&height) {
        return Err(OffscreenError::InvalidViewport);
    }
    if mount.host.spec().is_none() {
        return Err(OffscreenError::Unmounted);
    }
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err(OffscreenError::Unsupported);
    }
    let renderer = gpui_platform::current_headless_renderer().map_err(error)?;
    if renderer.is_none() {
        return Err(OffscreenError::Unsupported);
    }
    let renderer = std::cell::RefCell::new(renderer);
    let mut cx = gpui::HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        move || Ok(renderer.borrow_mut().take()),
    );
    let mut driver = GpuiDriver::new();
    let id = driver
        .create_view_window(
            &WindowSpec {
                logical_size: LogicalSize::new(width, height),
                ..WindowSpec::default()
            },
            mount,
        )
        .map_err(error)?;
    settle(&mut cx, &driver);
    let capture = (|| {
        let window = driver
            .window_of(id)
            .ok_or_else(|| error("offscreen view could not mount"))?;
        // The GPUI test platform starts at 2x. Fix its in-memory window
        // at 1x before drawing, rather than resizing or scaling pixels.
        cx.simulate_window_scale_factor_change(window, 1.0);
        let scale = cx
            .update_window(window, |_, window, app| {
                window.draw(app).clear(app);
                f64::from(window.scale_factor())
            })
            .map_err(error)?;
        let frame = cx.capture_screenshot(window).map_err(error)?;
        if scale.to_bits() != 1.0_f64.to_bits() || frame.dimensions() != (width, height) {
            return Err(error(format!(
                "unexpected offscreen scale {scale} or framebuffer {:?}, expected {width}×{height} at 1x",
                frame.dimensions()
            )));
        }
        let image = RgbaImage::new(width, height, frame.into_raw()).map_err(error)?;
        Ok(OffscreenFrame {
            image,
            scale_factor: scale,
        })
    })();
    let closed = driver.destroy_window(id).map_err(error);
    settle(&mut cx, &driver);
    closed?;
    capture
}

fn settle(cx: &mut gpui::HeadlessAppContext, driver: &GpuiDriver) {
    // Same app turn sequence as GpuiObserver, on a configured in-memory
    // renderer rather than the renderless TestAppContext::single platform.
    cx.update(|app| drain(&driver.inner, driver, app));
    cx.run_until_parked();
    cx.update(|app| drain(&driver.inner, driver, app));
    flush_events(&driver.inner, driver);
}
