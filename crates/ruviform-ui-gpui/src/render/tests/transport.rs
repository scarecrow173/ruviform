use super::*;

#[gpui::test]
fn measured_button_center_mints_one_action_but_blank_space_mints_none(cx: &mut TestAppContext) {
    let mut host = ViewHost::new(ViewInstanceId::new(7).unwrap(), AttachEpoch::new(1));
    host.mount(
        serde_json::from_str(include_str!(
            "../../../../ruviform-ui-test/tests/support/transport.json"
        ))
        .unwrap(),
    )
    .unwrap();
    host.drain_events();
    let commands = Rc::new(RefCell::new(Vec::<Intent>::new()));
    let sink = commands.clone();
    let (view, ref mut cx) = cx.add_window_view(|_, _| {
        RvfView::new(host, ViewPalette::fallback(), move |i| {
            sink.borrow_mut().push(i);
        })
    });
    cx.simulate_resize(size(px(320.0), px(200.0)));
    cx.run_until_parked();
    let viewport = Bounds::new(point(px(0.0), px(0.0)), size(px(320.0), px(200.0)));
    let actual = cx.update(|w, app| {
        assert_eq!(w.viewport_size(), viewport.size);
        assert_eq!(w.scale_factor(), 2.0);
        let bounds = view.read(app).bounds.borrow();
        assert_eq!(bounds.entries().count(), 1);
        bounds
            .bounds_of(&ComponentKey::from("transport_play"))
            .unwrap()
    });
    let visible = viewport.intersect(&actual);
    assert!(visible.size.width > px(0.0) && visible.size.height > px(0.0));
    assert!(
        [
            visible.origin.x,
            visible.origin.y,
            visible.size.width,
            visible.size.height
        ]
        .into_iter()
        .all(|v| f32::from(v).is_finite())
    );
    let blank = point(
        viewport.center().x,
        (visible.bottom() + viewport.bottom()) / 2.0,
    );
    assert!(viewport.contains(&blank) && !actual.contains(&blank));
    for (at, expected) in [(blank, 0), (visible.center(), 1)] {
        cx.simulate_mouse_move(at, None, Modifiers::default());
        cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(commands.borrow().len(), expected);
    }
    view.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let commands = commands.borrow();
    assert_eq!(commands.len(), 1);
    let args = &commands[0].params;
    assert_eq!(args["expect_receipt"], true);
    let intent = &args["intent"];
    assert_eq!(intent["kind"], "action");
    assert_eq!(intent["control_id"], "transport_play");
    assert_eq!(intent["target"], "transport");
    assert_eq!(intent["action"], "play");
    assert_eq!(intent["params"], json!({"from":480}));
}
