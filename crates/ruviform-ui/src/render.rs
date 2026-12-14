//! Adjacent native surface regions. For embedded editors use
//! [`crate::native_slot`] and its generation-checked lease protocol.

use crate::error::UiError;

/// Physical-pixel rectangle describing an adjacent native-surface
/// region relative to the window content area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceRegion {
    /// Left edge in physical pixels.
    pub x: i32,
    /// Top edge in physical pixels.
    pub y: i32,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
}

/// Opaque identifier of a live native surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SurfaceId(pub u64);

/// Port for managing adjacent native surfaces on the host window.
///
/// **RT contract:** non-RT only — UI-thread only.
pub trait NativeSurfaceHost {
    /// Creates a native surface covering `region`.
    ///
    /// # Errors
    /// Returns [`UiError`] when the backend cannot create a surface.
    fn create_surface(&self, region: SurfaceRegion) -> Result<SurfaceId, UiError>;

    /// Moves/resizes an existing surface (window resize, layout
    /// changes, DPI transitions).
    ///
    /// # Errors
    /// Returns [`UiError`] on unknown ids or backend failures.
    fn move_surface(&self, id: SurfaceId, region: SurfaceRegion) -> Result<(), UiError>;

    /// Destroys a surface.
    ///
    /// # Errors
    /// Returns [`UiError`] on unknown ids or backend failures.
    fn destroy_surface(&self, id: SurfaceId) -> Result<(), UiError>;
}
