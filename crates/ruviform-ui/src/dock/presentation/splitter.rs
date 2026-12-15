use super::{
    CommandIntent, ComponentSpec, DockNode, DockPath, DockProjection, DockProjectionError,
    DockView, DockWorkspace, ViewHost, ViewInstanceId, WindowId,
};
use crate::view::{DockSplitterSpec, Resize, SPLITTER_RESIZE_ACTION, SplitterLimits};

// One shared structural snapshot per enabled window, not a serialized
// copy of the subtree in every handle or in every pointer event.
pub(super) struct Snapshot {
    root: DockNode,
    last_sequence: u64,
    last_session: u64,
}

fn decorate(
    node: ComponentSpec,
    path: &DockPath,
    generation: u64,
    limits: &mut impl FnMut(&DockPath) -> Option<SplitterLimits>,
) -> ComponentSpec {
    let ComponentSpec::Split(mut split) = node else {
        // Stop at the projected tab strip. Consumer bodies are not dock nodes.
        return node;
    };
    split.children = split
        .children
        .into_iter()
        .enumerate()
        .map(|(i, child)| decorate(child, &path.child(i), generation, limits))
        .collect();
    if split.children.len() == 2
        && let Some(SplitterLimits { minimum, maximum }) = limits(path)
    {
        let splitter = DockSplitterSpec {
            path: path.clone(),
            generation,
            minimum,
            maximum,
        };
        return ComponentSpec::DockSplit { split, splitter };
    }
    ComponentSpec::Split(split)
}

impl DockProjection {
    /// Like [`Self::build`], but enable splitter handles on binary nodes for
    /// which `minima` returns two positive logical pixel lengths (first,
    /// second). Return `None` for passive splits. Supply a fresh display
    /// generation on every re-projection, including after recreating a host.
    /// Invalid minimums are rejected before mounting.
    pub fn build_with_splitters(
        workspace: &DockWorkspace,
        window: WindowId,
        namespace: &str,
        generation: u64,
        mut minima: impl FnMut(&DockPath) -> Option<[f64; 2]>,
        lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<Self>, DockProjectionError> {
        Self::build_with_splitter_limits(
            workspace,
            window,
            namespace,
            generation,
            |path| minima(path).map(Into::into),
            lookup,
        )
    }

    /// As [`Self::build_with_splitters`], with independent optional upper
    /// bounds. Limits constrain interactive operations, not passive layout
    /// or snapshot restoration.
    pub fn build_with_splitter_limits(
        workspace: &DockWorkspace,
        window: WindowId,
        namespace: &str,
        generation: u64,
        mut limits: impl FnMut(&DockPath) -> Option<SplitterLimits>,
        lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<Self>, DockProjectionError> {
        let Some(mut result) = Self::build(workspace, window, namespace, lookup)? else {
            return Ok(None);
        };
        result.spec.root = decorate(result.spec.root, &DockPath::root(), generation, &mut limits);
        ViewHost::validate_spec(&result.spec).map_err(DockProjectionError::InvalidView)?;
        result.resize = Some(Snapshot {
            root: workspace
                .tree(window)
                .ok_or(DockProjectionError::StaleSplitter)?
                .root()
                .clone(),
            last_sequence: 0,
            last_session: 0,
        });
        Ok(Some(result))
    }

    /// Reduce a release from the driver-routed `window` into the sole model
    /// authority, [`DockWorkspace::set_ratio`]. Returns the committed fraction
    /// (including no-ops), or `None` for unrelated commands. Return the normal
    /// application receipt and re-project with a fresh generation after success.
    /// Malformed, replayed and stale releases never change the workspace.
    pub fn resize(
        &mut self,
        workspace: &mut DockWorkspace,
        window: WindowId,
        intent: &CommandIntent,
    ) -> Result<Option<f64>, DockProjectionError> {
        use DockProjectionError::{InvalidSplitter, StaleSplitter};
        let CommandIntent::Action {
            target,
            control_id,
            sequence,
            action,
            params,
            ..
        } = intent
        else {
            return Ok(None);
        };
        if action != SPLITTER_RESIZE_ACTION {
            return Ok(None);
        }
        let snapshot = self.resize.as_mut().ok_or(StaleSplitter)?;
        let r: Resize = serde_json::from_value(params.clone().ok_or(InvalidSplitter)?)
            .map_err(|_| InvalidSplitter)?;
        if window != self.window
            || *sequence <= snapshot.last_sequence
            || r.session <= snapshot.last_session
        {
            return Err(StaleSplitter);
        }
        let mut node = &self.spec.root;
        for &i in r.path.as_slice() {
            let (ComponentSpec::Split(split) | ComponentSpec::DockSplit { split, .. }) = node
            else {
                return Err(InvalidSplitter);
            };
            node = split.children.get(i).ok_or(InvalidSplitter)?;
        }
        let ComponentSpec::DockSplit { split, splitter } = node else {
            return Err(InvalidSplitter);
        };
        if split.key.0 != *control_id
            || *target != splitter.target(&split.key, r.session, *sequence)
        {
            return Err(StaleSplitter);
        }
        // The entire path matters: changing an ancestor's ratio changes
        // the measured coordinates even if this pair of panes is identical.
        if workspace.tree(window).map(super::super::DockTree::root) != Some(&snapshot.root) {
            return Err(StaleSplitter);
        }
        let ratio = splitter
            .ratio(r.origin, r.extent, r.pointer)
            .ok_or(InvalidSplitter)?;
        if ratio.to_bits() != split.ratio.to_bits() {
            workspace
                .set_ratio(window, &r.path, ratio)
                .map_err(DockProjectionError::Workspace)?;
        }
        snapshot.last_sequence = *sequence;
        snapshot.last_session = r.session;
        Ok(Some(ratio))
    }
}
