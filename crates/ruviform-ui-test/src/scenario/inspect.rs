//! Compare the current semantic projection, not a second layout engine.
use super::{ScenarioError, ScenarioTarget, SemanticGuiTest};
use ruviform_ui::view::{A11yRole, ComponentKey, ViewHost, VisibleA11yId, VisibleA11yNode};
use serde::Serialize;

/// Whole-view, read-only inspection. It does not drain intents or make
/// claims about toolkit paint, focus, hit-testing, or the OS a11y tree.
pub trait InspectGuiTest: SemanticGuiTest {
    /// Reads the current semantic tree from the live view.
    ///
    /// # Errors
    /// Stale pins, unknown views, a component-scoped target, or a
    /// mounted view without a semantic projection.
    fn inspect_view(&self, target: &ScenarioTarget) -> Result<SemanticTree, ScenarioError>;
}

/// Machine-comparable semantic view inspection, with runtime addresses and
/// display text excluded. Two independently created views can be compared.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SemanticTree {
    /// Stable schema identifier.
    pub schema: &'static str,
    /// All mounted keys in key order (including inactive tabs' children).
    pub mounted: Vec<ComponentKey>,
    /// Semantic projection in display order, not a pixel observation.
    pub visible: SemanticNode,
}

/// One semantically visible element in the `ViewHost` projection.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct SemanticNode {
    /// Stable structured identity; table indices are snapshot-local.
    pub id: SemanticId,
    /// Current semantic role.
    pub role: A11yRole,
    /// Whether this semantic node is selected, if applicable.
    pub selected: Option<bool>,
    /// Host-side input availability, if applicable. Not OS clickability.
    pub enabled: Option<bool>,
    /// Visible children, in semantic order.
    pub children: Vec<SemanticNode>,
}

/// Stable view-local identity, preserving component boundaries.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[non_exhaustive]
pub enum SemanticId {
    /// A mounted component.
    Component {
        /// Component key.
        key: ComponentKey,
    },
    /// A tab header.
    Tab {
        /// Strip component.
        strip: ComponentKey,
        /// Header key.
        key: ComponentKey,
    },
    /// The heading row of a table.
    Header {
        /// Table component.
        table: ComponentKey,
    },
    /// A column heading.
    Column {
        /// Table component.
        table: ComponentKey,
        /// Zero-based column index.
        column: usize,
    },
    /// A data row.
    Row {
        /// Table component.
        table: ComponentKey,
        /// Zero-based data index.
        row: usize,
    },
    /// A cell of a data row.
    Cell {
        /// Table component.
        table: ComponentKey,
        /// Zero-based data index.
        row: usize,
        /// Zero-based column index.
        column: usize,
    },
}

impl SemanticTree {
    /// Shared normalization from the live host, for test adapters only.
    ///
    /// # Errors
    /// Returns a driver error for a component target or missing projection,
    /// or the original typed epoch/generation error on a stale target.
    /// The adapter must first verify the window and view identities.
    pub fn read(host: &ViewHost, target: &ScenarioTarget) -> Result<Self, ScenarioError> {
        if host.view_id() != target.view {
            return Err(ScenarioError::NoSuchView {
                window: target.window,
                view: target.view,
            });
        }
        if host.attach_epoch() != target.attach_epoch {
            return Err(ScenarioError::StaleEpoch {
                expected: target.attach_epoch,
                got: host.attach_epoch(),
            });
        }
        if host.generation() != target.generation {
            return Err(ScenarioError::StaleGeneration {
                expected: target.generation,
                got: host.generation(),
            });
        }
        if target.component.is_some() {
            return Err(ScenarioError::Driver(
                "semantic tree requires a view-level target".into(),
            ));
        }
        let tree = host
            .visible_a11y_tree()
            .ok_or_else(|| ScenarioError::Driver("no visible semantic projection".into()))?;
        Ok(Self {
            schema: "rvf.semantic-tree.v1",
            mounted: host.mounted_keys(),
            visible: project(tree)?,
        })
    }
}

fn project(node: VisibleA11yNode) -> Result<SemanticNode, ScenarioError> {
    let id = match node.id {
        VisibleA11yId::Component(key) => SemanticId::Component { key },
        VisibleA11yId::Tab(strip, key) => SemanticId::Tab { strip, key },
        VisibleA11yId::Header(table) => SemanticId::Header { table },
        VisibleA11yId::Column(table, column) => SemanticId::Column { table, column },
        VisibleA11yId::Row(table, row) => SemanticId::Row { table, row },
        VisibleA11yId::Cell(table, row, column) => SemanticId::Cell { table, row, column },
        _ => {
            return Err(ScenarioError::Driver(
                "unrecognized semantic node identity".into(),
            ));
        }
    };
    Ok(SemanticNode {
        id,
        role: node.role,
        selected: node.selected,
        enabled: node.enabled,
        children: node
            .children
            .into_iter()
            .map(project)
            .collect::<Result<_, _>>()?,
    })
}
