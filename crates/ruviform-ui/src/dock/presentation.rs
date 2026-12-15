//! Project the ownership model into existing app view components.
//! No toolkit, OS window or native plugin lifecycle is managed here.

mod splitter;
pub(super) mod tab_drag;

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use super::{DockError, DockNode, DockPath, DockWorkspace, ViewInstanceId, WindowId};
use crate::behavior::CommandIntent;
use crate::view::{
    A11ySpec, ComponentKey, ComponentSpec, ComponentVisualState, SplitSpec, TAB_SELECT_ACTION,
    TabSpec, TabsSelectionSpec, TabsSpec, ViewError, ViewHost, ViewSpec,
};

/// Consumer-supplied title and component tree for one logical dock view.
#[derive(Debug, Clone)]
pub struct DockView {
    /// Tab title.
    pub title: String,
    /// Root of the view; its keys must remain stable and window-unique.
    pub body: ComponentSpec,
}

/// Projection or reducer errors, distinct from backend failures.
#[derive(Debug)]
#[non_exhaustive]
pub enum DockProjectionError {
    /// Caller supplied no definition for an owned view.
    MissingView(ViewInstanceId),
    /// The full projected spec failed the existing host validation.
    InvalidView(ViewError),
    /// A matching selection was malformed or referred to the wrong control.
    InvalidSelection,
    /// The projected leaf's identity or ordered views no longer match.
    StaleSelection,
    /// A splitter action does not describe a valid, current handle or release.
    InvalidSplitter,
    /// The window, display generation, session or split tree is no longer current.
    StaleSplitter,
    /// A drop was malformed or no longer refers to this projection.
    InvalidTabDrop,
    /// The workspace refused the requested operation.
    Workspace(DockError),
}

impl fmt::Display for DockProjectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingView(id) => write!(f, "no dock view definition for {id}"),
            Self::InvalidView(err) => write!(f, "invalid dock presentation: {err:?}"),
            Self::InvalidSplitter => f.write_str("invalid dock splitter action"),
            Self::StaleSplitter => f.write_str("stale dock splitter action"),
            Self::InvalidSelection => f.write_str("invalid dock tab selection"),
            Self::StaleSelection => f.write_str("stale dock tab selection"),
            Self::InvalidTabDrop => f.write_str("stale or invalid dock tab drop"),
            Self::Workspace(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for DockProjectionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Workspace(err) => Some(err),
            _ => None,
        }
    }
}

struct Selection {
    path: DockPath,
    key: ComponentKey,
    views: Vec<ViewInstanceId>,
    native: bool,
}

/// A reusable driver-neutral projection of one registered dock window.
///
/// Mount the returned spec in a regular `ViewHost`, route its tab
/// intents through `select`, and re-project
/// after workspace changes. The workspace is still the only authority
/// on ownership, move/rollback and arrangement. This does not create,
/// close or focus OS windows and is not a Native Plugin Dock adapter.
pub struct DockProjection {
    window: WindowId,
    prefix: String,
    spec: ViewSpec,
    resize: Option<splitter::Snapshot>,
    tab_generation: Option<u64>,
    selections: BTreeMap<String, Selection>,
}

impl DockProjection {
    /// Converts the existing tree into weighted containers and selectable tabs.
    ///
    /// `namespace` owns this projection's generated component-key prefix.
    /// Use a stable per-presentation name; consumer component keys must
    /// not collide with generated keys or other bodies in the window.
    /// A registered empty window returns `Ok(None)` without calling
    /// `lookup`. Detached views are not rendered.
    ///
    /// # Errors
    /// Unregistered windows, absent definitions and invalid/duplicate
    /// view components are rejected before the result can be mounted.
    pub fn build(
        workspace: &DockWorkspace,
        window: WindowId,
        namespace: &str,
        mut lookup: impl FnMut(ViewInstanceId) -> Option<DockView>,
    ) -> Result<Option<Self>, DockProjectionError> {
        if !workspace.is_registered(window) {
            return Err(DockProjectionError::Workspace(DockError::UnknownWindow {
                window,
            }));
        }
        let Some(tree) = workspace.tree(window) else {
            return Ok(None);
        };
        let prefix = format!("dock:{}:{namespace}:{window}", namespace.len());
        let mut projection = Builder {
            prefix: &prefix,
            lookup: &mut lookup,
            selections: BTreeMap::new(),
        };
        let root = projection.node(tree.root(), &DockPath::root())?;
        let spec = ViewSpec { root };
        ViewHost::validate_spec(&spec).map_err(DockProjectionError::InvalidView)?;
        let selections = projection.selections;
        Ok(Some(Self {
            window,
            prefix,
            spec,
            resize: None,
            tab_generation: None,
            selections,
        }))
    }

    // Keep mounted keys stable but fence even a late selection from a
    // previous host with exactly the same ordered tabs (ABA).
    pub(super) fn bind_generation(&mut self, generation: u64) {
        fn bind(
            node: &mut ComponentSpec,
            generation: u64,
            selections: &mut BTreeMap<String, Selection>,
        ) {
            match node {
                ComponentSpec::Split(split) | ComponentSpec::DockSplit { split, .. } => {
                    for child in &mut split.children {
                        bind(child, generation, selections);
                    }
                }
                ComponentSpec::Tabs(tabs) => {
                    if let Some(selection) = &mut tabs.selection
                        && let Some(binding) = selections.remove(&selection.target)
                    {
                        let _ = write!(selection.target, ":g{generation}");
                        selections.insert(selection.target.clone(), binding);
                    }
                }
                _ => {}
            }
        }
        bind(&mut self.spec.root, generation, &mut self.selections);
    }

    /// The validated spec to use in the existing mount/update API.
    #[must_use]
    pub const fn spec(&self) -> &ViewSpec {
        &self.spec
    }

    /// Applies a tab selection emitted by the mounted projection.
    ///
    /// Returns `Ok(None)` for unrelated application commands. A matching
    /// command must name the exact projected control and valid index, and
    /// its original leaf must still contain the same views in the same
    /// order. Changing just the active tab does not invalidate the leaf.
    /// Handle the command receipt with the existing `ViewHost` contract.
    ///
    /// # Errors
    /// Malformed or stale matching intents are rejected without modifying
    /// the workspace, as are moves that have locked the selected view.
    pub fn select(
        &self,
        workspace: &mut DockWorkspace,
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
        if action != TAB_SELECT_ACTION {
            return Ok(None);
        }
        let Some(binding) = self.selections.get(target) else {
            if target
                .strip_prefix(&self.prefix)
                .is_some_and(|suffix| suffix.starts_with(":tabs:"))
            {
                return Err(DockProjectionError::StaleSelection);
            }
            return Ok(None);
        };
        if *control_id != binding.key.0 {
            return Err(DockProjectionError::InvalidSelection);
        }
        let view = params
            .as_ref()
            .and_then(|p| p.get("index"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| binding.views.get(i).copied())
            .ok_or(DockProjectionError::InvalidSelection)?;
        let current = workspace
            .tree(self.window)
            .and_then(|tree| tree.node(&binding.path));
        if !matches!(current, Some(DockNode::Tabs { views, .. }) if *views == binding.views) {
            return Err(DockProjectionError::StaleSelection);
        }
        workspace
            .activate_view(view)
            .map_err(DockProjectionError::Workspace)?;
        Ok(Some(view))
    }
}

struct Builder<'a, F> {
    prefix: &'a str,
    lookup: &'a mut F,
    selections: BTreeMap<String, Selection>,
}

impl<F: FnMut(ViewInstanceId) -> Option<DockView>> Builder<'_, F> {
    fn key(&self, kind: &str, path: &DockPath) -> ComponentKey {
        let mut key = format!("{}:{kind}", self.prefix);
        for index in path.as_slice() {
            let _ = write!(key, ":{index}");
        }
        ComponentKey(key)
    }

    fn node(
        &mut self,
        node: &DockNode,
        path: &DockPath,
    ) -> Result<ComponentSpec, DockProjectionError> {
        Ok(match node {
            DockNode::Split {
                axis,
                ratio,
                children,
            } => ComponentSpec::Split(SplitSpec {
                key: self.key("split", path),
                axis: *axis,
                ratio: *ratio,
                children: children
                    .iter()
                    .enumerate()
                    .map(|(i, child)| self.node(child, &path.child(i)))
                    .collect::<Result<_, _>>()?,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
            DockNode::Tabs { views, active } => {
                let key = self.key("tabs", path);
                let mut target = format!("{}:selection", key.0);
                let mut tabs = Vec::with_capacity(views.len());
                for &id in views {
                    let view = (self.lookup)(id).ok_or(DockProjectionError::MissingView(id))?;
                    // Exact order in the command target prevents a delayed
                    // index from selecting a different view after re-projecting.
                    let _ = write!(target, ":{}", id.get());
                    tabs.push(TabSpec {
                        key: ComponentKey(format!("{}:view:{}", self.prefix, id.get())),
                        title: view.title,
                        child: Box::new(view.body),
                    });
                }
                self.selections.insert(
                    target.clone(),
                    Selection {
                        path: path.clone(),
                        key: key.clone(),
                        views: views.clone(),
                        native: false,
                    },
                );
                ComponentSpec::Tabs(TabsSpec {
                    key,
                    active: *active,
                    tabs,
                    selection: Some(TabsSelectionSpec { target }),
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                })
            }
        })
    }
}
