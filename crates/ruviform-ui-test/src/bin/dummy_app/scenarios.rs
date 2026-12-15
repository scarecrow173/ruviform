//! An ordinary test consumer exporting fixed cases on its live GUI. The
//! transport button and its command oracle are shared with the parity tests.
use super::DummyApp;
use ruviform_ui::behavior::{CommandPhase, CommandReceipt};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{ComponentKey, ViewSpec};
use ruviform_ui::{DriverEvent, Event, WindowLifecycle};
use ruviform_ui_test::scenario::{button::press_button, inspect::InspectGuiTest};
use ruviform_ui_test::{
    FakeGuiTest, ScenarioCapability, ScenarioEntry, ScenarioError, ScenarioOutcome, ScenarioReport,
    ScenarioSpec, ScenarioSpecExtras, ScenarioVerdict, SemanticGuiTest, TargetQuery, run_scenario,
};
use serde_json::json;

#[derive(Default)]
pub(super) struct Demo {
    gui: FakeGuiTest,
    live: Option<TargetQuery>,
}

impl Demo {
    pub(super) fn on_event(&mut self, event: &DriverEvent) {
        // Only the initial host window owns this fixture. A replacement
        // window must not inherit a stale view or alias its target.
        if let DriverEvent::Windowed { window, event } = event
            && window.get() == 1
        {
            match event {
                WindowLifecycle::Ready if self.live.is_none() => {
                    let view = ViewInstanceId::new(1).expect("nonzero");
                    let spec: ViewSpec =
                        serde_json::from_str(include_str!("../../../tests/support/transport.json"))
                            .expect("checked-in transport");
                    if self.gui.open_window() == *window
                        && self.gui.mount_view(*window, view, spec).is_ok()
                    {
                        self.live = Some(TargetQuery::new(*window, view));
                    }
                }
                WindowLifecycle::Destroyed => {
                    self.live = None;
                    self.gui = FakeGuiTest::new();
                }
                _ => {}
            }
        }
    }
}

const fn case(
    name: &'static str,
    required: &'static [ScenarioCapability],
) -> ScenarioEntry<DummyApp> {
    ScenarioEntry {
        scenario: "transport",
        case: name,
        required,
        spec_extras: |_| ScenarioSpecExtras::none(),
        run,
    }
}
const SEMANTIC: &[ScenarioCapability] = &[ScenarioCapability::SemanticAction];
pub(super) const CASES: [ScenarioEntry<DummyApp>; 4] = [
    case("idle", SEMANTIC),
    case("play", SEMANTIC),
    case("applied", SEMANTIC),
    case("visual", &[ScenarioCapability::VisualCapture]),
];

fn run(app: &mut DummyApp, spec: &ScenarioSpec) -> ScenarioReport {
    let demo = app
        .demo
        .as_mut()
        .expect("only explicitly enabled cases run");
    let case = spec.case.as_ref().map(ruviform_ui_test::CaseId::as_str);
    run_scenario(&mut demo.gui, spec, |gui| {
        let query = demo
            .live
            .as_ref()
            .ok_or_else(|| ScenarioError::Driver("initial view is not live".into()))?;
        let view = gui.resolve_target(query)?;
        let key = ComponentKey::from("transport_play");
        let pin = gui.resolve_target(&query.clone().component(key.clone()))?;
        let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Pass);
        let mut intent = None;
        let expected = match case {
            Some("idle") => CommandPhase::Idle,
            Some("play") => {
                let command = press_button(
                    gui,
                    query,
                    &key,
                    "transport",
                    "play",
                    Some(&json!({"from":480})),
                )?
                .command;
                let event = Event::result_ok(command.command_id, json!({"status":"applied"}));
                gui.post_event(&pin, &event)?;
                gui.settle()?;
                let receipt = CommandReceipt::from_result(&event)
                    .ok_or_else(|| ScenarioError::Driver("missing receipt".into()))?;
                outcome.receipts.push(receipt);
                intent = Some(command.intent);
                CommandPhase::Applied
            }
            Some("applied") => CommandPhase::Applied,
            // Visual capture must fail preflight, never silently fall back to semantics.
            _ => {
                return Err(ScenarioError::Driver(
                    "unsupported case body reached".into(),
                ));
            }
        };
        let observed = gui.observe(&pin, &key)?;
        let tree = gui.inspect_view(&view)?;
        if !observed.mounted || observed.phase != expected || tree.mounted != [key] {
            outcome.verdict = ScenarioVerdict::Fail;
            outcome.detail = Some("transport state or structure mismatch".into());
        }
        outcome.expected = Some(json!({"phase":expected}));
        outcome.observed = Some(json!({"phase":observed.phase,"tree":tree,"intent":intent}));
        outcome.targets.push(pin);
        Ok(outcome)
    })
}
