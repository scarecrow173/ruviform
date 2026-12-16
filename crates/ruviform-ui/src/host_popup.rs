//! Driver-neutral host-owned popup contract (Issue #1729).
//!
//! A *host popup* is a transient top-level window owned by a host window:
//! menus, popovers, and tooltips that must paint and hit-test above a
//! `NativeSurfaceSlot` embedded in that host window. It is not a
//! plugin-owned popup. The contract never reparents, hooks, enumerates, or
//! otherwise rewrites a window a plugin created itself.
//!
//! The types here carry no GPUI, Win32, or compositor vocabulary. Anchor
//! geometry is logical; the measured owner frame and the resulting window
//! rect are physical so a driver can place the popup without guessing DPI.
//! [`place_host_popup`] is the pure placement policy shared by drivers and
//! headless tests.
//!
//! **RT contract:** non-RT only — UI-thread only.

use std::num::NonZeroU64;

use crate::driver::LogicalSize;
use crate::native_slot::{LogicalRect, SurfaceSlotId};
use crate::window::WindowId;

/// Opaque identifier of one host-owned popup.
///
/// Ids are driver-session unique and never reused. Unlike surface slots no
/// index recycling exists, so the id itself is sufficient stale identity.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HostPopupId(NonZeroU64);

impl HostPopupId {
    /// Creates an id from a nonzero raw value.
    ///
    /// `#[doc(hidden)]` public because minting is driver-internal.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[doc(hidden)]
    #[must_use]
    pub const fn new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(raw) => Some(Self(raw)),
            None => None,
        }
    }

    /// The nonzero raw value.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Rectangle in physical screen pixels (virtual-desktop coordinates).
///
/// This is the unit Win32 `SetWindowPos`, OS hit-testing, and screen pixel
/// capture share. Width and height are positive for a real open popup.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PhysicalRect {
    /// Left edge in physical screen pixels.
    pub x: i32,
    /// Top edge in physical screen pixels.
    pub y: i32,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
}

/// Logical popup offset applied after anchoring.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PopupOffset {
    /// Horizontal offset in logical units.
    pub x: f64,
    /// Vertical offset in logical units.
    pub y: f64,
}

/// What a host popup is anchored to.
///
/// Window rectangles are in the owner window's client-coordinate logical
/// space. A surface-slot rectangle is local to the slot; `None` means the
/// whole slot. The owner window is implicit for a window anchor and is the
/// slot's declared owner window for a surface anchor.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum HostPopupAnchor {
    /// A rectangle inside a host window.
    WindowRect {
        /// Owner host window.
        window: WindowId,
        /// Owner-client logical anchor rectangle.
        rect: LogicalRect,
    },
    /// A rectangle inside a native-surface slot.
    SurfaceSlot {
        /// Slot whose surface the popup belongs to.
        slot: SurfaceSlotId,
        /// Slot-local logical anchor rectangle, or the whole slot.
        rect: Option<LogicalRect>,
    },
}

/// The point of the anchor rectangle the popup is anchored to.
///
/// The names mirror the platform-popup vocabulary GPUI and Wayland already
/// use, without exposing either backend.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupAnchorPoint {
    /// Center of the anchor rectangle.
    #[default]
    Center,
    /// Center of the top edge.
    Top,
    /// Center of the bottom edge.
    Bottom,
    /// Center of the left edge.
    Left,
    /// Center of the right edge.
    Right,
    /// Top-left corner.
    TopLeft,
    /// Bottom-left corner.
    BottomLeft,
    /// Top-right corner.
    TopRight,
    /// Bottom-right corner.
    BottomRight,
}

/// Direction in which the popup extends away from the anchor point.
///
/// For example `BottomLeft` + `BottomRight` is the usual dropdown-menu
/// placement: anchored at the button's bottom-left and extending down/right.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupGravity {
    /// Center the popup over the anchor point.
    #[default]
    Center,
    /// Extend upward from the anchor point.
    Top,
    /// Extend downward from the anchor point.
    Bottom,
    /// Extend left from the anchor point.
    Left,
    /// Extend right from the anchor point.
    Right,
    /// Extend up and left.
    TopLeft,
    /// Extend down and left.
    BottomLeft,
    /// Extend up and right.
    TopRight,
    /// Extend down and right.
    BottomRight,
}

/// Keyboard activation policy of a host popup.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupActivation {
    /// The popup may take keyboard focus like a menu or combo dropdown. When
    /// it closes while active, the backend returns activation to its owner as
    /// the platform permits, without synthetic input or cross-process queue
    /// attachment.
    #[default]
    Activate,
    /// The popup opens without activation like a tooltip. It must not steal
    /// focus from the owner window or an embedded native editor.
    Passive,
}

/// Ownership boundary a driver may implement.
///
/// Only same-process host windows are in scope. Cross-process attachment and
/// plugin-owned popup windows are explicitly outside this contract.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupOwnerScope {
    /// A host-created popup owned by a host window in the same process.
    #[default]
    SameProcessOwnerWindow,
}

/// How clipping of the anchor affects the transient popup.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupClipPolicy {
    /// Keep the popup open even when its anchor is clipped out.
    IgnoreAnchorClip,
    /// Close the popup when the anchor is fully clipped or its surface is
    /// hidden. This is the menu/popover behavior needed when a docked native
    /// surface is clipped, hidden, or moved away.
    #[default]
    CloseWhenAnchorHidden,
}

/// Dismissal behavior of a transient host popup.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct PopupTransientLifecycle {
    /// Escape closes the popup.
    pub close_on_escape: bool,
    /// Clicking outside the popup closes it. For a same-process owner this
    /// includes clicks in the owner window and in another application.
    pub close_on_outside_click: bool,
    /// Keep the popup following its anchor while the owner or surface moves.
    /// When false, the initial placement is retained until close.
    pub follow_anchor: bool,
}

impl PopupTransientLifecycle {
    /// Menu/popover defaults: Escape and outside click close, and the popup
    /// follows its anchor.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn menu() -> Self {
        Self {
            close_on_escape: true,
            close_on_outside_click: true,
            follow_anchor: true,
        }
    }

    /// Passive tooltip defaults: no explicit grab-like dismissal semantics,
    /// but geometry follows the anchor.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn tooltip() -> Self {
        Self {
            close_on_escape: false,
            close_on_outside_click: false,
            follow_anchor: true,
        }
    }
}

impl Default for PopupTransientLifecycle {
    fn default() -> Self {
        Self::menu()
    }
}

/// Driver-neutral description of one host-owned popup.
///
/// Consumers construct this — it is deliberately not `#[non_exhaustive]`.
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct HostPopupSpec {
    /// Anchor and implicit owner.
    pub anchor: HostPopupAnchor,
    /// Logical popup size.
    pub size: LogicalSize,
    /// Anchor point on the anchor rectangle.
    pub anchor_point: PopupAnchorPoint,
    /// Direction the popup extends from that point.
    pub gravity: PopupGravity,
    /// Additional logical offset after anchoring.
    pub offset: PopupOffset,
    /// Keyboard activation policy.
    pub activation: PopupActivation,
    /// Ownership boundary. Only same-process host-window ownership exists in
    /// this contract.
    pub owner_scope: PopupOwnerScope,
    /// Anchor clipping policy.
    pub clip: PopupClipPolicy,
    /// Transient dismissal/focus lifecycle.
    pub lifecycle: PopupTransientLifecycle,
}

impl HostPopupSpec {
    /// A menu/popover anchored to `anchor`.
    ///
    /// **RT contract:** non-RT only — pure constructor.
    #[must_use]
    pub fn menu(anchor: HostPopupAnchor, size: LogicalSize) -> Self {
        Self {
            anchor,
            size,
            anchor_point: PopupAnchorPoint::BottomLeft,
            gravity: PopupGravity::BottomRight,
            offset: PopupOffset::default(),
            activation: PopupActivation::Activate,
            owner_scope: PopupOwnerScope::SameProcessOwnerWindow,
            clip: PopupClipPolicy::CloseWhenAnchorHidden,
            lifecycle: PopupTransientLifecycle::menu(),
        }
    }
}

/// Measured frame of the owner window used for placement.
///
/// The client area is measured in physical screen pixels. `scale_factor`
/// maps owner logical units to those pixels. Mixed-DPI virtual-desktop
/// coordinates are not globally linear; this contract therefore uses the
/// owner client's measured physical origin and converts only popup geometry
/// belonging to the same logical coordinate space.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PopupPlacementFrame {
    /// Owner client-area rectangle in physical screen pixels.
    pub owner_physical_rect: PhysicalRect,
    /// Owner logical-to-physical scale factor.
    pub scale_factor: f64,
}

/// How much of the anchor rectangle remains visible.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PopupAnchorVisibility {
    /// The whole anchor is inside the visible region.
    Visible,
    /// Some, but not all, of the anchor is inside the visible region.
    PartiallyClipped,
    /// No anchor area remains visible.
    FullyClipped,
}

/// Final popup placement in both coordinate systems.
///
/// `logical_rect` is screen-position logical geometry in the owner's scale
/// space. `physical_rect` is the rect the driver must present and the rect
/// OS hit-testing/pixel capture must agree with.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PopupPlacement {
    /// Popup rectangle in logical screen coordinates.
    pub logical_rect: LogicalRect,
    /// Popup rectangle in physical screen pixels.
    pub physical_rect: PhysicalRect,
    /// Visibility state of the anchor used for this placement.
    pub anchor_visibility: PopupAnchorVisibility,
}

/// Placement input validation failure.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PopupPlacementError {
    /// Anchor, popup size, offset, or owner geometry is non-finite, negative
    /// where forbidden, or empty where a real area is required.
    InvalidGeometry,
    /// The logical-to-physical scale factor is non-finite or non-positive.
    InvalidScale,
}

fn valid_rect(rect: LogicalRect, allow_empty: bool) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.height.is_finite()
        && rect.width >= 0.0
        && rect.height >= 0.0
        && (allow_empty || (rect.width > 0.0 && rect.height > 0.0))
}

fn right(rect: LogicalRect) -> f64 {
    rect.x + rect.width
}

fn bottom(rect: LogicalRect) -> f64 {
    rect.y + rect.height
}

/// Inclusive one-dimensional clip overlap. Zero-length anchors are point
/// anchors and remain visible on the clip boundary; positive-length edges
/// use half-open area intersection semantics.
fn axis_clip(start: f64, len: f64, clip_start: f64, clip_len: f64) -> (bool, bool) {
    let end = start + len;
    let clip_end = clip_start + clip_len;
    if len == 0.0 {
        let inside = start >= clip_start && start <= clip_end;
        return (inside, inside);
    }
    let any = end > clip_start && start < clip_end;
    let full = start >= clip_start && end <= clip_end;
    (any, full)
}

fn anchor_visibility(anchor: LogicalRect, clip: LogicalRect) -> PopupAnchorVisibility {
    let (x_any, x_full) = axis_clip(anchor.x, anchor.width, clip.x, clip.width);
    let (y_any, y_full) = axis_clip(anchor.y, anchor.height, clip.y, clip.height);
    if !x_any || !y_any {
        PopupAnchorVisibility::FullyClipped
    } else if x_full && y_full {
        PopupAnchorVisibility::Visible
    } else {
        PopupAnchorVisibility::PartiallyClipped
    }
}

fn anchor_xy(rect: LogicalRect, point: PopupAnchorPoint) -> (f64, f64) {
    let cx = rect.x + rect.width / 2.0;
    let cy = rect.y + rect.height / 2.0;
    match point {
        PopupAnchorPoint::Center => (cx, cy),
        PopupAnchorPoint::Top => (cx, rect.y),
        PopupAnchorPoint::Bottom => (cx, bottom(rect)),
        PopupAnchorPoint::Left => (rect.x, cy),
        PopupAnchorPoint::Right => (right(rect), cy),
        PopupAnchorPoint::TopLeft => (rect.x, rect.y),
        PopupAnchorPoint::BottomLeft => (rect.x, bottom(rect)),
        PopupAnchorPoint::TopRight => (right(rect), rect.y),
        PopupAnchorPoint::BottomRight => (right(rect), bottom(rect)),
    }
}

fn centered_on_anchor(point: PopupAnchorPoint) -> (bool, bool) {
    match point {
        PopupAnchorPoint::Center | PopupAnchorPoint::Top | PopupAnchorPoint::Bottom => {
            (true, false)
        }
        PopupAnchorPoint::Left | PopupAnchorPoint::Right => (false, true),
        _ => (false, false),
    }
}

fn logical_position(
    anchor: (f64, f64),
    width: f64,
    height: f64,
    point: PopupAnchorPoint,
    gravity: PopupGravity,
) -> (f64, f64) {
    let (anchor_center_x, anchor_center_y) = centered_on_anchor(point);
    let x = match gravity {
        PopupGravity::Left | PopupGravity::TopLeft | PopupGravity::BottomLeft => anchor.0 - width,
        PopupGravity::Center => anchor.0 - width / 2.0,
        PopupGravity::Top | PopupGravity::Bottom if anchor_center_x => anchor.0 - width / 2.0,
        _ => anchor.0,
    };
    let y = match gravity {
        PopupGravity::Top | PopupGravity::TopLeft | PopupGravity::TopRight => anchor.1 - height,
        PopupGravity::Center => anchor.1 - height / 2.0,
        PopupGravity::Left | PopupGravity::Right if anchor_center_y => anchor.1 - height / 2.0,
        _ => anchor.1,
    };
    (x, y)
}

fn physical_position(
    anchor: (i32, i32),
    width: i32,
    height: i32,
    point: PopupAnchorPoint,
    gravity: PopupGravity,
) -> (i32, i32) {
    let (anchor_center_x, anchor_center_y) = centered_on_anchor(point);
    let x = match gravity {
        PopupGravity::Left | PopupGravity::TopLeft | PopupGravity::BottomLeft => anchor.0 - width,
        PopupGravity::Center => anchor.0 - width.div_euclid(2),
        PopupGravity::Top | PopupGravity::Bottom if anchor_center_x => {
            anchor.0 - width.div_euclid(2)
        }
        _ => anchor.0,
    };
    let y = match gravity {
        PopupGravity::Top | PopupGravity::TopLeft | PopupGravity::TopRight => anchor.1 - height,
        PopupGravity::Center => anchor.1 - height.div_euclid(2),
        PopupGravity::Left | PopupGravity::Right if anchor_center_y => {
            anchor.1 - height.div_euclid(2)
        }
        _ => anchor.1,
    };
    (x, y)
}

fn round_phys(value: f64) -> i32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "virtual-desktop coordinates fit i32 for real displays"
    )]
    {
        value.round() as i32
    }
}

/// Computes the driver-neutral popup placement.
///
/// `anchor_rect` is the resolved owner-client logical anchor. `anchor_clip`
/// is the owner-client logical region in which the anchor remains visible;
/// `None` means unconstrained. The function performs no constraint solving
/// against monitor work areas: popup/owner mismatch across mixed-DPI
/// monitors remains a driver/platform limitation to report honestly rather
/// than hide behind global coordinates.
///
/// # Errors
/// [`PopupPlacementError::InvalidGeometry`] or
/// [`PopupPlacementError::InvalidScale`] for input that cannot produce a
/// finite positive physical popup rectangle.
///
/// **RT contract:** non-RT only — pure calculation.
pub fn place_host_popup(
    spec: &HostPopupSpec,
    frame: PopupPlacementFrame,
    anchor_rect: LogicalRect,
    anchor_clip: Option<LogicalRect>,
) -> Result<PopupPlacement, PopupPlacementError> {
    if !valid_rect(anchor_rect, true)
        || !spec.offset.x.is_finite()
        || !spec.offset.y.is_finite()
        || spec.size.width == 0
        || spec.size.height == 0
        || frame.owner_physical_rect.width == 0
        || frame.owner_physical_rect.height == 0
    {
        return Err(PopupPlacementError::InvalidGeometry);
    }
    if let Some(clip) = anchor_clip
        && !valid_rect(clip, true)
    {
        return Err(PopupPlacementError::InvalidGeometry);
    }
    if !frame.scale_factor.is_finite() || frame.scale_factor <= 0.0 {
        return Err(PopupPlacementError::InvalidScale);
    }

    let visibility = match anchor_clip {
        None => PopupAnchorVisibility::Visible,
        Some(clip) => anchor_visibility(anchor_rect, clip),
    };

    let scale = frame.scale_factor;
    let owner = frame.owner_physical_rect;
    let logical_owner_x = f64::from(owner.x) / scale;
    let logical_owner_y = f64::from(owner.y) / scale;

    let logical_width = f64::from(spec.size.width);
    let logical_height = f64::from(spec.size.height);
    let logical_anchor_rect = LogicalRect {
        x: logical_owner_x + anchor_rect.x,
        y: logical_owner_y + anchor_rect.y,
        width: anchor_rect.width,
        height: anchor_rect.height,
    };
    let logical_point = anchor_xy(logical_anchor_rect, spec.anchor_point);
    let (placed_x, placed_y) = logical_position(
        logical_point,
        logical_width,
        logical_height,
        spec.anchor_point,
        spec.gravity,
    );
    let (logical_x, logical_y) = (placed_x + spec.offset.x, placed_y + spec.offset.y);

    // Physical edge conversion happens before subtracting extents so a
    // fractional logical width does not disappear or gain a pixel through
    // two independent roundings.
    let edge_x = |v| owner.x + round_phys(v * scale);
    let edge_y = |v| owner.y + round_phys(v * scale);
    let anchor_left = edge_x(anchor_rect.x);
    let anchor_top = edge_y(anchor_rect.y);
    let anchor_right = edge_x(anchor_rect.x + anchor_rect.width);
    let anchor_bottom = edge_y(anchor_rect.y + anchor_rect.height);
    let physical_anchor_rect = LogicalRect {
        x: f64::from(anchor_left),
        y: f64::from(anchor_top),
        width: f64::from(anchor_right - anchor_left),
        height: f64::from(anchor_bottom - anchor_top),
    };
    let physical_point_f = anchor_xy(physical_anchor_rect, spec.anchor_point);
    let physical_point = (
        round_phys(physical_point_f.0),
        round_phys(physical_point_f.1),
    );
    let width = round_phys(logical_width * scale).max(1);
    let height = round_phys(logical_height * scale).max(1);
    let (placed_x, placed_y) = physical_position(
        physical_point,
        width,
        height,
        spec.anchor_point,
        spec.gravity,
    );
    let physical_x = placed_x + round_phys(spec.offset.x * scale);
    let physical_y = placed_y + round_phys(spec.offset.y * scale);

    #[expect(
        clippy::cast_sign_loss,
        reason = "popup dimensions are positive and far below u32 for real displays"
    )]
    let physical_rect = PhysicalRect {
        x: physical_x,
        y: physical_y,
        width: width as u32,
        height: height as u32,
    };

    Ok(PopupPlacement {
        logical_rect: LogicalRect {
            x: logical_x,
            y: logical_y,
            width: logical_width,
            height: logical_height,
        },
        physical_rect,
        anchor_visibility: visibility,
    })
}

/// Why a host popup closed.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum PopupCloseReason {
    /// The consumer explicitly closed it.
    Explicit,
    /// Escape dismissal.
    Escape,
    /// Activation left the popup because input went outside it.
    OutsideClick,
    /// The owner window was destroyed or otherwise became unavailable.
    OwnerDestroyed,
    /// The anchor became fully clipped or its surface was hidden.
    AnchorHidden,
    /// Opening failed before the popup became visible.
    OpenFailed,
    /// Backend/window loss not covered by a more specific reason.
    Backend,
}

/// Driver-neutral host-popup event payload.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum HostPopupEvent {
    /// The popup is open, owned, and initially placed.
    Opened {
        /// Initial measured placement.
        placement: PopupPlacement,
    },
    /// The popup followed its anchor or DPI/geometry changed.
    PlacementChanged {
        /// New measured placement.
        placement: PopupPlacement,
    },
    /// Keyboard activation of the popup itself changed.
    FocusChanged {
        /// Whether the popup is active.
        active: bool,
    },
    /// Terminal close. The popup id is never reused.
    Closed {
        /// Why it closed.
        reason: PopupCloseReason,
    },
}
