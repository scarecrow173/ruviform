//! Exercise only the stable public model, projection and host APIs.
use ruviform_ui::behavior::{CommandIntent, CommandReceipt, ReceiptStatus};
use ruviform_ui::view::{
    A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec,
    SplitterDrag, ViewEvent, ViewHost,
};
use ruviform_ui::{
    Axis, DockEvent, DockNode, DockPath, DockProjection, DockTree, DockView, DockWorkspace,
    LayoutSnapshot, ViewInstanceId, WindowGeometry, WindowId,
};

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn w() -> WindowId {
    WindowId::new(1).unwrap()
}

fn fixture() -> DockWorkspace {
    let mut dock = DockWorkspace::new();
    dock.register_window(w());
    let tabs = |ids: &[u64]| DockNode::tabs(ids.iter().copied().map(id).collect(), 0).unwrap();
    let three = DockNode::split(
        Axis::Vertical,
        0.25,
        vec![tabs(&[3]), tabs(&[4]), tabs(&[5])],
    )
    .unwrap();
    let node = DockNode::split(Axis::Horizontal, 0.5, vec![tabs(&[1, 2]), three]).unwrap();
    dock.attach_tree(w(), DockTree::new(node).unwrap()).unwrap();
    dock.drain_events();
    dock
}

fn definition(v: ViewInstanceId) -> DockView {
    DockView {
        title: v.to_string(),
        body: ComponentSpec::Label(LabelSpec {
            key: ComponentKey(format!("view-{v}")),
            text: v.to_string(),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

fn project(dock: &DockWorkspace, generation: u64) -> DockProjection {
    DockProjection::build_with_splitters(
        dock,
        w(),
        "test",
        generation,
        |_| Some([25., 50.]),
        |v| Some(definition(v)),
    )
    .unwrap()
    .unwrap()
}

fn mount(p: &DockProjection) -> ViewHost {
    let mut host = ViewHost::new(id(71), AttachEpoch::new(7));
    host.mount(p.spec().clone()).unwrap();
    host.drain_events();
    host
}

fn press(p: &DockProjection, host: &mut ViewHost) -> SplitterDrag {
    let ComponentSpec::DockSplit { split, splitter } = &p.spec().root else {
        panic!()
    };
    host.begin_splitter(host.generation(), &split.key, splitter, 20., 200.)
        .unwrap()
}

fn action(p: &DockProjection, host: &mut ViewHost, pointer: f64) -> CommandIntent {
    let ticket = press(p, host);
    let preview = ticket.preview(pointer).unwrap();
    assert!((0.125..=0.75).contains(&preview));
    assert!(host.drain_events().is_empty());
    let command_id = ticket.release(host, pointer).unwrap();
    let mut events = host.drain_events();
    assert_eq!(events.len(), 1);
    let ViewEvent::Intent {
        intent,
        command_id: emitted,
        ..
    } = events.pop().unwrap()
    else {
        panic!()
    };
    assert_eq!(command_id, emitted);
    assert!(host.apply_receipt(&CommandReceipt {
        command_id,
        status: ReceiptStatus::Applied,
        revision: None,
        detail: None,
    }));
    host.drain_events();
    serde_json::from_str(&serde_json::to_string(&intent).unwrap()).unwrap()
}

#[test]
fn splitter_commits_once_persists_and_retains_owners_and_selection() {
    let mut dock = fixture();
    let mut p = project(&dock, 1);
    let mut host = mount(&p);
    let prior = dock.tree(w()).unwrap().clone();
    let intent = action(&p, &mut host, 70.);
    assert_eq!(dock.tree(w()), Some(&prior));
    assert_eq!(p.resize(&mut dock, w(), &intent).unwrap(), Some(0.25));
    assert!(p.resize(&mut dock, w(), &intent).is_err());
    assert!(
        matches!(dock.drain_events().as_slice(), [DockEvent::TreeChanged {window}] if *window == w())
    );
    for i in 1..=5 {
        assert_eq!(dock.owner_of(id(i)), Some(w()));
        assert_eq!(prior.locate(id(i)), dock.tree(w()).unwrap().locate(id(i)));
    }
    assert_eq!(
        prior.node(&DockPath::root().child(0)),
        dock.tree(w()).unwrap().node(&DockPath::root().child(0))
    );
    let geometry = WindowGeometry {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        monitor: None,
    };
    let snapshot = LayoutSnapshot::capture(&[w()], &[geometry], &dock).unwrap();
    let restored = LayoutSnapshot::from_json(&snapshot.to_json().unwrap())
        .unwrap()
        .restore(&[])
        .unwrap();
    assert_eq!(restored.placements[0].tree.as_ref(), dock.tree(w()));
}

#[test]
fn splitter_invalid_constraints_and_immutable_multiway_splits() {
    let dock = fixture();
    let p = project(&dock, 2);
    let mut host = mount(&p);
    let ComponentSpec::DockSplit { split, splitter } = &p.spec().root else {
        panic!()
    };
    assert!(matches!(split.children[1], ComponentSpec::Split(_)));
    assert_eq!(host.input_enabled(split.children[1].key()), Some(false));
    assert_eq!(host.visible_a11y_tree().unwrap().children.len(), 2);
    let plain = DockProjection::build(&dock, w(), "test", |v| Some(definition(v)))
        .unwrap()
        .unwrap();
    assert!(matches!(plain.spec().root, ComponentSpec::Split(_)));
    for bad in [0., -1., f64::NAN, f64::INFINITY] {
        assert!(
            DockProjection::build_with_splitters(
                &dock,
                w(),
                "test",
                2,
                |_| Some([bad, 3.]),
                |v| Some(definition(v))
            )
            .is_err()
        );
    }
    for extent in [75., 74., 0., -1., f64::INFINITY, f64::NAN] {
        assert!(
            host.begin_splitter(host.generation(), &split.key, splitter, 0., extent)
                .is_err()
        );
    }
    let drag = press(&p, &mut host);
    assert_eq!(drag.preview(-15.), Some(0.125));
    assert_eq!(drag.preview(500.), Some(0.75));
    assert_eq!(drag.preview(f64::NAN), None);
    assert!(drag.release(&mut host, f64::INFINITY).is_err());
    assert!(host.drain_events().is_empty());
}

#[test]
fn splitter_superseded_press_update_detach_and_wrong_host_emit_nothing() {
    let dock = fixture();
    let p = project(&dock, 3);
    let mut host = mount(&p);
    let old = press(&p, &mut host);
    let new = press(&p, &mut host);
    assert!(old.release(&mut host, 70.).is_err());
    let mut alien = ViewHost::new(id(71), AttachEpoch::new(8));
    alien.mount(p.spec().clone()).unwrap();
    drop(press(&p, &mut alien));
    assert!(new.release(&mut alien, 70.).is_err());
    let drag = press(&p, &mut host);
    host.update(p.spec().clone(), host.generation()).unwrap();
    assert!(drag.release(&mut host, 70.).is_err());
    let drag = press(&p, &mut host);
    host.detach("dock transfer");
    assert!(drag.release(&mut host, 70.).is_err());
    host.attach();
    let drag = press(&p, &mut host);
    host.unmount();
    assert!(drag.release(&mut host, 70.).is_err());
    assert!(
        !host
            .drain_events()
            .iter()
            .any(|ev| matches!(ev, ViewEvent::Intent { .. }))
    );
}

#[test]
fn splitter_rejects_old_generation_wrong_window_key_sequence_and_replayed_noop() {
    let mut dock = fixture();
    let mut p = project(&dock, 4);
    let mut host = mount(&p);
    let intent = action(&p, &mut host, 120.);
    assert!(
        p.resize(&mut dock, WindowId::new(2).unwrap(), &intent)
            .is_err()
    );
    assert!(project(&dock, 5).resize(&mut dock, w(), &intent).is_err());
    for case in 0..4 {
        let mut forged = intent.clone();
        let CommandIntent::Action {
            sequence,
            control_id,
            params: Some(params),
            ..
        } = &mut forged
        else {
            panic!()
        };
        match case {
            0 => *sequence += 1,
            1 => control_id.push('x'),
            2 => params["session"] = serde_json::json!(42),
            _ => params["path"] = serde_json::json!([1]),
        }
        assert!(p.resize(&mut dock, w(), &forged).is_err());
    }
    assert_eq!(p.resize(&mut dock, w(), &intent).unwrap(), Some(0.5));
    assert!(p.resize(&mut dock, w(), &intent).is_err());
    assert_eq!(dock.drain_events(), []);
}

#[test]
fn splitter_rejects_subtree_reorder_descendant_ratio_and_concurrent_resize() {
    for case in 0..3 {
        let mut dock = fixture();
        let mut p = project(&dock, 6);
        let intent = action(&p, &mut mount(&p), 70.);
        match case {
            0 => dock.move_tab(id(1), 1).unwrap(),
            1 => dock
                .set_ratio(w(), &DockPath::root().child(1), 0.4)
                .unwrap(),
            _ => dock.set_ratio(w(), &DockPath::root(), 0.4).unwrap(),
        }
        dock.drain_events();
        let before = dock.tree(w()).unwrap().clone();
        assert!(p.resize(&mut dock, w(), &intent).is_err());
        assert_eq!(dock.drain_events(), []);
        assert_eq!(dock.tree(w()), Some(&before));
    }
}

#[test]
fn both_caps_bound_releases_without_rewriting_the_restored_model() {
    use ruviform_ui::view::SplitterLimits;
    let build = |dock: &DockWorkspace, max| {
        DockProjection::build_with_splitter_limits(
            dock,
            w(),
            "test",
            7,
            |_| {
                Some(SplitterLimits {
                    minimum: [25., 50.],
                    maximum: max,
                })
            },
            |v| Some(definition(v)),
        )
    };
    for (pointer, expected) in [(-500., 0.4_f64), (800., 0.625)] {
        let mut dock = fixture();
        let mut p = build(&dock, [Some(125.), Some(120.)]).unwrap().unwrap();
        let ComponentSpec::DockSplit { split, splitter } = &p.spec().root else {
            panic!()
        };
        let range = splitter.range(split.axis, split.ratio, 200.).unwrap();
        assert_eq!(
            (range.minimum, range.maximum, range.current),
            (80., 125., 100.)
        );
        assert!(splitter.ratio(0., 245., 10.).is_none());
        assert!(splitter.ratio(0., 246., 10.).is_none());
        let mut host = mount(&p);
        let intent = action(&p, &mut host, pointer);
        assert_eq!(dock.drain_events(), []);
        assert_eq!(p.resize(&mut dock, w(), &intent).unwrap(), Some(expected));
        assert!(p.resize(&mut dock, w(), &intent).is_err());
    }
    let dock = fixture();
    for max in [Some(24.), Some(f64::NAN), Some(f64::INFINITY)] {
        assert!(build(&dock, [max, None]).is_err());
    }
    let p = project(&dock, 2);
    let spec = serde_json::to_value(p.spec()).unwrap();
    assert!(!spec.to_string().contains("maximum"));
    let spec: ruviform_ui::view::ViewSpec = serde_json::from_value(spec).unwrap();
    assert_eq!(&spec, p.spec());
}
