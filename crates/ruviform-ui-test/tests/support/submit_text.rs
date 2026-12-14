//! One contract for both adapters; no OS keyboard or IME simulation.
use ruviform_ui::Event;
use ruviform_ui::behavior::{CommandIntent, CommandPhase};
use ruviform_ui::view::{
    AttachEpoch, ComponentKey, ComponentSpec, InputSpec, InputValueSpec, PanelSpec, ViewError,
    ViewSpec,
};
use ruviform_ui_test::{
    GuiAction, RunId, ScenarioCapability, ScenarioError, ScenarioId, ScenarioOutcome, ScenarioSpec,
    ScenarioTarget, ScenarioVerdict, SemanticGuiTest, run_scenario,
};
use serde_json::json;

pub fn spec() -> ViewSpec {
    let field = |key: &str, value| {
        ComponentSpec::Input(InputSpec {
            key: key.into(),
            label: key.into(),
            target: "test.form".into(),
            action: "set".into(),
            param: "value".into(),
            value,
            visual: ruviform_ui::view::ComponentVisualState::default(),
            a11y: ruviform_ui::view::A11ySpec::default(),
        })
    };
    ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: "panel".into(),
            title: None,
            visual: ruviform_ui::view::ComponentVisualState::default(),
            a11y: ruviform_ui::view::A11ySpec::default(),
            children: vec![
                field(
                    "integer",
                    InputValueSpec::Integer {
                        min: Some(1),
                        max: Some(3),
                    },
                ),
                field("text", InputValueSpec::Text),
                field(
                    "number",
                    InputValueSpec::Number {
                        min: None,
                        max: None,
                    },
                ),
            ],
        }),
    }
}

fn action(key: &str, text: &str) -> GuiAction {
    GuiAction::SubmitText {
        key: key.into(),
        text: text.into(),
    }
}

pub fn exercise(gui: &mut impl SemanticGuiTest, pin: &ScenarioTarget) {
    assert!(
        gui.capabilities()
            .contains(&ScenarioCapability::SemanticTextEntry)
    );
    assert_eq!(
        json!(ScenarioCapability::SemanticTextEntry),
        "semantic-text-entry"
    );
    let mut old_id = None;
    for (name, input, expected) in [
        ("integer", " 1 ", json!(1)),
        ("integer", "3", json!(3)),
        ("number", "0.5", json!(0.5)),
        ("text", "", json!("")),
        ("text", " 日本語 ", json!(" 日本語 ")),
    ] {
        let key = ComponentKey::from(name);
        gui.perform(pin, action(name, input)).unwrap();
        gui.settle().unwrap();
        let mut all = gui.drain_intents();
        assert_eq!(all.len(), 1);
        let command = all.pop().unwrap();
        assert!(command.expect_receipt);
        let CommandIntent::Action {
            control_id,
            target,
            action: op,
            params,
            ..
        } = command.intent
        else {
            panic!("action expected")
        };
        assert_eq!(control_id, name);
        assert_eq!(target, "test.form");
        assert_eq!(op, "set");
        assert_eq!(params, Some(json!({"value":expected})));
        assert_eq!(gui.drain_intents().len(), 0);
        assert_eq!(gui.observe(pin, &key).unwrap().phase, CommandPhase::Pending);
        if let Some(id) = old_id.take() {
            assert_ne!(command.command_id, id);
            gui.post_event(pin, &Event::result_ok(id, json!({"status":"applied"})))
                .unwrap();
            gui.settle().unwrap();
            assert_eq!(gui.observe(pin, &key).unwrap().phase, CommandPhase::Pending);
        } else {
            for (invalid, text) in [
                ("integer", "x"),
                ("integer", "4"),
                ("number", "NaN"),
                ("panel", ""),
            ] {
                assert!(matches!(
                    gui.perform(pin, action(invalid, text)),
                    Err(ScenarioError::View(ViewError::InvalidInput { .. }))
                ));
                gui.settle().unwrap();
                assert_eq!(gui.drain_intents().len(), 0);
                assert_eq!(gui.observe(pin, &key).unwrap().phase, CommandPhase::Pending);
            }
        }
        for (status, phase) in [
            ("accepted", CommandPhase::Accepted),
            ("applied", CommandPhase::Applied),
        ] {
            gui.post_event(
                pin,
                &Event::result_ok(&command.command_id, json!({"status":status})),
            )
            .unwrap();
            gui.settle().unwrap();
            assert_eq!(gui.observe(pin, &key).unwrap().phase, phase);
        }
        old_id = Some(command.command_id);
    }
    check_invalid_and_stale(gui, pin);
}

fn check_invalid_and_stale(gui: &mut impl SemanticGuiTest, pin: &ScenarioTarget) {
    let report = run_scenario(
        gui,
        &ScenarioSpec::new(RunId::new("invalid"), ScenarioId::new("form"))
            .require(ScenarioCapability::SemanticTextEntry),
        |d| {
            d.perform(pin, action("integer", "x"))?;
            Ok(ScenarioOutcome::new(ScenarioVerdict::Pass))
        },
    );
    assert_eq!(report.verdict, ScenarioVerdict::Fail);
    let mut stale = pin.clone();
    stale.generation += 1;
    assert!(matches!(
        gui.perform(&stale, action("integer", "1")),
        Err(ScenarioError::StaleGeneration { .. })
    ));
    stale.attach_epoch = AttachEpoch::new(999);
    assert!(matches!(
        gui.perform(&stale, action("unknown", "1")),
        Err(ScenarioError::StaleEpoch { .. })
    ));
    assert!(matches!(
        gui.perform(pin, action("unknown", "1")),
        Err(ScenarioError::UnknownComponent { .. })
    ));
    gui.settle().unwrap();
    assert_eq!(gui.drain_intents().len(), 0);
}
