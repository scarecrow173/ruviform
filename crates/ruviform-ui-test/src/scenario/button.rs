//! One bounded semantic press. This is deliberately not pointer, OS or
//! pixel evidence. Call this only when the adapter's intent queue is owned
//! by the scenario; the function drains it.
use super::{
    GuiAction, MintedIntent, ScenarioCapability, ScenarioError, SemanticGuiTest, TargetQuery,
    runner::try_settle_until,
};
use ruviform_ui::behavior::{CommandIntent, CommandPhase};
use ruviform_ui::view::{ComponentKey, ComponentSnapshot};
use serde_json::Value;

/// Before and after one semantic command.
#[derive(Debug, Clone)]
pub struct ButtonObservation {
    /// Requested component.
    pub key: ComponentKey,
    /// Observed state before dispatch.
    pub before: ComponentSnapshot,
    /// Observed state after dispatch.
    pub after: ComponentSnapshot,
    /// The only command delivered, consumed exactly once.
    pub command: MintedIntent,
    /// Bounded flush count, including the no-redelivery check.
    pub settles: usize,
}

/// Press a mounted button and verify the command against an independent
/// expectation. No implicit retries, acknowledgements or clock reads.
///
/// # Errors
/// Unsupported capability, stale pins and observation failures propagate;
/// mismatched state, command shape, counts or exhaustion fail the case.
pub fn press_button(
    gui: &mut impl SemanticGuiTest,
    query: &TargetQuery,
    key: &ComponentKey,
    expected_target: &str,
    expected_action: &str,
    expected_params: Option<&Value>,
) -> Result<ButtonObservation, ScenarioError> {
    gui.require_capabilities(&[ScenarioCapability::SemanticAction].into())?;
    if query.component.as_ref().is_some_and(|c| c != key) {
        return Err(ScenarioError::Driver(
            "button query and action disagree".into(),
        ));
    }
    let target = gui.resolve_target(&query.clone().component(key.clone()))?;
    let before = gui.observe(&target, key)?;
    if !before.mounted || !gui.drain_intents().is_empty() {
        return Err(ScenarioError::Driver("button precondition failed".into()));
    }
    gui.perform(&target, GuiAction::Invoke { key: key.clone() })?;
    gui.settle()?;
    let mut checks = 0;
    if !try_settle_until(
        gui,
        |g| {
            checks += 1;
            let s = g.observe(&target, key)?;
            Ok(s.mounted && s.phase == CommandPhase::Pending)
        },
        6,
    )? {
        return Err(ScenarioError::Driver("button did not reach Pending".into()));
    }
    let mut batch = gui.drain_intents();
    if batch.len() != 1 {
        return Err(ScenarioError::Driver(
            "button expected exactly one command".into(),
        ));
    }
    let command = batch.remove(0);
    if !command.expect_receipt
        || !matches!(&command.intent,CommandIntent::Action{control_id,target,action,params,..}
        if control_id==&key.0 && target==expected_target && action==expected_action && params.as_ref()==expected_params)
    {
        return Err(ScenarioError::Driver("button command mismatch".into()));
    }
    gui.settle()?;
    let after = gui.observe(&target, key)?;
    if !after.mounted || after.phase != CommandPhase::Pending || !gui.drain_intents().is_empty() {
        return Err(ScenarioError::Driver("button did not stabilize".into()));
    }
    Ok(ButtonObservation {
        key: key.clone(),
        before,
        after,
        command,
        settles: checks + 1,
    })
}
