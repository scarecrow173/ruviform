use super::*;
fn label(name: &str) -> ComponentSpec {
    ComponentSpec::Label(LabelSpec {
        key: name.into(),
        text: name.into(),
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    })
}
fn tree(children: Vec<ComponentSpec>) -> ViewSpec {
    ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: "panel".into(),
            title: None,
            children,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

#[gpui::test]
fn full_delta_releases_evicted_removals_and_bounds_the_registry(cx: &mut TestAppContext) {
    let many = tree((0..513).map(|i| label(&format!("label{i}"))).collect());
    let key = ComponentKey::from("fader");
    let mut host = host_with_fader();
    let ops = host.update(many.clone(), host.generation()).unwrap();
    assert!(ops.contains(&ProjectionOp::Removed { key: key.clone() }));
    assert!(
        !host
            .drain_events()
            .iter()
            .any(|e| matches!(e,ViewEvent::Op(ProjectionOp::Removed{key:k}) if k==&key))
    );

    let (view, cx) =
        cx.add_window_view(|_, _| RvfView::new(host_with_fader(), ViewPalette::fallback(), |_| {}));
    cx.run_until_parked();
    view.update(cx, |v, cx| {
        assert!(v.control_focus.contains_key(&key));
        assert!(
            v.update_spec(tree(vec![label("duplicate"), label("duplicate")]), cx)
                .is_err()
        );
        assert!(v.control_focus.contains_key(&key));
        v.update_spec(many, cx).unwrap();
        assert!(!v.control_focus.contains_key(&key));
    });
    cx.run_until_parked();
    for i in 0..100 {
        let name = format!("control{i}");
        view.update(cx, |v, cx| {
            v.update_spec(tree(vec![fader_spec(&name)]), cx).unwrap();
        });
        cx.run_until_parked();
        view.update(cx, |v, _| {
            assert_eq!(v.control_focus.len(), 1);
            assert!(v.control_focus.contains_key(&ComponentKey(name)));
        });
    }
    view.update(cx, |v, cx| {
        v.host.unmount();
        v.flush_events(cx);
        assert_eq!(
            v.drags.len() + v.control_focus.len() + v.tab_focus.len() + v.inputs.len(),
            0
        );
    });
}

#[gpui::test]
fn only_the_live_gesture_survives_spec_updates(cx: &mut TestAppContext) {
    let log = Rc::new(RefCell::new(Vec::<Intent>::new()));
    let sink = log.clone();
    let (view, cx) = cx.add_window_view(|_, _| {
        RvfView::new(host_with_fader(), ViewPalette::fallback(), move |i| {
            sink.borrow_mut().push(i);
        })
    });
    cx.run_until_parked();
    let key = ComponentKey::from("fader");
    let sibling = ComponentKey::from("sibling");
    let two = || tree(vec![fader_spec("fader"), fader_spec("sibling")]);
    let pos = point(px(16.0), px(50.0));
    for change in ["title", "descriptor", "swap", "remove"] {
        view.update(cx, |v, cx| v.update_spec(two(), cx).unwrap());
        cx.run_until_parked();
        cx.simulate_mouse_down(pos, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert!(v.drags.contains_key(&key), "{change}");
            let mut spec = two();
            let ComponentSpec::Panel(panel) = &mut spec.root else {
                unreachable!()
            };
            match change {
                "title" => panel.title = Some("new".into()),
                "descriptor" => {
                    let ComponentSpec::Fader(control) = &mut panel.children[0] else {
                        unreachable!()
                    };
                    control.descriptor.step = Some(0.1);
                }
                "swap" => panel.children[0] = label("fader"),
                _ => {
                    panel.children.remove(0);
                }
            }
            v.update_spec(spec, cx).unwrap();
            assert_eq!(v.drags.contains_key(&key), change == "title");
            assert_eq!(
                v.control_focus.contains_key(&key),
                matches!(change, "title" | "descriptor")
            );
            assert!(v.control_focus.contains_key(&sibling));
        });
        cx.run_until_parked();
        if matches!(change, "swap" | "remove") {
            view.update(cx, |v, cx| v.update_spec(two(), cx).unwrap());
            cx.run_until_parked();
        }
        log.borrow_mut().clear();
        cx.simulate_mouse_up(
            point(px(16.0), px(90.0)),
            MouseButton::Left,
            Modifiers::default(),
        );
        cx.run_until_parked();
        assert_eq!(
            log.borrow()
                .iter()
                .filter(|i| i.params["intent"]["kind"] == "commit")
                .count(),
            usize::from(change == "title"),
            "{change}"
        );
    }
}
