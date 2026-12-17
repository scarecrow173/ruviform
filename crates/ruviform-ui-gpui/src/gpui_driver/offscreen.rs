use super::{Inner, ViewMount, observe::GpuiObserver};
use ruviform_ui::{LogicalSize, WindowDriver, WindowSpec};
use ruviform_ui_test::golden::{CapturePath, RgbaImage};
use std::fmt::{Display, Formatter};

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
    /// A completed paint matching the live state is not available yet.
    Pending,
    /// The component has no current visible pixel rectangle.
    NoRegion,
    /// Device creation, rendering, or readback failed. Never an empty golden.
    Backend(String),
}

impl Display for OffscreenError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported => f.write_str("GPUI offscreen renderer unavailable on this OS"),
            Self::InvalidViewport => f.write_str("expected 1–2048 logical px and scale 1–2"),
            Self::Pending => f.write_str("settle the observer before capture"),
            Self::NoRegion => f.write_str("no current component region"),
            Self::Unmounted => f.write_str("no spec mounted on the supplied view host"),
            Self::Backend(reason) => write!(f, "GPUI offscreen capture: {reason}"),
        }
    }
}
impl std::error::Error for OffscreenError {}

pub(super) fn error(e: impl Display) -> OffscreenError {
    OffscreenError::Backend(e.to_string())
}

/// Draws one mounted RF view at a fixed logical viewport into the pinned GPUI
/// GPU backend (wgpu on Linux, Metal on macOS, D3D11 on Windows), without
/// creating an OS window.
/// Reuses the production driver/mount/renderer; no cursor, compositor, fake
/// pixels, or OS fallback. Each call creates a fresh deterministic GPUI test
/// context. Set the theme on the supplied mount; pin fonts, backend and
/// GPU across runs before promoting a Golden baseline.
///
/// Non-RT. On macOS call from the process main thread. The pinned GPUI
/// text system requires it even for headless Metal rendering. A worker
/// gets [`OffscreenError::Backend`] before device initialization.
/// Retains no files and does not manage baselines. A flat frame can be valid
/// for a flat view: the caller's oracle determines if the measured content
/// is right for that view.
///
/// # Errors
/// Reports unsupported platforms, invalid input and any setup/readback failure
/// separately. The verified backends are Vulkan on Linux, Metal on macOS,
/// and D3D11 on Windows.
pub fn render_offscreen(
    mount: ViewMount,
    width: u32,
    height: u32,
) -> Result<OffscreenFrame, OffscreenError> {
    let logical_size = LogicalSize::new(width, height);
    if !valid_size(logical_size) {
        return Err(OffscreenError::InvalidViewport);
    }
    if mount.host.spec().is_none() {
        return Err(OffscreenError::Unmounted);
    }
    let mut session = GpuiObserver::offscreen()?;
    let id = session
        .driver_mut()
        .create_view_window(
            &WindowSpec {
                logical_size,
                ..WindowSpec::default()
            },
            mount,
        )
        .map_err(error)?;
    session.settle(|_, _| {});
    let capture = session
        .set_offscreen_viewport(id, logical_size, 1.0)
        .and_then(|()| session.capture_offscreen(id));
    session.driver_mut().destroy_window(id).map_err(error)?;
    session.settle(|_, _| {});
    capture.map(|s| s.frame)
}

pub(super) const MAX_VIEWPORT: u32 = 2048;

pub(super) fn valid_size(size: LogicalSize) -> bool {
    fits(size, MAX_VIEWPORT)
}

fn fits(size: LogicalSize, max: u32) -> bool {
    (1..=max).contains(&size.width) && (1..=max).contains(&size.height)
}

pub(super) fn check_size(inner: &Inner, size: LogicalSize) -> Result<(), ruviform_ui::UiError> {
    if inner.max_viewport.is_some_and(|max| !fits(size, max)) {
        return Err(ruviform_ui::UiError::host("invalid offscreen viewport"));
    }
    Ok(())
}
