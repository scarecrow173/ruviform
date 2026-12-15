//! Optional projection policy for the existing ordinary-view coordinator.
use super::{
    DockPath, DockProjection, DockProjectionError, DockView, DockWorkspace, ViewInstanceId,
};
use crate::{
    WindowId,
    behavior::CommandIntent,
    view::{SplitterLimits, ViewHost},
};
use std::collections::BTreeMap;

type Constraints = dyn Fn(WindowId, &DockPath) -> Option<SplitterLimits> + Send + Sync;

/// One local operation accepted by the dock model. Re-project the changed
/// window and settle the normal application receipt before the next input.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DockChange {
    /// A tab was selected.
    Selected(ViewInstanceId),
    /// A split ratio was committed.
    Resized(f64),
    /// A view was reordered or moved within its original window.
    Dropped(ViewInstanceId),
}

#[derive(Default)]
pub(super) struct Interaction {
    limits: Option<Box<Constraints>>,
    generation: u64,
    active: BTreeMap<WindowId, DockProjection>,
}

impl Interaction {
    pub(super) fn enable(&mut self, limits: Box<Constraints>) {
        self.limits = Some(limits);
    }

    pub(super) fn build(
        &mut self,
        workspace: &DockWorkspace,
        window: WindowId,
        namespace: &str,
        lookup: &mut impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<DockProjection>, DockProjectionError> {
        let Some(limits) = &self.limits else {
            return DockProjection::build(workspace, window, namespace, lookup);
        };
        // Aborted and failed preparations also consume the generation.
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(DockProjectionError::StaleSelection)?;
        let generation = self.generation;
        let Some(mut projection) = DockProjection::build_with_splitter_limits(
            workspace,
            window,
            namespace,
            generation,
            |path| limits(window, path),
            lookup,
        )?
        else {
            return Ok(None);
        };
        projection.bind_generation(generation);
        let projection = projection.with_tab_drag(generation);
        ViewHost::validate_spec(projection.spec()).map_err(DockProjectionError::InvalidView)?;
        Ok(Some(projection))
    }

    pub(super) fn publish(&mut self, window: WindowId, projection: Option<DockProjection>) {
        if let Some(p) = projection {
            self.active.insert(window, p);
        } else {
            self.active.remove(&window);
        }
    }

    pub(super) fn get(&self, window: WindowId) -> Option<&DockProjection> {
        self.active.get(&window)
    }

    pub(super) fn reduce(
        &mut self,
        workspace: &mut DockWorkspace,
        window: WindowId,
        intent: &CommandIntent,
    ) -> Result<Option<DockChange>, DockProjectionError> {
        let Some(p) = self.active.get_mut(&window) else {
            return Ok(None);
        };
        let change = if let Some(view) = p.select(workspace, intent)? {
            DockChange::Selected(view)
        } else if let Some(view) = p.apply_tab_drop(workspace, window, intent)? {
            DockChange::Dropped(view)
        } else if let Some(ratio) = p.resize(workspace, window, intent)? {
            DockChange::Resized(ratio)
        } else {
            return Ok(None);
        };
        self.active.remove(&window);
        Ok(Some(change))
    }
}
