//! The permitted move is resolved from a single painted frame. Neither
//! the model nor the renderer infers a pane's position from a split ratio.

use serde::{Deserialize, Serialize};

use super::{DockProjection, DockProjectionError, Selection};
use crate::behavior::{CommandIntent, CommandParam, CommandParams};
use crate::dock::{DockNode, DockTarget, DockWorkspace, DropZone, ViewInstanceId};
use crate::view::{ComponentKey, ComponentSpec, TabsSpec, ViewError, ViewHost};
use crate::{LogicalRect, WindowId};

mod desktop;
pub use desktop::{DockDrop, ValidatedDockDrop};

const DROP: &str = "dock-tab-drop";
const INVALID: DockProjectionError = DockProjectionError::InvalidTabDrop;

/// Data for one projected strip, supplied by [`DockProjection::with_tab_drag`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DockTabDragSpec {
    window: WindowId,
    projection: String,
    generation: u64,
    views: Vec<ViewInstanceId>,
    native: bool,
}

impl DockTabDragSpec {
    pub(crate) fn validate(&self, tabs: &TabsSpec) -> Result<(), ViewError> {
        if tabs.selection.is_none()
            || self.views.len() != tabs.tabs.len()
            || self.native != has_native(tabs)
            || self
                .views
                .iter()
                .zip(&tabs.tabs)
                .any(|(id, tab)| tab.key.0 != format!("{}:view:{}", self.projection, id.get()))
        {
            return Err(ViewError::InvalidSpec {
                detail: format!("invalid dock tab binding for {}", tabs.key),
            });
        }
        Ok(())
    }
}

fn has_native(tabs: &TabsSpec) -> bool {
    fn contains(node: &ComponentSpec) -> bool {
        match node {
            ComponentSpec::NativeSlot(_) => true,
            ComponentSpec::Panel(p) => p.children.iter().any(contains),
            ComponentSpec::Split(s) | ComponentSpec::DockSplit { split: s, .. } => {
                s.children.iter().any(contains)
            }
            ComponentSpec::Tabs(t) | ComponentSpec::DockTabs { tabs: t, .. } => has_native(t),
            _ => false,
        }
    }
    tabs.tabs.iter().any(|tab| contains(&tab.child))
}

// A delayed Action can arrive after the layout changed but before
// the host mounted the next generation. A leaf-path check alone misses
// an ancestor resize. Compare the structural projection, not view bodies.
fn same_layout(node: &DockNode, spec: &ComponentSpec) -> bool {
    match (node, spec) {
        (DockNode::Tabs { views, active }, ComponentSpec::DockTabs { tabs, drag }) => {
            *views == drag.views && *active == tabs.active
        }
        (
            DockNode::Split {
                axis,
                ratio,
                children,
            },
            ComponentSpec::Split(split) | ComponentSpec::DockSplit { split, .. },
        ) => {
            *axis == split.axis
                && ratio.to_bits() == split.ratio.to_bits()
                && children.len() == split.children.len()
                && children
                    .iter()
                    .zip(&split.children)
                    .all(|(c, s)| same_layout(c, s))
        }
        _ => false,
    }
}

impl DockProjection {
    /// Enable header drags on the projected leaves (not on arbitrary tabs
    /// inside a consumer view). Use a fresh generation on every projection,
    /// including remounts. Mount [`Self::spec`] as usual, route selections
    /// through [`Self::select`] and releases through [`Self::apply_tab_drop`].
    #[must_use]
    pub fn with_tab_drag(mut self, generation: u64) -> Self {
        fn decorate(
            node: &mut ComponentSpec,
            generation: u64,
            window: WindowId,
            prefix: &str,
            bindings: &mut std::collections::BTreeMap<String, Selection>,
        ) {
            match node {
                ComponentSpec::Split(split) | ComponentSpec::DockSplit { split, .. } => {
                    for child in &mut split.children {
                        decorate(child, generation, window, prefix, bindings);
                    }
                }
                ComponentSpec::Tabs(tabs) | ComponentSpec::DockTabs { tabs, .. } => {
                    let Some(binding) = tabs
                        .selection
                        .as_ref()
                        .and_then(|s| bindings.get_mut(&s.target))
                    else {
                        return;
                    };
                    binding.native = has_native(tabs);
                    *node = ComponentSpec::DockTabs {
                        tabs: tabs.clone(),
                        drag: DockTabDragSpec {
                            window,
                            generation,
                            projection: prefix.to_owned(),
                            views: binding.views.clone(),
                            native: binding.native,
                        },
                    };
                }
                _ => {}
            }
        }
        decorate(
            &mut self.spec.root,
            generation,
            self.window,
            &self.prefix,
            &mut self.selections,
        );
        self.tab_generation = Some(generation);
        self
    }

    /// Apply one release from this window's Action channel. Returns
    /// `Ok(None)` for unrelated actions. A success consumes this projection's
    /// drop authority: settle the receipt and re-project before another move.
    /// Origin comes from the enclosing driver event, not a wire parameter.
    ///
    /// # Errors
    /// Reject stale, malformed, busy, foreign and native moves without
    /// changing ownership. This never opens or closes a window.
    pub fn apply_tab_drop(
        &mut self,
        workspace: &mut DockWorkspace,
        origin: WindowId,
        intent: &CommandIntent,
    ) -> Result<Option<ViewInstanceId>, DockProjectionError> {
        let CommandIntent::Action {
            target,
            control_id,
            action,
            params,
            ..
        } = intent
        else {
            return Ok(None);
        };
        if action != DROP {
            return Ok(None);
        }
        let params = params
            .as_ref()
            .and_then(serde_json::Value::as_object)
            .ok_or(INVALID)?;
        let string = |name: &str| {
            params
                .get(name)
                .and_then(serde_json::Value::as_str)
                .ok_or(INVALID)
        };
        if self.window != origin
            || params.len() != 4
            || !workspace
                .tree(origin)
                .is_some_and(|tree| same_layout(tree.root(), &self.spec.root))
            || self.tab_generation.ok_or(INVALID)?.to_string() != string("generation")?
        {
            return Err(INVALID);
        }
        let leaf = |name: &str| {
            let binding = self.selections.get(name)?;
            (!binding.native).then_some(binding)
        };
        let from = leaf(target).ok_or(INVALID)?;
        let to = leaf(string("destination")?).ok_or(INVALID)?;
        let source = string("view")?
            .parse::<u64>()
            .ok()
            .and_then(ViewInstanceId::new)
            .ok_or(INVALID)?;
        if from.key.0 != *control_id || !from.views.contains(&source) {
            return Err(INVALID);
        }
        let same_leaf = from.key == to.key;
        let operation = if let Some(index) = params.get("index") {
            let index = index
                .as_u64()
                .and_then(|i| usize::try_from(i).ok())
                .ok_or(INVALID)?;
            if !same_leaf || index >= from.views.len() || from.views[index] == source {
                return Err(INVALID);
            }
            workspace.move_tab(source, index)
        } else {
            let zone = match string("zone")? {
                "tab" if !same_leaf => DropZone::Tab,
                "left" => DropZone::Left,
                "right" => DropZone::Right,
                "top" => DropZone::Top,
                "bottom" => DropZone::Bottom,
                _ => return Err(INVALID),
            };
            let anchor = to
                .views
                .iter()
                .copied()
                .find(|id| *id != source)
                .ok_or(INVALID)?;
            workspace
                .move_view(
                    source,
                    DockTarget::Zone {
                        window: origin,
                        anchor,
                        zone,
                    },
                )
                .map(|_| ())
        };
        operation.map_err(DockProjectionError::Workspace)?;
        self.tab_generation = None;
        Ok(Some(source))
    }
}

/// One actually rendered leaf in logical window coordinates, including
/// the precise bounds of its headers in spec order. Rebuild the frame on
/// every paint; omit hidden leaves. The order of leaves is back to front.
#[derive(Clone, Debug, PartialEq)]
pub struct PaintedDockLeaf {
    key: ComponentKey,
    target: String,
    binding: DockTabDragSpec,
    strip: LogicalRect,
    headers: Vec<LogicalRect>,
    body: LogicalRect,
}

fn valid(r: LogicalRect) -> bool {
    r.x + r.width > r.x
        && r.y + r.height > r.y
        && r.x.is_finite()
        && r.y.is_finite()
        && (r.x + r.width).is_finite()
        && (r.y + r.height).is_finite()
}

fn contains(r: LogicalRect, [x, y]: [f64; 2]) -> bool {
    valid(r) && x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

impl PaintedDockLeaf {
    /// Projected tab strip identity. Only meaningful in this painted frame.
    #[must_use]
    pub const fn key(&self) -> &ComponentKey {
        &self.key
    }

    /// Header rectangles in tab order. A clipped-away tab has no hit area.
    #[must_use]
    pub fn headers(&self) -> &[LogicalRect] {
        &self.headers
    }

    /// View identities corresponding one-to-one to [`Self::headers`].
    #[must_use]
    pub fn views(&self) -> &[ViewInstanceId] {
        &self.binding.views
    }

    /// Clipped tab strip in window-logical coordinates.
    #[must_use]
    pub const fn strip(&self) -> LogicalRect {
        self.strip
    }

    /// Clipped content region in window-logical coordinates.
    #[must_use]
    pub const fn body(&self) -> LogicalRect {
        self.body
    }

    /// `strip`, `headers` and `body` must all be intersected with their active
    /// clip. Never guess an insertion point past a hidden tab.
    #[must_use]
    pub fn measured(
        key: &ComponentKey,
        target: &str,
        drag: &DockTabDragSpec,
        strip: LogicalRect,
        headers: Vec<LogicalRect>,
        body: LogicalRect,
    ) -> Option<Self> {
        if !valid(strip)
            || !valid(body)
            || headers.len() != drag.views.len()
            || headers.is_empty()
            || headers.iter().all(|&h| !valid(h))
            || headers.iter().any(|h| {
                !h.x.is_finite()
                    || !h.y.is_finite()
                    || !h.width.is_finite()
                    || !h.height.is_finite()
            })
            || headers.windows(2).any(|pair| {
                valid(pair[0]) && valid(pair[1]) && midpoint(pair[0]) >= midpoint(pair[1])
            })
        {
            return None;
        }
        Some(Self {
            key: key.clone(),
            target: target.to_owned(),
            binding: drag.clone(),
            strip,
            headers,
            body,
        })
    }

    fn live(&self, frame: &[Self]) -> bool {
        let mut matching = frame.iter().filter(|leaf| self.key == leaf.key);
        matching.next() == Some(self) && matching.next().is_none()
    }
}

fn midpoint(r: LogicalRect) -> f64 {
    r.x + r.width / 2.
}

#[derive(Clone, Debug, PartialEq)]
enum Operation {
    Insert(usize),
    Dock(DropZone),
}

#[derive(Clone, Debug, PartialEq)]
struct Hit {
    leaf: PaintedDockLeaf,
    op: Operation,
    preview: LogicalRect,
}

// Use the normalized distances on both axes. Strictly smaller wins,
// preserving Left / Right / Top / Bottom precedence at ties.
fn zone(r: LogicalRect, [x, y]: [f64; 2]) -> DropZone {
    let candidates = [
        ((x - r.x) / r.width, DropZone::Left),
        ((r.x + r.width - x) / r.width, DropZone::Right),
        ((y - r.y) / r.height, DropZone::Top),
        ((r.y + r.height - y) / r.height, DropZone::Bottom),
    ];
    candidates
        .into_iter()
        .filter(|(d, _)| *d <= 0.2)
        .min_by(|(a, _), (b, _)| a.total_cmp(b))
        .map_or(DropZone::Tab, |(_, side)| side)
}

fn highlight(mut r: LogicalRect, side: DropZone) -> LogicalRect {
    match side {
        DropZone::Left | DropZone::Right => {
            r.width /= 2.;
            if side == DropZone::Right {
                r.x += r.width;
            }
        }
        DropZone::Top | DropZone::Bottom => {
            r.height /= 2.;
            if side == DropZone::Bottom {
                r.y += r.height;
            }
        }
        DropZone::Tab => {}
    }
    r
}

/// Local interaction only. The source remains in the model and no
/// selection is emitted until a click or a validated release.
#[derive(Debug)]
pub struct TabDrag {
    source: PaintedDockLeaf,
    index: usize,
    start: [f64; 2],
    dragging: bool,
    hit: Option<Hit>,
}

impl TabDrag {
    /// Called by a left press on the rendered header. Dropping this
    /// value cancels the operation without a command.
    #[must_use]
    pub fn begin(
        frame: &[PaintedDockLeaf],
        key: &ComponentKey,
        index: usize,
        start: [f64; 2],
    ) -> Option<Self> {
        let leaf = frame
            .iter()
            .rev()
            .find(|leaf| leaf.headers.iter().any(|&r| contains(r, start)))?;
        if leaf.key != *key || !leaf.live(frame) || !contains(*leaf.headers.get(index)?, start) {
            return None;
        }
        Some(Self {
            source: leaf.clone(),
            index,
            start,
            dragging: false,
            hit: None,
        })
    }

    /// Cancel on a missing, moved, ambiguous or replaced source/target,
    /// even if a subsequent frame would put the old geometry back.
    #[must_use]
    pub fn current(&self, frame: &[PaintedDockLeaf]) -> bool {
        self.source.live(frame) && self.hit.as_ref().is_none_or(|h| h.leaf.live(frame))
    }

    /// The currently previewed region (logical window coordinates).
    #[must_use]
    pub fn preview(&self) -> Option<LogicalRect> {
        self.hit.as_ref().map(|h| h.preview)
    }

    fn threshold(&self, [x, y]: [f64; 2]) -> bool {
        (x - self.start[0]).hypot(y - self.start[1]) >= 4.
    }

    fn resolve(&self, frame: &[PaintedDockLeaf], at: [f64; 2]) -> Option<Hit> {
        let precise = frame
            .iter()
            .rev()
            .find(|l| l.headers.iter().any(|&r| contains(r, at)));
        let leaf = precise.or_else(|| {
            frame
                .iter()
                .rev()
                .find(|l| contains(l.strip, at) || contains(l.body, at))
        })?;
        let a = &self.source.binding;
        let b = &leaf.binding;
        if a.native
            || b.native
            || a.window != b.window
            || a.generation != b.generation
            || a.projection != b.projection
            || !leaf.live(frame)
        {
            return None;
        }
        let same_leaf = self.source.key == leaf.key;
        let (op, preview) = if same_leaf && contains(leaf.strip, at) {
            // A clipped-away header has no midpoint. Keep clicks on the
            // remaining visible headers, but never infer a hidden slot.
            if leaf.headers.iter().any(|&h| !valid(h)) {
                return None;
            }
            let slot = leaf.headers.partition_point(|&r| midpoint(r) <= at[0]);
            let index = slot - usize::from(slot > self.index);
            if index == self.index {
                return None;
            }
            let width = leaf.strip.width.min(3.);
            let x = leaf.headers.get(slot).map_or_else(
                || {
                    let last = leaf.headers[slot - 1];
                    last.x + last.width
                },
                |h| h.x,
            );
            let x = x.clamp(leaf.strip.x, leaf.strip.x + (leaf.strip.width - width));
            (
                Operation::Insert(index),
                LogicalRect {
                    x,
                    width,
                    ..leaf.strip
                },
            )
        } else {
            let side = if precise.is_some() {
                DropZone::Tab
            } else if contains(leaf.body, at) {
                zone(leaf.body, at)
            } else {
                return None;
            };
            if same_leaf && (b.views.len() < 2 || side == DropZone::Tab) {
                return None;
            }
            (Operation::Dock(side), highlight(leaf.body, side))
        };
        Some(Hit {
            leaf: leaf.clone(),
            op,
            preview,
        })
    }

    /// Recompute preview from this frame. False means cancel the entire
    /// session; true with no preview means no current drop destination.
    #[must_use]
    pub fn advance(&mut self, frame: &[PaintedDockLeaf], at: [f64; 2]) -> bool {
        if !at.iter().all(|x| x.is_finite()) || !self.current(frame) {
            return false;
        }
        self.dragging |= self.threshold(at);
        if self.dragging {
            self.hit = self.resolve(frame, at);
        }
        true
    }

    /// Consume a left-up exactly once. A click retains the standard tab
    /// selection path. Drags emit one Action only if the release still
    /// resolves to the previewed operation. False means no command.
    pub fn release(
        self,
        frame: &[PaintedDockLeaf],
        at: [f64; 2],
        host: &mut ViewHost,
        generation: u64,
    ) -> Result<bool, ViewError> {
        if !self.current(frame) {
            return Ok(false);
        }
        if !self.dragging {
            if self.threshold(at) || !contains(self.source.headers[self.index], at) {
                return Ok(false);
            }
            host.select_tab(generation, &self.source.key, self.index)?;
            return Ok(true);
        }
        let Some(hit) = self.resolve(frame, at) else {
            return Ok(false);
        };
        if self.hit.as_ref() != Some(&hit) {
            return Ok(false);
        }
        let mut params = CommandParams::new();
        let binding = &self.source.binding;
        params.insert(
            "generation",
            CommandParam::Text(binding.generation.to_string()),
        );
        params.insert(
            "view",
            CommandParam::Text(binding.views[self.index].get().to_string()),
        );
        params.insert("destination", CommandParam::Text(hit.leaf.target));
        match hit.op {
            Operation::Dock(side) => {
                let zone = match side {
                    DropZone::Tab => "tab",
                    DropZone::Left => "left",
                    DropZone::Right => "right",
                    DropZone::Top => "top",
                    DropZone::Bottom => "bottom",
                };
                params.insert("zone", CommandParam::Enum(zone.to_owned()));
            }
            Operation::Insert(i) => {
                let Ok(index) = i64::try_from(i) else {
                    return Ok(false);
                };
                params.insert("index", CommandParam::Integer(index));
            }
        }
        host.dispatch_action(
            generation,
            &self.source.key,
            self.source.target,
            DROP,
            Some(params),
        )?;
        Ok(true)
    }
}
