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
    /// Prepaint bounds after applying the active content mask.
    #[cfg(feature = "gpui-test")]
    pub clipped: Option<LogicalRect>,
}

/// Mounted-component paint-oracle profile: whether the component kind has
/// a painted-bounds recording path, and the host-authoritative
/// primary-input bit. `enabled` is sampled from [`ViewHost::input_enabled`]
/// at every prime (mount, spec update, and frame boundary) so even hidden
/// entries carry the true host authority; target failure for hidden
/// components is reported through the status, never through a falsified
/// enabled bit.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct MountedPaintProfile {
    pub targetable: bool,
    pub enabled: bool,
}

/// Frame-aware paint-state ledger. Bounds from an older frame are never
/// served as current input targets: `begin_frame` invalidates every entry
/// before the tree is rebuilt, and readers additionally reject any bounds
/// whose `bounds_frame` is not the current frame, so even a future caller
/// that skipped the frame boundary could not serve stale geometry.
#[derive(Debug, Default)]
pub(crate) struct PaintedBoundsStore {
    entries: BTreeMap<ComponentKey, ComponentPaintEntry>,
    frame: u64,
}

impl PaintedBoundsStore {
    /// Synchronizes the mounted component set without inventing paint
    /// measurements. Existing current-frame state is invalidated because a
    /// spec change can move every layout position.
    pub(crate) fn prime_spec(&mut self, registry: &BTreeMap<ComponentKey, MountedPaintProfile>) {
        self.entries.retain(|key, _| registry.contains_key(key));
        for (key, profile) in registry {
            let entry = self.entries.entry(key.clone()).or_default();
            entry.targetable = profile.targetable;
            entry.enabled = profile.enabled;
            entry.rendered = false;
            entry.bounds = None;
            entry.bounds_frame = 0;
            #[cfg(feature = "gpui-test")]
            {
                entry.clipped = None;
            }
        }
    }

    /// Starts one render pass. Entries absent from the active tree are
    /// hidden unless a later element-builder call marks them rendered.
    pub(crate) fn begin_frame(&mut self, registry: &BTreeMap<ComponentKey, MountedPaintProfile>) {
        self.frame = self.frame.checked_add(1).expect("paint frame exhausted");
        self.prime_spec(registry);
    }

    /// Marks a component element as present in the active render tree.
    pub(crate) fn note_rendered(&mut self, key: &ComponentKey) {
        let entry = self.entries.entry(key.clone()).or_default();
        entry.rendered = true;
    }

    /// Records laid-out bounds measured by the paint pass.
    pub(crate) fn record(&mut self, key: &ComponentKey, bounds: Bounds<Pixels>) {
        if let Some(entry) = self.entries.get_mut(key) {
            entry.bounds = Some(bounds);
            entry.bounds_frame = self.frame;
        }
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn record_clip(&mut self, key: &ComponentKey, b: Bounds<Pixels>) {
        if let Some(entry) = self.entries.get_mut(key) {
            let r = crate::render::logical_rect_of(b);
            entry.clipped = (r.width > 0. && r.height > 0.).then_some(r);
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

    /// The current render-frame generation.
    pub(crate) fn frame(&self) -> u64 {
        self.frame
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
/// OS occlusion claim. `enabled` is the host-authoritative primary-input
/// bit sampled from [`ruviform_ui::view::ViewHost::input_enabled`] at the
/// latest registry prime — it is reported truthfully even for hidden
/// components, so a hidden but enabled component reads `enabled=true` with
/// `status=hidden`; target failure for hidden components is carried by the
/// status alone.
///
/// Tab keys: [`crate::GpuiDriver::painted_component`] accepts any mounted
/// key, including tab keys, which are host-level aliases of their child
/// component in the view host. The paint ledger records geometry only under
/// canonical component keys, so a tab key always resolves to
/// `not_targetable` — query the child component's canonical key for
/// geometry.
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
    current_frame: u64,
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
    // Generation check: even though `begin_frame` invalidates every entry,
    // bounds from any frame other than the current one are rejected here as
    // a structural invariant, so stale geometry can never be served.
    let current_bounds = entry.bounds.filter(|_| entry.bounds_frame == current_frame);
    let bounds = current_bounds.map(|bounds| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px, size};

    fn key(name: &str) -> ComponentKey {
        ComponentKey(name.to_string())
    }

    fn profile(targetable: bool, enabled: bool) -> MountedPaintProfile {
        MountedPaintProfile {
            targetable,
            enabled,
        }
    }

    fn registry(entries: &[(&str, bool, bool)]) -> BTreeMap<ComponentKey, MountedPaintProfile> {
        entries
            .iter()
            .map(|(name, targetable, enabled)| (key(name), profile(*targetable, *enabled)))
            .collect()
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn window() -> WindowId {
        WindowId::new(7).expect("nonzero")
    }

    fn read(store: &PaintedBoundsStore, name: &str) -> PaintedComponent {
        painted_component_of(
            window(),
            &key(name),
            store.entry(&key(name)),
            2.0,
            store.frame(),
        )
    }

    /// Zero-width and zero-height paint measurements are degenerate, never
    /// ready: the status is distinct and input resolution must fail closed.
    #[test]
    fn degenerate_bounds_are_distinct_and_fail_closed() {
        for (w, h, label) in [(0.0, 20.0, "zero width"), (20.0, 0.0, "zero height")] {
            let mut store = PaintedBoundsStore::default();
            store.begin_frame(&registry(&[("button", true, true)]));
            store.note_rendered(&key("button"));
            store.record(&key("button"), rect(0.0, 0.0, w, h));

            let painted = read(&store, "button");
            assert_eq!(
                painted.status,
                PaintedComponentStatus::DegenerateBounds,
                "{label}"
            );
            assert!(painted.bounds.is_some(), "{label} keeps measured rect");
            assert!(!painted.visible, "{label} is not visibly targetable");
            assert!(painted.enabled, "{label} keeps host authority bit");
        }
    }

    /// Bounds from an older frame are never served: `begin_frame`
    /// invalidates the measurement, and the generation check in the reader
    /// rejects anything the invalidation somehow missed.
    #[test]
    fn stale_frame_bounds_are_never_served() {
        let mut store = PaintedBoundsStore::default();
        store.begin_frame(&registry(&[("button", true, true)]));
        store.note_rendered(&key("button"));
        store.record(&key("button"), rect(0.0, 0.0, 100.0, 30.0));
        assert_eq!(read(&store, "button").status, PaintedComponentStatus::Ready);

        // A moved/hidden/removed component re-renders without re-recording:
        // the new frame must not serve the old rectangle.
        store.begin_frame(&registry(&[("button", true, true)]));
        let painted = read(&store, "button");
        assert_eq!(painted.status, PaintedComponentStatus::Hidden);
        assert!(painted.bounds.is_none(), "old bounds invalidated");

        // Structural generation check: even bounds written under an older
        // frame number are rejected by the reader independent of clearing.
        store.note_rendered(&key("button"));
        store.record(&key("button"), rect(0.0, 0.0, 100.0, 30.0));
        let stale_frame = store.frame() - 1;
        if let Some(entry) = store.entries.get_mut(&key("button")) {
            entry.bounds_frame = stale_frame;
        }
        let painted = read(&store, "button");
        assert_eq!(
            painted.status,
            PaintedComponentStatus::NotYetPainted,
            "stale-generation bounds fail closed"
        );
        assert!(painted.bounds.is_none());
    }

    /// Hidden entries keep the host-authoritative enabled bit; only the
    /// status carries the target failure.
    #[test]
    fn hidden_entries_keep_host_enabled_authority() {
        let mut store = PaintedBoundsStore::default();
        store.begin_frame(&registry(&[("button", true, true)]));
        let painted = read(&store, "button");
        assert_eq!(painted.status, PaintedComponentStatus::Hidden);
        assert!(painted.enabled, "host authority survives hidden state");
        assert!(!painted.visible);
    }

    /// A mounted but not-yet-painted component is distinct from ready and
    /// never exposes bounds.
    #[test]
    fn rendered_without_paint_is_not_yet_painted() {
        let mut store = PaintedBoundsStore::default();
        store.begin_frame(&registry(&[("button", true, true)]));
        store.note_rendered(&key("button"));
        let painted = read(&store, "button");
        assert_eq!(painted.status, PaintedComponentStatus::NotYetPainted);
        assert!(painted.bounds.is_none());
    }
}
