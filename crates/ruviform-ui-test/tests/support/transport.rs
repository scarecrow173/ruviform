//! A fixed, headless interaction. No Rune/GPU/real-OS input is required.
use ruviform_ui::behavior::CommandPhase;
use ruviform_ui::view::{A11yRole, ComponentKey, ViewSpec};
use ruviform_ui::{ErrorBody, Event};
use ruviform_ui_test::scenario::{
    button::press_button,
    snapshot::{ButtonDeclaration, ButtonSnapshot, button_snapshot},
};
use ruviform_ui_test::{
    GuiAction, ScenarioCapability, ScenarioError, SemanticGuiTest, TargetQuery,
};
use serde_json::json;

pub fn spec() -> ViewSpec {
    serde_json::from_str(include_str!("transport.json")).unwrap()
}

fn expected(phase: CommandPhase, commands: usize) -> ButtonSnapshot {
    ButtonSnapshot {
        declared: ButtonDeclaration {
            key: "transport_play".into(),
            kind: "button",
            role: A11yRole::Button,
            name: Some("Play".into()),
        },
        mounted: true,
        phase,
        commands,
    }
}

pub fn exercise(
    gui: &mut impl SemanticGuiTest,
    q: &TargetQuery,
    reject: bool,
) -> Vec<ButtonSnapshot> {
    use CommandPhase::{Accepted, Applied, Idle, Pending, Rejected};
    let key = ComponentKey::from("transport_play");
    let pin = gui
        .resolve_target(&q.clone().component(key.clone()))
        .unwrap();
    assert!(
        !gui.capabilities()
            .contains(&ScenarioCapability::VisualCapture)
    );
    let press = |g: &mut _| {
        press_button(g, q, &key, "transport", "play", Some(&json!({"from":480}))).unwrap()
    };
    let first = press(gui);
    assert!(first.settles <= 8);
    let declaration = spec();
    let mut trace = vec![
        button_snapshot(&declaration, &key, &first.before, 0).unwrap(),
        button_snapshot(&declaration, &key, &first.after, 1).unwrap(),
    ];
    let id = first.command.command_id;
    gui.post_event(
        &pin,
        &Event::result_ok("another", json!({"status":"applied"})),
    )
    .unwrap();
    gui.settle().unwrap();
    assert_eq!(gui.observe(&pin, &key).unwrap().phase, Pending);
    let results = if reject {
        vec![Event::result_err(&id, ErrorBody::new("rejected", "no"))]
    } else {
        vec![
            Event::result_ok(&id, json!({"status":"accepted"})),
            Event::result_ok(&id, json!({"status":"applied"})),
        ]
    };
    let mut total = 1;
    for event in results {
        gui.post_event(&pin, &event).unwrap();
        gui.settle().unwrap();
        total += gui.drain_intents().len();
        trace.push(
            button_snapshot(&declaration, &key, &gui.observe(&pin, &key).unwrap(), total).unwrap(),
        );
    }
    if reject {
        assert_eq!(
            trace,
            [
                expected(Idle, 0),
                expected(Pending, 1),
                expected(Rejected, 1)
            ]
        );
    } else {
        assert_eq!(
            trace,
            [
                expected(Idle, 0),
                expected(Pending, 1),
                expected(Accepted, 1),
                expected(Applied, 1)
            ]
        );
    }
    let second = press(gui);
    assert_ne!(second.command.command_id, id);
    let mut wrong = pin.clone();
    wrong.attach_epoch = ruviform_ui::view::AttachEpoch::new(222);
    let invoke = GuiAction::Invoke { key: key.clone() };
    assert!(matches!(
        gui.perform(&wrong, invoke),
        Err(ScenarioError::StaleEpoch { .. })
    ));
    assert!(matches!(
        gui.perform(
            &pin,
            GuiAction::Invoke {
                key: "missing".into()
            }
        ),
        Err(ScenarioError::UnknownComponent { .. })
    ));
    gui.settle().unwrap();
    assert_eq!(gui.drain_intents().len(), 0);
    for mutation in 0..4 {
        let mut altered = trace.clone();
        match mutation {
            0 => altered.swap(0, 1),
            1 => altered[0].declared.name = Some("Stop".into()),
            2 => altered[1].phase = Idle,
            _ => altered[1].commands = 2,
        }
        assert_ne!(trace, altered);
    }
    trace
}
