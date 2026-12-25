use super::super::{RvfView, SlotMount, ViewChannels};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::view::{
    A11ySpec, AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec, ViewHost,
};
use ruviform_ui::{
    Axis, DockEvent, DockNode, DockProjection, DockTree, DockView, DockWorkspace, Intent,
    ViewInstanceId, WindowDriver, WindowId, WindowSpec,
};
use std::cell::RefCell;
use std::rc::Rc;

fn project(
    dock: &DockWorkspace,
    window: WindowId,
    generation: u64,
    minimum: f64,
) -> DockProjection {
    DockProjection::build_with_splitters(
        dock,
        window,
        "test",
        generation,
        |_| Some([minimum, minimum]),
        |id| {
            Some(DockView {
                title: id.to_string(),
                body: ComponentSpec::Label(LabelSpec {
                    key: ComponentKey(format!("content-{id}")),
                    text: id.to_string(),
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                }),
            })
        },
    )
    .unwrap()
    .unwrap()
}

struct Fixture {
    cx: VisualTestContext,
    view: Entity<RvfView>,
    dock: DockWorkspace,
    window: WindowId,
    projection: DockProjection,
    emitted: Rc<RefCell<Vec<Intent>>>,
}

fn fixture(cx: &mut TestAppContext, axis: Axis, minimum: f64) -> Fixture {
    let mut driver = crate::GpuiDriver::new();
    let window = driver.create_window(&WindowSpec::default()).unwrap();
    let slots = SlotMount {
        adapter: driver.surface(),
        bindings: driver.slot_binding_map(window).unwrap(),
    };
    let sink = driver.intent_sink(window);
    let id = |n| ViewInstanceId::new(n).unwrap();
    let mut dock = DockWorkspace::new();
    dock.register_window(window);
    let panes = [1, 2].map(|i| DockNode::tabs(vec![id(i)], 0).unwrap());
    dock.attach_tree(
        window,
        DockTree::new(DockNode::split(axis, 0.5, panes.into()).unwrap()).unwrap(),
    )
    .unwrap();
    dock.drain_events();
    let projection = project(&dock, window, 1, minimum);
    let mut host = ViewHost::new(id(100), AttachEpoch::new(1));
    host.mount(projection.spec().clone()).unwrap();
    host.drain_events();
    let emitted = Rc::new(RefCell::new(Vec::new()));
    let pipe = Rc::clone(&emitted);
    let (view, mut cx) = cx.add_window_view(move |w, cx| {
        let mut v = RvfView::mounted(
            host,
            None,
            &sink,
            ViewChannels {
                inbox: Rc::new(RefCell::new(Vec::new())),
                slots,
                bounds: Rc::new(RefCell::new(crate::painted::PaintedBoundsStore::default())),
                outside_host_popups: None,
            },
            w,
            cx,
        );
        v.intent_handler = Box::new(move |i| pipe.borrow_mut().push(i.into_wire()));
        v
    });
    view.update_in(&mut cx, |_, w, _| w.activate_window());
    cx.run_until_parked();
    Fixture {
        cx,
        view,
        dock,
        window,
        projection,
        emitted,
    }
}

impl Fixture {
    fn begin(&mut self, horizontal: bool) -> (Point<Pixels>, f32) {
        let a = self.cx.debug_bounds("dock:4:test:w1:split-pane-0").unwrap();
        let b = self.cx.debug_bounds("dock:4:test:w1:split-pane-1").unwrap();
        let (start, extent) = if horizontal {
            (point(b.origin.x, a.center().y), a.size.width + b.size.width)
        } else {
            (
                point(a.center().x, b.origin.y),
                a.size.height + b.size.height,
            )
        };
        self.cx
            .simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        self.cx.run_until_parked();
        (start, f32::from(extent))
    }

    fn active(&mut self) -> bool {
        self.view.update_in(&mut self.cx, |v, w, _| {
            let state = v.splitter.0.borrow();
            assert_eq!(state.as_ref().map(|d| d.capture), w.captured_hitbox());
            state.is_some()
        })
    }

    fn release(&mut self, end: Point<Pixels>) {
        self.cx
            .simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        self.cx.run_until_parked();
        assert!(!self.active());
    }
}

#[gpui::test]
fn splitter_horizontal_and_vertical_pointer_commit_reprojects_bounds(cx: &mut TestAppContext) {
    for axis in [Axis::Horizontal, Axis::Vertical] {
        let mut f = fixture(cx, axis, 32.);
        let horizontal = axis == Axis::Horizontal;
        let (mut end, length) = f.begin(horizontal);
        assert!(f.active());
        if horizontal {
            end.x = px(length * 0.25);
        } else {
            end.y = px(length * 0.25);
        }
        f.cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        f.cx.run_until_parked();
        assert_eq!(
            f.view.update(&mut f.cx, |v, _| v
                .splitter
                .0
                .borrow()
                .as_ref()
                .unwrap()
                .preview),
            Some(0.25)
        );
        assert!(f.emitted.borrow().is_empty());
        assert!(matches!(
            f.dock.tree(f.window).unwrap().root(),
            DockNode::Split { ratio: 0.5, .. }
        ));
        f.release(end);
        f.release(end);
        assert_eq!(f.emitted.borrow().len(), 1);
        let intent: CommandIntent =
            serde_json::from_value(f.emitted.borrow()[0].params["intent"].clone()).unwrap();
        assert_eq!(
            f.projection.resize(&mut f.dock, f.window, &intent).unwrap(),
            Some(0.25)
        );
        assert!(matches!(
            f.dock.drain_events().as_slice(),
            [DockEvent::TreeChanged { .. }]
        ));
        assert!(matches!(
            f.dock.tree(f.window).unwrap().root(),
            DockNode::Split { ratio: 0.25, .. }
        ));
        let p = project(&f.dock, f.window, 2, 32.);
        f.view
            .update(&mut f.cx, |v, cx| v.update_spec(p.spec().clone(), cx))
            .unwrap();
        f.cx.run_until_parked_with_frame();
        let pane = f.cx.debug_bounds("dock:4:test:w1:split-pane-0").unwrap();
        let actual = f32::from(if horizontal {
            pane.size.width
        } else {
            pane.size.height
        });
        assert!((actual - length * 0.25).abs() <= 1., "{actual} of {length}");
    }
}

#[gpui::test]
fn splitter_clamps_both_edges_but_has_no_hitbox_for_infeasible_minima(cx: &mut TestAppContext) {
    let mut disabled = fixture(cx, Axis::Horizontal, 100_000.);
    let (point, _) = disabled.begin(true);
    assert!(!disabled.active());
    disabled.release(point);
    assert!(disabled.emitted.borrow().is_empty());
    for left in [true, false] {
        let mut f = fixture(cx, Axis::Horizontal, 50.);
        let (mut end, length) = f.begin(true);
        end.x = px(if left { 1. } else { length - 1. });
        f.release(end);
        let intent =
            serde_json::from_value(f.emitted.borrow()[0].params["intent"].clone()).unwrap();
        let ratio = f
            .projection
            .resize(&mut f.dock, f.window, &intent)
            .unwrap()
            .unwrap();
        let expected = if left { 50. } else { length - 50. };
        assert!((ratio * f64::from(length) - f64::from(expected)).abs() < 1e-6);
    }
}

#[gpui::test]
fn splitter_escape_blur_deactivation_capture_loss_and_replacement_discard_preview(
    cx: &mut TestAppContext,
) {
    for case in 0..7 {
        let mut f = fixture(cx, Axis::Horizontal, 32.);
        let (mut end, length) = f.begin(true);
        assert!(f.active());
        end.x = px(length * 0.4);
        f.cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
        f.cx.run_until_parked();
        assert!(f.active());
        match case {
            0 => f.cx.simulate_keystrokes("escape"),
            1 => f.cx.update(gpui::Window::blur),
            2 => f.cx.deactivate_window(),
            3 => f.cx.update(|w, _| w.release_pointer()),
            4 => {
                let new = project(&f.dock, f.window, 2, 32.);
                f.view
                    .update(&mut f.cx, |v, cx| v.update_spec(new.spec().clone(), cx))
                    .unwrap();
            }
            5 => f.view.update(&mut f.cx, |v, cx| {
                v.host.unmount();
                v.flush_events(cx);
            }),
            _ => f.cx.simulate_mouse_move(end, None, Modifiers::default()),
        }
        f.cx.run_until_parked();
        f.release(end);
        assert!(f.emitted.borrow().is_empty(), "case {case}");
        assert_eq!(f.dock.drain_events(), []);
    }
}

#[gpui::test]
fn splitter_nested_origin_and_transfer_of_capture(cx: &mut TestAppContext) {
    use ruviform_ui::{DockTarget, DropZone};
    let mut f = fixture(cx, Axis::Horizontal, 20.);
    let extra = ViewInstanceId::new(3).unwrap();
    f.dock.add_detached(extra).unwrap();
    f.dock
        .move_view(
            extra,
            DockTarget::Zone {
                window: f.window,
                anchor: ViewInstanceId::new(2).unwrap(),
                zone: DropZone::Right,
            },
        )
        .unwrap();
    let mut p = project(&f.dock, f.window, 2, 20.);
    f.view
        .update(&mut f.cx, |v, cx| v.update_spec(p.spec().clone(), cx))
        .unwrap();
    f.cx.run_until_parked_with_frame();
    let child = f.cx.debug_bounds("dock:4:test:w1:split:1-pane-1").unwrap();
    let container = f.cx.debug_bounds("dock:4:test:w1:split-pane-1").unwrap();
    let start = point(child.origin.x, child.center().y);
    let end = point(container.origin.x + container.size.width * 0.25, start.y);
    f.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    f.cx.run_until_parked();
    assert!(f.active());
    f.cx.update(|w, _| w.capture_pointer(gpui::HitboxId::placeholder()));
    f.cx.simulate_mouse_move(end, MouseButton::Left, Modifiers::default());
    f.cx.run_until_parked();
    f.cx.update(|w, _| assert_eq!(w.captured_hitbox(), Some(gpui::HitboxId::placeholder())));
    f.release(end);
    assert!(f.emitted.borrow().is_empty());
    f.cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    f.cx.run_until_parked();
    assert!(f.active());
    f.release(end);
    let intent = serde_json::from_value(f.emitted.borrow()[0].params["intent"].clone()).unwrap();
    assert_eq!(
        p.resize(&mut f.dock, f.window, &intent).unwrap(),
        Some(0.25)
    );
    assert!(
        matches!(f.dock.tree(f.window).unwrap().root(), DockNode::Split {ratio: 0.5, children, ..}
        if matches!(children[1], DockNode::Split {ratio: 0.25, ..}))
    );
}

#[gpui::test]
fn splitter_hidden_by_parent_tab_drops_capture_without_unmount(cx: &mut TestAppContext) {
    use ruviform_ui::view::{TabSpec, TabsSelectionSpec, TabsSpec, ViewSpec};
    let mut f = fixture(cx, Axis::Horizontal, 32.);
    let outer = ComponentKey::from("outer");
    let spec = ViewSpec {
        root: ComponentSpec::Tabs(TabsSpec {
            key: outer.clone(),
            active: 0,
            tabs: vec![
                TabSpec {
                    key: ComponentKey::from("outer-dock"),
                    title: "Dock".into(),
                    child: Box::new(f.projection.spec().root.clone()),
                },
                TabSpec {
                    key: ComponentKey::from("outer-away"),
                    title: "Away".into(),
                    child: Box::new(ComponentSpec::Label(LabelSpec {
                        key: ComponentKey::from("away"),
                        text: "Away".into(),
                        visual: ComponentVisualState::default(),
                        a11y: A11ySpec::default(),
                    })),
                },
            ],
            selection: Some(TabsSelectionSpec {
                target: "outer-select".into(),
            }),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    };
    f.view
        .update(&mut f.cx, |v, cx| v.update_spec(spec, cx))
        .unwrap();
    f.cx.run_until_parked_with_frame();
    let (mut end, _) = f.begin(true);
    assert!(f.active());
    f.view
        .update(&mut f.cx, |v, cx| v.try_select_tab(&outer, 1, cx))
        .unwrap();
    f.cx.run_until_parked_with_frame();
    assert_eq!(f.emitted.borrow().len(), 1);
    assert!(!f.active());
    assert!(f.cx.debug_bounds("dock:4:test:w1:split-pane-0").is_none());
    end.x = px(90.);
    f.release(end);
    assert_eq!(f.emitted.borrow().len(), 1);
}

#[gpui::test]
fn splitter_keyboard_extremes_and_capture_use_one_reducer(cx: &mut TestAppContext) {
    for (key, first) in [("home", true), ("end", false)] {
        let mut f = fixture(cx, Axis::Horizontal, 32.);
        let (point, length) = f.begin(true);
        f.cx.simulate_keystrokes(key);
        f.cx.run_until_parked();
        assert_eq!(f.emitted.borrow().len(), 0);
        assert!(f.active());
        f.release(point);
        f.emitted.borrow_mut().clear();
        f.cx.simulate_keystrokes(key);
        f.cx.run_until_parked();
        assert_eq!(f.emitted.borrow().len(), 1);
        let intent: CommandIntent =
            serde_json::from_value(f.emitted.borrow()[0].params["intent"].clone()).unwrap();
        let ratio = f
            .projection
            .resize(&mut f.dock, f.window, &intent)
            .unwrap()
            .unwrap();
        let actual = if first { ratio } else { 1. - ratio };
        assert!((actual * f64::from(length) - 32.).abs() < 1e-6);
    }
}

#[gpui::test]
fn splitter_accesskit_ranges_are_measured_and_unavailable_handle_is_absent(
    cx: &mut TestAppContext,
) {
    for (axis, orientation, minimum) in [
        (Axis::Horizontal, "Vertical", 32.),
        (Axis::Vertical, "Horizontal", 32.),
        (Axis::Horizontal, "Vertical", 100_000.),
    ] {
        let mut f = fixture(cx, axis, minimum);
        f.cx.simulate_accessibility_activation();
        f.cx.update(|w, app| {
            w.refresh();
            w.draw(app).clear(app);
        });
        let tree = f.cx.update(|w, _| {
            w.debug_a11y_tree_json()
                .expect("live toolkit accessibility tree")
        });
        let json: serde_json::Value = serde_json::from_str(&tree).unwrap();
        let mut handles = json["nodes"]
            .as_object()
            .unwrap()
            .values()
            .map(|node| &node["aria"])
            .filter(|aria| aria["role"] == "Splitter");
        if minimum > 1000. {
            assert!(handles.next().is_none());
            continue;
        }
        let item = handles.next().unwrap();
        assert!(handles.next().is_none());
        let ranges = f.view.update(&mut f.cx, |v, _| v.splitter_ranges());
        let range = ranges.values().next().unwrap();
        assert_eq!(item["orientation"], orientation);
        assert_eq!(item["numeric_value"], range.current);
        assert_eq!(item["min_numeric_value"], range.minimum);
        assert_eq!(item["max_numeric_value"], range.maximum);
        for name in ["Focus", "Increment", "Decrement"] {
            assert!(
                item["on_action"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a == name)
            );
        }
    }
}
