//! A consumer mounts the existing Dock model without implementing a
//! constructor for every split or a custom tab-index reducer.
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::view::{
    A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec, ViewEvent,
    ViewHost, VisibleA11yNode,
};
use ruviform_ui::{
    Axis, DockNode, DockPath, DockProjection, DockProjectionError, DockTree, DockView,
    DockWorkspace, ViewInstanceId, WindowId,
};

fn v(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn definition(id: ViewInstanceId) -> DockView {
    DockView {
        title: format!("Tab {id}"),
        body: ComponentSpec::Label(LabelSpec {
            key: ComponentKey(format!("content-{id}")),
            text: format!("Body {id}"),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

fn fixture() -> (DockWorkspace, WindowId) {
    let tree = DockNode::split(
        Axis::Horizontal,
        0.25,
        vec![
            DockNode::tabs(vec![v(1), v(2)], 1).unwrap(),
            DockNode::split(
                Axis::Vertical,
                0.5,
                vec![
                    DockNode::tabs(vec![v(3)], 0).unwrap(),
                    DockNode::tabs(vec![v(4)], 0).unwrap(),
                    DockNode::tabs(vec![v(5)], 0).unwrap(),
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut ws = DockWorkspace::new();
    let w = WindowId::new(1).unwrap();
    ws.register_window(w);
    ws.attach_tree(w, DockTree::new(tree).unwrap()).unwrap();
    (ws, w)
}

fn content_names(node: &VisibleA11yNode, names: &mut Vec<String>) {
    if let ruviform_ui::view::VisibleA11yId::Component(key) = &node.id
        && key.0.starts_with("content-")
    {
        names.push(key.0.clone());
    }
    for child in &node.children {
        content_names(child, names);
    }
}

fn root_components(projection: &DockProjection) -> (&ComponentKey, Vec<f64>) {
    let ComponentSpec::Split(root) = &projection.spec().root else {
        panic!("root must be a real split");
    };
    assert_eq!(root.axis, Axis::Horizontal);
    let shares = (0..root.children.len())
        .map(|i| root.fraction(i).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(shares, [0.25, 0.75]);
    let ComponentSpec::Tabs(left) = &root.children[0] else {
        panic!("left must be an existing selectable Tabs");
    };
    let ComponentSpec::Split(vertical) = &root.children[1] else {
        panic!("nested split");
    };
    assert_eq!(vertical.axis, Axis::Vertical);
    let nested_shares = (0..vertical.children.len())
        .map(|i| vertical.fraction(i).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(nested_shares, [0.5, 0.25, 0.25]);
    assert_eq!(left.tabs[1].title, "Tab v2");
    (&left.key, nested_shares)
}

fn intent_for(host: &mut ViewHost, tab: &ComponentKey, index: usize) -> CommandIntent {
    host.drain_events();
    host.select_tab(host.generation(), tab, index).unwrap();
    host.drain_events()
        .into_iter()
        .find_map(|e| match e {
            ViewEvent::Intent { intent, .. } => Some(intent),
            _ => None,
        })
        .unwrap()
}

#[test]
fn public_tree_projects_weighted_layout_and_existing_selectable_tabs() {
    let (mut ws, w) = fixture();
    let projection = DockProjection::build(&ws, w, "example", |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    let (left, _) = root_components(&projection);
    let mut host = ViewHost::new(v(99), AttachEpoch::new(1));
    host.mount(projection.spec().clone()).unwrap();
    assert_eq!(host.observe(left).unwrap().selected, Some(1));

    let mut names = Vec::new();
    content_names(&host.visible_a11y_tree().unwrap(), &mut names);
    assert_eq!(
        names,
        ["content-v2", "content-v3", "content-v4", "content-v5"]
    );

    let command = intent_for(&mut host, left, 0);
    assert_eq!(projection.select(&mut ws, &command).unwrap(), Some(v(1)));
    let active = ws
        .tree(w)
        .unwrap()
        .node(&DockPath::root().child(0))
        .unwrap();
    assert!(matches!(active, DockNode::Tabs { views, active } if views[*active] == v(1)));
    let next = DockProjection::build(&ws, w, "example", |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    host.update(next.spec().clone(), host.generation()).unwrap();
    assert_eq!(host.observe(left).unwrap().selected, Some(0));
    let mut next_names = Vec::new();
    content_names(&host.visible_a11y_tree().unwrap(), &mut next_names);
    assert_eq!(
        next_names,
        ["content-v1", "content-v3", "content-v4", "content-v5"]
    );
}

#[test]
fn stale_or_malformed_selection_does_not_target_a_different_view() {
    let (mut ws, w) = fixture();
    let p = DockProjection::build(&ws, w, "example", |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    let (left, _) = root_components(&p);
    let mut host = ViewHost::new(v(99), AttachEpoch::new(1));
    host.mount(p.spec().clone()).unwrap();
    let command = intent_for(&mut host, left, 0);
    let mut invalid = command.clone();
    if let CommandIntent::Action { control_id, .. } = &mut invalid {
        control_id.push_str("-foreign");
    }
    assert!(matches!(
        p.select(&mut ws, &invalid),
        Err(DockProjectionError::InvalidSelection)
    ));
    ws.move_tab(v(1), 1).unwrap();
    let before = ws.tree(w).unwrap().clone();
    assert!(matches!(
        p.select(&mut ws, &command),
        Err(DockProjectionError::StaleSelection)
    ));
    let latest = DockProjection::build(&ws, w, "example", |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    assert!(matches!(
        latest.select(&mut ws, &command),
        Err(DockProjectionError::StaleSelection)
    ));
    assert_eq!(ws.tree(w).unwrap(), &before);
}

#[test]
fn empty_unknown_missing_and_malformed_are_distinct() {
    let (mut ws, w) = fixture();
    assert!(matches!(
        DockProjection::build(&ws, w, "x", |_| None),
        Err(DockProjectionError::MissingView(id)) if id == v(1)
    ));
    let empty = WindowId::new(2).unwrap();
    assert!(matches!(
        DockProjection::build(&ws, empty, "x", |_| None),
        Err(DockProjectionError::Workspace(
            ruviform_ui::DockError::UnknownWindow { .. }
        ))
    ));
    ws.register_window(empty);
    assert!(
        DockProjection::build(&ws, empty, "x", |_| panic!("empty lookup"))
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        DockProjection::build(&ws, w, "x", |_| Some(definition(v(9)))),
        Err(DockProjectionError::InvalidView(_))
    ));

    let p = DockProjection::build(&ws, w, "x", |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    let mut bad = p.spec().clone();
    let ComponentSpec::Split(split) = &mut bad.root else {
        unreachable!()
    };
    split.ratio = f64::NAN;
    let mut host = ViewHost::new(v(99), AttachEpoch::new(1));
    assert!(host.mount(bad).is_err());
    assert!(host.spec().is_none());

    let mut one_child = p.spec().clone();
    let ComponentSpec::Split(split) = &mut one_child.root else {
        unreachable!()
    };
    split.children.truncate(1);
    assert!(host.mount(one_child).is_err());
    assert!(host.spec().is_none());
}
