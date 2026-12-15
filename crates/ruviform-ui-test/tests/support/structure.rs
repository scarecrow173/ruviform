//! Shared external integration contract. No backend types or absolute IDs.
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::{
    WindowId,
    view::{
        A11ySpec, ButtonSpec, ComponentSpec, ComponentVisualState, PanelSpec, TabSpec,
        TabsSelectionSpec, TabsSpec, ViewSpec,
    },
};
use ruviform_ui_test::scenario::inspect::InspectGuiTest;
use ruviform_ui_test::{GuiAction, ScenarioError, TargetQuery};
use serde_json::{Value, json};

pub fn spec() -> ViewSpec {
    let tab = |tab, button| TabSpec {
        key: tab,
        title: "declaration deliberately omitted from dump".into(),
        child: Box::new(ComponentSpec::Button(ButtonSpec {
            key: button,
            label: "unused label".into(),
            target: "inspect".into(),
            action: "run".into(),
            params: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        })),
    };
    let tabs = ComponentSpec::Tabs(TabsSpec {
        key: "strip".into(),
        active: 0,
        tabs: vec![
            tab("a".into(), "button-a".into()),
            tab("b".into(), "button-b".into()),
        ],
        selection: Some(TabsSelectionSpec {
            target: "inspect".into(),
        }),
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    });
    ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: "outer".into(),
            title: Some("unneeded title".into()),
            children: vec![tabs],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

pub fn check(gui: &mut impl InspectGuiTest, window: WindowId, view: ViewInstanceId) -> [Value; 2] {
    let query = TargetQuery::new(window, view);
    let target = gui.resolve_target(&query).expect("resolve view");
    let narrowed = gui
        .resolve_target(&query.component("strip".into()))
        .expect("resolve strip");
    let mut old = target.clone();
    old.generation += 1;
    assert!(matches!(
        gui.inspect_view(&old),
        Err(ScenarioError::StaleGeneration { .. })
    ));
    assert!(gui.inspect_view(&narrowed).is_err());
    let before = serde_json::to_value(gui.inspect_view(&target).unwrap()).unwrap();
    let read_tabs = |tree: &Value, active: usize| {
        let tabs = &tree["visible"]["children"][0];
        assert_eq!(tabs["id"], json!({"kind":"component","key":"strip"}));
        assert_eq!(
            tabs["children"][active]["children"][0]["id"]["key"],
            if active == 0 { "button-a" } else { "button-b" }
        );
        assert_eq!(tabs["children"][1 - active]["children"], json!([]));
        assert_eq!(tabs["children"][active]["selected"], true);
        assert_eq!(tabs["children"][1 - active]["selected"], false);
    };
    assert_eq!(before["schema"], "rvf.semantic-tree.v1");
    assert_eq!(
        before["mounted"],
        json!(["a", "b", "button-a", "button-b", "outer", "strip"])
    );
    read_tabs(&before, 0);
    assert_eq!(gui.drain_intents().len(), 0);
    gui.perform(
        &narrowed,
        GuiAction::SelectTab {
            key: "strip".into(),
            index: 1,
        },
    )
    .unwrap();
    gui.settle().unwrap();
    let after = serde_json::to_value(gui.inspect_view(&target).unwrap()).unwrap();
    read_tabs(&after, 1);
    assert_eq!(before["mounted"], after["mounted"]);
    assert_eq!(
        gui.drain_intents().len(),
        1,
        "inspection must not consume the command"
    );
    assert!(!after.to_string().contains("unused label"));
    [before, after]
}
