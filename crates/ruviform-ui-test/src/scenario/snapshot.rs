//! Stable structural observations. Declarations are never promoted to
//! observed accessibility, pointer or pixel evidence.
use super::ScenarioError;
use ruviform_ui::behavior::CommandPhase;
use ruviform_ui::view::{A11yRole, ComponentKey, ComponentSnapshot, ComponentSpec, ViewSpec};

/// Static data from the sole button in the supplied spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonDeclaration {
    /// Declared identity.
    pub key: ComponentKey,
    /// Declared kind.
    pub kind: &'static str,
    /// Declared accessible role.
    pub role: A11yRole,
    /// Declared accessible name.
    pub name: Option<String>,
}

/// Comparison-safe structural record. Contains no runtime-generated IDs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonSnapshot {
    /// Declaration from the view spec.
    pub declared: ButtonDeclaration,
    /// Observed mount status.
    pub mounted: bool,
    /// Observed binding phase.
    pub phase: CommandPhase,
    /// Cumulative count already drained by the caller.
    pub commands: usize,
}

/// Normalize a single button, without consuming intents a second time.
///
/// # Errors
/// Reject a missing, ambiguous or different declaration.
pub fn button_snapshot(
    spec: &ViewSpec,
    key: &ComponentKey,
    observed: &ComponentSnapshot,
    commands: usize,
) -> Result<ButtonSnapshot, ScenarioError> {
    let root = &spec.root;
    if !matches!(root, ComponentSpec::Button(_)) || root.key() != key {
        return Err(ScenarioError::UnknownComponent { key: key.clone() });
    }
    let node = root
        .a11y_node()
        .ok_or_else(|| ScenarioError::Driver("missing button declaration".into()))?;
    Ok(ButtonSnapshot {
        declared: ButtonDeclaration {
            key: key.clone(),
            kind: root.kind(),
            role: node.role,
            name: node.name,
        },
        mounted: observed.mounted,
        phase: observed.phase,
        commands,
    })
}
