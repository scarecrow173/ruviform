//! Painted-component input-target contract (Issue #1245).
//!
//! The renderer records where interactive or visualization components were
//! actually painted, and this module turns those measurements into a
//! fail-closed consumer oracle. Coordinates are window-client logical pixels;
//! capture coordinates are physical pixels in the client-area image produced
//! by [`crate::GpuiDriver::capture_window`], so `capture = logical *
//! scale_factor`. OS screen injection additionally needs the client origin
//! from [`crate::GpuiDriver::window_geometry`].

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::rc::Rc;

use gpui::{Bounds, Pixels};
use ruviform_ui::view::ComponentKey;
use ruviform_ui::{LogicalRect, WindowId};

/// Shared `ComponentKey` paint-state store: the mounted view writes it
/// during layout/paint and the driver reads it at the public API boundary.
pub(crate) type ComponentBounds = Rc<RefCell<PaintedBoundsStore>>;

/// One component's state for the current renderer frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct ComponentPaintEntry {
    /// Whether the element was part of the active render tree this frame.
    pub rendered: bool,
    /// Whether this component kind has a painted-bounds recording path.
    pub targetable: bool,
    /// Host-authoritative primary-input availability at render time.
    pub enabled: bool,
    /// Bounds recorded by the component's paint canvas in `frame`.
    pub bounds: Option<Bounds<Pixels>>,
    /// Frame number that produced `bounds`.
    pub bounds_frame: u64,
}

/// Frame-aware paint-state ledger. Bounds from an older frame are never
/// served as current input targets.
#[derive(Debug, Default)]
pub(crate) struct PaintedBoundsStore {
    entries: BTreeMap<ComponentKey, ComponentPaintEntry>,
    frame: u64,
}

impl PaintedBoundsStore {
    /// Synchronizes the mounted component set without inventing paint
    /// measurements. Existing current-frame state is invalidated because a
    /// spec change can move every layout position.
    pub(crate) fn prime_spec(&mut self, targetable: &BTreeMap<ComponentKey, bool>) {
        self.entries.retain(|key, _| targetable.contains_key(key));
        for (key, targetable) in targetable {
            let entry = self.entries.entry(key.clone()).or_default();
            entry.targetable = *targetable;
            entry.rendered = false;
            entry.enabled = false;
            entry.bounds = None;
            entry.bounds_frame = 0;
        }
    }

    /// Starts one render pass. Entries absent from the active tree are
    /// hidden unless a later element-builder call marks them rendered.
    pub(crate) fn begin_frame(&mut self, targetable: &BTreeMap<ComponentKey, bool>) {
        self.frame = self.frame.checked_add(1).expect("paint frame exhausted");
        self.prime_spec(targetable);
    }

    /// Marks a component element as present in the active render tree.
    pub(crate) fn note_rendered(&mut self, key: &ComponentKey, targetable: bool, enabled: bool) {
        let entry = self.entries.entry(key.clone()).or_default();
        entry.rendered = true;
        entry.targetable = targetable;
        entry.enabled = enabled;
    }

    /// Records laid-out bounds measured by the paint pass.
    pub(crate) fn record(&mut self, key: &ComponentKey, bounds: Bounds<Pixels>) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.bounds = Some(bounds);
            entry.bounds_frame = self.frame;
        }
    }

    /// Reads one entry exactly as the last completed paint pass left it.
    pub(crate) fn entry(&self, key: &ComponentKey) -> Option<&ComponentPaintEntry> {
        self.entries.get(key)
    }

    /// Current laid-out bounds for the renderer's own pointer mapping.
    pub(crate) fn bounds_of(&self, key: &ComponentKey) -> Option<Bounds<Pixels>> {
        self.entries.get(key).and_then(|entry| entry.bounds)
    }

    /// Iterates the mounted component entries in stable key order.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&ComponentKey, &ComponentPaintEntry)> {
        self.entries.iter()
    }
}

/// Why a component can or cannot be used as a current input target.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintedComponentStatus {
    /// Current nonzero bounds exist and the primary input is enabled.
    Ready,
    /// The component is mounted and in the active render tree, but the
    /// current frame has not produced paint bounds yet.
    NotYetPainted,
    /// The component is mounted but absent from the active render tree
    /// (for example inside an inactive tab).
    Hidden,
    /// The component is present but its primary input is disabled or the
    /// component has no input interaction.
    Disabled,
    /// The paint pass produced a zero-width or zero-height rectangle.
    DegenerateBounds,
    /// The component kind has no painted-bounds recording path.
    NotTargetable,
    /// No component with this stable key exists in the mounted view.
    NotMounted,
}

impl PaintedComponentStatus {
    /// Stable machine-readable status token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::NotYetPainted => "not_yet_painted",
            Self::Hidden => "hidden",
            Self::Disabled => "disabled",
            Self::DegenerateBounds => "degenerate_bounds",
            Self::NotTargetable => "not_targetable",
            Self::NotMounted => "not_mounted",
        }
    }
}

/// Coordinate space of [`PaintedComponentBounds::window_logical`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintedCoordinateSpace {
    /// Logical pixels whose origin is the window client area's top-left.
    WindowClientLogical,
}

impl PaintedCoordinateSpace {
    /// Stable machine-readable coordinate-space token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WindowClientLogical => "window_client_logical",
        }
    }
}

/// Coordinate space of [`PaintedComponentBounds::capture_physical`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureCoordinateSpace {
    /// Physical pixels in the client-area capture image; the origin is the
    /// client area's top-left, not the OS screen origin.
    ClientPhysicalPixels,
}

impl CaptureCoordinateSpace {
    /// Stable machine-readable capture-coordinate-space token.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClientPhysicalPixels => "client_physical_pixels",
        }
    }
}

/// A rectangle in physical capture pixels. Fractional values are retained
/// because logical bounds and scale factors are continuous.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct CaptureRect {
    /// Left edge in physical capture pixels.
    pub x: f64,
    /// Top edge in physical capture pixels.
    pub y: f64,
    /// Width in physical capture pixels.
    pub width: f64,
    /// Height in physical capture pixels.
    pub height: f64,
}

/// Painted bounds in both coordinate systems a real input/pixel oracle
/// needs. `capture_physical` is derived by multiplying the window-logical
/// rect by the same-frame window scale factor; it is not screen-relative.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PaintedComponentBounds {
    /// Window-client logical rectangle.
    pub window_logical: LogicalRect,
    /// Client-capture physical-pixel rectangle.
    pub capture_physical: CaptureRect,
}

/// Machine-readable paint/input state for one stable component identity.
/// `visible` means rendered and nonzero in the current frame; it is not an
/// OS occlusion claim. `enabled` is the view host's primary-input authority.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PaintedComponent {
    /// Stable component key inside the mounted view.
    pub component: ComponentKey,
    /// Window whose client coordinate space contains the bounds.
    pub window: WindowId,
    /// Fail-closed target status.
    pub status: PaintedComponentStatus,
    /// Current bounds in logical and capture coordinates, when painted.
    pub bounds: Option<PaintedComponentBounds>,
    /// Whether the component painted nonzero bounds in the active tree.
    pub visible: bool,
    /// Whether primary input is enabled for this component.
    pub enabled: bool,
    /// Logical-to-physical scale factor used for the capture conversion.
    pub scale_factor: f64,
    /// Meaning of `bounds.window_logical`.
    pub coordinate_space: PaintedCoordinateSpace,
    /// Meaning of `bounds.capture_physical`.
    pub capture_coordinate_space: CaptureCoordinateSpace,
}

/// Error returned when a component cannot be resolved as a same-run input
/// target. Window-level failures and component-level unavailable states are
/// both explicit so an unknown or stale target can never masquerade as a pass.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum PaintedInputTargetError {
    /// The window or its mounted-view paint oracle is unavailable.
    Window {
        /// Window that was queried.
        window: WindowId,
        /// Human-readable detail.
        detail: String,
    },
    /// The component exists only as an unavailable/nonexistent target.
    Component {
        /// Stable component key that was queried.
        component: ComponentKey,
        /// Machine-readable unavailable state.
        status: PaintedComponentStatus,
        /// Human-readable detail.
        detail: String,
    },
}

impl Display for PaintedInputTargetError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Window { window, detail } => write!(f, "window {window}: {detail}"),
            Self::Component {
                component,
                status,
                detail,
            } => write!(f, "component {component} is {}: {detail}", status.as_str()),
        }
    }
}

impl Error for PaintedInputTargetError {}

pub(crate) fn capture_rect_of(logical: LogicalRect, scale_factor: f64) -> CaptureRect {
    CaptureRect {
        x: logical.x * scale_factor,
        y: logical.y * scale_factor,
        width: logical.width * scale_factor,
        height: logical.height * scale_factor,
    }
}

pub(crate) fn painted_component_of(
    window: WindowId,
    component: &ComponentKey,
    entry: Option<&ComponentPaintEntry>,
    scale_factor: f64,
) -> PaintedComponent {
    let Some(entry) = entry else {
        return PaintedComponent {
            component: component.clone(),
            window,
            status: PaintedComponentStatus::NotMounted,
            bounds: None,
            visible: false,
            enabled: false,
            scale_factor,
            coordinate_space: PaintedCoordinateSpace::WindowClientLogical,
            capture_coordinate_space: CaptureCoordinateSpace::ClientPhysicalPixels,
        };
    };
    let bounds = entry.bounds.map(|bounds| {
        let logical = crate::render::logical_rect_of(bounds);
        PaintedComponentBounds {
            window_logical: logical,
            capture_physical: capture_rect_of(logical, scale_factor),
        }
    });
    let nonzero =
        bounds.is_some_and(|b| b.window_logical.width > 0.0 && b.window_logical.height > 0.0);
    let visible = entry.rendered && nonzero;
    let status = if !entry.targetable {
        PaintedComponentStatus::NotTargetable
    } else if !entry.rendered {
        PaintedComponentStatus::Hidden
    } else if !entry.enabled {
        PaintedComponentStatus::Disabled
    } else if bounds.is_none() {
        PaintedComponentStatus::NotYetPainted
    } else if !nonzero {
        PaintedComponentStatus::DegenerateBounds
    } else {
        PaintedComponentStatus::Ready
    };
    PaintedComponent {
        component: component.clone(),
        window,
        status,
        bounds,
        visible,
        enabled: entry.enabled,
        scale_factor,
        coordinate_space: PaintedCoordinateSpace::WindowClientLogical,
        capture_coordinate_space: CaptureCoordinateSpace::ClientPhysicalPixels,
    }
}
