//! Issue #387 — GPUI Controls/Viz renderer.
//!
//! Projects the driver-neutral [`ViewSpec`] tree owned by a
//! [`ViewHost`] into a GPUI element tree, normalizes pointer/key
//! input into [`ControlInput`], and routes minted
//! [`CommandIntent`]s back to the consumer as `rvf.ui.command.v1`
//! [`Intent`]s.
//!
//! All GPUI types live inside this module — it is crate-private so
//! no `gpui` path reaches the public surface. Consumers mount a view
//! through [`crate::ViewMount`] + `create_view_window`; the driver
//! builds `RvfView` internally.
//!
//! **RT contract:** non-RT only.

mod accessibility;
mod actions;
mod appearance;
mod capture_loss;
mod splitter;
mod tab_drag;
mod text_area;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, Canvas, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, LineLayout, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, Rgba,
    ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Subscription,
    UTF16Selection, Window, WrappedLine, canvas, div, fill, point, px, rgb, size,
};
use ruviform_ui::behavior::{
    ControlInput, Extreme, GestureId, InputModifiers, InputSource, ValueInput,
};
use ruviform_ui::view::{
    ButtonSpec, CellValue, ComponentKey, ComponentSpec, ControlSpec, InputSpec, LabelSpec,
    MeterSpec, NativeSlotSpec, Orientation, ProjectionOp, SpectrogramSpec, SplitSpec, TableSpec,
    TimeAxisSpec, ViewError, ViewEvent, ViewHost, ViewSpec, WaveformBin, WaveformSpec,
};
use ruviform_ui::{
    Event, Intent, LogicalRect, SlotError, SlotGeometry, SlotVisibility, SurfaceSlotId,
};
use ruviform_ui_theme::{
    LengthUnit, ResolvedLength, ResolvedTheme, Rounding, view_roles::ViewRole,
};

use crate::IntentSink;
use crate::gpui_driver::surface::SharedSurface;
use crate::painted::ComponentBounds;

/// `op` carried on the [`Intent`] envelope for every projected
/// [`ruviform_ui::behavior::CommandIntent`] — the Action-channel
/// contract name consumers route on.
pub const COMMAND_INTENT_OP: &str = "rvf.ui.command.v1";

/// Palette resolved one-way from a [`ResolvedTheme`]. Unknown tokens
/// fall back to literal defaults — the theme interpreter stays the
/// single source of truth; this struct never re-derives token logic.
#[derive(Debug, Clone)]
pub struct ViewPalette {
    /// Panel/window background.
    pub surface_bg: Hsla,
    /// Raised surface (tab header, card).
    pub surface_raised: Hsla,
    /// Hairline borders.
    pub border: Hsla,
    /// Primary label text.
    pub text_primary: Hsla,
    /// Secondary/dim text.
    pub text_dim: Hsla,
    /// Accent (active tab underline, focus ring).
    pub accent: Hsla,
    /// Error state.
    pub error: Hsla,
    /// Disabled chrome.
    pub disabled: Hsla,
    /// Control track (unfilled portion).
    pub control_track: Hsla,
    /// Control fill (value portion).
    pub control_fill: Hsla,
    /// Control thumb/handle.
    pub control_thumb: Hsla,
    /// Waveform peak color.
    pub viz_waveform: Hsla,
    /// Waveform RMS overlay.
    pub viz_waveform_rms: Hsla,
    /// Waveform baseline.
    pub viz_baseline: Hsla,
    /// Playhead/cursor.
    pub viz_cursor: Hsla,
    /// Small spacing quantum (px).
    pub space_sm: f32,
    /// Medium spacing quantum (px).
    pub space_md: f32,
}

/// Token components and alpha are normalized `[0, 1]` — f64→f32
/// truncation is intentional for GPU colors.
#[allow(clippy::cast_possible_truncation)]
fn color_or(theme: &ResolvedTheme, role: ViewRole, fallback: Hsla) -> Hsla {
    theme.color(role.key()).map_or(fallback, |c| {
        let [r, g, b] = c.components;
        Rgba {
            r: r as f32,
            g: g as f32,
            b: b as f32,
            a: c.alpha as f32,
        }
        .into()
    })
}

/// Convert to logical pixels, snapping at most once in physical pixels.
/// The snapshot scale is a hint for callers without a window, never a multiplier.
#[allow(clippy::cast_possible_truncation)]
fn project_spacing(length: ResolvedLength, rem_base_px: f64, device_scale: f64) -> Option<f32> {
    if !length.value.is_finite()
        || length.value < 0.0
        || !device_scale.is_finite()
        || device_scale <= 0.0
    {
        return None;
    }
    let logical = match length.unit {
        LengthUnit::Px => length.value,
        LengthUnit::Rem if rem_base_px.is_finite() && rem_base_px > 0.0 => {
            length.value * rem_base_px
        }
        _ => return None,
    };
    let physical = logical * device_scale;
    if !physical.is_finite() {
        return None;
    }
    let mapped = match length.rounding {
        Rounding::None => logical,
        Rounding::Floor => physical.floor() / device_scale,
        Rounding::Ceil => physical.ceil() / device_scale,
        Rounding::Nearest => physical.round() / device_scale,
        _ => return None,
    };
    if mapped > f64::from(f32::MAX) || !mapped.is_finite() {
        return None;
    }
    Some(mapped as f32)
}

#[derive(Clone, Copy)]
struct ViewSpacing {
    sm: Option<ResolvedLength>,
    md: Option<ResolvedLength>,
    base: f64,
}
impl ViewSpacing {
    fn from_theme(theme: &ResolvedTheme) -> Self {
        Self {
            sm: theme.length(ViewRole::SpaceSm.key()),
            md: theme.length(ViewRole::SpaceMd.key()),
            base: theme.scale().rem_base_px,
        }
    }
    fn apply(self, palette: &mut ViewPalette, scale: f64) {
        let project = |len| project_spacing(len, self.base, scale);
        palette.space_sm = self.sm.and_then(project).unwrap_or(ViewPalette::DEFAULT_SM);
        palette.space_md = self.md.and_then(project).unwrap_or(ViewPalette::DEFAULT_MD);
    }
}

impl ViewPalette {
    const DEFAULT_SM: f32 = 4.0;
    const DEFAULT_MD: f32 = 8.0;
    /// Resolve typed roles. Without a window the theme supplies the scale.
    #[must_use]
    pub fn from_theme(theme: &ResolvedTheme) -> Self {
        let mut p = Self::fallback();
        p.surface_bg = color_or(theme, ViewRole::SurfaceBg, p.surface_bg);
        p.surface_raised = color_or(theme, ViewRole::SurfaceRaised, p.surface_raised);
        p.border = color_or(theme, ViewRole::SurfaceBorder, p.border);
        p.text_primary = color_or(theme, ViewRole::TextPrimary, p.text_primary);
        p.text_dim = color_or(theme, ViewRole::TextDim, p.text_dim);
        p.accent = color_or(theme, ViewRole::AccentPrimary, p.accent);
        p.error = color_or(theme, ViewRole::StateError, p.error);
        p.disabled = color_or(theme, ViewRole::StateDisabled, p.disabled);
        p.control_track = color_or(theme, ViewRole::ControlTrack, p.control_track);
        p.control_fill = color_or(theme, ViewRole::ControlFill, p.control_fill);
        p.control_thumb = color_or(theme, ViewRole::ControlThumb, p.control_thumb);
        p.viz_waveform = color_or(theme, ViewRole::VizWaveform, p.viz_waveform);
        p.viz_waveform_rms = color_or(theme, ViewRole::VizWaveformRms, p.viz_waveform_rms);
        p.viz_baseline = color_or(theme, ViewRole::VizBaseline, p.viz_baseline);
        p.viz_cursor = color_or(theme, ViewRole::VizCursor, p.viz_cursor);
        ViewSpacing::from_theme(theme).apply(&mut p, theme.scale().scale_factor);
        p
    }

    /// Literal default palette (no theme resolved yet).
    #[must_use]
    pub fn fallback() -> Self {
        Self {
            surface_bg: rgb(0x14_181d).into(),
            surface_raised: rgb(0x1d_232a).into(),
            border: rgb(0x2e_3640).into(),
            text_primary: rgb(0xd7_dde4).into(),
            text_dim: rgb(0x8a_949f).into(),
            accent: rgb(0x3d_7be0).into(),
            error: rgb(0xe0_5555).into(),
            disabled: rgb(0x5a_636d).into(),
            control_track: rgb(0x26_2d36).into(),
            control_fill: rgb(0x3d_7be0).into(),
            control_thumb: rgb(0xe8_edf2).into(),
            viz_waveform: rgb(0x4a_90d9).into(),
            viz_waveform_rms: rgb(0x2b_5f9e).into(),
            viz_baseline: rgb(0x39_424d).into(),
            viz_cursor: rgb(0xe8_edf2).into(),
            space_sm: Self::DEFAULT_SM,
            space_md: Self::DEFAULT_MD,
        }
    }
}

/// Track/fill/thumb quads for a slider-style control at fill ratio
/// `fill_frac` (`[0, 1]`). `thumb_frac` is the thumb's axis fraction.
fn slider_geometry(
    bounds: Bounds<Pixels>,
    fill_frac: f32,
    thumb_frac: f32,
    horizontal: bool,
) -> (Bounds<Pixels>, Bounds<Pixels>, Bounds<Pixels>) {
    let extent = bounds.size;
    let track = Bounds::new(bounds.origin, extent);
    if horizontal {
        let w = extent.width * fill_frac;
        let fill_b = Bounds::new(bounds.origin, size(w, extent.height));
        let tw = extent.width * thumb_frac;
        let tx = bounds.origin.x + w - tw / 2.0;
        let thumb = Bounds::new(
            point(tx, bounds.origin.y),
            size(tw.max(px(2.0)), extent.height),
        );
        (track, fill_b, thumb)
    } else {
        let h = extent.height * fill_frac;
        let fy = bounds.origin.y + (extent.height - h);
        let fill_b = Bounds::new(point(bounds.origin.x, fy), size(extent.width, h));
        let th = extent.height * thumb_frac;
        let ty = fy - th / 2.0;
        let thumb = Bounds::new(
            point(bounds.origin.x, ty),
            size(extent.width, th.max(px(2.0))),
        );
        (track, fill_b, thumb)
    }
}

/// Pointer→normalized mapping for one axis.
/// `pos`/`origin`/`extent` are pixel coordinates; `clamped` to `[0,1]`.
fn normalized_at(pos: f32, origin: f32, extent: f32, invert: bool) -> f64 {
    if extent <= 0.0 {
        return 0.0;
    }
    let n = ((pos - origin) / extent).clamp(0.0, 1.0);
    f64::from(if invert { 1.0 - n } else { n })
}

/// Drag bookkeeping for one control.
#[derive(Debug)]
struct DragState {
    gesture_id: GestureId,
}

/// GPUI `Render` entity projecting one [`ViewHost`].
///
/// Owns pointer→input normalization and intent egress. The host owns
/// all semantics — this entity never mutates control state directly.
/// Driver-side wiring the mounted view needs for native-surface
/// projection (Issue #387 × #388 glue): the canonical shared adapter
/// plus this window's `key → slot` map.
pub(crate) struct SlotMount {
    /// The driver's canonical surface handle — the same ledger
    /// consumers declare/lease/release on through
    /// `GpuiDriver::surface`. Per-call borrows only, so no foreign
    /// guard can starve the renderer's pushes.
    pub adapter: SharedSurface,
    /// `bind_native_slot` associations for this window — mutated
    /// live by the consumer, read each frame by the renderer.
    pub bindings: Rc<RefCell<BTreeMap<ComponentKey, SurfaceSlotId>>>,
}

/// Driver-owned channels a mounted view needs beyond its spec:
/// the `post_event` inbox, the native-slot mount, and the
/// component-bounds store. Bundled so [`RvfView::mounted`] stays
/// under the argument-count lint.
pub(crate) struct ViewChannels {
    /// `post_event` payloads drained into the host each render.
    pub inbox: Rc<RefCell<Vec<Event>>>,
    /// Native-surface projection mount.
    pub slots: SlotMount,
    /// Component-bounds store the paint pass records into.
    pub bounds: ComponentBounds,
    /// Owner-window mouse press callback used by host-popup transient
    /// dismissal (Issue #1729). `None` for non-driver fixture mounts and
    /// for popup backend windows themselves.
    pub outside_host_popups: Option<Rc<dyn Fn()>>,
}

/// What the renderer last pushed onto a slot — the dedupe ledger.
/// `None` on an aspect means "never pushed" (not `Some(default)`);
/// for `clip` that coincides with the port's initial state, so an
/// unpushed `None` legitimately reads as "no clip applied".
#[derive(Default)]
struct AppliedSlot {
    geometry: Option<SlotGeometry>,
    clip: Option<LogicalRect>,
    visibility: Option<SlotVisibility>,
    /// Aspects that failed with a permanent error — retried only when
    /// `Backend`/`SlotBusy` (transient) so a dead/unsupported slot
    /// does not spam the port every frame.
    failed: HashSet<&'static str>,
}

impl AppliedSlot {
    /// `true` while the port state recorded here satisfies what the
    /// current frame requires — geometry equal to the request and a
    /// clip equal to the request. `clip == None` is satisfied by a
    /// never-pushed ledger (the port's initial state is unclipped),
    /// which is the contract-level distinction that keeps a
    /// clip-incapable driver usable when the layout needs no clip.
    fn holds(&self, geometry: SlotGeometry, clip: Option<LogicalRect>) -> bool {
        self.geometry == Some(geometry) && self.clip == clip
    }
}

/// Per-view slot projection state — Panel/Tab/clip →
/// [`NativeSurfaceSlot`] port glue. `placeable` is rebuilt each
/// render pass: a bound slot not painted this frame (inactive tab,
/// removed component, unbound key) is suppressed `Hidden`, matching
/// the dock contract that invisible regions hide their native child.
struct SlotProjection {
    mount: SlotMount,
    applied: HashMap<SurfaceSlotId, AppliedSlot>,
    placeable: HashSet<SurfaceSlotId>,
    /// Last port error — surfaced for diagnostics; paint cannot
    /// propagate failures, so they are recorded instead.
    last_error: Option<SlotError>,
}

/// Slot for a vertically-growing element: viz paint canvases and
/// Fader/Knob controls share the Panel's remaining height through
/// `flex_grow` and keep the `min_h` floor (Issue #478 unifies the
/// floor with the viz slot's). The child fills the slot.
fn grow_slot(child: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_grow(1.0)
        .min_h(px(120.0))
        .child(child)
}

/// Slot for a viz paint canvas. A canvas has no intrinsic size and a
/// block child with auto height paints at 0 px, so the canvas fills
/// this flex column (`size_full`) and the slot owns the minimum height.
fn viz_slot<T: 'static>(paint: Canvas<T>) -> gpui::Div {
    grow_slot(paint.size_full())
}

/// `Bounds<Pixels>` → window-coords [`LogicalRect`] for the slot port.
pub(crate) fn logical_rect_of(bounds: Bounds<Pixels>) -> LogicalRect {
    LogicalRect {
        x: f64::from(f32::from(bounds.origin.x)),
        y: f64::from(f32::from(bounds.origin.y)),
        width: f64::from(f32::from(bounds.size.width)),
        height: f64::from(f32::from(bounds.size.height)),
    }
}

/// The clip the slot port must enforce this frame: the part of the
/// element's laid-out `bounds` still inside the ancestor `mask`,
/// or `None` when the mask does not narrow the element (the native
/// child is already confined by its container and the OS window
/// clip). A fully-masked element yields an empty clip so the child
/// can never show outside its ancestor region; `Bounds::intersect`
/// reports negative extents for disjoint inputs, clamped to zero.
fn slot_clip(bounds: Bounds<Pixels>, mask: Bounds<Pixels>) -> Option<LogicalRect> {
    let mut visible = bounds.intersect(&mask);
    if f32::from(visible.size.width) < 0.0 {
        visible.size.width = px(0.0);
    }
    if f32::from(visible.size.height) < 0.0 {
        visible.size.height = px(0.0);
    }
    (visible != bounds).then(|| logical_rect_of(visible))
}

/// Whether a port error is permanent for this slot — permanent
/// failures stop retrying that aspect (the ledger/adapter already
/// reported them; hammering every frame adds nothing). `Backend`
/// (OS/driver transient), `SlotBusy` (dock two-phase move — clears
/// on `BusyCleared`), and `InvalidValue` (request-specific — the
/// next frame's request may be valid) stay retryable.
fn permanent_slot_error(error: SlotError) -> bool {
    !matches!(
        error,
        SlotError::Backend | SlotError::SlotBusy | SlotError::InvalidValue
    )
}

/// Applies a single port call through the dedupe ledger — shared by
/// the painted path (`project_slot_frame`) and the suppression pass.
fn push_slot_op(
    proj: &mut SlotProjection,
    slot: SurfaceSlotId,
    aspect: &'static str,
    op: impl FnOnce(&SharedSurface) -> Result<(), SlotError>,
    mark: impl FnOnce(&mut AppliedSlot),
) {
    if proj
        .applied
        .get(&slot)
        .is_some_and(|a| a.failed.contains(aspect))
    {
        return;
    }
    match op(&proj.mount.adapter) {
        Ok(()) => mark(proj.applied.entry(slot).or_default()),
        Err(error) => {
            if permanent_slot_error(error) {
                proj.applied.entry(slot).or_default().failed.insert(aspect);
            }
            proj.last_error = Some(error);
        }
    }
}

/// Painted-frame projection for one bound slot: the element's
/// laid-out bounds → `set_geometry`, the ancestor clip mask ∩
/// element bounds → `set_clip` (`None` when no ancestor narrows the
/// element — the layout applied no real clip). Visibility is
/// fail-closed: the
/// native child is shown only while the port state actually holds
/// the geometry and clip this frame requests — a refused borrow, a
/// transient port error, or a permanent refusal on a required op
/// keeps (or returns) the slot `Hidden`, so an unclipped or
/// misplaced child is never exposed outside its ancestor region.
/// A `None` clip request needs nothing applied — a driver without
/// clip support still satisfies it; the `set_clip(None)` refusal
/// case is a contract-level necessary condition, not a silent
/// workaround for the upstream clip-clear defect (Issue #404).
fn project_slot_frame(
    proj: &Rc<RefCell<SlotProjection>>,
    slot: SurfaceSlotId,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let mut proj = proj.borrow_mut();
    let geometry = SlotGeometry {
        rect: logical_rect_of(bounds),
        scale_factor: f64::from(window.scale_factor()),
    };
    let clip = slot_clip(bounds, window.content_mask().bounds);
    if proj.applied.get(&slot).and_then(|a| a.geometry) != Some(geometry) {
        push_slot_op(
            &mut proj,
            slot,
            "geometry",
            |adapter| adapter.set_geometry(slot, geometry),
            |a| a.geometry = Some(geometry),
        );
    }
    if proj.applied.get(&slot).and_then(|a| a.clip) != clip {
        push_slot_op(
            &mut proj,
            slot,
            "clip",
            |adapter| adapter.set_clip(slot, clip),
            |a| a.clip = clip,
        );
    }
    // Readiness is judged on the post-push ledger, not the op
    // results — dedupe means "not pushed this frame" can still be
    // "already holding the requested state".
    let ready = proj
        .applied
        .get(&slot)
        .is_some_and(|a| a.holds(geometry, clip));
    let wanted = if ready {
        SlotVisibility::Visible
    } else {
        SlotVisibility::Hidden
    };
    if proj.applied.get(&slot).and_then(|a| a.visibility) != Some(wanted) {
        push_slot_op(
            &mut proj,
            slot,
            "visibility",
            |adapter| adapter.set_visibility(slot, wanted),
            |a| a.visibility = Some(wanted),
        );
    }
}

struct InputEditor {
    focus: FocusHandle,
    text: String,
    marked_start: Option<usize>,
    validation_error: Option<String>,
    _blur: Subscription,
}

impl InputEditor {
    fn cancel_composition(&mut self) -> bool {
        if let Some(start) = self.marked_start.take() {
            self.text.truncate(start);
            return true;
        }
        false
    }

    fn marked_range(&self) -> Option<Range<usize>> {
        let start = self.marked_start?;
        Some(self.text[..start].encode_utf16().count()..self.text.encode_utf16().count())
    }

    // The caret stays at the end; IME may replace the provisional suffix.
    fn replace_suffix(&mut self, range: Option<Range<usize>>, text: &str, mark: bool) -> bool {
        if !text.is_empty() && text.chars().all(char::is_control) {
            return false;
        }
        let end = self.text.encode_utf16().count();
        let start = match range {
            None => self.marked_start.unwrap_or(self.text.len()),
            Some(range) if range == (end..end) => self.text.len(),
            Some(range) if self.marked_range() == Some(range.clone()) => {
                self.marked_start.unwrap_or(self.text.len())
            }
            Some(_) => return false,
        };
        self.text.truncate(start);
        self.text.extend(text.chars().filter(|c| !c.is_control()));
        self.marked_start = (mark && start < self.text.len()).then_some(start);
        self.validation_error = None;
        true
    }
}

struct InputPlan {
    label: String,
    text: String,
    error: Option<String>,
}

fn input_plan(spec: &InputSpec, editor: Option<&InputEditor>) -> InputPlan {
    InputPlan {
        label: spec.label.clone(),
        text: editor.map_or_else(String::new, |editor| editor.text.clone()),
        error: editor
            .and_then(|editor| editor.validation_error.clone())
            .or_else(|| spec.visual.error.clone()),
    }
}

/// Whether this component kind records painted bounds for the real-input
/// oracle. `Toggle` is intentionally absent: its legacy renderer never had
/// the Issue #313 canvas contract, and this issue does not widen that scope.
fn painted_bounds_targetable(spec: &ComponentSpec) -> bool {
    matches!(
        spec,
        ComponentSpec::Fader(_)
            | ComponentSpec::Seek(_)
            | ComponentSpec::Knob(_)
            | ComponentSpec::Waveform(_)
            | ComponentSpec::Meter(_)
            | ComponentSpec::TimeAxis(_)
            | ComponentSpec::Table(_)
            | ComponentSpec::Button(_)
            | ComponentSpec::Input(_)
            | ComponentSpec::TextArea(_)
            | ComponentSpec::Spectrogram(_)
            | ComponentSpec::NativeSlot(_)
    )
}

/// Stable mounted-component registry for the paint ledger. The traversal
/// covers inactive tab children too: mounted-but-hidden is a distinct
/// oracle state from not-mounted. Tab keys are registered as
/// non-targetable entries because the view host mounts them as aliases of
/// their child component — they are addressable mounted identities, so the
/// oracle must answer `not_targetable` rather than `not_mounted`; geometry
/// is recorded only under canonical component keys. `enabled` is the host
/// authority sampled here for every key, including ones that end up hidden.
fn painted_bounds_registry(
    host: &ViewHost,
) -> BTreeMap<ComponentKey, crate::painted::MountedPaintProfile> {
    fn profile(
        host: &ViewHost,
        key: &ComponentKey,
        targetable: bool,
    ) -> crate::painted::MountedPaintProfile {
        crate::painted::MountedPaintProfile {
            targetable,
            enabled: host.input_enabled(key).unwrap_or(false),
        }
    }
    fn walk(
        host: &ViewHost,
        spec: &ComponentSpec,
        out: &mut BTreeMap<ComponentKey, crate::painted::MountedPaintProfile>,
    ) {
        let targetable = painted_bounds_targetable(spec);
        out.insert(spec.key().clone(), profile(host, spec.key(), targetable));
        match spec {
            ComponentSpec::Panel(panel) => {
                for child in &panel.children {
                    walk(host, child, out);
                }
            }
            ComponentSpec::Split(split) | ComponentSpec::DockSplit { split, .. } => {
                for child in &split.children {
                    walk(host, child, out);
                }
            }
            ComponentSpec::Tabs(tabs) | ComponentSpec::DockTabs { tabs, .. } => {
                for tab in &tabs.tabs {
                    out.insert(tab.key.clone(), profile(host, &tab.key, false));
                    walk(host, &tab.child, out);
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeMap::new();
    if let Some(spec) = host.spec() {
        walk(host, &spec.root, &mut out);
    }
    out
}

pub(crate) struct ViewIntent {
    pub(crate) origin: Option<ruviform_ui::view::ViewIntentOrigin>,
    pub(crate) intent: ruviform_ui::behavior::CommandIntent,
    pub(crate) command_id: ruviform_ui::behavior::CommandId,
    pub(crate) expect_receipt: bool,
}

impl ViewIntent {
    pub(crate) fn into_wire(self) -> Intent {
        let params = serde_json::json!({
            "command_id": self.command_id,
            "expect_receipt": self.expect_receipt,
            "intent": self.intent,
        });
        Intent::new(self.command_id, COMMAND_INTENT_OP, params)
    }
}

pub struct RvfView {
    pub(crate) images:
        BTreeMap<ComponentKey, Rc<RefCell<crate::gpui_driver::mounted_image::FrameSlot>>>,
    host: ViewHost,
    palette: ViewPalette,
    #[cfg(feature = "gpui-offscreen-test")]
    pub(crate) theme_mode: Option<String>,
    spacing: Option<ViewSpacing>,
    body: Option<appearance::Body>,
    follow: Option<Box<appearance::Follow>>,
    /// Intent egress — `IntentSink` or an arbitrary consumer callback.
    intent_handler: Box<dyn FnMut(ViewIntent)>,
    /// Component bounds recorded during the last paint — maps pointer
    /// position to normalized values.
    bounds: ComponentBounds,
    splitter: splitter::State,
    drags: BTreeMap<ComponentKey, DragState>,
    tab_drag: tab_drag::TabState,
    next_gesture: u64,
    /// `post_event` channel drained into the host each render —
    /// `Some` only for driver-mounted views (Issue #387 seam).
    inbox: Option<Rc<RefCell<Vec<Event>>>>,
    /// Panel/Tab/clip → [`NativeSurfaceSlot`] projection — `Some`
    /// only for driver-mounted views.
    slots: Option<Rc<RefCell<SlotProjection>>>,
    /// Host-popup outside-press dismissal callback for owner windows.
    outside_host_popups: Option<Rc<dyn Fn()>>,
    /// Focus handle of each tab strip with a selection, created on the
    /// strip's first render and released when the strip's key leaves
    /// the spec (`Removed`/`Unmounted` op, Issue #480); the keyboard
    /// target of [`tab_key_target`].
    tab_focus: BTreeMap<ComponentKey, FocusHandle>,
    /// Focus handle of each value control, created on the control's
    /// first render; the keyboard target of [`control_key_input`]
    /// (Issue #479).
    control_focus: BTreeMap<ComponentKey, FocusHandle>,
    inputs: BTreeMap<ComponentKey, InputEditor>,
    areas: BTreeMap<ComponentKey, text_area::Area>,
    actions: BTreeMap<ComponentKey, actions::ActionFocus>,
    subscriptions: Vec<Subscription>,
}

impl RvfView {
    #[cfg(feature = "gpui-test")]
    pub(crate) fn observed_focus(&self, window: &Window) -> Option<ComponentKey> {
        self.focused_tab_key(window)
            .or_else(|| self.focused_control_key(window))
            .or_else(|| self.focused_input_key(window))
            .or_else(|| self.focused_area(window).cloned())
            .or_else(|| {
                self.actions
                    .iter()
                    .find_map(|(key, a)| a.focus.is_focused(window).then(|| key.clone()))
            })
    }

    /// Initializes the mounted-component ledger without claiming any paint
    /// measurement. `render` repeats this at every frame boundary; calling it
    /// on mount/update is what lets an early query distinguish mounted but
    /// not-yet-painted from a nonexistent key.
    fn prime_bounds_registry(&self) {
        let registry = painted_bounds_registry(&self.host);
        self.bounds.borrow_mut().prime_spec(&registry);
    }

    /// Replaces the mounted spec at the current generation and repaints —
    /// the driver's [`crate::GpuiDriver::update_view`] apply step. A
    /// rejected spec leaves the mounted tree untouched.
    pub(crate) fn update_spec(
        &mut self,
        spec: ViewSpec,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        let generation = self.host.generation();
        let result = self.host.update(spec, generation);
        if let Ok(ops) = &result {
            self.tab_drag.invalidate();
            // Host events are bounded; a large replacement can evict the
            // earliest removals. Only the returned delta is authoritative.
            for op in ops {
                self.reconcile_owned_state(op, cx);
            }
            self.prime_bounds_registry();
        }
        self.flush_events(cx);
        result.map(|_| ())
    }

    /// Creates a view projecting `host` with a callback receiving
    /// minted command intents — test construction; production views
    /// come through [`Self::mounted`].
    #[cfg(all(test, feature = "gpui-test"))]
    pub fn new(
        host: ViewHost,
        palette: ViewPalette,
        mut intent_handler: impl FnMut(Intent) + 'static,
    ) -> Self {
        let view = Self {
            host,
            palette,
            #[cfg(feature = "gpui-offscreen-test")]
            theme_mode: None,
            spacing: None,
            body: None,
            follow: None,
            intent_handler: Box::new(move |intent| intent_handler(intent.into_wire())),
            bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
            splitter: splitter::State::default(),
            images: BTreeMap::new(),
            drags: BTreeMap::new(),
            tab_drag: tab_drag::TabState::default(),
            next_gesture: 0,
            inbox: None,
            slots: None,
            outside_host_popups: None,
            tab_focus: BTreeMap::new(),
            control_focus: BTreeMap::new(),
            inputs: BTreeMap::new(),
            areas: BTreeMap::new(),
            actions: BTreeMap::new(),
            subscriptions: Vec::new(),
        };
        view.prime_bounds_registry();
        view
    }

    /// Mounts a consumer view inside a driver window — called by
    /// `open_window` for [`crate::GpuiDriver::create_view_window`].
    /// `sink` carries minted intents onto the window's `Action`
    /// channel; `channels` carries the `post_event` inbox, the
    /// native-slot mount, and the caller-owned bounds store the paint
    /// pass records component bounds into (the driver's real-OS
    /// input-targeting query reads the same map). Window
    /// deactivation cancels in-flight drags through the canonical
    /// `FocusLost` lifecycle input.
    pub(crate) fn mounted(
        mut host: ViewHost,
        theme: Option<&ResolvedTheme>,
        sink: &IntentSink,
        channels: ViewChannels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // The new sink cannot attribute actions queued before this binding
        // to this window. Legacy unscoped payloads still use the old path.
        host.retire_queued_intent_origins();
        let palette = theme.map_or_else(ViewPalette::fallback, ViewPalette::from_theme);
        let sink = sink.clone();
        let view = Self {
            host,
            palette,
            #[cfg(feature = "gpui-offscreen-test")]
            theme_mode: theme.map(|t| t.mode().to_owned()),
            spacing: theme.map(ViewSpacing::from_theme),
            body: theme.and_then(appearance::Body::from_theme),
            follow: None,
            intent_handler: Box::new(move |intent| sink.send_view_intent(intent)),
            bounds: channels.bounds,
            splitter: splitter::State::default(),
            images: BTreeMap::new(),
            drags: BTreeMap::new(),
            tab_drag: tab_drag::TabState::default(),
            next_gesture: 0,
            inbox: Some(channels.inbox),
            slots: Some(Rc::new(RefCell::new(SlotProjection {
                mount: channels.slots,
                applied: HashMap::new(),
                placeable: HashSet::new(),
                last_error: None,
            }))),
            outside_host_popups: channels.outside_host_popups,
            tab_focus: BTreeMap::new(),
            control_focus: BTreeMap::new(),
            inputs: BTreeMap::new(),
            areas: BTreeMap::new(),
            actions: BTreeMap::new(),
            subscriptions: vec![
                cx.on_release(|this, cx| {
                    for (_, slot) in std::mem::take(&mut this.images) {
                        slot.borrow_mut().retire(cx);
                    }
                }),
                cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active() {
                        this.cancel_splitter(window, cx);
                        this.cancel_active_drags(cx);
                        this.cancel_tab_drag(window, cx);
                        for area in this.areas.values_mut() {
                            if area.cancel() {
                                cx.notify();
                            }
                        }
                        for editor in this.inputs.values_mut() {
                            if editor.cancel_composition() {
                                cx.notify();
                            }
                        }
                    }
                }),
            ],
        };
        view.prime_bounds_registry();
        view
    }

    fn mint_gesture(&mut self) -> GestureId {
        self.next_gesture += 1;
        format!("gpui-{}", self.next_gesture)
    }

    pub(crate) fn host(&self) -> &ViewHost {
        &self.host
    }

    /// Mutable host access for the `gpui-test` lifecycle seams
    /// (Issue #464 detach/dock-transfer simulation).
    #[cfg(feature = "gpui-test")]
    pub(crate) fn host_mut(&mut self) -> &mut ViewHost {
        self.tab_drag.invalidate();
        &mut self.host
    }

    /// Dispatch an input to `key` and flush emitted events.
    pub(crate) fn input(
        &mut self,
        key: &ComponentKey,
        input: ControlInput,
        cx: &mut Context<Self>,
    ) {
        let _ = self.try_input(key, input, cx);
    }

    /// [`input`](Self::input) with the host's [`ViewError`] surfaced —
    /// the scenario adapter's honest-error path (Issue #464). Pointer
    /// handlers keep the dropping [`input`](Self::input).
    pub(crate) fn try_input(
        &mut self,
        key: &ComponentKey,
        input: ControlInput,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        let generation = self.host.generation();
        let result = self.host.dispatch_input(generation, key, input);
        self.flush_events(cx);
        result.map(|_| ())
    }

    /// Semantic submission uses the host parser, not a synthetic key.
    #[cfg(feature = "gpui-test")]
    pub(crate) fn try_submit_text(
        &mut self,
        key: &ComponentKey,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        self.host.submit_input(self.host.generation(), key, text)?;
        self.flush_events(cx);
        Ok(())
    }

    /// Selects `row` of the table `key` (a row press) and flushes its intent.
    pub(crate) fn select_row(&mut self, key: &ComponentKey, row: usize, cx: &mut Context<Self>) {
        let _ = self.try_select_row(key, row, cx);
    }

    /// [`select_row`](Self::select_row) with the host's [`ViewError`]
    /// surfaced (Issue #464).
    pub(crate) fn try_select_row(
        &mut self,
        key: &ComponentKey,
        row: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        let generation = self.host.generation();
        let result = self.host.select_row(generation, key, row);
        self.flush_events(cx);
        result
    }

    /// Presses tab `index` of the tab strip `key` and flushes its intent.
    pub(crate) fn select_tab(&mut self, key: &ComponentKey, index: usize, cx: &mut Context<Self>) {
        let _ = self.try_select_tab(key, index, cx);
    }

    /// [`select_tab`](Self::select_tab) with the host's [`ViewError`]
    /// surfaced (Issue #464).
    pub(crate) fn try_select_tab(
        &mut self,
        key: &ComponentKey,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        let generation = self.host.generation();
        let result = self.host.select_tab(generation, key, index);
        self.flush_events(cx);
        result
    }

    /// The focus handle of the tab strip `key`, created on first use.
    /// `tab_stop(true)` lives on the handle itself: gpui applies an
    /// element's `.tab_stop` flag only to auto-created handles, so a
    /// `track_focus` handle must opt in for `focus_next`/`focus_prev`
    /// traversal to reach it (Issue #451 FU-1b).
    pub(crate) fn tab_focus(&mut self, key: &ComponentKey, cx: &mut Context<Self>) -> FocusHandle {
        self.tab_focus
            .entry(key.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The tab strip whose header currently holds keyboard focus —
    /// read-only; never creates a handle (Issue #451 FU-1b
    /// `gpui-test` observation seam).
    #[cfg(feature = "gpui-test")]
    pub(crate) fn focused_tab_key(&self, window: &Window) -> Option<ComponentKey> {
        self.tab_focus
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(key, _)| key.clone())
    }

    /// The focus handle of the value control `key`, created on first
    /// use. `tab_stop(true)` lives on the handle itself for the same
    /// reason as [`tab_focus`](Self::tab_focus) (Issue #479).
    pub(crate) fn control_focus(
        &mut self,
        key: &ComponentKey,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        self.control_focus
            .entry(key.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    /// The value control whose element holds keyboard focus —
    /// read-only; never creates a handle (Issue #479 `gpui-test`
    /// observation seam).
    #[cfg(feature = "gpui-test")]
    pub(crate) fn focused_control_key(&self, window: &Window) -> Option<ComponentKey> {
        self.control_focus
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .map(|(key, _)| key.clone())
    }

    /// Presses the button `key` and flushes its intent.
    pub(crate) fn invoke(&mut self, key: &ComponentKey, cx: &mut Context<Self>) {
        let _ = self.try_invoke(key, cx);
    }

    /// [`invoke`](Self::invoke) with the host's [`ViewError`] surfaced
    /// (Issue #464).
    pub(crate) fn try_invoke(
        &mut self,
        key: &ComponentKey,
        cx: &mut Context<Self>,
    ) -> Result<(), ViewError> {
        let generation = self.host.generation();
        let result = self.host.invoke(generation, key);
        self.flush_events(cx);
        result
    }

    /// Cancels every in-flight drag on window deactivation — the
    /// canonical `FocusLost` lifecycle input (exempt from seq drops).
    fn cancel_active_drags(&mut self, cx: &mut Context<Self>) {
        let active: Vec<(ComponentKey, GestureId)> = self
            .drags
            .iter()
            .map(|(k, d)| (k.clone(), d.gesture_id.clone()))
            .collect();
        for (key, gesture_id) in active {
            self.input(
                &key,
                ControlInput::FocusLost {
                    gesture_id: Some(gesture_id),
                    seq: None,
                },
                cx,
            );
        }
        self.drags.clear();
    }

    /// Dispatches a Ready window's event during the driver App turn,
    /// not at paint time. Any residual pre-Ready backlog precedes it.
    pub(crate) fn deliver_posted_event(&mut self, event: &Event, cx: &mut Context<Self>) {
        self.drain_inbox();
        self.host.deliver_event(event);
        cx.notify();
    }

    /// Flushes the bounded pre-Ready backlog into the host. Decode lives
    /// in [`ViewHost::deliver_event`], shared with the fake adapter.
    fn drain_inbox(&mut self) {
        let Some(inbox) = &self.inbox else { return };
        let events: Vec<Event> = inbox.borrow_mut().drain(..).collect();
        for event in &events {
            self.host.deliver_event(event);
        }
    }

    fn forget_key(&mut self, key: &ComponentKey) {
        self.tab_focus.remove(key);
        self.control_focus.remove(key);
        self.drags.remove(key);
        self.inputs.remove(key);
        self.areas.remove(key);
        self.actions.remove(key);
    }

    // Idempotent even when both the complete update result and the
    // bounded notification stream contain this op. Never redispatch.
    fn reconcile_owned_state(&mut self, op: &ProjectionOp, cx: &mut Context<Self>) {
        match op {
            ProjectionOp::Removed { key } | ProjectionOp::Unmounted { key } => {
                if let Some(slot) = self.images.remove(key) {
                    slot.borrow_mut().retire(cx);
                }
                self.forget_key(key);
            }
            ProjectionOp::Updated { key } => {
                if let Some(state) = self.actions.get_mut(key) {
                    state.cursor = None;
                }

                if self.host.input_enabled(key) != Some(true) {
                    self.tab_focus.remove(key);
                }
                if self
                    .drags
                    .get(key)
                    .is_some_and(|d| self.host.active_gesture_id(key) != Some(&d.gesture_id))
                {
                    self.drags.remove(key);
                }
                if let Some(editor) = self.inputs.get_mut(key) {
                    editor.validation_error = None;
                }
            }
            _ => {}
        }
    }

    /// Deliver intent notifications once, then repaint.
    pub(crate) fn flush_events(&mut self, cx: &mut Context<Self>) {
        self.reconcile_areas();
        for queued in self.host.drain_events_with_origin() {
            let (event, origin) = queued.into_parts();
            match event {
                ViewEvent::Intent {
                    intent,
                    command_id,
                    expect_receipt,
                } => (self.intent_handler)(ViewIntent {
                    origin,
                    intent,
                    command_id,
                    expect_receipt,
                }),
                ViewEvent::Op(op) => self.reconcile_owned_state(&op, cx),
                _ => {}
            }
        }
        if self.host.spec().is_none() {
            self.tab_focus.clear();
            self.control_focus.clear();
            self.drags.clear();
            self.tab_drag.invalidate();
            self.inputs.clear();
            self.areas.clear();
            self.actions.clear();
        }
        cx.notify();
    }

    /// Normalized position for `key`'s control at window `position`,
    /// using bounds recorded by the last paint.
    fn normalized_for(
        &self,
        key: &ComponentKey,
        orientation: Orientation,
        position: Point<Pixels>,
    ) -> f64 {
        let b = self.bounds.borrow();
        let Some(bounds) = b.bounds_of(key) else {
            return 0.0;
        };
        match orientation {
            // Vertical faders: bottom = min, top = max.
            Orientation::Vertical => normalized_at(
                f32::from(position.y),
                f32::from(bounds.origin.y),
                f32::from(bounds.size.height),
                true,
            ),
            // Horizontal and unknown future orientations map onto the
            // horizontal axis.
            _ => normalized_at(
                f32::from(position.x),
                f32::from(bounds.origin.x),
                f32::from(bounds.size.width),
                false,
            ),
        }
    }

    fn dispatch(
        &mut self,
        key: &ComponentKey,
        orientation: Orientation,
        make: impl FnOnce(f64) -> ControlInput,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let n = self.normalized_for(key, orientation, position);
        self.input(key, make(n), cx);
    }

    // -- element builders --------------------------------------------------

    /// Canvas prepaint hook: records the paint canvas's laid-out bounds
    /// under `key`. Pointer mapping and the drawn-size audit read this
    /// same value, so every paint canvas reports through it.
    fn record_bounds(
        &self,
        key: ComponentKey,
    ) -> impl FnOnce(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        let store = self.bounds.clone();
        move |bounds, window, _cx| {
            #[cfg(not(feature = "gpui-test"))]
            let _ = window;
            store.borrow_mut().record(&key, bounds);
            #[cfg(feature = "gpui-test")]
            store
                .borrow_mut()
                .record_clip(&key, bounds.intersect(&window.content_mask().bounds));
        }
    }

    /// The displayed normalized value is already `[0, 1]` — the
    /// f64→f32 narrowing for quad geometry is intentional.
    #[allow(clippy::cast_possible_truncation)]
    fn control_element(
        &mut self,
        spec: &ControlSpec,
        is_seek: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = spec.key.clone();
        let orientation = spec.orientation;
        let palette = self.palette.clone();
        let snap = self.host.observe(&spec.key);
        let n = snap.and_then(|s| s.display).map_or(0.0, |v| v.normalized) as f32;
        let horizontal = matches!(orientation, Orientation::Horizontal);
        let thumb_frac = 0.06_f32;
        let (fill_color, thumb_color) = control_colors(&palette, spec, is_seek);

        // The control paints itself: track + fill + thumb via quads,
        // and records its bounds for pointer mapping.
        let paint = canvas(
            self.record_bounds(key.clone()),
            move |bounds, (), window, _cx| {
                let (track_b, fill_b, thumb_b) =
                    slider_geometry(bounds, n.clamp(0.0, 1.0), thumb_frac, horizontal);
                window.paint_quad(fill(track_b, palette.control_track));
                window.paint_quad(fill(fill_b, fill_color));
                window.paint_quad(fill(thumb_b, thumb_color));
            },
        )
        .size_full();

        let down_key = key.clone();
        let move_key = key.clone();
        let up_key = key.clone();
        let scroll_key = key.clone();
        let key_key = key.clone();
        let focus = self.control_focus(&key, cx);
        let focus_down = focus.clone();
        let accent = self.palette.accent;
        accessibility::slider(self, spec, &key, cx)
            .size_full()
            .flex()
            .when(is_seek, |d| d.h(px(24.0)))
            .when(!is_seek, |d| d.w(px(32.0)))
            .track_focus(&focus)
            .tab_stop(true)
            .focus(|s| s.border_1().border_color(accent))
            .child(paint)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _w, cx| {
                this.control_key_down(&key_key, ev, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&focus_down, cx);
                    let gid = this.mint_gesture();
                    this.drags.insert(
                        down_key.clone(),
                        DragState {
                            gesture_id: gid.clone(),
                        },
                    );
                    this.dispatch(
                        &down_key,
                        orientation,
                        move |n| ControlInput::Begin {
                            gesture_id: gid,
                            source: InputSource::from(InputSource::POINTER),
                            origin_view: None,
                            target: None,
                            at: Some(ValueInput::Normalized(n)),
                            modifiers: None,
                            seq: None,
                        },
                        ev.position,
                        cx,
                    );
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _w, cx| {
                if !ev.dragging() || !this.drags.contains_key(&move_key) {
                    return;
                }
                let gid = this.drags[&move_key].gesture_id.clone();
                this.dispatch(
                    &move_key,
                    orientation,
                    move |n| ControlInput::Preview {
                        gesture_id: gid,
                        value: ValueInput::Normalized(n),
                        modifiers: None,
                        seq: None,
                    },
                    ev.position,
                    cx,
                );
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseUpEvent, _w, cx| {
                    this.end_drag(&up_key, orientation, ev.position, cx);
                }),
            )
            .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _w, cx| {
                this.scroll_input(&scroll_key, ev, cx);
            }))
    }

    /// Toggle: one click is one atomic `Set` to the flipped binary
    /// value — no drag, so there is no preview phase to coalesce.
    fn toggle_element(&mut self, spec: &ControlSpec, cx: &mut Context<Self>) -> impl IntoElement {
        let key = spec.key.clone();
        let on = self.toggle_on(&key);
        let color = if spec.descriptor.disabled || spec.descriptor.read_only {
            self.palette.disabled
        } else if on {
            self.palette.accent
        } else {
            self.palette.control_track
        };
        let key_key = key.clone();
        let focus = self.control_focus(&key, cx);
        let focus_down = focus.clone();
        let accent = self.palette.accent;
        accessibility::switch(self, spec, &key, on, cx)
            .w(px(32.0))
            .h(px(24.0))
            .bg(color)
            .track_focus(&focus)
            .tab_stop(true)
            .focus(|s| s.border_1().border_color(accent))
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _w, cx| {
                this.control_key_down(&key_key, ev, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _ev: &MouseDownEvent, window, cx| {
                    window.focus(&focus_down, cx);
                    let next = !this.toggle_on(&key);
                    this.input(
                        &key,
                        ControlInput::Set {
                            value: ValueInput::Normalized(if next { 1.0 } else { 0.0 }),
                            gesture_id: None,
                            source: Some(InputSource::from(InputSource::POINTER)),
                            modifiers: None,
                            seq: None,
                        },
                        cx,
                    );
                }),
            )
    }

    /// Current binary state of a toggle, read from the display value.
    fn toggle_on(&self, key: &ComponentKey) -> bool {
        self.host
            .observe(key)
            .and_then(|s| s.display)
            .is_some_and(|v| v.normalized >= 0.5)
    }

    /// Key down on a focused value control → the shared key convention
    /// ([`control_key_input`]); handled keys stop propagation so Tab
    /// traversal and other bindings stay free (Issue #479).
    fn control_key_down(&mut self, key: &ComponentKey, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(input) = control_key_input(&ev.keystroke.key, ev.keystroke.modifiers) else {
            return;
        };
        cx.stop_propagation();
        self.input(key, input, cx);
    }

    /// Wheel input → `Adjust` (Shift = fine step).
    fn scroll_input(&mut self, key: &ComponentKey, ev: &ScrollEvent, cx: &mut Context<Self>) {
        if let Some(input) = control_scroll_input(ev) {
            self.input(key, input, cx);
        }
    }

    fn end_drag(
        &mut self,
        key: &ComponentKey,
        orientation: Orientation,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.drags.remove(key) else {
            return;
        };
        let gid = drag.gesture_id.clone();
        self.dispatch(
            key,
            orientation,
            move |n| ControlInput::Commit {
                gesture_id: gid,
                value: Some(ValueInput::Normalized(n)),
                modifiers: None,
                seq: None,
            },
            position,
            cx,
        );
    }

    /// Frame indices (`u64`/`usize`) and sample amplitudes (`f64`)
    /// narrow to `f32` pixel coordinates — sub-pixel error at extreme
    /// zoom-out is intentional; bin semantics are never consumed here.
    #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    fn waveform_element(&mut self, spec: &WaveformSpec) -> impl IntoElement {
        let palette = self.palette.clone();
        let channels = spec.channel_bins.clone();
        let viewport: Range<u64> = spec.viewport.clone();
        let channel_count = channels.len().max(1);
        let paint = canvas(
            self.record_bounds(spec.key.clone()),
            move |bounds, (), window, _cx| {
                let span = (viewport.end - viewport.start).max(1) as f32;
                let origin = viewport.start as f32;
                let ch_h = bounds.size.height / channel_count as f32;
                window.paint_quad(fill(bounds, palette.surface_bg));
                // Issue #461: spec-proportional quads share one layer
                // order instead of paying a `BoundsTree::insert` each.
                window.paint_layer(|window| {
                    for (ci, bins) in channels.iter().enumerate() {
                        let top = bounds.origin.y + ch_h * ci as f32;
                        // baseline
                        let base_y = top + ch_h * 0.5;
                        window.paint_quad(fill(
                            Bounds::new(
                                point(bounds.origin.x, base_y),
                                size(bounds.size.width, px(1.0)),
                            ),
                            palette.viz_baseline,
                        ));
                        for bin in bins {
                            if !waveform_bin_drawn(bin) {
                                continue; // gap — draw nothing
                            }
                            let x0 = bounds.origin.x
                                + ((bin.start as f32 - origin) / span) * bounds.size.width;
                            let x1 = bounds.origin.x
                                + ((bin.end as f32 - origin) / span) * bounds.size.width;
                            let w = (x1 - x0).max(px(1.0));
                            // min..max mapped [-1,1] → channel band.
                            let y_min = top + (1.0 - (bin.max as f32 * 0.5 + 0.5)) * ch_h;
                            let y_max = top + (1.0 - (bin.min as f32 * 0.5 + 0.5)) * ch_h;
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(x0, y_min),
                                    size(w, (y_max - y_min).max(px(1.0))),
                                ),
                                palette.viz_waveform,
                            ));
                            if bin.rms.is_finite() {
                                let half = (bin.rms as f32 * 0.5) * ch_h;
                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(x0, base_y - half),
                                        size(w, (half * 2.0).max(px(1.0))),
                                    ),
                                    palette.viz_waveform_rms,
                                ));
                            }
                        }
                    }
                });
            },
        );
        accessibility::component(
            viz_slot(paint),
            &spec.key,
            &spec.a11y,
            gpui::Role::Image,
            None,
        )
    }

    /// Level bars per channel band. Peaks grow from the band floor and
    /// the RMS overlay sits inside them; gap bins draw nothing.
    #[allow(clippy::cast_precision_loss)]
    fn meter_element(&self, spec: &MeterSpec) -> impl IntoElement {
        let palette = self.palette.clone();
        let channel_count = spec.channel_levels.len().max(1);
        let bars = meter_bar_plan(spec);
        let paint = canvas(
            self.record_bounds(spec.key.clone()),
            move |bounds, (), window, _cx| {
                window.paint_quad(fill(bounds, palette.surface_bg));
                let ch_h = bounds.size.height / channel_count as f32;
                // Issue #461: spec-proportional quads share one layer
                // order instead of paying a `BoundsTree::insert` each.
                window.paint_layer(|window| {
                    for bar in &bars {
                        let floor = bounds.origin.y + ch_h * (bar.channel + 1) as f32;
                        let x0 = bounds.origin.x + bounds.size.width * bar.x0;
                        let w = bounds.size.width * (bar.x1 - bar.x0);
                        let peak_h = ch_h * bar.peak;
                        window.paint_quad(fill(
                            Bounds::new(point(x0, floor - peak_h), size(w, peak_h)),
                            palette.viz_waveform,
                        ));
                        if let Some(rms) = bar.rms {
                            let rms_h = ch_h * rms;
                            window.paint_quad(fill(
                                Bounds::new(point(x0, floor - rms_h), size(w, rms_h)),
                                palette.viz_waveform_rms,
                            ));
                        }
                    }
                });
            },
        );
        accessibility::component(
            viz_slot(paint),
            &spec.key,
            &spec.a11y,
            gpui::Role::Image,
            None,
        )
    }

    /// Tick marks along a baseline with labels above each mark. Major
    /// ticks span the full height; minor ticks span half of it.
    ///
    /// Issue #461 follow-up: labels paint as shaped glyphs inside the
    /// canvas instead of one `div` per tick. Each label `div`'s text
    /// line paid its own `paint_layer` → `BoundsTree::insert`, and
    /// overlapping label bounds made the inserts scan wide subtrees —
    /// O(n²) at the 1,024-tick contract ceiling (~0.8 s/repaint,
    /// debug). Shaping still goes through gpui's `WindowTextSystem`
    /// line-layout cache, so identical labels across frames stay
    /// cache hits.
    fn time_axis_element(&self, spec: &TimeAxisSpec) -> impl IntoElement {
        let palette = self.palette.clone();
        let marks = Rc::new(axis_mark_plan(spec));
        let key = spec.key.clone();
        let bounds_store = self.bounds.clone();
        let prepaint_marks = Rc::clone(&marks);
        let prepaint_palette = palette.clone();
        let paint = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, _cx: &mut App| {
                // Same record as `record_bounds`: pointer mapping and
                // the drawn-size audit read the canvas bounds.
                bounds_store.borrow_mut().record(&key, bounds);
                #[cfg(feature = "gpui-test")]
                bounds_store
                    .borrow_mut()
                    .record_clip(&key, bounds.intersect(&window.content_mask().bounds));
                shape_axis_labels(bounds, &prepaint_marks, &prepaint_palette, window)
            },
            move |bounds, labels, window, _cx| {
                // Issue #461: spec-proportional quads share one layer
                // order instead of paying a `BoundsTree::insert` each.
                window.paint_layer(|window| {
                    for m in &*marks {
                        let h = if m.major {
                            bounds.size.height
                        } else {
                            bounds.size.height * 0.5
                        };
                        let x = bounds.origin.x + bounds.size.width * m.x;
                        let top = bounds.origin.y + bounds.size.height - h;
                        window.paint_quad(fill(
                            Bounds::new(point(x, top), size(px(1.0), h)),
                            palette.viz_baseline,
                        ));
                    }
                });
                // Labels share one layer whose bounds cover exactly the
                // label ink — the region the per-line layers of the
                // old label `div`s covered — so draw order against
                // sibling elements is preserved.
                if labels.ink.is_some() {
                    window.paint_layer(|window| {
                        for label in &labels.items {
                            let mut line_origin = label.origin;
                            for line in &label.lines {
                                paint_axis_label_line(
                                    line_origin,
                                    labels.line_height,
                                    &line.unwrapped_layout,
                                    palette.text_dim,
                                    window,
                                );
                                line_origin.y += line.size(labels.line_height).height;
                            }
                        }
                    });
                }
            },
        )
        .size_full();
        accessibility::component(div(), &spec.key, &spec.a11y, gpui::Role::Image, None)
            .relative()
            .w_full()
            .h(px(24.0))
            .flex_shrink_0()
            .child(paint)
    }

    /// Static label text in the primary text color.
    fn label_element(&self, spec: &LabelSpec) -> impl IntoElement {
        accessibility::component(
            div(),
            &spec.key,
            &spec.a11y,
            gpui::Role::Label,
            Some(&spec.text),
        )
        .text_color(self.palette.text_primary)
        .child(spec.text.clone())
    }

    /// Measures an element whose renderer is a `div` tree rather than a
    /// paint canvas. The wrapper adds no padding, border, size constraint,
    /// or event handling, so its layout box is the child component's layout
    /// box; the transparent prepaint canvas only observes that box.
    fn measured_element(&self, key: ComponentKey, element: gpui::AnyElement) -> gpui::AnyElement {
        let measure = canvas(self.record_bounds(key), |_, (), _, _| {})
            .absolute()
            .size_full();
        div()
            .relative()
            .child(measure)
            .child(element)
            .into_any_element()
    }

    fn measured_table_element(
        &mut self,
        spec: &TableSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let key = spec.key.clone();
        let element = self.table_element(spec, window, cx).into_any_element();
        self.measured_element(key, element)
    }

    fn measured_button_element(
        &mut self,
        spec: &ButtonSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let key = spec.key.clone();
        let element = self.button_element(spec, window, cx).into_any_element();
        self.measured_element(key, element)
    }

    fn input_editor_mut(&mut self, window: &Window) -> Option<&mut InputEditor> {
        self.inputs
            .values_mut()
            .find(|editor| editor.focus.is_focused(window))
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn focused_input_key(&self, window: &Window) -> Option<ComponentKey> {
        self.inputs
            .iter()
            .find(|(_, editor)| editor.focus.is_focused(window))
            .map(|(key, _)| key.clone())
    }

    #[cfg(feature = "real-scenario")]
    pub(crate) fn input_state(&self, key: &ComponentKey) -> Option<(String, Option<String>)> {
        let editor = self.inputs.get(key)?;
        Some((editor.text.clone(), editor.validation_error.clone()))
    }

    #[cfg(feature = "gpui-test")]
    pub(crate) fn drawn_plans(&self) -> Vec<(ComponentKey, DrawPlan)> {
        drawn_plans(&self.host, &self.inputs)
    }

    fn input_key_down(&mut self, key: &ComponentKey, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(editor) = self.inputs.get_mut(key) else {
            return;
        };
        let stroke = &event.keystroke;
        let modifiers = stroke.modifiers;
        match stroke.key.as_str() {
            "enter" if modifiers.number_of_modifiers() == 0 && editor.marked_start.is_none() => {
                cx.stop_propagation();
                if !event.is_held {
                    let generation = self.host.generation();
                    editor.validation_error = self
                        .host
                        .submit_input(generation, key, &editor.text)
                        .err()
                        .map(|error| match error {
                            ViewError::InvalidInput { detail, .. } => detail,
                            other => other.to_string(),
                        });
                    self.flush_events(cx);
                }
            }
            "backspace"
                if modifiers.number_of_modifiers() == 0 && editor.marked_start.is_none() =>
            {
                cx.stop_propagation();
                if editor.text.pop().is_some() {
                    editor.validation_error = None;
                    cx.notify();
                }
            }
            "v" if modifiers.number_of_modifiers() == 1
                && (if cfg!(target_os = "macos") {
                    modifiers.platform
                } else {
                    modifiers.control
                })
                && editor.marked_start.is_none() =>
            {
                cx.stop_propagation();
                if let Some(text) = cx
                    .read_clipboard(gpui::ClipboardKind::Standard)
                    .and_then(|item| item.text())
                {
                    editor.replace_suffix(None, &text, false);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn input_element(
        &mut self,
        spec: &InputSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = spec.key.clone();
        let editor = self.inputs.entry(key.clone()).or_insert_with(|| {
            let focus = cx.focus_handle().tab_stop(true);
            let key = key.clone();
            let blur = cx.on_blur(&focus, window, move |view, _, cx| {
                if view
                    .inputs
                    .get_mut(&key)
                    .is_some_and(InputEditor::cancel_composition)
                {
                    cx.notify();
                }
            });
            InputEditor {
                focus,
                text: String::new(),
                marked_start: None,
                validation_error: None,
                _blur: blur,
            }
        });
        let focus = editor.focus.clone();
        let plan = input_plan(spec, Some(editor));
        let record = self.record_bounds(key.clone());
        let entity = cx.entity();
        let input_focus = focus.clone();
        let input_layer = canvas(record, move |bounds, (), window, cx| {
            window.handle_input(&input_focus, ElementInputHandler::new(bounds, entity), cx);
        })
        .absolute()
        .size_full();
        let palette = &self.palette;
        let (accent, error_color) = (palette.accent, palette.error);
        let error = plan.error.is_some();
        let caret_focus = focus.clone();
        let caret = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                if caret_focus.is_focused(window) {
                    window.paint_quad(fill(bounds, accent));
                }
            },
        )
        .w(px(1.0))
        .h(px(14.0))
        .flex_shrink_0();
        let field = accessibility::input(spec, &key, &plan.text, cx)
            .relative()
            .flex()
            .items_center()
            .gap(px(1.0))
            .min_h(px(24.0))
            .px(px(palette.space_sm))
            .overflow_hidden()
            .whitespace_nowrap()
            .bg(palette.surface_raised)
            .border_1()
            .border_color(if error { error_color } else { palette.border })
            .track_focus(&focus)
            .focus(move |style| style.border_color(if error { error_color } else { accent }))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&focus, cx);
            })
            .on_key_down(cx.listener(move |this, event, _, cx| {
                this.input_key_down(&key, event, cx);
            }))
            .child(input_layer)
            .child(plan.text)
            .child(caret);
        div()
            .flex()
            .flex_col()
            .gap(px(palette.space_sm))
            .px(px(palette.space_md))
            .py(px(palette.space_sm))
            .child(plan.label)
            .child(field)
            .children(
                plan.error
                    .map(|error| div().text_color(error_color).child(error)),
            )
    }

    /// Intensity cells per time column and frequency row. Gap cells
    /// draw nothing; intensity is composited into an opaque cell
    /// colour (see [`spectrogram_cell_color`]).
    fn spectrogram_element(&self, spec: &SpectrogramSpec) -> impl IntoElement {
        let palette = self.palette.clone();
        let cells = spectrogram_cell_plan(spec);
        let paint = canvas(
            self.record_bounds(spec.key.clone()),
            move |bounds, (), window, _cx| {
                window.paint_quad(fill(bounds, palette.surface_bg));
                // Issue #461: spec-proportional quads share one layer
                // order instead of paying a `BoundsTree::insert` each.
                window.paint_layer(|window| {
                    for cell in &cells {
                        let x0 = bounds.origin.x + bounds.size.width * cell.x0;
                        let y0 = bounds.origin.y + bounds.size.height * cell.y0;
                        let w = bounds.size.width * (cell.x1 - cell.x0);
                        let h = bounds.size.height * (cell.y1 - cell.y0);
                        window.paint_quad(fill(
                            Bounds::new(point(x0, y0), size(w.max(px(1.0)), h.max(px(1.0)))),
                            spectrogram_cell_color(
                                palette.viz_waveform,
                                palette.surface_bg,
                                cell.intensity,
                            ),
                        ));
                    }
                });
            },
        );
        accessibility::component(
            viz_slot(paint),
            &spec.key,
            &spec.a11y,
            gpui::Role::Image,
            None,
        )
    }

    fn split_element(
        &mut self,
        s: &SplitSpec,
        binding: Option<&ruviform_ui::view::DockSplitterSpec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let horizontal = s.axis == ruviform_ui::Axis::Horizontal;
        let el = div().size_full().flex().overflow_hidden();
        let mut el = if horizontal {
            el.flex_row()
        } else {
            el.flex_col()
        };
        for (i, child) in s.children.iter().enumerate() {
            // ViewHost validates before render. Keep any malformed or
            // unrepresentable spec out of the element tree.
            let Some(fraction) = s.fraction(i) else { break };
            #[expect(clippy::cast_possible_truncation)]
            let extent = gpui::relative(fraction as f32);
            let pane = div()
                .flex_none()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .debug_selector(|| format!("{}-pane-{i}", s.key));
            let pane = if horizontal {
                pane.w(extent).h_full()
            } else {
                pane.w_full().h(extent)
            };
            el = el.child(pane.child(self.element_for(child, window, cx)));
        }
        if let Some(binding) = binding {
            el = self.add_splitter(el, s, binding, cx);
        }
        accessibility::component(el, &s.key, &s.a11y, gpui::Role::Group, None).into_any_element()
    }

    fn tabs_element(
        &mut self,
        t: &ruviform_ui::view::TabsSpec,
        drag: Option<&ruviform_ui::dock::DockTabDragSpec>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let draggable = drag.is_some();
        let active = displayed_tab(&self.host, &t.key, t.active);
        let mut header = div()
            .flex()
            .flex_row()
            .bg(self.palette.surface_raised)
            .border_b_1()
            .border_color(self.palette.border);
        let focus = t.selection.is_some().then(|| self.tab_focus(&t.key, cx));
        if let Some(focus) = &focus {
            let (key, spec_active, len) = (t.key.clone(), t.active, t.tabs.len());
            let accent = self.palette.accent;
            header = header
                .track_focus(focus)
                .tab_stop(true)
                .focus(|s| s.border_1().border_color(accent))
                .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _w, cx| {
                    if ev.keystroke.modifiers.number_of_modifiers() > 0 {
                        return;
                    }
                    let current = displayed_tab(&this.host, &key, spec_active);
                    if let Some(next) = tab_key_target(&ev.keystroke.key, current, len) {
                        cx.stop_propagation();
                        this.select_tab(&key, next, cx);
                    }
                }));
        }
        for (i, tab) in t.tabs.iter().enumerate() {
            let mut tab_el = div()
                .id(tab.key.0.clone())
                .accessibility_id(tab.key.0.clone())
                .role(gpui::Role::Tab)
                .aria_label(tab.title.clone())
                .aria_selected(i == active)
                .px(px(self.palette.space_md))
                .py(px(self.palette.space_sm))
                .text_color(if i == active {
                    self.palette.text_primary
                } else {
                    self.palette.text_dim
                })
                .child(tab.title.clone());
            if i == active {
                tab_el = tab_el.border_b_2().border_color(self.palette.accent);
            }
            tab_el = tab_el.debug_selector(|| format!("{}-tab-{i}", t.key));
            if let Some(focus) = &focus {
                let (key, focus) = (t.key.clone(), focus.clone());
                tab_el = tab_el.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        window.focus(&focus, cx);
                        if draggable {
                            this.press_dock_tab(&key, i, ev, window, cx);
                        } else {
                            this.select_tab(&key, i, cx);
                        }
                    }),
                );
                let entity = cx.entity().downgrade();
                let action_key = t.key.clone();
                tab_el = tab_el.on_a11y_action(gpui::AccessibleAction::Click, move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| this.select_tab(&action_key, i, cx));
                });
            }
            header = header.child(tab_el);
        }
        if let Some(drag) = drag {
            let child = self.element_for(&t.tabs[active].child, window, cx);
            return self
                .tab_drag
                .measure(t, drag, header, child)
                .into_any_element();
        }
        let header = accessibility::component(header, &t.key, &t.a11y, gpui::Role::TabList, None);
        let mut body = div().size_full().flex().flex_col().child(header);
        if let Some(tab) = t.tabs.get(active) {
            body = body.child(self.element_for(&tab.child, window, cx));
        }
        body.into_any_element()
    }

    fn element_for(
        &mut self,
        spec: &ComponentSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        // Presence in the active tree only: targetability and the enabled
        // bit are host authority primed at the frame boundary, so hidden
        // components keep truthful state and rendered ones only add their
        // presence bit here.
        self.bounds.borrow_mut().note_rendered(spec.key());
        match spec {
            ComponentSpec::Panel(p) => {
                let mut el = accessibility::component(
                    div(),
                    &p.key,
                    &p.a11y,
                    gpui::Role::Group,
                    p.title.as_deref(),
                )
                .size_full()
                .flex()
                .flex_col()
                .bg(self.palette.surface_bg)
                .text_color(self.palette.text_primary);
                for child in &p.children {
                    el = el.child(self.element_for(child, window, cx));
                }
                el.into_any_element()
            }
            ComponentSpec::Split(s) => self.split_element(s, None, window, cx),
            ComponentSpec::DockSplit { split, splitter } => {
                self.split_element(split, Some(splitter), window, cx)
            }
            ComponentSpec::Tabs(t) => self.tabs_element(t, None, window, cx),
            ComponentSpec::DockTabs { tabs, drag } => {
                self.tabs_element(tabs, Some(drag), window, cx)
            }
            ComponentSpec::Fader(c) | ComponentSpec::Knob(c) => {
                grow_slot(self.control_element(c, false, cx)).into_any_element()
            }
            ComponentSpec::Toggle(c) => self.toggle_element(c, cx).into_any_element(),
            ComponentSpec::Seek(c) => div()
                .flex()
                .w_full()
                .child(self.control_element(c, true, cx))
                .into_any_element(),
            ComponentSpec::Waveform(w) => self.waveform_element(w).into_any_element(),
            ComponentSpec::Meter(m) => self.meter_element(m).into_any_element(),
            ComponentSpec::TimeAxis(t) => self.time_axis_element(t).into_any_element(),
            ComponentSpec::Label(l) => self.label_element(l).into_any_element(),
            ComponentSpec::Table(t) => self.measured_table_element(t, window, cx),
            ComponentSpec::Button(b) => self.measured_button_element(b, window, cx),
            ComponentSpec::Input(i) => self.input_element(i, window, cx).into_any_element(),
            ComponentSpec::TextArea(i) => self.area_element(i, window, cx).into_any_element(),
            ComponentSpec::Spectrogram(s) => self.spectrogram_element(s).into_any_element(),
            ComponentSpec::ImageSlot(s) => {
                let mut el = div().overflow_hidden();
                el = match s.size {
                    Some([w, h]) => el
                        .w(px(f32::from(w.get())))
                        .h(px(f32::from(h.get())))
                        .flex_none(),
                    None => el.size_full(),
                };
                if let Some(image) = self.images.get(&s.key).and_then(|slot| {
                    let slot = slot.borrow();
                    if slot.matches(&self.host) {
                        slot.current()
                    } else {
                        None
                    }
                }) {
                    el = el.child(crate::gpui_driver::mounted_image::element(image, s.fit));
                }
                accessibility::component(el, &s.key, &s.a11y, gpui::Role::Image, None)
                    .into_any_element()
            }
            ComponentSpec::NativeSlot(n) => self.native_slot_element(n),
            other => div()
                .child(format!("unsupported component: {}", other.kind()))
                .into_any_element(),
        }
    }

    /// A region a native child surface draws into. When `key` is
    /// bound (`GpuiDriver::bind_native_slot`) the canvas prepaint
    /// hook projects the laid-out bounds + content-mask clip onto
    /// the slot and registers it `placeable` for the frame;
    /// unbound components render the placeholder only.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "min_size logical extents stay far below f32 range"
    )]
    fn native_slot_element(&mut self, spec: &NativeSlotSpec) -> gpui::AnyElement {
        let bound = self
            .slots
            .as_ref()
            .and_then(|p| p.borrow().mount.bindings.borrow().get(&spec.key).copied());
        let mut el = div()
            .flex_grow(1.0)
            .border_1()
            .border_color(self.palette.border)
            .bg(self.palette.surface_raised);
        if let Some([w, h]) = spec.min_size {
            el = el.min_w(px(w as f32)).min_h(px(h as f32));
        }
        let el = accessibility::component(el, &spec.key, &spec.a11y, gpui::Role::Group, None);
        let Some(proj) = self.slots.clone() else {
            return el.into_any_element();
        };
        let Some(slot) = bound else {
            return el
                .child(format!("native slot {}", spec.key.0))
                .into_any_element();
        };
        proj.borrow_mut().placeable.insert(slot);
        let fill_color = self.palette.control_track;
        let record = self.record_bounds(spec.key.clone());
        let projection = canvas(
            move |bounds, window, cx| {
                record(bounds, window, cx);
                project_slot_frame(&proj, slot, bounds, window);
            },
            move |bounds, (), window, _cx| {
                // Placeholder under the native surface — visible only
                // where the native child does not cover the region.
                window.paint_quad(fill(bounds, fill_color));
            },
        )
        .size_full();
        el.child(projection).into_any_element()
    }

    /// Suppresses bound slots that were not painted this frame —
    /// inactive-tab children, removed components, and dropped
    /// bindings all count as "not painted". Bound slots stay in the
    /// dedupe ledger (re-activation re-projects them); unbound ones
    /// are hidden once then dropped from it.
    fn suppress_unpainted_slots(&mut self) {
        let Some(proj) = &self.slots else { return };
        let mut proj = proj.borrow_mut();
        let bound: HashSet<SurfaceSlotId> =
            proj.mount.bindings.borrow().values().copied().collect();
        let suppressed: Vec<SurfaceSlotId> = bound
            .iter()
            .copied()
            .chain(proj.applied.keys().copied())
            .collect::<HashSet<_>>()
            .into_iter()
            .filter(|s| !proj.placeable.contains(s))
            .collect();
        for slot in suppressed {
            let hidden = proj
                .applied
                .get(&slot)
                .is_some_and(|a| a.visibility == Some(SlotVisibility::Hidden));
            if !hidden {
                push_slot_op(
                    &mut proj,
                    slot,
                    "visibility",
                    |adapter| adapter.set_visibility(slot, SlotVisibility::Hidden),
                    |a| a.visibility = Some(SlotVisibility::Hidden),
                );
            }
            if bound.contains(&slot) {
                continue;
            }
            // Forgetting an unbound slot must leave the port at the
            // fresh-ledger invariant — hidden AND unclipped — or a
            // rebound slot's `clip: None` ledger would vacuously
            // satisfy a `None` request while the port still clips to
            // a stale rect.
            if proj.applied.get(&slot).is_some_and(|a| a.clip.is_some()) {
                push_slot_op(
                    &mut proj,
                    slot,
                    "clip",
                    |adapter| adapter.set_clip(slot, None),
                    |a| a.clip = None,
                );
            }
            let forgotten = proj
                .applied
                .get(&slot)
                .is_some_and(|a| a.visibility == Some(SlotVisibility::Hidden) && a.clip.is_none());
            if forgotten {
                proj.applied.remove(&slot);
            }
        }
    }
}

// Preserve Ruviform's text metrics now that GPUI enables DirectWrite kerning by default.
#[cfg(windows)]
fn windows_font_features(features: gpui::FontFeatures) -> gpui::FontFeatures {
    const KERN: gpui::FontFeatureTag = gpui::FontFeatureTag::expect_valid(*b"kern");
    let tags = features.tag_value_list();
    if tags.iter().any(|(tag, _)| *tag == KERN) {
        return features;
    }
    gpui::FontFeatures::new(tags.iter().copied().chain([(KERN, 0)]))
}

impl Render for RvfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(spacing) = self.spacing {
            spacing.apply(&mut self.palette, f64::from(window.scale_factor()));
        }
        // Flush any residual pre-Ready backlog before the first paint.
        // Ready events are delivered in the driver App turn.
        self.drain_inbox();
        self.reconcile_areas();
        // Painted-bounds frame boundary: entries for components absent
        // from this active render tree become Hidden rather than serving
        // stale geometry. The registry still covers inactive tab children
        // because they remain mounted in the host spec.
        let registry = painted_bounds_registry(&self.host);
        self.bounds.borrow_mut().begin_frame(&registry);
        self.tab_drag.begin_frame(window);
        #[cfg(feature = "gpui-test")]
        self.clear_splitter_bounds();
        // Slot projection frame boundary: `placeable` is repopulated
        // as `element_for` builds bound `NativeSlot` elements; slots
        // absent from the set after the tree is built are suppressed.
        if let Some(proj) = &self.slots {
            proj.borrow_mut().placeable.clear();
        }
        // Commit any drag still in flight when the pointer is released
        // anywhere in the window (window-wide mouse-up continuation).
        let root = div()
            .size_full()
            .relative()
            .child(Self::capture_loss_observer(cx))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, _w, _cx| {
                    if let Some(close) = &this.outside_host_popups {
                        close();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseUpEvent, _w, cx| {
                    let keys: Vec<ComponentKey> = this.drags.keys().cloned().collect();
                    for key in keys {
                        let orientation = this
                            .host
                            .spec()
                            .and_then(|s| find_control(&s.root, &key))
                            .map_or(Orientation::Horizontal, |c| c.orientation);
                        this.end_drag(&key, orientation, ev.position, cx);
                    }
                }),
            );
        #[cfg(windows)]
        let root = root.font_features(windows_font_features(window.text_style().font_features));
        let root = match &self.body {
            Some(body) => body.apply(root, window),
            None => root,
        };
        // Hidden tabs and tables that lost selection or their last row
        // must not retain a focus handle or a stale cursor.
        for area in self.areas.values_mut() {
            area.visible = false;
        }
        for state in self.actions.values_mut() {
            state.visible = false;
        }
        let tree = match self.host.spec().map(|s| s.root.clone()) {
            Some(spec) => root.child(self.element_for(&spec, window, cx)),
            None => root,
        };
        self.areas.retain(|_, area| area.visible);
        self.actions.retain(|_, state| state.visible);
        self.finish_splitter_frame(window);
        self.suppress_unpainted_slots();
        self.tab_overlay(tree, window, cx)
    }
}

impl EntityInputHandler for RvfView {
    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.focused_area(window).is_some() {
            return self.area_selection(window);
        }
        let end = self.input_editor_mut(window)?.text.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.focused_area(window).is_some() {
            return self.area_mark(window);
        }
        self.inputs
            .values()
            .find(|editor| editor.focus.is_focused(window))?
            .marked_range()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.focused_area(window).is_some() {
            let value = self.area_text(window, range.clone())?;
            *adjusted_range = Some(range);
            return Some(value);
        }
        let text: Vec<u16> = self.input_editor_mut(window)?.text.encode_utf16().collect();
        let result = String::from_utf16(text.get(range.clone())?).ok()?;
        *adjusted_range = Some(range);
        Some(result)
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_area(window).is_some() {
            self.area_replace(window, range, text, false, None, cx);
            return;
        }
        if self
            .input_editor_mut(window)
            .is_some_and(|editor| editor.replace_suffix(range, text, false))
        {
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.focused_area(window).is_some() {
            self.area_replace(window, range, text, true, new_selected_range, cx);
            return;
        }
        if self
            .input_editor_mut(window)
            .is_some_and(|editor| editor.replace_suffix(range, text, true))
        {
            cx.notify();
        }
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focused_area(window).is_some() {
            self.area_unmark(window, cx);
            return;
        }
        if let Some(editor) = self.input_editor_mut(window) {
            editor.marked_start = None;
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.focused_area(window).is_some() {
            return self.area_bounds(window, range_utf16);
        }
        self.input_editor_mut(window).map(|_| element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.area_index(window, point)
    }
}

pub(crate) fn find_control<'a>(
    spec: &'a ComponentSpec,
    key: &ComponentKey,
) -> Option<&'a ControlSpec> {
    match spec {
        ComponentSpec::Panel(p) => p.children.iter().find_map(|c| find_control(c, key)),
        ComponentSpec::Split(p) | ComponentSpec::DockSplit { split: p, .. } => {
            p.children.iter().find_map(|c| find_control(c, key))
        }
        ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
            t.tabs.iter().find_map(|tab| find_control(&tab.child, key))
        }
        ComponentSpec::Fader(c)
        | ComponentSpec::Seek(c)
        | ComponentSpec::Knob(c)
        | ComponentSpec::Toggle(c)
            if c.key == *key =>
        {
            Some(c)
        }
        _ => None,
    }
}

/// Fraction of `viewport` at which `at` falls (`0.0` = start, `1.0` =
/// end). The common layer validates `end >= start`; a zero-length
/// viewport counts as one frame wide so the division stays finite.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn viewport_fraction(at: f64, viewport: &Range<u64>) -> f32 {
    let span = (viewport.end - viewport.start).max(1) as f64;
    ((at - viewport.start as f64) / span) as f32
}

/// One drawn Meter bar: a normalized x span inside the viewport, its
/// channel band, and `[0, 1]` peak/RMS heights (amplitudes clamped).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MeterBarPlan {
    pub(crate) channel: usize,
    pub(crate) x0: f32,
    pub(crate) x1: f32,
    pub(crate) peak: f32,
    pub(crate) rms: Option<f32>,
}

/// Bars to draw for a Meter spec. A gap bin (`count == 0` or a
/// non-finite peak), an empty or inverted bin, and a bin fully outside
/// the viewport draw nothing; a non-finite RMS draws the peak alone.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn meter_bar_plan(spec: &MeterSpec) -> Vec<MeterBarPlan> {
    spec.channel_levels
        .iter()
        .enumerate()
        .flat_map(|(channel, bins)| {
            bins.iter().filter_map(move |bin| {
                if bin.count == 0 || !bin.peak.is_finite() {
                    return None;
                }
                let f0 = viewport_fraction(bin.start as f64, &spec.viewport);
                let f1 = viewport_fraction(bin.end as f64, &spec.viewport);
                if f1 <= f0 || f1 <= 0.0 || f0 >= 1.0 {
                    return None;
                }
                Some(MeterBarPlan {
                    channel,
                    x0: f0.max(0.0),
                    x1: f1.min(1.0),
                    peak: bin.peak.clamp(0.0, 1.0) as f32,
                    rms: bin.rms.is_finite().then(|| bin.rms.clamp(0.0, 1.0) as f32),
                })
            })
        })
        .collect()
}

/// One drawn time-axis tick: normalized x inside the viewport and its
/// weight and label.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AxisMarkPlan {
    pub(crate) x: f32,
    pub(crate) major: bool,
    pub(crate) label: String,
}

/// Ticks to draw for a `TimeAxis` spec. Ticks outside the viewport are
/// culled — the payload keeps them, the renderer does not draw them.
fn axis_mark_plan(spec: &TimeAxisSpec) -> Vec<AxisMarkPlan> {
    spec.ticks
        .iter()
        .filter_map(|tick| {
            let x = viewport_fraction(tick.at, &spec.viewport);
            (0.0..=1.0).contains(&x).then(|| AxisMarkPlan {
                x,
                major: tick.major,
                label: tick.label.clone(),
            })
        })
        .collect()
}

/// Shaped label lines for one drawn `TimeAxis` mark, produced by the
/// canvas prepaint (text shaping needs `Window` access).
struct AxisLabelLines {
    /// Top-left of the label's first line — the same spot the
    /// absolutely-positioned label `div` occupied (`left: m.x`,
    /// `top: space_sm` inside the axis box).
    origin: Point<Pixels>,
    /// Shaped lines in paint order; `\n` inside a label splits into
    /// several, stacked by `line_height` like `TextLayout::paint`.
    lines: Vec<WrappedLine>,
}

/// Paint payload for `time_axis_element` labels, built during canvas
/// prepaint and consumed by the paint callback.
struct AxisLabelPaint {
    /// One entry per drawn mark, in mark order.
    items: Vec<AxisLabelLines>,
    /// Union of every label line's bounds — the `paint_layer` bounds
    /// covering exactly the label ink, matching the region the old
    /// per-line label layers covered.
    ink: Option<Bounds<Pixels>>,
    /// Shared line height (all labels use one text style).
    line_height: Pixels,
}

/// Canvas prepaint for `time_axis_element`: shapes every drawn mark's
/// label through `WindowTextSystem::shape_text` — the same entry the
/// `div` text elements used — with the style the label `div`s resolved
/// to (`window.text_style()` refined by the dim text color, exactly
/// what `.text_color(palette.text_dim)` did). Returns the paint
/// payload for the paint phase.
fn shape_axis_labels(
    bounds: Bounds<Pixels>,
    marks: &[AxisMarkPlan],
    palette: &ViewPalette,
    window: &Window,
) -> AxisLabelPaint {
    let mut style = window.text_style();
    style.color = palette.text_dim;
    let rem_size = window.rem_size();
    let font_size = style.font_size.to_pixels(rem_size);
    let line_height = style.line_height.to_pixels(font_size.into(), rem_size);
    let mut ink: Option<Bounds<Pixels>> = None;
    let mut items = Vec::with_capacity(marks.len());
    for mark in marks {
        let origin = point(
            bounds.origin.x + bounds.size.width * mark.x,
            bounds.origin.y + px(palette.space_sm),
        );
        let text = SharedString::from(mark.label.clone());
        let runs = [style.to_run(text.len())];
        let lines = window
            .text_system()
            .shape_text(text, font_size, &runs, None, None)
            .unwrap_or_default()
            .into_iter()
            .collect::<Vec<_>>();
        let mut line_origin = origin;
        for line in &lines {
            // `shape_text` was called without a wrap width, so no line
            // carries wrap boundaries — `paint_axis_label_line`
            // replicates only the unwrapped glyph placement.
            debug_assert_eq!(line.wrap_boundaries(), &[]);
            let line_bounds = Bounds::new(line_origin, line.size(line_height));
            ink = Some(ink.map_or(line_bounds, |u| u.union(&line_bounds)));
            line_origin.y += line.size(line_height).height;
        }
        items.push(AxisLabelLines { origin, lines });
    }
    AxisLabelPaint {
        items,
        ink,
        line_height,
    }
}

/// Paints one shaped label line's glyphs with `origin` as the line's
/// top-left, replicating gpui's `paint_line` glyph placement for the
/// single-style, left-aligned, unwrapped case — but emitting every
/// glyph into the caller's already-open `paint_layer` instead of
/// paying a `BoundsTree::insert` per text line.
fn paint_axis_label_line(
    origin: Point<Pixels>,
    line_height: Pixels,
    layout: &LineLayout,
    color: Hsla,
    window: &mut Window,
) {
    let padding_top = (line_height - layout.ascent - layout.descent) / 2.;
    let baseline_offset = point(px(0.), padding_top + layout.ascent);
    let mut glyph_origin = origin;
    let mut prev_glyph_position = Point::default();
    let content_mask = window.content_mask();
    for run in &layout.runs {
        let max_glyph_size = window
            .text_system()
            .bounding_box(run.font_id, layout.font_size)
            .size;
        for glyph in &run.glyphs {
            glyph_origin.x += glyph.position.x - prev_glyph_position.x;
            prev_glyph_position = glyph.position;
            if Bounds::new(glyph_origin, max_glyph_size).intersects(&content_mask.bounds) {
                let paint_origin = glyph_origin + baseline_offset;
                if glyph.is_emoji {
                    let _ =
                        window.paint_emoji(paint_origin, run.font_id, glyph.id, layout.font_size);
                } else {
                    let _ = window.paint_glyph(
                        paint_origin,
                        run.font_id,
                        glyph.id,
                        layout.font_size,
                        color,
                    );
                }
            }
        }
    }
}

/// Drawn Table grid: header titles and data rows as display text, in
/// declared order. `None` is a missing cell (drawn empty, position kept).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TablePlan {
    pub(crate) header: Vec<String>,
    pub(crate) rows: Vec<Vec<Option<String>>>,
}

fn table_plan(spec: &TableSpec) -> TablePlan {
    TablePlan {
        header: spec.columns.clone(),
        rows: spec
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.as_ref().map(CellValue::to_string))
                    .collect()
            })
            .collect(),
    }
}

/// One drawn spectrogram cell: normalized x span inside the viewport,
/// top-down normalized y span (row 0 = lowest Hz sits at the bottom),
/// and intensity in `[0, 1]`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpectrogramCellPlan {
    pub(crate) x0: f32,
    pub(crate) x1: f32,
    pub(crate) y0: f32,
    pub(crate) y1: f32,
    pub(crate) intensity: f32,
}

/// Cells to draw for a `Spectrogram` spec. A gap column (`count == 0`)
/// and a non-finite magnitude draw nothing; a column fully outside the
/// viewport is culled; magnitudes map linearly onto the declared
/// `magnitude_range` and clamp to `[0, 1]`.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn spectrogram_cell_plan(spec: &SpectrogramSpec) -> Vec<SpectrogramCellPlan> {
    let rows = spec.rows.max(1) as f32;
    let lo = spec.magnitude_range.start;
    let span = spec.magnitude_range.end - lo;
    let mut cells = Vec::new();
    for column in &spec.columns {
        let f0 = viewport_fraction(column.start as f64, &spec.viewport);
        let f1 = viewport_fraction(column.end as f64, &spec.viewport);
        if column.count == 0 || f1 <= f0 || f1 <= 0.0 || f0 >= 1.0 {
            continue;
        }
        for (row, &magnitude) in column.magnitudes.iter().enumerate() {
            if !magnitude.is_finite() {
                continue;
            }
            cells.push(SpectrogramCellPlan {
                x0: f0.max(0.0),
                x1: f1.min(1.0),
                y0: 1.0 - (row + 1) as f32 / rows,
                y1: 1.0 - row as f32 / rows,
                intensity: ((magnitude - lo) / span).clamp(0.0, 1.0) as f32,
            });
        }
    }
    cells
}

/// Paint colour for one spectrogram cell (Issue #463): `viz` at
/// `intensity` alpha composited source-over onto `surface`, returned
/// as an opaque colour.
///
/// Column frame ranges may legally overlap — `ruviform-viz`
/// `Tile::columns` shares frames when `cols > frames` — so translucent
/// cell quads would blend `1-(1-a)^n` toward saturation and flatten
/// every intensity to the same near-opaque colour. Pre-compositing
/// makes each cell quad opaque, so overlapping cells resolve by paint
/// order (later columns/rows win) instead of accumulating alpha.
fn spectrogram_cell_color(viz: Hsla, surface: Hsla, intensity: f32) -> Rgba {
    Rgba::from(surface).blend(Rgba::from(viz.opacity(intensity)))
}

/// A Waveform bin that paints. A gap bin (`count == 0` or a non-finite
/// min/max) draws nothing; the paint closure and the drawn plan share
/// this rule.
fn waveform_bin_drawn(bin: &WaveformBin) -> bool {
    bin.count != 0 && bin.min.is_finite() && bin.max.is_finite()
}

/// Plan of one drawing component, the crate-internal form of the
/// consumer observation (`observe::DrawnPlan`).
#[cfg(feature = "gpui-test")]
pub(crate) enum DrawPlan {
    Meter(Vec<MeterBarPlan>),
    TimeAxis(Vec<AxisMarkPlan>),
    /// Per channel, the frame ranges of the bins that paint.
    Waveform(Vec<Vec<Range<u64>>>),
    Spectrogram(Vec<SpectrogramCellPlan>),
    /// The text `label_element` paints.
    Label(String),
    Table(TablePlan),
    /// The text `button_element` paints.
    Button(String),
    Input {
        label: String,
        text: String,
        error: Option<String>,
    },
}

/// Drawing plans of the drawing components the renderer paints under the
/// mounted tree of `host`, in paint order. Follows `element_for`: a Panel
/// paints every child, and a Tabs strip paints only its displayed tab.
#[cfg(feature = "gpui-test")]
fn drawn_plans(
    host: &ViewHost,
    inputs: &BTreeMap<ComponentKey, InputEditor>,
) -> Vec<(ComponentKey, DrawPlan)> {
    let mut out = Vec::new();
    if let Some(spec) = host.spec() {
        collect_drawn(&spec.root, host, inputs, &mut out);
    }
    out
}

/// The tab a `Tabs` strip displays: the host's selection, which starts on
/// the spec's active tab and follows the user's tab presses.
fn displayed_tab(host: &ViewHost, key: &ComponentKey, active: usize) -> usize {
    host.observe(key).and_then(|s| s.selected).unwrap_or(active)
}

/// The tab a key press moves a tab strip to, from the displayed tab
/// `current` of `len` tabs. Follows the WAI-ARIA tabs pattern: Left and
/// Right step with wrap-around, Home and End jump to the ends. `None` for
/// other keys, for a strip with no tabs, and for a move that keeps the
/// displayed tab.
fn tab_key_target(key: &str, current: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let next = match key {
        "left" => (current + len - 1) % len,
        "right" => (current + 1) % len,
        "home" => 0,
        "end" => len - 1,
        _ => return None,
    };
    (next != current).then_some(next)
}

/// Fill/thumb color pair for a value control: the descriptor is the
/// availability authority (`disabled`/`read_only`), `visual.error`
/// marks the control, and a Seek's thumb is the viz cursor.
fn control_colors(palette: &ViewPalette, spec: &ControlSpec, is_seek: bool) -> (Hsla, Hsla) {
    if spec.descriptor.disabled || spec.descriptor.read_only {
        (palette.disabled, palette.disabled)
    } else if spec.visual.error.is_some() {
        (palette.control_fill, palette.error)
    } else if is_seek {
        (palette.control_fill, palette.viz_cursor)
    } else {
        (palette.control_fill, palette.control_thumb)
    }
}

/// Step count of one PageUp/PageDown press — ten effective steps, so a
/// page key is always "one step × 10" whatever the descriptor declares
/// (Issue #479).
const PAGE_KEY_STEPS: f64 = 10.0;

fn control_scroll_input(ev: &ScrollEvent) -> Option<ControlInput> {
    let steps = match ev.delta {
        ScrollDelta::Lines(p) => f64::from(p.y),
        ScrollDelta::Pixels(p) => f64::from(p.y) / 20.0,
        ScrollDelta::Pages(p) => f64::from(p.y) * PAGE_KEY_STEPS,
    };
    (steps != 0.0).then(|| ControlInput::Adjust {
        steps,
        gesture_id: None,
        source: Some(InputSource::from(InputSource::WHEEL)),
        modifiers: Some(InputModifiers {
            fine: ev.modifiers.shift,
        }),
        seq: None,
    })
}

/// The atomic [`ControlInput`] a key press on a focused value control
/// produces (Issue #479). Every `ControlSpec` kind — Fader, Seek, Knob,
/// Toggle — shares one convention:
///
/// - `right`/`up` step up, `left`/`down` step down by one effective
///   step; `shift` selects the fine step (`InputModifiers.fine`).
/// - `pageup`/`pagedown` step by [`PAGE_KEY_STEPS`] effective steps.
/// - `home`/`end` jump to the descriptor minimum/maximum.
/// - `control`/`alt`/`platform`/`function` modifiers and unlisted keys
///   leave the press unhandled (`None`) so global bindings and Tab
///   traversal stay free.
///
/// Each press is one atomic input (`gesture_id: None`) with
/// `source: keyboard` — the same synthesized `begin`+`commit` pair the
/// wheel path produces, and key repeat is just another press.
fn control_key_input(key: &str, modifiers: Modifiers) -> Option<ControlInput> {
    if modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    let modifiers = Some(InputModifiers {
        fine: modifiers.shift,
    });
    let adjust = |steps: f64| ControlInput::Adjust {
        steps,
        gesture_id: None,
        source: Some(InputSource::from(InputSource::KEYBOARD)),
        modifiers,
        seq: None,
    };
    match key {
        "right" | "up" => Some(adjust(1.0)),
        "left" | "down" => Some(adjust(-1.0)),
        "pageup" => Some(adjust(PAGE_KEY_STEPS)),
        "pagedown" => Some(adjust(-PAGE_KEY_STEPS)),
        "home" => Some(ControlInput::Set {
            value: ValueInput::Extreme(Extreme::Min),
            gesture_id: None,
            source: Some(InputSource::from(InputSource::KEYBOARD)),
            modifiers,
            seq: None,
        }),
        "end" => Some(ControlInput::Set {
            value: ValueInput::Extreme(Extreme::Max),
            gesture_id: None,
            source: Some(InputSource::from(InputSource::KEYBOARD)),
            modifiers,
            seq: None,
        }),
        _ => None,
    }
}

#[cfg(feature = "gpui-test")]
fn collect_drawn(
    spec: &ComponentSpec,
    host: &ViewHost,
    inputs: &BTreeMap<ComponentKey, InputEditor>,
    out: &mut Vec<(ComponentKey, DrawPlan)>,
) {
    match spec {
        ComponentSpec::Panel(p) => p
            .children
            .iter()
            .for_each(|c| collect_drawn(c, host, inputs, out)),
        ComponentSpec::Split(p) | ComponentSpec::DockSplit { split: p, .. } => p
            .children
            .iter()
            .for_each(|c| collect_drawn(c, host, inputs, out)),
        ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => {
            if let Some(tab) = t.tabs.get(displayed_tab(host, &t.key, t.active)) {
                collect_drawn(&tab.child, host, inputs, out);
            }
        }
        ComponentSpec::Meter(m) => out.push((m.key.clone(), DrawPlan::Meter(meter_bar_plan(m)))),
        ComponentSpec::TimeAxis(t) => {
            out.push((t.key.clone(), DrawPlan::TimeAxis(axis_mark_plan(t))));
        }
        ComponentSpec::Waveform(w) => {
            let channels = w
                .channel_bins
                .iter()
                .map(|bins| {
                    bins.iter()
                        .filter(|bin| waveform_bin_drawn(bin))
                        .map(|bin| bin.start..bin.end)
                        .collect()
                })
                .collect();
            out.push((w.key.clone(), DrawPlan::Waveform(channels)));
        }
        ComponentSpec::Spectrogram(s) => {
            out.push((
                s.key.clone(),
                DrawPlan::Spectrogram(spectrogram_cell_plan(s)),
            ));
        }
        ComponentSpec::Label(l) => out.push((l.key.clone(), DrawPlan::Label(l.text.clone()))),
        ComponentSpec::Table(t) => out.push((t.key.clone(), DrawPlan::Table(table_plan(t)))),
        ComponentSpec::Button(b) => out.push((b.key.clone(), DrawPlan::Button(b.label.clone()))),
        ComponentSpec::Input(i) => {
            let InputPlan { label, text, error } = input_plan(i, inputs.get(&i.key));
            out.push((i.key.clone(), DrawPlan::Input { label, text, error }));
        }
        _ => {}
    }
}

#[cfg(all(test, feature = "gpui-test"))]
mod tests {
    mod appearance_test;
    mod reconcile;
    mod theme;
    mod transport;
    use super::*;
    use gpui::{Modifiers, MouseButton, TestAppContext, point, px};
    use ruviform_ui::behavior::{DetachPolicy, ValueDescriptor};
    use ruviform_ui::dock::ViewInstanceId;
    use ruviform_ui::view::{
        A11ySpec, AttachEpoch, AxisTick, ComponentVisualState, MAX_TIME_AXIS_TICKS, MeterBin,
        PanelSpec, ProjectionOp, SpectrogramColumn, TabSpec, TabsSpec, ViewSpec,
    };
    use ruviform_ui_theme::{ThemeResolver, TokenDocument};
    use serde_json::json;

    #[cfg(windows)]
    #[test]
    fn windows_kerning_defaults_off_without_overriding_font_features() {
        let kern = gpui::FontFeatureTag::expect_valid(*b"kern");
        let calt = gpui::FontFeatureTag::CALT;
        assert_eq!(
            windows_font_features(gpui::FontFeatures::default()),
            gpui::FontFeatures::new([(kern, 0)])
        );
        assert_eq!(
            windows_font_features(gpui::FontFeatures::new([(calt, 1)])),
            gpui::FontFeatures::new([(calt, 1), (kern, 0)])
        );
        for value in [0, 1] {
            let explicit = gpui::FontFeatures::new([(kern, value), (calt, 0)]);
            assert_eq!(windows_font_features(explicit.clone()), explicit);
        }
    }

    fn fader_spec(key_name: &str) -> ComponentSpec {
        ComponentSpec::Fader(ControlSpec {
            key: ComponentKey(key_name.to_string()),
            control_id: None,
            target: Some("mixer.fader".to_string()),
            descriptor: ValueDescriptor {
                default_value: Some(0.5),
                step: Some(0.05),
                ..ValueDescriptor::ranged(0.0, 1.0)
            },
            orientation: Orientation::Vertical,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    fn toggle_spec(key_name: &str) -> ComponentSpec {
        ComponentSpec::Toggle(ControlSpec {
            key: ComponentKey(key_name.to_string()),
            control_id: None,
            target: Some("mixer.mute".to_string()),
            descriptor: ValueDescriptor {
                default_value: Some(0.0),
                step: Some(1.0),
                ..ValueDescriptor::ranged(0.0, 1.0)
            },
            orientation: Orientation::Horizontal,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    fn host_with_fader() -> ViewHost {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![fader_spec("fader")],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        host
    }

    // Inspect the actual AccessKit TreeUpdate assembled by GPUI,
    // not the neutral ViewHost accessibility snapshot.
    #[gpui::test]
    fn ordinary_components_publish_platform_accessibility_nodes(cx: &mut TestAppContext) {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json"
        ))
        .unwrap();
        let inputs: serde_json::Value = serde_json::from_str(include_str!(
            "../../ruviform-ui-test/fixtures/driver-lab/parity/input-command.json"
        ))
        .unwrap();
        let mut spec: ViewSpec = serde_json::from_value(fixture["view"].clone()).unwrap();
        let ComponentSpec::Panel(panel) = &mut spec.root else {
            panic!("fixture panel");
        };
        let ComponentSpec::Fader(mut gain) = fader_spec("probe-gain") else {
            unreachable!();
        };
        gain.a11y.label = Some("Probe gain".to_owned());
        panel.children.push(ComponentSpec::Fader(gain));
        panel
            .children
            .push(serde_json::from_value(inputs["view"]["root"]["children"][2].clone()).unwrap());
        let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
        host.mount(spec).unwrap();
        let (_, ref mut cx) =
            cx.add_window_view(|_, _| RvfView::new(host, ViewPalette::fallback(), |_| {}));
        cx.simulate_accessibility_activation();
        cx.run_until_parked_with_frame();
        let tree: serde_json::Value = cx.update(|window, _| {
            serde_json::from_str(&window.debug_a11y_tree_json().expect("AccessKit update")).unwrap()
        });
        let nodes = tree["nodes"]
            .as_object()
            .unwrap()
            .values()
            .collect::<Vec<_>>();
        let find = |role: &str, label: &str| {
            nodes
                .iter()
                .copied()
                .find(|n| n["aria"]["role"] == role && n["aria"]["label"] == label)
                .unwrap_or_else(|| panic!("missing {role} {label}: {tree}"))
        };
        let slider = find("Slider", "Probe gain");
        assert_eq!(slider["aria"]["numeric_value"], 0.5);
        assert_eq!(slider["aria"]["min_numeric_value"], 0.0);
        assert_eq!(slider["aria"]["max_numeric_value"], 1.0);
        let button = find("Button", "Run");
        assert!(
            button["aria"]["on_action"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "Click")
        );
        let table = find("Table", "jobs");
        assert_eq!(table["children"].as_array().unwrap().len(), 4);
        assert!(nodes.iter().any(|n| n["aria"]["role"] == "ColumnHeader"));
        assert!(nodes.iter().any(|n| n["aria"]["role"] == "Cell"));
        let _ = find("TabList", "mixer tabs");
        assert_eq!(find("Tab", "Mixer")["aria"]["selected"], true);
        assert_eq!(find("Tab", "Routing")["aria"]["selected"], false);
        let _ = find("TextInput", "Name");
    }

    /// The fail-closed readiness truth table: `Visible` is allowed
    /// only while the recorded port state equals the frame's exact
    /// request — a stale geometry (layout moved, re-push refused),
    /// a stale clip (clear denied), or a never-pushed ledger all
    /// hold the slot `Hidden`; a never-pushed clip satisfies a
    /// `None` request since the port starts unclipped.
    #[test]
    fn applied_slot_holds_only_matching_state() {
        let geo = |x: f64| SlotGeometry {
            rect: LogicalRect {
                x,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            scale_factor: 1.0,
        };
        let clip_r = |x: f64| {
            Some(LogicalRect {
                x,
                y: 0.0,
                width: 5.0,
                height: 5.0,
            })
        };

        // Never pushed anything → not ready (geometry is required).
        assert!(!AppliedSlot::default().holds(geo(0.0), None));

        // Geometry + clip both applied as requested → ready.
        let applied = AppliedSlot {
            geometry: Some(geo(0.0)),
            clip: clip_r(0.0),
            ..AppliedSlot::default()
        };
        assert!(applied.holds(geo(0.0), clip_r(0.0)));

        // Geometry applied but clip required and never landed → Hidden.
        let applied = AppliedSlot {
            geometry: Some(geo(0.0)),
            clip: None,
            ..AppliedSlot::default()
        };
        assert!(!applied.holds(geo(0.0), clip_r(0.0)));
        // …while the same ledger satisfies a clip-free frame.
        assert!(applied.holds(geo(0.0), None));

        // Layout moved but the new geometry push was refused → the
        // stale ledger must not justify visibility.
        let applied = AppliedSlot {
            geometry: Some(geo(0.0)),
            clip: None,
            visibility: Some(SlotVisibility::Visible),
            ..AppliedSlot::default()
        };
        assert!(!applied.holds(geo(2.0), None));

        // Clip was applied, then a clear (`None`) was refused → the
        // stale clip keeps the slot hidden rather than leaking.
        let applied = AppliedSlot {
            geometry: Some(geo(0.0)),
            clip: clip_r(0.0),
            ..AppliedSlot::default()
        };
        assert!(!applied.holds(geo(0.0), None));
    }

    /// `slot_clip` truth table: `None` exactly when the ancestor mask
    /// does not narrow the element; the visible intersection
    /// otherwise — including an empty clip for a fully-masked element.
    #[test]
    fn slot_clip_reports_only_real_restrictions() {
        let b = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        };
        let lr = |x: f64, y: f64, w: f64, h: f64| LogicalRect {
            x,
            y,
            width: w,
            height: h,
        };
        let viewport = b(0.0, 0.0, 1000.0, 720.0);

        // Element fully inside the viewport mask → no clip needed.
        assert_eq!(slot_clip(b(10.0, 40.0, 400.0, 300.0), viewport), None);

        // Element overhanging the viewport → clip to the visible part.
        assert_eq!(
            slot_clip(b(900.0, 0.0, 400.0, 300.0), viewport),
            Some(lr(900.0, 0.0, 100.0, 300.0))
        );

        // An ancestor mask smaller than the element (e.g. a future
        // clipping container) → clip to mask ∩ element.
        assert_eq!(
            slot_clip(b(0.0, 0.0, 400.0, 300.0), b(100.0, 50.0, 200.0, 100.0)),
            Some(lr(100.0, 50.0, 200.0, 100.0))
        );

        // Element fully outside the mask → empty clip (never visible).
        let clip = slot_clip(b(2000.0, 2000.0, 100.0, 100.0), viewport).expect("clip");
        assert_eq!((clip.width, clip.height), (0.0, 0.0));
    }

    #[test]
    fn normalized_at_math() {
        // Horizontal: left edge = 0, right edge = 1, clamped outside.
        assert_eq!(normalized_at(0.0, 0.0, 100.0, false), 0.0);
        assert_eq!(normalized_at(50.0, 0.0, 100.0, false), 0.5);
        assert_eq!(normalized_at(200.0, 0.0, 100.0, false), 1.0);
        assert_eq!(normalized_at(-10.0, 0.0, 100.0, false), 0.0);
        // Vertical fader: bottom = 0 (inverted axis).
        assert_eq!(normalized_at(100.0, 0.0, 100.0, true), 0.0);
        assert_eq!(normalized_at(0.0, 0.0, 100.0, true), 1.0);
        // Degenerate extent.
        assert_eq!(normalized_at(10.0, 0.0, 0.0, false), 0.0);
    }

    #[test]
    fn palettes_differ_per_product_theme() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ruviform-ui-test/fixtures/themes"
        );
        let resolve = |name: &str| {
            let json =
                std::fs::read_to_string(format!("{dir}/{name}.dtcg.json")).expect("read fixture");
            let doc = TokenDocument::from_json(&json).expect("parse");
            ThemeResolver::resolve(&[doc], "dark").expect("resolve")
        };
        let sv = ViewPalette::from_theme(&resolve("synvelis-dark"));
        let al = ViewPalette::from_theme(&resolve("audiolens-dark"));
        // The two product themes must project to different palettes.
        assert_ne!(sv.accent.l, al.accent.l);
        assert_ne!(sv.viz_waveform.h, al.viz_waveform.h);
        assert_ne!(sv.control_fill.h, al.control_fill.h);
    }

    /// UI-DVR-04 GPUI lane: the palette the view paints follows the
    /// resolved theme's consumer override (the highest-precedence product
    /// document) and leaves untouched tokens alone. A mode the theme does
    /// not declare never reaches a palette — the resolver rejects it.
    #[test]
    fn ui_dvr_04_gpui_mode_override_palette() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ruviform-ui-test/fixtures/themes/synvelis-dark.dtcg.json"
        );
        let base_json = std::fs::read_to_string(path).expect("read fixture");
        let mut override_value: serde_json::Value =
            serde_json::from_str(&base_json).expect("fixture json");
        override_value["accent"]["primary"]["$value"] = serde_json::json!("#ff0000");
        override_value["$extensions"]["dev.ruviform.dtcg-profile"]["id"] =
            serde_json::json!("synvelis-dark-consumer-override");
        let parse = |json: &str| TokenDocument::from_json(json).expect("parse");

        let base = ThemeResolver::resolve(&[parse(&base_json)], "dark").expect("resolve");
        let overridden = ThemeResolver::resolve(
            &[parse(&base_json), parse(&override_value.to_string())],
            "dark",
        )
        .expect("resolve override");
        let base_p = ViewPalette::from_theme(&base);
        let over_p = ViewPalette::from_theme(&overridden);
        let hsla = |c: Hsla| (c.h, c.s, c.l, c.a);
        assert_ne!(hsla(base_p.accent), hsla(over_p.accent));
        assert_eq!(hsla(base_p.surface_bg), hsla(over_p.surface_bg));
        assert!(ThemeResolver::resolve(&[parse(&base_json)], "light").is_err());
    }

    /// UI-DVR-03 GPUI lane (cancel + delayed arrival): window deactivation
    /// mid-drag cancels through the canonical `FocusLost` input. The drag
    /// is released, the committed value keeps its pre-gesture value (no
    /// commit applied), and a late preview for the cancelled gesture is
    /// rejected by the mounted host.
    #[gpui::test]
    fn ui_dvr_03_gpui_cancel_on_deactivate_keeps_committed(cx: &mut TestAppContext) {
        use ruviform_ui::WindowDriver;
        use ruviform_ui::behavior::{ControlInput, InteractionEvent, RejectReason, ValueInput};
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host_with_fader(),
                None,
                &sink,
                ViewChannels {
                    inbox: Rc::new(RefCell::new(Vec::new())),
                    slots: SlotMount { adapter, bindings },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        view.update_in(cx, |_v, window, _cx| window.activate_window());
        cx.run_until_parked();
        cx.simulate_mouse_down(
            point(px(16.0), px(300.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();
        cx.simulate_mouse_move(
            point(px(16.0), px(200.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();
        let key = ComponentKey("fader".to_string());
        let gesture_id = view.update(cx, |v, _cx| {
            v.drags.get(&key).expect("active drag").gesture_id.clone()
        });
        cx.deactivate_window();
        cx.run_until_parked();

        view.update(cx, |v, _cx| {
            assert!(v.drags.is_empty(), "deactivation releases the drag");
            let snap = v.host.observe(&key).expect("fader snapshot");
            assert_eq!(snap.committed.map(|c| c.normalized), Some(0.5));
            let late = ControlInput::Preview {
                gesture_id: gesture_id.clone(),
                value: ValueInput::Plain(0.9),
                modifiers: None,
                seq: None,
            };
            let generation = v.host.generation();
            let ev = v
                .host
                .dispatch_input(generation, &key, late)
                .expect("dispatch late");
            assert!(ev.iter().any(|e| matches!(
                e,
                InteractionEvent::Rejected {
                    reason: RejectReason::StaleGesture | RejectReason::AlreadyTerminated,
                    ..
                }
            )));
        });
    }

    /// A selectable tab strip; each header is addressable as
    /// `"mixer_tabs-tab-<index>"` for the pointer test.
    fn host_with_selectable_tabs() -> ViewHost {
        use ruviform_ui::view::{TabSpec, TabsSelectionSpec};
        let tab = |key_name: &str, title: &str| TabSpec {
            key: ComponentKey(key_name.to_string()),
            title: title.to_string(),
            child: Box::new(ComponentSpec::Label(LabelSpec {
                key: ComponentKey(format!("{key_name}.body")),
                text: format!("{title} body"),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })),
        };
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Tabs(TabsSpec {
                key: ComponentKey("mixer_tabs".to_string()),
                active: 0,
                tabs: vec![tab("tab.mixer", "Mixer"), tab("tab.routing", "Routing")],
                selection: Some(TabsSelectionSpec {
                    target: "mixer.tabs.select".to_string(),
                }),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        host
    }

    #[gpui::test]
    fn projected_dock_weights_panes_and_routes_a_simulated_tab_click(cx: &mut TestAppContext) {
        use ruviform_ui::{
            Axis, DockNode, DockProjection, DockTree, DockView, DockWorkspace, WindowId,
        };
        let id = |n| ViewInstanceId::new(n).unwrap();
        let window = WindowId::new(1).unwrap();
        let leaf = |views, active| DockNode::tabs(views, active).unwrap();
        let body = DockNode::split(
            Axis::Horizontal,
            0.25,
            vec![
                leaf(vec![id(1), id(2)], 0),
                DockNode::split(
                    Axis::Vertical,
                    0.6,
                    vec![leaf(vec![id(3)], 0), leaf(vec![id(4)], 0)],
                )
                .unwrap(),
            ],
        )
        .unwrap();
        let mut dock = DockWorkspace::new();
        dock.register_window(window);
        dock.attach_tree(window, DockTree::new(body).unwrap())
            .unwrap();
        let projected = DockProjection::build(&dock, window, "test", |id| {
            Some(DockView {
                title: format!("Tab {id}"),
                body: ComponentSpec::Label(LabelSpec {
                    key: ComponentKey(format!("body-{id}")),
                    text: format!("Body {id}"),
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                }),
            })
        })
        .unwrap()
        .unwrap();
        let ComponentSpec::Split(root) = &projected.spec().root else {
            panic!("split")
        };
        let ComponentSpec::Tabs(left) = &root.children[0] else {
            panic!("tabs")
        };
        let tabs = left.key.clone();

        let mut host = ViewHost::new(id(100), AttachEpoch::new(1));
        host.mount(projected.spec().clone()).unwrap();
        let emitted = Rc::new(RefCell::new(Vec::<Intent>::new()));
        let sink = Rc::clone(&emitted);
        let (view, ref mut cx) = cx.add_window_view(move |_, _| {
            RvfView::new(host, ViewPalette::fallback(), move |intent| {
                sink.borrow_mut().push(intent);
            })
        });
        cx.run_until_parked();
        // GPUI's test-only debug selector lookup accepts static strings.
        // These names are tied to window 1, namespace "test", and the
        // known split paths in this fixture; production keys remain dynamic.
        let bounds = ["dock:4:test:w1:split-pane-0", "dock:4:test:w1:split-pane-1"]
            .map(|id| cx.debug_bounds(id).expect("horizontal pane"));
        let widths = bounds.map(|b| f32::from(b.size.width));
        assert!(
            widths[0] > 0.0 && (widths[1] - 3.0 * widths[0]).abs() <= 2.0,
            "{widths:?}"
        );
        assert!(bounds[1].origin.x >= bounds[0].origin.x + bounds[0].size.width - px(1.0));
        let heights = [
            "dock:4:test:w1:split:1-pane-0",
            "dock:4:test:w1:split:1-pane-1",
        ]
        .map(|id| f32::from(cx.debug_bounds(id).expect("vertical pane").size.height));
        assert!(
            heights[1] > 0.0 && (heights[0] - 1.5 * heights[1]).abs() <= 2.0,
            "{heights:?}"
        );

        let tab = cx
            .debug_bounds("dock:4:test:w1:tabs:0-tab-1")
            .expect("real rendered tab");
        cx.simulate_mouse_down(tab.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        let selection = emitted.borrow().last().unwrap().params["intent"].clone();
        let selection = serde_json::from_value(selection).unwrap();
        assert_eq!(
            projected.select(&mut dock, &selection).unwrap(),
            Some(id(2))
        );
        let selected = view.update(cx, |v, _| v.host.observe(&tabs).unwrap().selected);
        assert_eq!(selected, Some(1));
    }

    /// Issue #451: a press on a tab header selects that tab through the
    /// element's mouse listener, and the displayed tab follows the host.
    #[gpui::test]
    fn tab_header_press_selects_the_tab_through_the_pointer(cx: &mut TestAppContext) {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host_with_selectable_tabs(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        let key = ComponentKey("mixer_tabs".to_string());
        let selected = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, _cx| v.host.observe(&key).and_then(|s| s.selected))
        };
        assert_eq!(selected(cx), Some(0));

        let header = cx
            .debug_bounds("mixer_tabs-tab-1")
            .expect("routing tab header is drawn");
        cx.simulate_mouse_down(header.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(1));
    }

    /// Issue #451 FU-1: Left/Right step the focused strip with wrap-around
    /// and Home/End jump to its ends. Keys that keep the displayed tab move
    /// nothing, so they emit no intent.
    #[test]
    fn tab_key_target_steps_wraps_and_jumps() {
        let target = |key: &str, current: usize| tab_key_target(key, current, 3);
        assert_eq!(target("right", 0), Some(1));
        assert_eq!(target("right", 2), Some(0));
        assert_eq!(target("left", 0), Some(2));
        assert_eq!(target("left", 1), Some(0));
        assert_eq!(target("home", 2), Some(0));
        assert_eq!(target("end", 0), Some(2));
        assert_eq!(target("home", 0), None);
        assert_eq!(target("end", 2), None);
        assert_eq!(target("enter", 0), None);
        assert_eq!(tab_key_target("right", 0, 1), None, "one tab never moves");
        assert_eq!(tab_key_target("right", 0, 0), None, "no tabs never move");
    }

    /// Issue #451 FU-1: a header press focuses the strip, and the focused
    /// strip moves its selection with the arrow and Home/End keys through
    /// the same `tab-select` intent as the pointer. Keys without focus do
    /// nothing.
    #[gpui::test]
    fn tab_strip_keys_select_tabs_through_focus(cx: &mut TestAppContext) {
        let intents = Rc::new(RefCell::new(Vec::<Intent>::new()));
        let sink = intents.clone();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(
                host_with_selectable_tabs(),
                ViewPalette::fallback(),
                move |i| {
                    sink.borrow_mut().push(i);
                },
            )
        });
        cx.run_until_parked();
        let key = ComponentKey("mixer_tabs".to_string());
        let selected = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, _cx| v.host.observe(&key).and_then(|s| s.selected))
        };
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(0), "an unfocused strip ignores keys");

        let header = cx
            .debug_bounds("mixer_tabs-tab-1")
            .expect("routing tab header is drawn");
        cx.simulate_mouse_down(header.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(selected(cx), Some(1));

        for (keystroke, want) in [("left", 0), ("left", 1), ("home", 0), ("end", 1)] {
            cx.simulate_keystrokes(keystroke);
            cx.run_until_parked();
            assert_eq!(selected(cx), Some(want), "after {keystroke}");
        }
        let indices: Vec<serde_json::Value> = intents
            .borrow()
            .iter()
            .filter(|i| i.op == COMMAND_INTENT_OP)
            .map(|i| i.params["intent"]["params"]["index"].clone())
            .collect();
        assert_eq!(indices, [json!(1), json!(0), json!(1), json!(0), json!(1)]);
    }

    /// A selectable tab strip for `key` with two tabs — enough for the
    /// arrow-key path to move its selection.
    fn selectable_tabs(key: &str) -> ComponentSpec {
        use ruviform_ui::view::TabsSelectionSpec;
        let tab = |index: usize| TabSpec {
            key: ComponentKey(format!("{key}.tab.{index}")),
            title: format!("Tab {index}"),
            child: Box::new(ComponentSpec::Label(LabelSpec {
                key: ComponentKey(format!("{key}.tab.{index}.body")),
                text: format!("Tab {index} body"),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })),
        };
        ComponentSpec::Tabs(TabsSpec {
            key: ComponentKey(key.to_string()),
            active: 0,
            tabs: vec![tab(0), tab(1)],
            selection: Some(TabsSelectionSpec {
                target: format!("{key}.select"),
            }),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    /// Two selectable strips (`strip.a`, `strip.b`) under one panel —
    /// the sibling-preservation fixture for Issue #480.
    fn two_strip_spec() -> ViewSpec {
        ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![selectable_tabs("strip.a"), selectable_tabs("strip.b")],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        }
    }

    fn two_strip_host() -> ViewHost {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(two_strip_spec()).expect("mount");
        host.drain_events();
        host
    }

    /// Issue #480: `update_spec` dropping a selectable strip releases
    /// its `tab_focus` entry (`Removed` op) while the surviving strip
    /// keeps its handle and keyboard focus — and keeps working. An
    /// `Updated` op on the survivor (selection dropped) keeps the
    /// handle: the key stays mounted and may regain selection.
    #[gpui::test]
    fn removed_tab_strip_releases_focus_handle(cx: &mut TestAppContext) {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(two_strip_host(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        let strip_a = ComponentKey("strip.a".to_string());
        let strip_b = ComponentKey("strip.b".to_string());
        view.update(cx, |v, _cx| {
            assert!(v.tab_focus.contains_key(&strip_a));
            assert!(v.tab_focus.contains_key(&strip_b));
        });

        // Focus strip.b through its real header press.
        let header = cx
            .debug_bounds("strip.b-tab-0")
            .expect("strip.b header is drawn");
        cx.simulate_mouse_down(header.center(), MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, app| {
            assert_eq!(
                view.read(app).focused_tab_key(window),
                Some(strip_b.clone())
            );
        });

        // Drop strip.a — `Removed` must release its handle only.
        view.update(cx, |v, cx| {
            let mut spec = two_strip_spec();
            if let ComponentSpec::Panel(p) = &mut spec.root {
                p.children.retain(|c| c.key().0 != strip_a.0);
            }
            v.update_spec(spec, cx).expect("update_spec");
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert!(
                !v.tab_focus.contains_key(&strip_a),
                "removed strip released"
            );
            assert!(v.tab_focus.contains_key(&strip_b), "sibling strip kept");
        });
        cx.update(|window, app| {
            assert_eq!(
                view.read(app).focused_tab_key(window),
                Some(strip_b.clone()),
                "sibling focus kept"
            );
        });

        // The surviving strip still takes arrow keys.
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert_eq!(v.host.observe(&strip_b).and_then(|s| s.selected), Some(1));
        });

        // A mounted but spec-driven strip is not a keyboard target.
        view.update(cx, |v, cx| {
            let mut spec = v.host.spec().expect("spec").clone();
            if let ComponentSpec::Panel(p) = &mut spec.root {
                for child in &mut p.children {
                    if let ComponentSpec::Tabs(t) = child
                        && t.key == strip_b
                    {
                        t.selection = None;
                    }
                }
            }
            v.update_spec(spec, cx).expect("update_spec");
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert!(!v.tab_focus.contains_key(&strip_b));
        });
        cx.update(|window, app| {
            assert_ne!(
                view.read(app).focused_tab_key(window),
                Some(strip_b.clone())
            );
        });
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        view.update(cx, |v, _| {
            assert_eq!(v.host.observe(&strip_b).unwrap().selected, Some(0));
        });
    }

    /// Issue #480: a kind swap keeps the key but replaces the
    /// component — the `Removed` half of the reconcile pair releases
    /// the old strip's focus handle.
    #[gpui::test]
    fn kind_swapped_tab_strip_releases_focus_handle(cx: &mut TestAppContext) {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(two_strip_host(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        let strip_a = ComponentKey("strip.a".to_string());
        let strip_b = ComponentKey("strip.b".to_string());
        view.update(cx, |v, cx| {
            assert!(v.tab_focus.contains_key(&strip_a));

            let mut spec = two_strip_spec();
            if let ComponentSpec::Panel(p) = &mut spec.root {
                for child in &mut p.children {
                    if child.key() == &strip_a {
                        *child = ComponentSpec::Label(LabelSpec {
                            key: strip_a.clone(),
                            text: "swapped".to_string(),
                            visual: ComponentVisualState::default(),
                            a11y: A11ySpec::default(),
                        });
                    }
                }
            }
            let generation = v.host.generation();
            let ops = v.host.update(spec, generation).expect("reconcile");
            assert!(ops.contains(&ProjectionOp::Removed {
                key: strip_a.clone()
            }));
            assert!(ops.contains(&ProjectionOp::Mounted {
                key: strip_a.clone()
            }));
            v.flush_events(cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert!(
                !v.tab_focus.contains_key(&strip_a),
                "kind-swapped strip released"
            );
            assert!(v.tab_focus.contains_key(&strip_b), "sibling strip kept");
        });
    }

    /// Issue #480: `Unmounted` ops release every strip's focus handle.
    #[gpui::test]
    fn unmounted_strips_release_focus_handles(cx: &mut TestAppContext) {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(two_strip_host(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert_eq!(v.tab_focus.len(), 2);
            v.host_mut().unmount();
            v.flush_events(cx);
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert!(v.tab_focus.is_empty(), "unmount releases every handle");
        });
    }

    #[test]
    fn wheel_pages_match_page_keys_and_keep_fractional_steps() {
        let wheel = |delta, shift| {
            control_scroll_input(&ScrollEvent {
                delta,
                modifiers: Modifiers {
                    shift,
                    ..Modifiers::default()
                },
                ..ScrollEvent::default()
            })
        };
        for (key, y) in [("pageup", 1.), ("pagedown", -1.)] {
            let Some(ControlInput::Adjust { steps, .. }) =
                control_key_input(key, Modifiers::default())
            else {
                panic!("expected page adjustment");
            };
            assert_eq!(
                wheel(ScrollDelta::Pages(point(0., y)), false),
                Some(ControlInput::Adjust {
                    steps,
                    gesture_id: None,
                    source: Some(InputSource::from(InputSource::WHEEL)),
                    modifiers: Some(InputModifiers { fine: false }),
                    seq: None,
                })
            );
        }
        let half = wheel(ScrollDelta::Pages(point(0., -0.5)), true);
        assert_eq!(half, wheel(ScrollDelta::Lines(point(0., -5.)), true));
        assert_eq!(
            half,
            wheel(ScrollDelta::Pixels(point(px(0.), px(-100.))), true)
        );
        assert!(matches!(
            half,
            Some(ControlInput::Adjust {
                modifiers: Some(InputModifiers { fine: true }),
                ..
            })
        ));
        assert_eq!(wheel(ScrollDelta::Pages(point(1., 0.)), false), None);
    }

    /// Issue #479: the shared key convention maps to atomic keyboard
    /// inputs — arrows step one effective step, Shift selects the fine
    /// step, PageUp/PageDown step ten quanta, Home/End jump to the
    /// extremes. Control/Alt/platform/function modifiers and unlisted
    /// keys stay unhandled.
    #[test]
    fn control_key_input_maps_keys_to_atomic_inputs() {
        let keyboard = |steps: f64, fine: bool| {
            Some(ControlInput::Adjust {
                steps,
                gesture_id: None,
                source: Some(InputSource::from(InputSource::KEYBOARD)),
                modifiers: Some(InputModifiers { fine }),
                seq: None,
            })
        };
        let extreme = |e: Extreme| {
            Some(ControlInput::Set {
                value: ValueInput::Extreme(e),
                gesture_id: None,
                source: Some(InputSource::from(InputSource::KEYBOARD)),
                modifiers: Some(InputModifiers { fine: false }),
                seq: None,
            })
        };
        let plain = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(control_key_input("right", plain), keyboard(1.0, false));
        assert_eq!(control_key_input("up", plain), keyboard(1.0, false));
        assert_eq!(control_key_input("left", plain), keyboard(-1.0, false));
        assert_eq!(control_key_input("down", plain), keyboard(-1.0, false));
        assert_eq!(control_key_input("right", shift), keyboard(1.0, true));
        assert_eq!(control_key_input("pageup", plain), keyboard(10.0, false));
        assert_eq!(control_key_input("pagedown", plain), keyboard(-10.0, false));
        assert_eq!(control_key_input("pagedown", shift), keyboard(-10.0, true));
        assert_eq!(control_key_input("home", plain), extreme(Extreme::Min));
        assert_eq!(control_key_input("end", plain), extreme(Extreme::Max));
        assert_eq!(control_key_input("enter", plain), None);
        assert_eq!(control_key_input("tab", plain), None);
        assert_eq!(control_key_input("escape", plain), None);
        for modifiers in [
            Modifiers {
                control: true,
                ..Modifiers::default()
            },
            Modifiers {
                alt: true,
                ..Modifiers::default()
            },
            Modifiers {
                platform: true,
                ..Modifiers::default()
            },
            Modifiers {
                function: true,
                ..Modifiers::default()
            },
            Modifiers {
                control: true,
                shift: true,
                ..Modifiers::default()
            },
        ] {
            assert_eq!(control_key_input("right", modifiers), None, "{modifiers:?}");
            assert_eq!(control_key_input("home", modifiers), None, "{modifiers:?}");
        }
    }

    /// Issue #479: a focused value control takes the shared key
    /// convention through real key dispatch — arrows, page keys, and
    /// Home/End adjust or jump the committed value; unhandled keys and
    /// other modifiers change nothing, and an unfocused control
    /// ignores keys.
    #[gpui::test]
    fn control_keys_adjust_value_through_focus(cx: &mut TestAppContext) {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host_with_fader(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        let key = ComponentKey("fader".to_string());
        let committed = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, _cx| {
                v.host
                    .observe(&key)
                    .and_then(|s| s.committed)
                    .map(|c| c.normalized)
            })
        };
        // Unfocused: keys do nothing.
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(committed(cx), Some(0.5));

        // Focus the control the way the observer seam does, then keys apply.
        // `host_with_fader` declares no `fine_step`, so Shift falls back
        // to the normal step — the shared fixture covers `fine_step`.
        cx.update(|window, app| {
            let focus = view.update(app, |v, cx| v.control_focus(&key, cx));
            window.focus(&focus, app);
        });
        for (keystroke, want) in [
            ("right", 0.55),
            ("shift-right", 0.60),
            ("pageup", 1.0),
            ("pagedown", 0.5),
            ("home", 0.0),
            ("end", 1.0),
            ("ctrl-right", 1.0),
            ("enter", 1.0),
        ] {
            cx.simulate_keystrokes(keystroke);
            cx.run_until_parked();
            let got = committed(cx).expect("committed value");
            assert!(
                (got - want).abs() < 1e-9,
                "after {keystroke}: {got} != {want}"
            );
        }
    }

    /// UI-DVR-03 GPUI lane (out-of-order): a preview whose `seq` is older
    /// than the last accepted input is rejected by the mounted view's
    /// host, and the newer accepted input is not displaced.
    #[gpui::test]
    fn ui_dvr_03_gpui_out_of_order_preview_rejected(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::{ControlInput, InteractionEvent, RejectReason, ValueInput};
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host_with_fader(), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        cx.simulate_mouse_down(
            point(px(16.0), px(300.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();

        view.update(cx, |v, _cx| {
            let key = ComponentKey("fader".to_string());
            let gesture_id = v.drags.get(&key).expect("active drag").gesture_id.clone();
            let generation = v.host.generation();
            let preview = |seq: u64| ControlInput::Preview {
                gesture_id: gesture_id.clone(),
                value: ValueInput::Plain(0.9),
                modifiers: None,
                seq: Some(seq),
            };
            let newer = v
                .host
                .dispatch_input(generation, &key, preview(10))
                .expect("dispatch newer");
            assert!(
                !newer
                    .iter()
                    .any(|e| matches!(e, InteractionEvent::Rejected { .. }))
            );
            let older = v
                .host
                .dispatch_input(generation, &key, preview(4))
                .expect("dispatch older");
            assert!(older.iter().any(|e| matches!(
                e,
                InteractionEvent::Rejected {
                    reason: RejectReason::OutOfOrder,
                    ..
                }
            )));
        });
    }

    /// Real GPUI element path on the headless test platform: mount a
    /// fader, simulate drag, expect begin → preview → commit intents.
    #[gpui::test]
    fn rvf_view_fader_gesture(cx: &mut TestAppContext) {
        let collected = Rc::new(RefCell::new(Vec::<Intent>::new()));
        let sink = collected.clone();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host_with_fader(), ViewPalette::fallback(), move |i| {
                sink.borrow_mut().push(i);
            })
        });
        cx.run_until_parked();

        // The fader occupies the window's left 32px column.
        let start = point(px(16.0), px(300.0));
        let mid = point(px(16.0), px(200.0));
        let end = point(px(16.0), px(100.0));
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(mid, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();

        let kinds: Vec<String> = collected
            .borrow()
            .iter()
            .filter(|i| i.op == COMMAND_INTENT_OP)
            .filter_map(|i| {
                i.params
                    .get("intent")?
                    .get("kind")?
                    .as_str()
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(kinds, ["begin", "preview", "commit"]);

        // Committed value lands between the mid/end normalized values.
        view.update(cx, |v, _cx| {
            let snap = v
                .host
                .observe(&ComponentKey("fader".to_string()))
                .expect("fader snapshot");
            let committed = snap.committed.expect("committed").normalized;
            assert!((0.0..=1.0).contains(&committed), "committed {committed}");
        });

        // Reconcile path: replace the spec with an empty panel — the
        // fader unmounts and the view keeps rendering without panic.
        view.update(cx, |v, _cx| {
            let generation = v.host.generation();
            v.host
                .update(
                    ViewSpec {
                        root: ComponentSpec::Panel(PanelSpec {
                            key: ComponentKey("panel".to_string()),
                            title: None,
                            children: vec![],
                            visual: ComponentVisualState::default(),
                            a11y: A11ySpec::default(),
                        }),
                    },
                    generation,
                )
                .expect("reconcile to empty panel");
            assert!(v.host.observe(&ComponentKey("fader".to_string())).is_none());
        });
        cx.run_until_parked();
    }

    fn seek_spec(key_name: &str) -> ComponentSpec {
        ComponentSpec::Seek(ControlSpec {
            key: ComponentKey(key_name.to_string()),
            control_id: None,
            target: Some("transport.seek".to_string()),
            descriptor: ValueDescriptor {
                default_value: Some(0.25),
                step: Some(0.01),
                ..ValueDescriptor::ranged(0.0, 1.0)
            },
            orientation: Orientation::Horizontal,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    #[gpui::test]
    fn rvf_view_seek_and_fader_canvas_bounds_nonzero(cx: &mut TestAppContext) {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![seek_spec("seek"), fader_spec("fader")],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host, ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();

        view.update(cx, |v, _cx| {
            let bounds = v.bounds.borrow();
            for key in ["seek", "fader"] {
                let b = bounds
                    .bounds_of(&ComponentKey(key.to_string()))
                    .unwrap_or_else(|| panic!("{key} canvas painted"));
                assert!(
                    f32::from(b.size.width) > 0.0 && f32::from(b.size.height) > 0.0,
                    "{key} canvas bounds non-zero: {b:?}"
                );
            }
        });
    }

    fn waveform_spec(key_name: &str) -> ComponentSpec {
        ComponentSpec::Waveform(WaveformSpec {
            key: ComponentKey(key_name.to_string()),
            sample_rate: 48_000,
            channels: 1,
            frames: 1_500,
            viewport: 0..1_500,
            channel_bins: vec![vec![WaveformBin {
                start: 0,
                end: 1_500,
                min: -0.5,
                max: 0.5,
                rms: 0.25,
                count: 1_500,
            }]],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    /// Issue #453 audit: every listed paint canvas reports a non-zero
    /// width and height. All keys are read before asserting, so a failure
    /// lists the whole measured table.
    fn assert_canvas_bounds_nonzero(v: &RvfView, keys: &[&str]) {
        let bounds = v.bounds.borrow();
        let measured = |k: &str| bounds.bounds_of(&ComponentKey(k.to_string()));
        let table: Vec<String> = keys
            .iter()
            .map(|k| format!("{k}: {:?}", measured(k)))
            .collect();
        let all_nonzero = keys.iter().all(|k| {
            measured(k)
                .is_some_and(|b| f32::from(b.size.width) > 0.0 && f32::from(b.size.height) > 0.0)
        });
        assert!(all_nonzero, "paint canvas bounds:\n{}", table.join("\n"));
    }

    /// Issue #453 audit: Fader, Seek and Waveform canvases in a Panel.
    #[gpui::test]
    fn rvf_view_canvas_bounds_nonzero_for_controls_and_waveform(cx: &mut TestAppContext) {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![
                    fader_spec("fader"),
                    seek_spec("seek"),
                    waveform_spec("wave"),
                ],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host, ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert_canvas_bounds_nonzero(v, &["fader", "seek", "wave"]);
        });
    }

    /// Issue #453 audit: Knob, Meter, `TimeAxis` and Spectrogram canvases in
    /// the shared parity fixture's Panel.
    #[gpui::test]
    fn rvf_view_canvas_bounds_nonzero_for_parity_kinds(cx: &mut TestAppContext) {
        let fx = parity_fixture();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(parity_host(&fx), ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert_canvas_bounds_nonzero(v, &["knob", "meter", "ruler", "spectrogram"]);
            let ruler = v.bounds.borrow().bounds_of(&ComponentKey("ruler".to_string())).expect("ruler canvas painted");
            assert_eq!(
                f32::from(ruler.size.height),
                24.0,
                "ruler keeps its slot height"
            );
            // Issue #478: the Knob slot is a `flex_grow` + `min_h(120)`
            // share of the Panel's remaining height — it keeps the
            // floor, and the three grow slots split what the fixed
            // rows (toggle 24 + ruler 24) leave of the 1080 px window.
            let knob = canvas_height_px(v, "knob");
            let meter = canvas_height_px(v, "meter");
            let spectrogram = canvas_height_px(v, "spectrogram");
            assert!(
                knob >= 120.0 && meter >= 120.0 && spectrogram >= 120.0,
                "grow slots keep the min_h floor: knob={knob} meter={meter} spectrogram={spectrogram}"
            );
            let grow_sum = knob + meter + spectrogram;
            assert!(
                (grow_sum - 1032.0).abs() <= 0.5,
                "grow slots share the Panel remainder: {grow_sum}"
            );
        });
    }

    /// Logical height of the gpui-test window content — `TestDisplay`
    /// is 1920×1080 and `add_window_view` opens a maximized window, so
    /// the Panel under test fills it edge to edge.
    const TEST_WINDOW_HEIGHT: f32 = 1080.0;

    /// Painted canvas height in logical px for `key`.
    fn canvas_height_px(v: &RvfView, key: &str) -> f32 {
        let bounds = v.bounds.borrow();
        let b = bounds
            .bounds_of(&ComponentKey(key.to_string()))
            .unwrap_or_else(|| panic!("{key} canvas painted"));
        f32::from(b.size.height)
    }

    /// Issue #478 contract: a Fader next to fixed/min-height siblings
    /// shares the Panel's remaining height instead of occupying the
    /// full height — Seek keeps 24 px, the Waveform slot keeps its
    /// `min_h` floor, and the column does not exceed the Panel height.
    #[gpui::test]
    fn rvf_view_fader_slot_shares_height_with_siblings(cx: &mut TestAppContext) {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![
                    fader_spec("fader"),
                    seek_spec("seek"),
                    waveform_spec("wave"),
                ],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host, ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            let fader = canvas_height_px(v, "fader");
            let seek = canvas_height_px(v, "seek");
            let wave = canvas_height_px(v, "wave");
            assert_eq!(seek, 24.0, "seek keeps its declared slot height");
            assert!(
                fader >= 120.0 && wave >= 120.0,
                "fader/viz slots keep the shared min_h floor: fader={fader} wave={wave}"
            );
            // Both slots are `flex_grow` shares of the same remainder —
            // under the old `h_full` contract the Fader took 936 px and
            // the Waveform was left at its 120 px floor instead.
            assert!(
                (fader - wave).abs() <= 0.5,
                "fader and viz slot split the remainder evenly: fader={fader} wave={wave}"
            );
            assert!(
                fader + seek + wave <= TEST_WINDOW_HEIGHT + 0.5,
                "siblings are not pushed out of the Panel: fader={fader} seek={seek} wave={wave}"
            );
        });
    }

    /// Issue #478 contract: a Fader that is the sole growing child of a
    /// Tabs body fills the remainder below the tab header — the header
    /// keeps its height and the fader grows past `min_h` rather than
    /// sticking to the floor.
    #[gpui::test]
    fn rvf_view_fader_in_tabs_fills_body_remainder(cx: &mut TestAppContext) {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![ComponentSpec::Tabs(TabsSpec {
                    key: ComponentKey("tabs".to_string()),
                    active: 0,
                    tabs: vec![TabSpec {
                        key: ComponentKey("tab.ch1".to_string()),
                        title: "Ch 1".to_string(),
                        child: Box::new(fader_spec("fader")),
                    }],
                    selection: None,
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                })],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host, ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();
        // The tab cell carries a debug selector; the header row adds
        // its 1 px bottom border on top of the cell's height.
        let tab_height = cx
            .debug_bounds("tabs-tab-0")
            .map(|b| f32::from(b.size.height))
            .expect("tab header cell painted");
        view.update(cx, |v, _cx| {
            let fader = canvas_height_px(v, "fader");
            let expected = TEST_WINDOW_HEIGHT - tab_height - 1.0;
            assert!(
                fader > 120.0,
                "sole growing child fills the body remainder, not min_h: {fader}"
            );
            assert!(
                (fader - expected).abs() <= 0.5,
                "fader height equals the tab-body remainder: fader={fader} expected={expected}"
            );
        });
    }

    /// Toggle click → atomic set: each click flips the binary value
    /// through the headless contract, and the re-rendered control
    /// reflects the new state on the next click.
    #[gpui::test]
    fn rvf_view_toggle_click_flips_binary(cx: &mut TestAppContext) {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![toggle_spec("mute")],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        let (view, ref mut cx) =
            cx.add_window_view(|_window, _cx| RvfView::new(host, ViewPalette::fallback(), |_| {}));
        cx.run_until_parked();

        // The toggle is the 32x24 cell at the window origin.
        let at = point(px(16.0), px(12.0));
        let committed = |cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, _cx| {
                v.host
                    .observe(&ComponentKey("mute".to_string()))
                    .and_then(|s| s.committed)
                    .map(|c| c.normalized)
            })
        };
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(committed(cx), Some(1.0));
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(committed(cx), Some(0.0));
    }

    /// Issue #421 Fake/GPUI parity — the shared fixture the Fake side
    /// (`ruviform-ui-test/tests/driver_parity.rs`) also reads.
    fn parity_fixture() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ruviform-ui-test/fixtures/driver-lab/parity/new-kinds.json"
        );
        let text = std::fs::read_to_string(path).expect("read parity fixture");
        serde_json::from_str(&text).expect("parse parity fixture")
    }

    fn parity_view(fx: &serde_json::Value) -> ViewSpec {
        serde_json::from_value(fx["view"].clone()).expect("ViewSpec from parity fixture")
    }

    fn parity_host(fx: &serde_json::Value) -> ViewHost {
        let mut host = ViewHost::new(
            ViewInstanceId::new(421).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(parity_view(fx)).expect("mount parity fixture");
        host.drain_events();
        host
    }

    fn fixture_strings(v: &serde_json::Value) -> Vec<String> {
        v.as_array()
            .expect("array")
            .iter()
            .map(|s| s.as_str().expect("string").to_string())
            .collect()
    }

    fn command_kinds(collected: &RefCell<Vec<Intent>>) -> Vec<String> {
        collected
            .borrow()
            .iter()
            .filter(|i| i.op == COMMAND_INTENT_OP)
            .filter_map(|i| {
                i.params
                    .get("intent")?
                    .get("kind")?
                    .as_str()
                    .map(str::to_string)
            })
            .collect()
    }

    fn assert_near(actual: f32, expected: Option<f64>) {
        let e = expected.expect("fixture number");
        assert!((f64::from(actual) - e).abs() < 1e-3, "{actual} != {e}");
    }

    /// Drawn Meter bars and `TimeAxis` marks equal the shared fixture's
    /// `expect` plan — the GPUI half of the Fake/GPUI parity contract.
    #[test]
    fn parity_new_kinds_plans_match_shared_fixture() {
        let fx = parity_fixture();
        let ComponentSpec::Panel(panel) = &parity_view(&fx).root else {
            panic!("parity fixture root must be a panel");
        };
        let meter = panel
            .children
            .iter()
            .find_map(|c| match c {
                ComponentSpec::Meter(m) => Some(m),
                _ => None,
            })
            .expect("meter");
        let axis = panel
            .children
            .iter()
            .find_map(|c| match c {
                ComponentSpec::TimeAxis(t) => Some(t),
                _ => None,
            })
            .expect("time_axis");

        let bars = meter_bar_plan(meter);
        let want_bars = fx["expect"]["meter"]["drawnBars"].as_array().expect("bars");
        assert_eq!(bars.len(), want_bars.len(), "drawn bar count");
        for (bar, want) in bars.iter().zip(want_bars) {
            assert_eq!(u64::try_from(bar.channel).ok(), want["channel"].as_u64());
            assert_near(bar.x0, want["x0"].as_f64());
            assert_near(bar.x1, want["x1"].as_f64());
            assert_near(bar.peak, want["peak"].as_f64());
            assert_near(bar.rms.expect("rms"), want["rms"].as_f64());
        }

        let marks = axis_mark_plan(axis);
        let want_marks = fx["expect"]["timeAxis"]["drawnMarks"]
            .as_array()
            .expect("marks");
        assert_eq!(marks.len(), want_marks.len(), "drawn mark count");
        for (mark, want) in marks.iter().zip(want_marks) {
            assert_near(mark.x, want["x"].as_f64());
            assert_eq!(Some(mark.major), want["major"].as_bool(), "major");
            assert_eq!(Some(mark.label.as_str()), want["label"].as_str(), "label");
        }

        let ComponentSpec::Spectrogram(spectrogram) = panel
            .children
            .iter()
            .find(|c| matches!(c, ComponentSpec::Spectrogram(_)))
            .expect("spectrogram")
        else {
            unreachable!("found by matches!")
        };
        let cells = spectrogram_cell_plan(spectrogram);
        let want_cells = fx["expect"]["spectrogram"]["drawnCells"]
            .as_array()
            .expect("cells");
        assert_eq!(cells.len(), want_cells.len(), "drawn cell count");
        for (cell, want) in cells.iter().zip(want_cells) {
            assert_near(cell.x0, want["x0"].as_f64());
            assert_near(cell.x1, want["x1"].as_f64());
            assert_near(cell.y0, want["y0"].as_f64());
            assert_near(cell.y1, want["y1"].as_f64());
            assert_near(cell.intensity, want["intensity"].as_f64());
        }
    }

    /// Spectrogram gap columns (`count == 0`), non-finite magnitudes and
    /// viewport-culled columns draw nothing; magnitudes clamp to the
    /// declared range; row 0 (lowest Hz) sits at the bottom.
    #[test]
    fn spectrogram_plan_skips_gaps_and_clamps() {
        let column = |start, end, count, magnitudes: Vec<f64>| SpectrogramColumn {
            start,
            end,
            count,
            magnitudes,
        };
        let spectrogram = SpectrogramSpec {
            key: ComponentKey("s".to_string()),
            viewport: 0..300,
            rows: 2,
            magnitude_range: 0.0..1.0,
            columns: vec![
                column(0, 100, 100, vec![f64::NAN, 0.5]),
                column(100, 200, 0, vec![1.0, 1.0]),
                column(200, 300, 100, vec![3.0, -1.0]),
                column(300, 400, 100, vec![1.0, 1.0]),
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        let cells = spectrogram_cell_plan(&spectrogram);
        assert_eq!(
            cells.len(),
            3,
            "NaN, count==0 and culled cells draw nothing"
        );
        assert!((cells[0].intensity - 0.5).abs() < f32::EPSILON);
        assert!(
            (cells[0].y0 - 0.0).abs() < f32::EPSILON,
            "row 1 sits at the top"
        );
        assert!((cells[0].y1 - 0.5).abs() < f32::EPSILON);
        assert!(
            (cells[1].intensity - 1.0).abs() < f32::EPSILON,
            "over-range clamps"
        );
        assert!(
            (cells[2].intensity - 0.0).abs() < f32::EPSILON,
            "under-range clamps"
        );
        assert!(
            (cells[1].y0 - 0.5).abs() < f32::EPSILON,
            "row 0 sits at the bottom"
        );
    }

    /// Gap bins (`count == 0`) and non-finite peaks draw nothing; a
    /// non-finite RMS keeps the peak bar; over-range levels clamp to the
    /// band; an out-of-range tick is culled.
    #[test]
    fn meter_and_axis_plans_skip_gaps_and_clamp() {
        let bin = |start, end, peak: f64, rms: f64, count| MeterBin {
            start,
            end,
            peak,
            rms,
            count,
        };
        let meter = MeterSpec {
            key: ComponentKey("m".to_string()),
            channels: 1,
            channel_levels: vec![vec![
                bin(0, 100, f64::NAN, f64::NAN, 100),
                bin(100, 200, 0.5, f64::NAN, 100),
                bin(200, 300, 2.0, 0.1, 0),
                bin(300, 400, 3.0, 0.2, 100),
                bin(350, 300, 0.5, 0.2, 10),
            ]],
            viewport: 0..400,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        let bars = meter_bar_plan(&meter);
        assert_eq!(bars.len(), 2, "NaN peak and count==0 bins draw nothing");
        assert_eq!(bars[0].rms, None, "non-finite RMS keeps the peak only");
        assert!(
            (bars[1].peak - 1.0).abs() < f32::EPSILON,
            "over-range peak clamps"
        );

        let axis = TimeAxisSpec {
            key: ComponentKey("t".to_string()),
            viewport: 100..200,
            ticks: vec![
                AxisTick {
                    at: 99.0,
                    label: "before".into(),
                    major: true,
                },
                AxisTick {
                    at: 150.0,
                    label: "mid".into(),
                    major: false,
                },
                AxisTick {
                    at: 200.0,
                    label: "end".into(),
                    major: true,
                },
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        let marks = axis_mark_plan(&axis);
        assert_eq!(
            marks.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            ["mid", "end"]
        );
        assert!(
            (marks[0].x - 0.5).abs() < f32::EPSILON,
            "culled ticks keep fractions"
        );
    }

    /// Issue #435 Fake/GPUI parity — the Label/Table fixture the Fake side
    /// (`ruviform-ui-test/tests/driver_parity.rs`) also reads.
    fn label_table_fixture() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../ruviform-ui-test/fixtures/driver-lab/parity/label-table.json"
        );
        let text = std::fs::read_to_string(path).expect("read label-table fixture");
        serde_json::from_str(&text).expect("parse label-table fixture")
    }

    /// Drawn Table rows equal the fixture plan, and the drawn grid is the
    /// same grid as the contract's a11y tree (header row included).
    #[test]
    fn parity_label_table_plans_match_shared_fixture() {
        let fx = label_table_fixture();
        let ComponentSpec::Panel(panel) = &parity_view(&fx).root else {
            panic!("label-table fixture root must be a panel");
        };
        let table_node = panel
            .children
            .iter()
            .find(|c| matches!(c, ComponentSpec::Table(_)))
            .expect("table");
        let ComponentSpec::Table(table) = table_node else {
            unreachable!("found a table above");
        };

        let plan = table_plan(table);
        assert_eq!(
            plan.header,
            fixture_strings(&fx["expect"]["table"]["drawnHeader"])
        );
        let want_rows = fx["expect"]["table"]["drawnRows"]
            .as_array()
            .expect("drawnRows");
        let want: Vec<Vec<Option<String>>> = want_rows
            .iter()
            .map(|row| {
                row.as_array()
                    .expect("row")
                    .iter()
                    .map(|c| c.as_str().map(str::to_string))
                    .collect()
            })
            .collect();
        assert_eq!(plan.rows, want);

        let grid: Vec<Vec<Option<String>>> = table_node
            .a11y_node()
            .expect("table a11y")
            .children
            .iter()
            .map(|row| {
                row.children
                    .iter()
                    .map(|cell| cell.value.as_ref().map(CellValue::to_string))
                    .collect()
            })
            .collect();
        let drawn: Vec<Vec<Option<String>>> =
            std::iter::once(plan.header.iter().cloned().map(Some).collect())
                .chain(plan.rows.iter().cloned())
                .collect();
        assert_eq!(grid, drawn, "drawn grid == a11y grid");
    }

    /// Declared column and row order survive the plan, and a missing cell
    /// keeps its column position instead of shifting the cells after it.
    #[test]
    fn table_plan_keeps_order_and_missing_cells() {
        let table = TableSpec {
            key: ComponentKey("t".to_string()),
            columns: vec!["a".into(), "b".into(), "c".into()],
            rows: vec![
                vec![
                    None,
                    Some(CellValue::Text("x".into())),
                    Some(CellValue::Number(2.0)),
                ],
                vec![Some(CellValue::Text("y".into())), None, None],
            ],
            selection: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        let plan = table_plan(&table);
        assert_eq!(plan.header, ["a", "b", "c"]);
        assert_eq!(
            plan.rows,
            vec![
                vec![None, Some("x".to_string()), Some("2".to_string())],
                vec![Some("y".to_string()), None, None],
            ]
        );
    }

    /// The Label/Table fixture mounts and paints through the real element
    /// path (a missing cell and a dim header included) in one frame.
    #[gpui::test]
    fn rvf_view_parity_label_table_renders(cx: &mut TestAppContext) {
        let fx = label_table_fixture();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(parity_host(&fx), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert!(
                v.host
                    .observe(&ComponentKey("events".to_string()))
                    .is_some()
            );
        });
    }

    /// Plans `root` through a mounted host, as the observer does.
    fn drawn_of(root: ComponentSpec) -> Vec<(ComponentKey, DrawPlan)> {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec { root }).expect("mount");
        drawn_plans(&host, &BTreeMap::new())
    }

    /// `drawn_plans` walks the tree the way `element_for` paints it: a
    /// Panel paints every child, a Tabs strip only its displayed tab.
    #[test]
    fn drawn_plans_follow_paint_tree() {
        let meter = |key_name: &str| {
            ComponentSpec::Meter(MeterSpec {
                key: ComponentKey(key_name.to_string()),
                channels: 1,
                channel_levels: vec![vec![MeterBin {
                    start: 0,
                    end: 100,
                    peak: 0.5,
                    rms: 0.2,
                    count: 100,
                }]],
                viewport: 0..100,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })
        };
        let tab = |key_name: &str| TabSpec {
            key: ComponentKey(format!("tab.{key_name}")),
            title: key_name.to_string(),
            child: Box::new(meter(key_name)),
        };
        let tabs = ComponentSpec::Tabs(TabsSpec {
            key: ComponentKey("tabs".to_string()),
            active: 1,
            tabs: vec![tab("hidden"), tab("shown")],
            selection: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        let root = ComponentSpec::Panel(PanelSpec {
            key: ComponentKey("root".to_string()),
            title: None,
            children: vec![meter("first"), tabs],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        let keys: Vec<String> = drawn_of(root).into_iter().map(|(key, _)| key.0).collect();
        assert_eq!(keys, ["first", "shown"]);
    }

    /// Gap bins (`count == 0` or a non-finite min/max) are absent from the
    /// Waveform plan; the painted bins keep their frame ranges per channel.
    #[test]
    fn waveform_plan_keeps_only_painted_bins() {
        let bin = |start, end, min: f64, max: f64, count| WaveformBin {
            start,
            end,
            min,
            max,
            rms: 0.1,
            count,
        };
        let waveform = ComponentSpec::Waveform(WaveformSpec {
            key: ComponentKey("wave".to_string()),
            sample_rate: 48_000,
            channels: 2,
            frames: 300,
            viewport: 0..300,
            channel_bins: vec![
                vec![
                    bin(0, 100, -0.5, 0.5, 100),
                    bin(100, 200, 0.0, 0.0, 0),
                    bin(200, 300, f64::NAN, f64::NAN, 100),
                ],
                vec![bin(0, 300, -1.0, 1.0, 300)],
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        let plans = drawn_of(waveform);
        let [(key, DrawPlan::Waveform(channels))] = plans.as_slice() else {
            panic!("one waveform plan");
        };
        assert_eq!(key.0, "wave");
        assert_eq!(channels, &vec![vec![0..100], vec![0..300]]);
    }

    /// Knob and Toggle gestures through the real element path mint the
    /// same intent kinds as the fixture, and the new kinds lay out and
    /// paint in the same frame.
    #[gpui::test]
    fn rvf_view_parity_new_kinds_gesture_and_render(cx: &mut TestAppContext) {
        let fx = parity_fixture();
        let collected = Rc::new(RefCell::new(Vec::<Intent>::new()));
        let sink = collected.clone();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(parity_host(&fx), ViewPalette::fallback(), move |i| {
                sink.borrow_mut().push(i);
            })
        });
        cx.run_until_parked();

        // The toggle is the first child — the 32x24 cell at the origin.
        cx.simulate_mouse_down(
            point(px(16.0), px(12.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();
        assert_eq!(
            command_kinds(&collected),
            fixture_strings(&fx["expect"]["toggle"]["intents"])
        );
        let toggled = view.update(cx, |v, _cx| {
            v.host
                .observe(&ComponentKey("toggle".to_string()))
                .and_then(|s| s.committed)
                .map(|c| c.normalized)
        });
        assert_eq!(
            toggled,
            fx["expect"]["toggle"]["committedAfterClick"].as_f64()
        );
        collected.borrow_mut().clear();

        // The knob's bounds are recorded at prepaint; drag up through its center.
        let knob = view.update(cx, |v, _cx| {
            v.bounds
                .borrow()
                .bounds_of(&ComponentKey("knob".to_string()))
                .expect("knob bounds")
        });
        let c = knob.center();
        let mid = point(c.x, c.y - px(20.0));
        let end = point(c.x, c.y - px(40.0));
        cx.simulate_mouse_down(c, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_move(mid, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            command_kinds(&collected),
            fixture_strings(&fx["expect"]["knob"]["intents"])
        );
    }

    /// `ui_dvr_02` GPUI lane: the view reconciles the new kinds with
    /// stable keys — a dropped key is removed, a surviving key keeps its
    /// identity — and the reconciled view still renders.
    #[gpui::test]
    fn rvf_view_parity_new_kinds_mount_reconcile(cx: &mut TestAppContext) {
        let fx = parity_fixture();
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(parity_host(&fx), ViewPalette::fallback(), |_| {})
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            let mut next = parity_view(&fx);
            if let ComponentSpec::Panel(p) = &mut next.root {
                p.children.retain(|c| c.key().0 != "toggle");
            }
            let generation = v.host.generation();
            let ops = v.host.update(next, generation).expect("reconcile");
            assert!(ops.contains(&ProjectionOp::Removed {
                key: ComponentKey("toggle".to_string()),
            }));
            assert!(v.host.observe(&ComponentKey("knob".to_string())).is_some());
        });
        cx.run_until_parked();
    }

    /// Window-wide mouse-up recovers a control's orientation through
    /// `find_control`; a vertical Knob must not fall back to horizontal.
    #[test]
    fn find_control_resolves_knob_orientation() {
        let knob = ComponentSpec::Knob(ControlSpec {
            key: ComponentKey("knob".to_string()),
            control_id: None,
            target: None,
            descriptor: ValueDescriptor::ranged(0.0, 1.0),
            orientation: Orientation::Vertical,
            detach_policy: DetachPolicy::Cancel,
            unsupported: false,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        let found = find_control(&knob, &ComponentKey("knob".to_string())).expect("knob");
        assert_eq!(found.orientation, Orientation::Vertical);
    }

    /// `Tabs` whose first tab holds a `NativeSlot` for `slot_key` —
    /// the docked-editor layout the slot glue is measured against.
    #[cfg(target_os = "windows")]
    fn tabs_with_native_slot(slot_key: &ComponentKey) -> ComponentSpec {
        use ruviform_ui::view::{NativeSlotSpec, TabSpec, TabsSpec};
        let slot_component = ComponentSpec::NativeSlot(NativeSlotSpec {
            key: slot_key.clone(),
            min_size: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        });
        ComponentSpec::Tabs(TabsSpec {
            key: ComponentKey("tabs".to_string()),
            active: 0,
            tabs: vec![
                TabSpec {
                    key: ComponentKey("tab.editor".to_string()),
                    title: "Editor".to_string(),
                    child: Box::new(slot_component),
                },
                TabSpec {
                    key: ComponentKey("tab.mixer".to_string()),
                    title: "Mixer".to_string(),
                    child: Box::new(ComponentSpec::Panel(PanelSpec {
                        key: ComponentKey("mixer".to_string()),
                        title: None,
                        children: vec![],
                        visual: ComponentVisualState::default(),
                        a11y: A11ySpec::default(),
                    })),
                },
            ],
            selection: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })
    }

    /// Declares a Hidden slot on `window`'s canonical adapter and
    /// binds it to `key` — the consumer-side mount flow.
    #[cfg(target_os = "windows")]
    fn declare_and_bind(
        driver: &mut crate::GpuiDriver,
        window: ruviform_ui::WindowId,
        view_id: ViewInstanceId,
        key: &ComponentKey,
    ) -> SurfaceSlotId {
        use ruviform_ui::{
            LogicalRect, SlotCapabilities, SlotGeometry, SlotSpec, SlotVisibility, Support,
        };
        let caps = SlotCapabilities {
            attach_parent: Support::Supported,
            hide_show: Support::Supported,
            clip: Support::Supported,
            ..SlotCapabilities::default()
        };
        let slot = driver
            .surface()
            .declare_slot(SlotSpec {
                window,
                view: view_id,
                geometry: SlotGeometry {
                    rect: LogicalRect {
                        x: 0.0,
                        y: 0.0,
                        width: 0.0,
                        height: 0.0,
                    },
                    scale_factor: 1.0,
                },
                visibility: SlotVisibility::Hidden,
                capabilities: caps,
            })
            .expect("declare slot");
        driver
            .bind_native_slot(window, key.clone(), slot)
            .expect("bind slot");
        slot
    }

    /// Panel/Tab → slot-port glue: a bound `NativeSlot` painted in
    /// the active tab gets geometry/clip/visible; switching to a tab
    /// where it is absent suppresses it `Hidden` — all asserted on
    /// the canonical adapter's event ledger (Issue #387 × #388).
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn rvf_view_native_slot_projects_layout(cx: &mut TestAppContext) {
        use ruviform_ui::{SlotEvent, WindowDriver};

        let key = ComponentKey("dock.editor".to_string());
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let view_id = ViewInstanceId::new(1).expect("nonzero");
        let slot = declare_and_bind(&mut driver, window, view_id, &key);
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();

        let mut host = ViewHost::new(view_id, AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![tabs_with_native_slot(&key)],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();

        let inbox = Rc::new(RefCell::new(Vec::new()));
        let mount_adapter = adapter.clone();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host,
                None,
                &sink,
                ViewChannels {
                    inbox,
                    slots: SlotMount {
                        adapter: mount_adapter,
                        bindings,
                    },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        view.update(cx, |v, _cx| {
            assert_canvas_bounds_nonzero(v, &["dock.editor"]);
        });

        // Painted + bound → geometry, clip, Visible all projected.
        {
            let spec = adapter
                .spec(slot)
                .expect("surface borrow")
                .expect("slot spec on canonical adapter");
            assert!(
                spec.geometry.rect.width > 0.0 && spec.geometry.rect.height > 0.0,
                "painted bounds projected: {:?}",
                spec.geometry.rect
            );
            assert_eq!(spec.visibility, SlotVisibility::Visible);
        }

        // Switch to the tab without the slot → suppressed Hidden.
        view.update(cx, |v, cx| {
            let generation = v.host.generation();
            let mut spec = v.host.spec().expect("spec").clone();
            if let ComponentSpec::Panel(p) = &mut spec.root
                && let ComponentSpec::Tabs(t) = &mut p.children[0]
            {
                t.active = 1;
            }
            v.host.update(spec, generation).expect("switch tab");
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        {
            let spec = adapter
                .spec(slot)
                .expect("surface borrow")
                .expect("slot spec");
            assert_eq!(
                spec.visibility,
                SlotVisibility::Hidden,
                "unpainted bound slot suppressed"
            );
        }
        let events = adapter.drain_events().expect("surface borrow");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SlotEvent::GeometryChanged { slot: s } if *s == slot)),
            "geometry event recorded: {events:?}"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, SlotEvent::VisibilityChanged { slot: s } if *s == slot)),
            "visibility event recorded: {events:?}"
        );
    }

    /// A mounted fader view with a driver-wired inbox — the seam a
    /// consumer's `post_event` replies travel through.
    fn mount_view_with_inbox(
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<RvfView>, Rc<RefCell<Vec<Event>>>) {
        use ruviform_ui::WindowDriver;
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();
        let inbox = Rc::new(RefCell::new(Vec::new()));
        let inbox_view = inbox.clone();
        let (view, _cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host_with_fader(),
                None,
                &sink,
                ViewChannels {
                    inbox: inbox_view,
                    slots: SlotMount { adapter, bindings },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        (view, inbox)
    }

    /// Begins + commits a gesture on `key` inside the view and
    /// returns the minted commit `command_id`.
    fn commit_in_view(
        view: &gpui::Entity<RvfView>,
        cx: &mut TestAppContext,
        gesture: &str,
    ) -> String {
        view.update(cx, |v, _cx| commit_on_host(&mut v.host, gesture))
    }

    /// Begins + commits a gesture on the `fader` control of `host`
    /// and returns the minted commit `command_id`. Works on a bare
    /// host, so a driver test can mint a pending command before the
    /// view is mounted.
    fn commit_on_host(host: &mut ViewHost, gesture: &str) -> String {
        let generation = host.generation();
        let key = ComponentKey("fader".to_string());
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Begin {
                gesture_id: gesture.to_string(),
                source: InputSource::from(InputSource::POINTER),
                origin_view: None,
                target: None,
                at: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("begin");
        host.dispatch_input(
            generation,
            &key,
            ControlInput::Commit {
                gesture_id: gesture.to_string(),
                value: None,
                modifiers: None,
                seq: None,
            },
        )
        .expect("commit");
        host.drain_events()
            .into_iter()
            .filter_map(|e| match e {
                ViewEvent::Intent {
                    intent: ruviform_ui::behavior::CommandIntent::Commit { .. },
                    command_id,
                    ..
                } => Some(command_id),
                _ => None,
            })
            .next_back()
            .expect("commit minted")
    }

    fn view_phase(
        view: &gpui::Entity<RvfView>,
        cx: &mut TestAppContext,
    ) -> ruviform_ui::behavior::CommandPhase {
        use ruviform_ui::behavior::CommandPhase;
        view.update(cx, |v, _cx| {
            v.host.binding("fader").map_or(
                CommandPhase::Idle,
                ruviform_ui::behavior::CommandBinding::phase,
            )
        })
    }

    /// `Result.ok` is a transport ack, not a semantic receipt: a
    /// typed `queued` keeps the head pending (still ack-bound, never
    /// faked `Applied`), and a later projection cannot retire a head
    /// that never reached `applied` rank.
    #[gpui::test]
    fn rvf_view_inbox_queued_receipt_keeps_head(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::CommandPhase;
        let (view, inbox) = mount_view_with_inbox(cx);
        cx.run_until_parked();
        let cmd = commit_in_view(&view, cx, "g1");
        inbox.borrow_mut().push(Event::result_ok(
            cmd.clone(),
            serde_json::json!({"status": "queued", "revision": 1}),
        ));
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Accepted);
        // An advancing projection proves domain state — but the head
        // still answers "did my command land": only an applied/terminal
        // receipt retires it.
        inbox.borrow_mut().push(Event::Notify {
            seq: 1,
            data: serde_json::json!({
                "control_id": "fader",
                "revision": 2,
                "value": 0.8
            }),
        });
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Accepted);
        let pending = view.update(cx, |v, _cx| {
            v.host
                .binding("fader")
                .and_then(|b| b.state().pending_command_id)
        });
        assert_eq!(pending.as_deref(), Some(cmd.as_str()));
    }

    /// `applied` then an advancing projection — the canonical
    /// settle path: head retires on the observed truth.
    #[gpui::test]
    fn rvf_view_inbox_applied_then_projection_observed(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::CommandPhase;
        let (view, inbox) = mount_view_with_inbox(cx);
        cx.run_until_parked();
        let cmd = commit_in_view(&view, cx, "g1");
        inbox.borrow_mut().push(Event::result_ok(
            cmd,
            serde_json::json!({"status": "applied", "revision": 3}),
        ));
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Applied);
        inbox.borrow_mut().push(Event::Notify {
            seq: 2,
            data: serde_json::json!({
                "control_id": "fader",
                "revision": 4,
                "value": 0.9
            }),
        });
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Observed);
    }

    /// Issue #423: a receipt posted through the driver before the window
    /// is `Ready` is held in the window inbox, then projected into the
    /// mounted view once the window opens — the head retires to
    /// `Applied` in the rendered binding. The headless lifecycle fixture
    /// only counts the inbox; this checks the projection itself.
    #[gpui::test]
    fn rvf_driver_late_receipt_projects_into_view_after_ready(cx: &mut TestAppContext) {
        use ruviform_ui::WindowDriver;
        use ruviform_ui::behavior::CommandPhase;
        let mut host = host_with_fader();
        let cmd = commit_on_host(&mut host, "late-g1");
        let mut driver = crate::GpuiDriver::new();
        let window = driver
            .create_view_window(
                &ruviform_ui::WindowSpec::default(),
                crate::ViewMount { host, theme: None },
            )
            .expect("create view window");
        driver.post_event(
            window,
            &Event::result_ok(cmd, serde_json::json!({"status": "applied", "revision": 3})),
        );
        assert_eq!(driver.inbox_len_for_test(window), 1);
        driver.settle_for_test(cx, |_, _| {});
        let view = driver.view_for_test(cx, window).expect("mounted view");
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(driver.inbox_len_for_test(window), 0);
        assert_eq!(view_phase(&view, cx), CommandPhase::Applied);
    }

    /// Issue #414: an authoritative projection must reach the value
    /// the renderer actually paints. `control_element` reads
    /// `snapshot.display.normalized` — this test asserts that exact
    /// field through the real inbox → `apply_projection` path, not
    /// merely that `observed` was recorded.
    #[gpui::test]
    fn rvf_view_inbox_projection_updates_controlled_display(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::CommandPhase;
        let (view, inbox) = mount_view_with_inbox(cx);
        cx.run_until_parked();
        // Baseline: the descriptor default is what the renderer reads.
        let before = view.update(cx, |v, _cx| {
            v.host
                .observe(&ComponentKey("fader".to_string()))
                .and_then(|s| s.display)
                .map(|d| d.normalized)
        });
        assert_eq!(before, Some(0.5));

        // Idle external nonzero update through the wire envelope.
        inbox.borrow_mut().push(Event::Notify {
            seq: 1,
            data: serde_json::json!({
                "control_id": "fader",
                "revision": 1,
                "value": {"normalized": 0.8}
            }),
        });
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        let after = view.update(cx, |v, _cx| {
            let snap = v
                .host
                .observe(&ComponentKey("fader".to_string()))
                .expect("snapshot");
            (snap.display.map(|d| d.normalized), snap.phase)
        });
        let (Some(after_n), CommandPhase::Observed) = after else {
            panic!("projection must land as observed display: {after:?}");
        };
        assert!((after_n - 0.8).abs() < 1e-9, "display={after_n}");
    }

    /// Issue #414: mid-gesture the authoritative write must not
    /// overwrite the local preview; once the gesture ends the staged
    /// truth becomes the displayed value.
    #[gpui::test]
    fn rvf_view_inbox_projection_defers_to_active_gesture(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::CommandPhase;
        let (view, inbox) = mount_view_with_inbox(cx);
        cx.run_until_parked();
        // Begin + preview a local drag to 0.7.
        view.update(cx, |v, _cx| {
            let generation = v.host.generation();
            let key = ComponentKey("fader".to_string());
            v.host
                .dispatch_input(
                    generation,
                    &key,
                    ControlInput::Begin {
                        gesture_id: "g1".to_string(),
                        source: InputSource::from(InputSource::POINTER),
                        origin_view: None,
                        target: None,
                        at: None,
                        modifiers: None,
                        seq: None,
                    },
                )
                .expect("begin");
            v.host
                .dispatch_input(
                    generation,
                    &key,
                    ControlInput::Preview {
                        gesture_id: "g1".to_string(),
                        value: ValueInput::Normalized(0.7),
                        modifiers: None,
                        seq: None,
                    },
                )
                .expect("preview");
        });
        // The projection lands while the gesture is active: observed
        // records it, but the display keeps the preview.
        inbox.borrow_mut().push(Event::Notify {
            seq: 1,
            data: serde_json::json!({
                "control_id": "fader",
                "revision": 1,
                "value": {"normalized": 0.3}
            }),
        });
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        let during = view.update(cx, |v, _cx| {
            let snap = v
                .host
                .observe(&ComponentKey("fader".to_string()))
                .expect("snapshot");
            (snap.display.map(|d| d.normalized), snap.phase)
        });
        let (Some(during_n), CommandPhase::Preview) = during else {
            panic!("preview must win mid-gesture: {during:?}");
        };
        assert!((during_n - 0.7).abs() < 1e-9, "display={during_n}");
        // Commit: the staged authoritative value takes the display.
        view.update(cx, |v, _cx| {
            let generation = v.host.generation();
            v.host
                .dispatch_input(
                    generation,
                    &ComponentKey("fader".to_string()),
                    ControlInput::Commit {
                        gesture_id: "g1".to_string(),
                        value: None,
                        modifiers: None,
                        seq: None,
                    },
                )
                .expect("commit");
        });
        let after = view.update(cx, |v, _cx| {
            v.host
                .observe(&ComponentKey("fader".to_string()))
                .and_then(|s| s.display)
                .map(|d| d.normalized)
        });
        let Some(after_n) = after else {
            panic!("display missing after commit");
        };
        assert!((after_n - 0.3).abs() < 1e-9, "display={after_n}");
    }

    /// Terminal and malformed replies stay honest: `ok:false` and an
    /// unrecognized typed status both read `Rejected` (the latter
    /// preserving the raw status in the detail), while a bare `ok`
    /// with no status is `Accepted` — never a default `Applied`.
    #[gpui::test]
    fn rvf_view_inbox_terminal_and_unknown_status(cx: &mut TestAppContext) {
        use ruviform_ui::behavior::CommandPhase;
        use ruviform_ui::ipc::ErrorBody;
        let (view, inbox) = mount_view_with_inbox(cx);
        cx.run_until_parked();

        let cmd = commit_in_view(&view, cx, "g1");
        inbox.borrow_mut().push(Event::result_err(
            cmd,
            ErrorBody::new("service_error", "domain refused"),
        ));
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Rejected);

        let cmd = commit_in_view(&view, cx, "g2");
        inbox.borrow_mut().push(Event::result_ok(
            cmd,
            serde_json::json!({"status": "bogus"}),
        ));
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Rejected);
        let detail = view.update(cx, |v, _cx| {
            v.host
                .binding("fader")
                .and_then(|b| b.state().last_receipt)
                .and_then(|r| r.detail)
        });
        assert!(
            detail.as_deref().is_some_and(|d| d.contains("bogus")),
            "unrecognized status surfaced in detail: {detail:?}"
        );

        let cmd = commit_in_view(&view, cx, "g3");
        inbox
            .borrow_mut()
            .push(Event::result_ok(cmd, serde_json::json!({"revision": 9})));
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        assert_eq!(view_phase(&view, cx), CommandPhase::Accepted);
    }

    /// Fail-closed visibility: a painted slot whose port ops are
    /// refused (released slot — permanent `Released` on every
    /// aspect) must never be shown, and nothing is recorded on the
    /// ledger as if it had been.
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn rvf_view_native_slot_fail_closed_on_refusal(cx: &mut TestAppContext) {
        use ruviform_ui::{SlotEvent, WindowDriver};

        let key = ComponentKey("dock.editor".to_string());
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let view_id = ViewInstanceId::new(1).expect("nonzero");
        let slot = declare_and_bind(&mut driver, window, view_id, &key);
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();

        let mut host = ViewHost::new(view_id, AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![tabs_with_native_slot(&key)],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();

        // Release after binding: every port op now refuses with a
        // permanent `Released` — the painted frame must stay Hidden.
        adapter.release_slot(slot).expect("release slot");
        adapter.drain_events().expect("surface borrow");

        let inbox = Rc::new(RefCell::new(Vec::new()));
        let mount_adapter = adapter.clone();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host,
                None,
                &sink,
                ViewChannels {
                    inbox,
                    slots: SlotMount {
                        adapter: mount_adapter,
                        bindings,
                    },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.run_until_parked();

        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(
            spec.visibility,
            SlotVisibility::Hidden,
            "a refused slot is never shown"
        );
        let events = adapter.drain_events().expect("surface borrow");
        assert!(
            !events.iter().any(|e| matches!(
                e,
                SlotEvent::VisibilityChanged { slot: s } if *s == slot
            )),
            "no visibility op could have landed: {events:?}"
        );
        // The refusals are recorded honestly — the ops ran and were
        // denied, not silently skipped.
        let last_error = view.update(cx, |v, _cx| {
            v.slots.as_ref().and_then(|p| p.borrow().last_error)
        });
        assert!(
            matches!(last_error, Some(SlotError::Released)),
            "refusal recorded: {last_error:?}"
        );
    }

    #[cfg(target_os = "windows")]
    fn switch_slot_tab(v: &mut RvfView, cx: &mut Context<RvfView>, active: usize) {
        let generation = v.host.generation();
        let mut spec = v.host.spec().expect("spec").clone();
        if let ComponentSpec::Panel(p) = &mut spec.root
            && let ComponentSpec::Tabs(t) = &mut p.children[0]
        {
            t.active = active;
        }
        v.host.update(spec, generation).expect("switch tab");
        cx.notify();
    }

    /// Public-API starvation regression: a consumer holding only a
    /// `SharedSurface` clone (per-call borrows — it cannot hold a
    /// `RefMut`) can never block the renderer's pushes, so every
    /// `Visible` → `Hidden` → `Visible` transition lands honestly.
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn rvf_view_native_slot_public_api_cannot_starve_pushes(cx: &mut TestAppContext) {
        use ruviform_ui::WindowDriver;

        let key = ComponentKey("dock.editor".to_string());
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let view_id = ViewInstanceId::new(1).expect("nonzero");
        let slot = declare_and_bind(&mut driver, window, view_id, &key);
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();

        let mut host = ViewHost::new(view_id, AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![tabs_with_native_slot(&key)],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();

        let inbox = Rc::new(RefCell::new(Vec::new()));
        let mount_adapter = adapter.clone();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host,
                None,
                &sink,
                ViewChannels {
                    inbox,
                    slots: SlotMount {
                        adapter: mount_adapter,
                        bindings,
                    },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();

        // The stale-`Visible` counterexample is unconstructible
        // through the public API: the consumer keeps its
        // `SharedSurface` clone across every frame below — the only
        // thing it *can* hold — and the renderer's pushes still land.
        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(spec.visibility, SlotVisibility::Visible);

        // Visible → inactive tab: `Hidden` must land — a starved
        // push would leave the port stuck at `Visible`.
        view.update(cx, |v, cx| switch_slot_tab(v, cx, 1));
        cx.run_until_parked_with_frame();
        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(
            spec.visibility,
            SlotVisibility::Hidden,
            "inactive tab must hide an already-Visible slot"
        );

        // Back to the slot's tab: geometry + Visible project again.
        view.update(cx, |v, cx| switch_slot_tab(v, cx, 0));
        cx.run_until_parked_with_frame();
        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(
            spec.visibility,
            SlotVisibility::Visible,
            "re-painting an already-Visible slot re-projects it"
        );

        // Unbind → suppressed + forgotten; rebind → Visible again.
        driver
            .unbind_native_slot(window, &key)
            .expect("unbind slot");
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        cx.run_until_parked();
        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(spec.visibility, SlotVisibility::Hidden);
        driver
            .bind_native_slot(window, key.clone(), slot)
            .expect("rebind slot");
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(
            spec.visibility,
            SlotVisibility::Visible,
            "rebound slot is re-projected, not left at a stale state"
        );
    }

    /// Necessary-condition distinction: a driver without clip
    /// support still satisfies a frame that needs no clip (mask ==
    /// viewport → `None`), so the slot shows — while `set_clip` is
    /// never pushed at all.
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn rvf_view_native_slot_unclipped_shows_without_clip_support(cx: &mut TestAppContext) {
        use ruviform_ui::{
            LogicalRect, SlotCapabilities, SlotGeometry, SlotSpec, SlotVisibility, Support,
            WindowDriver,
        };

        let key = ComponentKey("dock.editor".to_string());
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let view_id = ViewInstanceId::new(1).expect("nonzero");
        let slot = driver
            .surface()
            .declare_slot(SlotSpec {
                window,
                view: view_id,
                geometry: SlotGeometry {
                    rect: LogicalRect {
                        x: 0.0,
                        y: 0.0,
                        width: 0.0,
                        height: 0.0,
                    },
                    scale_factor: 1.0,
                },
                visibility: SlotVisibility::Hidden,
                capabilities: SlotCapabilities {
                    attach_parent: Support::Supported,
                    hide_show: Support::Supported,
                    clip: Support::Unsupported,
                    ..SlotCapabilities::default()
                },
            })
            .expect("declare slot");
        driver
            .bind_native_slot(window, key.clone(), slot)
            .expect("bind slot");
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();
        adapter.drain_events().expect("surface borrow");

        let mut host = ViewHost::new(view_id, AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![tabs_with_native_slot(&key)],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();

        let inbox = Rc::new(RefCell::new(Vec::new()));
        let mount_adapter = adapter.clone();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host,
                None,
                &sink,
                ViewChannels {
                    inbox,
                    slots: SlotMount {
                        adapter: mount_adapter,
                        bindings,
                    },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();

        let spec = adapter
            .spec(slot)
            .expect("surface borrow")
            .expect("slot spec");
        assert_eq!(
            spec.visibility,
            SlotVisibility::Visible,
            "no clip requested → clip capability irrelevant"
        );
        // A vacuous `None` clip request is satisfied without pushing
        // `set_clip` at all — the `Unsupported` refusal the port
        // would have returned is never even attempted.
        let last_error = view.update(cx, |v, _cx| {
            v.slots.as_ref().and_then(|p| p.borrow().last_error)
        });
        assert!(
            last_error.is_none(),
            "no clip op attempted for a clip-free frame: {last_error:?}"
        );
    }

    /// Unbind → ledger drop must restore the port to the
    /// fresh-ledger invariant — hidden AND unclipped. Without the
    /// clip reset, a rebound slot's fresh `clip: None` ledger
    /// vacuously satisfies a `None` request while the port still
    /// clips to a stale rect.
    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn rvf_view_native_slot_forget_clears_clip(cx: &mut TestAppContext) {
        use ruviform_ui::WindowDriver;

        let key = ComponentKey("dock.editor".to_string());
        let mut driver = crate::GpuiDriver::new();
        let window = WindowDriver::create_window(&mut driver, &ruviform_ui::WindowSpec::default())
            .expect("reserve window");
        let view_id = ViewInstanceId::new(1).expect("nonzero");
        let slot = declare_and_bind(&mut driver, window, view_id, &key);
        let bindings = driver.slot_binding_map(window).expect("binding map");
        let sink = driver.intent_sink(window);
        let adapter = driver.surface();

        let mut host = ViewHost::new(view_id, AttachEpoch::new(1));
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("root".to_string()),
                title: None,
                children: vec![tabs_with_native_slot(&key)],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();

        let inbox = Rc::new(RefCell::new(Vec::new()));
        let mount_adapter = adapter.clone();
        let (view, ref mut cx) = cx.add_window_view(move |window, cx| {
            RvfView::mounted(
                host,
                None,
                &sink,
                ViewChannels {
                    inbox,
                    slots: SlotMount {
                        adapter: mount_adapter,
                        bindings,
                    },
                    bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                    outside_host_popups: None,
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(
            adapter
                .spec(slot)
                .expect("surface borrow")
                .expect("spec")
                .visibility,
            SlotVisibility::Visible
        );

        // Stage a previously-applied clip on both sides — the
        // port's recorded clip and the renderer's dedupe ledger —
        // as if an earlier frame had required a real clip mask.
        let stale_clip = LogicalRect {
            x: 4.0,
            y: 4.0,
            width: 40.0,
            height: 40.0,
        };
        adapter
            .set_clip(slot, Some(stale_clip))
            .expect("stage port clip");
        view.update(cx, |v, _cx| {
            if let Some(proj) = &v.slots {
                proj.borrow_mut().applied.entry(slot).or_default().clip = Some(stale_clip);
            }
        });

        // Unbind → suppressed → forgotten only once port state is
        // back at hidden + unclipped.
        driver
            .unbind_native_slot(window, &key)
            .expect("unbind slot");
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked_with_frame();
        cx.run_until_parked();

        assert_eq!(
            adapter.clip_of(slot).expect("surface borrow"),
            None,
            "port clip restored to unclipped before forgetting"
        );
        let retained = view.update(cx, |v, _cx| {
            v.slots
                .as_ref()
                .is_some_and(|p| p.borrow().applied.contains_key(&slot))
        });
        assert!(!retained, "ledger entry dropped after hidden+clear");
    }

    /// Issue #463 regression gate: every spectrogram cell must paint
    /// as an opaque composite of `viz_waveform.opacity(intensity)`
    /// over `surface_bg`. Translucent cells blend `1-(1-a)^n` toward
    /// saturation wherever column frame ranges legally overlap
    /// (`ruviform-viz` `Tile::columns` shares frames when
    /// `cols > frames`), which produced the AL#179 all-blue canvas.
    /// Exercises the same `spectrogram_cell_plan` →
    /// `spectrogram_cell_color` path `spectrogram_element` paints.
    #[test]
    fn spectrogram_cell_color_is_opaque_intensity_composite() {
        /// Source-over of `src` onto an opaque `dst`, written out
        /// independently of `Rgba::blend` so the gate pins the
        /// contract rather than the helper's implementation.
        fn over(dst: Rgba, src: Rgba) -> Rgba {
            Rgba {
                r: src.r * src.a + dst.r * (1.0 - src.a),
                g: src.g * src.a + dst.g * (1.0 - src.a),
                b: src.b * src.a + dst.b * (1.0 - src.a),
                a: 1.0,
            }
        }
        fn assert_color(actual: Rgba, expected: Rgba, ctx: &str) {
            for (name, got, want) in [
                ("r", actual.r, expected.r),
                ("g", actual.g, expected.g),
                ("b", actual.b, expected.b),
                ("a", actual.a, expected.a),
            ] {
                assert!(
                    (got - want).abs() < 1e-5,
                    "{ctx}: {name} {got} != expected {want}"
                );
            }
        }

        let palette = ViewPalette::fallback();
        let (viz, surface) = (palette.viz_waveform, palette.surface_bg);
        let surface_rgb = Rgba::from(surface);
        let viz_rgb = Rgba::from(viz);

        // Endpoints: intensity 0 reveals the surface, intensity 1 the
        // full viz colour; both paint opaque.
        assert_color(
            spectrogram_cell_color(viz, surface, 0.0),
            over(surface_rgb, Rgba { a: 0.0, ..viz_rgb }),
            "intensity 0",
        );
        assert_color(
            spectrogram_cell_color(viz, surface, 1.0),
            over(surface_rgb, Rgba { a: 1.0, ..viz_rgb }),
            "intensity 1",
        );

        // A gradient stays visible: consecutive intensities produce
        // distinct opaque colours, each matching source-over.
        let levels = [0.0_f32, 0.25, 0.5, 0.75, 1.0];
        let gradient = levels.map(|i| spectrogram_cell_color(viz, surface, i));
        for pair in gradient.windows(2) {
            assert_ne!(pair[0], pair[1], "intensity gradient must stay visible");
            assert_eq!(pair[1].a, 1.0);
        }
        for (&intensity, &color) in levels.iter().zip(gradient.iter()) {
            let src = Rgba::from(viz.opacity(intensity));
            assert_color(color, over(surface_rgb, src), "gradient step");
        }

        // Contract-legal overlap: two columns covering the same frame
        // range paint identical x rects. Each cell must still emit its
        // own opaque composite so the later column wins by paint
        // order instead of alpha accumulating toward saturation.
        let spec = SpectrogramSpec {
            key: ComponentKey("spectrogram".to_string()),
            viewport: 0..2,
            rows: 2,
            magnitude_range: 0.0..1.0,
            columns: vec![
                SpectrogramColumn {
                    start: 0,
                    end: 2,
                    count: 2,
                    magnitudes: vec![1.0, 0.0],
                },
                SpectrogramColumn {
                    start: 0,
                    end: 2,
                    count: 2,
                    magnitudes: vec![0.0, 1.0],
                },
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        let cells = spectrogram_cell_plan(&spec);
        assert_eq!(cells.len(), 4, "2 columns x 2 rows");
        assert!(
            cells.iter().all(|c| c.x0.to_bits() == cells[0].x0.to_bits()
                && c.x1.to_bits() == cells[0].x1.to_bits()),
            "both columns must share the same x range"
        );
        for cell in &cells {
            let actual = spectrogram_cell_color(viz, surface, cell.intensity);
            let src = Rgba::from(viz.opacity(cell.intensity));
            assert_color(actual, over(surface_rgb, src), "overlapped cell");
        }
        // Swapped intensities under full overlap still produce
        // distinct paint colours — intensity survives into output.
        let first = spectrogram_cell_color(viz, surface, cells[0].intensity);
        let third = spectrogram_cell_color(viz, surface, cells[2].intensity);
        assert_ne!(first, third, "overlapping cells must differ by intensity");
    }

    fn panel_with(child: ComponentSpec) -> ViewHost {
        let mut host = ViewHost::new(
            ViewInstanceId::new(1).expect("nonzero"),
            AttachEpoch::new(1),
        );
        host.mount(ViewSpec {
            root: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey("panel".to_string()),
                title: None,
                children: vec![child],
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .expect("mount");
        host.drain_events();
        host
    }

    /// One warmup repaint (untimed), then a timed repaint.
    /// `notify` marks the window dirty and `flush_effects` draws
    /// it synchronously inside `update`, so the repaint cost lands
    /// inside the timed region.
    fn timed_repaint(cx: &mut TestAppContext, host: ViewHost) -> std::time::Duration {
        let (view, ref mut cx) = cx.add_window_view(|_window, _cx| {
            RvfView::new(host, ViewPalette::fallback(), |_intent| {})
        });
        cx.run_until_parked();
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked();
        let start = std::time::Instant::now();
        view.update(cx, |_v, cx| cx.notify());
        cx.run_until_parked();
        start.elapsed()
    }

    /// Issue #461 regression gate: spec-proportional canvas painters
    /// batch their per-item quads through `Window::paint_layer`, so a
    /// repaint at the contract payload ceiling stays in the
    /// tens-of-milliseconds range. Pre-fix debug measurements on this
    /// path (headless `TestAppContext`, which still builds the full
    /// `Scene`): spectrogram 6.4 s, waveform 45.2 s, meter 13.1 s —
    /// every quad paid a `BoundsTree::insert`, O(n²) overall.
    ///
    /// The budget is deliberately ~10x the measured post-fix cost
    /// (<= ~55 ms): it exists to catch an algorithmic regression back
    /// to per-item scene inserts, not to benchmark the painter.
    /// `TimeAxis` labels went through the same per-line layer cost
    /// (Issue #461 follow-up, ~0.8 s at the 1,024-tick ceiling in
    /// debug); they now share one label layer.
    #[gpui::test]
    fn rvf_view_max_payload_canvas_repaint_budget(cx: &mut TestAppContext) {
        const REPAINT_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);

        fn assert_budget(label: &str, elapsed: std::time::Duration) {
            eprintln!("{label}: {elapsed:?} per repaint");
            assert!(
                elapsed < REPAINT_BUDGET,
                "{label} repaint {elapsed:?} exceeds budget {REPAINT_BUDGET:?}"
            );
        }

        // Spectrogram at MAX_SPECTROGRAM_CELLS: 512 columns x 128 rows.
        let spectrogram = SpectrogramSpec {
            key: ComponentKey("spectrogram".to_string()),
            viewport: 0..512,
            rows: 128,
            magnitude_range: 0.0..1.0,
            columns: (0..512)
                .map(|i| SpectrogramColumn {
                    start: i,
                    end: i + 1,
                    count: 128,
                    magnitudes: vec![0.5; 128],
                })
                .collect(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        assert_budget(
            "spectrogram 65536 cells",
            timed_repaint(cx, panel_with(ComponentSpec::Spectrogram(spectrogram))),
        );

        // Waveform at MAX_WAVEFORM_BINS: 2 channels x 8192 drawn bins,
        // each with an RMS overlay (up to 2 quads per bin).
        let waveform_bins = || {
            (0..8192)
                .map(|i| WaveformBin {
                    start: i,
                    end: i + 1,
                    min: -1.0,
                    max: 1.0,
                    rms: 0.5,
                    count: 1,
                })
                .collect::<Vec<_>>()
        };
        let waveform = WaveformSpec {
            key: ComponentKey("wave".to_string()),
            sample_rate: 48_000,
            channels: 2,
            frames: 8192,
            viewport: 0..8192,
            channel_bins: vec![waveform_bins(), waveform_bins()],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        assert_budget(
            "waveform 16384 bins",
            timed_repaint(cx, panel_with(ComponentSpec::Waveform(waveform))),
        );

        // Meter at MAX_METER_BINS: 2 channels x 4096 drawn bars, each
        // with an RMS overlay (up to 2 quads per bar).
        let meter_levels = || {
            (0..4096)
                .map(|i| MeterBin {
                    start: i,
                    end: i + 1,
                    peak: 0.5,
                    rms: 0.25,
                    count: 1,
                })
                .collect::<Vec<_>>()
        };
        let meter = MeterSpec {
            key: ComponentKey("meter".to_string()),
            channels: 2,
            channel_levels: vec![meter_levels(), meter_levels()],
            viewport: 0..4096,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        assert_budget(
            "meter 8192 bins",
            timed_repaint(cx, panel_with(ComponentSpec::Meter(meter))),
        );

        // TimeAxis at MAX_TIME_AXIS_TICKS: 1024 labelled ticks. Tick
        // quads share one canvas layer (Issue #461) and labels paint
        // as shaped glyphs inside a second shared layer (Issue #461
        // follow-up); the per-tick label `div` text path regressed to
        // ~0.8 s/repaint in debug before that fix.
        let axis = TimeAxisSpec {
            key: ComponentKey("axis".to_string()),
            viewport: 0..MAX_TIME_AXIS_TICKS as u64,
            ticks: (0..MAX_TIME_AXIS_TICKS)
                .map(|i| AxisTick {
                    at: f64::from(u32::try_from(i).expect("tick cap")),
                    label: format!("0:{:02}.{:03}", i / 60, i % 60),
                    major: i % 16 == 0,
                })
                .collect(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        };
        assert_budget(
            "time axis 1024 labelled ticks",
            timed_repaint(cx, panel_with(ComponentSpec::TimeAxis(axis))),
        );
    }
}
