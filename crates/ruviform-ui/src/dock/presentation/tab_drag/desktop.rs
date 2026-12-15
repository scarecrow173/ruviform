//! One-shot transfer intent resolved from actual painted strips. Display
//! topology and pointer capture stay adapter concerns.
use super::{PaintedDockLeaf, TabDrag, contains, highlight, same_layout, zone};
use crate::{
    DockDestination, DockOperation, DockRelocationError as Error, DockRelocator, DockTarget,
    DockView, DropZone, LogicalRect, ViewInstanceId, WindowDriver, WindowId, WindowSpec,
};
use std::time::Duration;

/// A candidate resolved by the capturing adapter. Never serialize this or
/// replay it across sessions. Compare an independently resolved release to
/// the last preview and pass the matching release to the coordinator once.
#[derive(Debug, PartialEq)]
pub struct DockDrop {
    view: ViewInstanceId,
    source: PaintedDockLeaf,
    destination: DockDestination,
    hit: Option<(PaintedDockLeaf, LogicalRect)>,
}

impl DockDrop {
    /// The visual highlight belongs to the destination, not the capture
    /// window. A floating-window proposal does not have a pane highlight.
    #[must_use]
    pub fn highlight(&self) -> Option<(WindowId, LogicalRect)> {
        self.hit.as_ref().map(|(leaf, r)| (leaf.binding.window, *r))
    }

    /// Proposed geometry or placement. This is not a commit receipt.
    #[must_use]
    pub const fn destination(&self) -> &DockDestination {
        &self.destination
    }

    /// Revalidate the precise source and destination leaves at release and
    /// delivery. `other` is empty only on the floating path.
    #[must_use]
    pub fn current(&self, source: &[PaintedDockLeaf], other: &[PaintedDockLeaf]) -> bool {
        self.source.live(source)
            && self
                .hit
                .as_ref()
                .map_or_else(|| other.is_empty(), |(l, _)| l.live(other))
    }

    /// Is the current highlight still part of this exact painted frame?
    #[must_use]
    pub fn highlights(&self, window: WindowId, frame: &[PaintedDockLeaf]) -> bool {
        self.hit
            .as_ref()
            .is_some_and(|(l, _)| l.binding.window == window && l.live(frame))
    }
}

impl TabDrag {
    fn external_source(
        &self,
        origin: WindowId,
        frame: &[PaintedDockLeaf],
    ) -> Option<ViewInstanceId> {
        let binding = &self.source.binding;
        (self.dragging && !binding.native && binding.window == origin && self.current(frame))
            .then(|| binding.views[self.index])
    }

    /// After [advancing](Self::advance) over a different, unambiguous
    /// client, test that destination's measured leaves in its own logical
    /// coordinates. A strip gap, native leaf or stale frame is not a drop.
    #[must_use]
    pub fn preview_redock(
        &self,
        origin: WindowId,
        source: &[PaintedDockLeaf],
        window: WindowId,
        other: &[PaintedDockLeaf],
        at: [f64; 2],
    ) -> Option<DockDrop> {
        let view = self.external_source(origin, source)?;
        let mut hits = other
            .iter()
            .filter(|l| contains(l.body, at) || contains(l.strip, at));
        let leaf = hits.next()?;
        if origin == window
            || hits.next().is_some()
            || leaf.binding.window != window
            || leaf.binding.native
            || !leaf.live(other)
            || leaf.views().contains(&view)
        {
            return None;
        }
        let side = if leaf.headers.iter().any(|&r| contains(r, at)) {
            DropZone::Tab
        } else if contains(leaf.body, at) {
            zone(leaf.body, at)
        } else {
            return None;
        };
        Some(DockDrop {
            view,
            source: self.source.clone(),
            destination: DockDestination::Redock(DockTarget::Zone {
                window,
                anchor: *leaf.views().first()?,
                zone: side,
            }),
            hit: Some((leaf.clone(), highlight(leaf.body, side))),
        })
    }

    /// Only after the adapter resolved one work area and excluded every
    /// application client. Prepare a candidate without opening a window.
    #[must_use]
    pub fn preview_detach(
        &self,
        origin: WindowId,
        source: &[PaintedDockLeaf],
        spec: WindowSpec,
    ) -> Option<DockDrop> {
        spec.position?;
        if spec.logical_size.width == 0 || spec.logical_size.height == 0 {
            return None;
        }
        Some(DockDrop {
            view: self.external_source(origin, source)?,
            source: self.source.clone(),
            destination: DockDestination::Detach(spec),
            hit: None,
        })
    }
}

impl DockRelocator {
    /// Start exactly one ordinary move from a validated captured release.
    /// The adapter owns the current desktop measurements and frame checks;
    /// here both published projections and the current model are authoritative.
    /// Continue via [mount](Self::mount) and the usual Ready + commit path.
    pub fn begin_drop(
        &mut self,
        driver: &mut dyn WindowDriver,
        release: DockDrop,
        deadline: Duration,
        lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<DockOperation, Error> {
        let matches = |leaf: &PaintedDockLeaf| {
            let b = &leaf.binding;
            let Some(p) = self.projection(b.window) else {
                return false;
            };
            p.tab_generation == Some(b.generation)
                && p.prefix == b.projection
                && p.selections
                    .get(&leaf.target)
                    .is_some_and(|s| !s.native && s.key == leaf.key && s.views == b.views)
                && self
                    .workspace()
                    .tree(b.window)
                    .is_some_and(|tree| same_layout(tree.root(), &p.spec.root))
        };
        if self.workspace().owner_of(release.view) != Some(release.source.binding.window)
            || !matches(&release.source)
            || release.hit.as_ref().is_some_and(|(l, _)| !matches(l))
        {
            return Err(Error::LayoutChanged);
        }
        self.begin(driver, release.view, release.destination, deadline, lookup)
    }
}
