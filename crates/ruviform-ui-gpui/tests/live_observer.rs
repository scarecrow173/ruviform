//! Exercise the persistent observer as a downstream crate. Only the
//! toolkit test window receives input; no OS or pixel claims.
#![cfg(feature = "gpui-test")]

#[path = "live_observer/clock.rs"]
mod clock;
#[path = "live_observer/local_dialog.rs"]
mod local_dialog;
#[path = "live_observer/view_update.rs"]
mod view_update;

use ruviform_ui::{
    Axis, DockNode, DockProjection, DockTree, DockView, DockWorkspace, LogicalRect, ViewInstanceId,
    WindowDriver, WindowId, WindowSpec,
    view::{AttachEpoch, ComponentKey, ComponentSpec, ViewHost, ViewSpec},
};
use ruviform_ui_gpui::{GpuiGuiTest, SimulatedFrame, SimulatedInput as Input, ViewMount};
use ruviform_ui_test::{ScenarioError, ScenarioTarget, SemanticGuiTest, TargetQuery};

fn button() -> ViewSpec {
    serde_json::from_str(include_str!(
        "../../ruviform-ui-test/tests/support/transport.json"
    ))
    .unwrap()
}

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}

fn mount(gui: &mut GpuiGuiTest, spec: ViewSpec, n: u64) -> ScenarioTarget {
    let mut host = ViewHost::new(id(n), AttachEpoch::new(n));
    host.mount(spec).unwrap();
    host.drain_events();
    let window = gui
        .observer_mut()
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    gui.settle().unwrap();
    gui.resolve_target(&TargetQuery::new(window, id(n)))
        .unwrap()
}

fn inspect(gui: &mut GpuiGuiTest, target: &ScenarioTarget) -> SimulatedFrame {
    gui.observer_mut().inspect_frame(target).unwrap()
}

fn send(gui: &mut GpuiGuiTest, target: &ScenarioTarget, input: Input) {
    let frame = inspect(gui, target);
    gui.observer_mut().simulate(&frame, input).unwrap();
    gui.settle().unwrap();
}

fn center(r: LogicalRect) -> [f64; 2] {
    [r.x + r.width / 2., r.y + r.height / 2.]
}

fn click() -> Input {
    Input::Click(ComponentKey::from("transport_play"))
}

#[test]
fn actual_dispatch_not_semantic_invocation() {
    let mut gui = GpuiGuiTest::new();
    let target = mount(&mut gui, button(), 1);
    let key = ComponentKey::from("transport_play");
    let mut frame = inspect(&mut gui, &target);
    assert_eq!(frame.target(), &target);
    let rect = frame.components[&key].bounds.unwrap().window_logical;
    assert!(rect.y + rect.height < frame.viewport[1]);
    let x = center(rect)[0];
    let y = frame.viewport[1] - 2.;
    gui.observer_mut()
        .simulate(&frame, Input::MouseDown { x, y })
        .unwrap();
    gui.settle().unwrap();
    send(&mut gui, &target, Input::MouseUp { x, y });
    assert_eq!(gui.drain_intents().len(), 0);
    frame = inspect(&mut gui, &target);
    frame.components.clear(); // DTO mutation cannot redirect the measured target.
    gui.observer_mut().simulate(&frame, click()).unwrap();
    assert!(gui.observer_mut().simulate(&frame, click()).is_err());
    gui.settle().unwrap();
    let intents = gui.drain_intents();
    assert_eq!(intents.len(), 1);
    assert_eq!(
        gui.observer().intents()[0].params["intent"]["action"],
        "play"
    );
    let after = inspect(&mut gui, &target);
    assert_eq!(after.focused, Some(key));
    assert_eq!(after.semantic, frame.semantic);
    assert!(after.serial() > frame.serial());
    send(
        &mut gui,
        &target,
        Input::DoubleClick(ComponentKey::from("transport_play")),
    );
    assert_eq!(gui.drain_intents().len(), 2);
}

#[test]
fn foreign_stale_and_impossible_operations_fail_closed() {
    let mut a = GpuiGuiTest::new();
    let mut b = GpuiGuiTest::new();
    let target = mount(&mut a, button(), 1);
    let other = mount(&mut b, button(), 1);
    assert_eq!(target, other);
    let old = inspect(&mut a, &target);
    assert!(b.observer_mut().simulate(&old, click()).is_err());
    let current = inspect(&mut a, &target);
    assert!(a.observer_mut().simulate(&old, click()).is_err());
    a.observer()
        .driver()
        .update_view(target.window, button())
        .unwrap();
    assert!(a.observer_mut().simulate(&current, click()).is_err());
    a.settle().unwrap();
    assert!(a.observer_mut().simulate(&current, click()).is_err());
    for input in [
        Input::MouseDown { x: f64::NAN, y: 1. },
        Input::MouseUp { x: -1., y: 0. },
        Input::MouseMove {
            x: f64::INFINITY,
            y: 1.,
            held: false,
        },
        Input::Click("absent".into()),
        Input::Scroll {
            x: 1.,
            y: 2.,
            delta: [f32::NAN, 0.],
        },
    ] {
        let frame = inspect(&mut a, &target);
        assert!(a.observer_mut().simulate(&frame, input).is_err());
    }
    let frame = inspect(&mut a, &target);
    a.detach_view(target.window, "move").unwrap();
    assert!(matches!(
        a.observer_mut().simulate(&frame, click()),
        Err(ScenarioError::StaleGeneration { .. })
    ));
    let other_frame = inspect(&mut b, &other);
    b.observer_mut()
        .driver_mut()
        .destroy_window(other.window)
        .unwrap();
    b.settle().unwrap();
    assert!(matches!(
        b.observer_mut().simulate(&other_frame, click()),
        Err(ScenarioError::NoSuchWindow { .. })
    ));
    assert_eq!(a.drain_intents().len(), 0);
    assert_eq!(b.drain_intents().len(), 0);
}

#[test]
fn dock_regions_drive_capture_cancel_and_one_release() {
    let mut gui = GpuiGuiTest::new();
    let window = WindowId::new(1).unwrap();
    let mut ws = DockWorkspace::new();
    ws.register_window(window);
    let tabs = DockNode::tabs(vec![id(1), id(2)], 0).unwrap();
    let right = DockNode::tabs(vec![id(3)], 0).unwrap();
    ws.attach_tree(
        window,
        DockTree::new(DockNode::split(Axis::Horizontal, 0.5, vec![tabs, right]).unwrap()).unwrap(),
    )
    .unwrap();
    let projection = DockProjection::build_with_splitters(
        &ws,
        window,
        "demo",
        1,
        |_| Some([30., 30.]),
        |v| {
            let ComponentSpec::Button(mut b) = button().root else {
                unreachable!()
            };
            b.key = ComponentKey(format!("play-{v}"));
            Some(DockView {
                title: format!("Tab {v}"),
                body: ComponentSpec::Button(b),
            })
        },
    )
    .unwrap()
    .unwrap()
    .with_tab_drag(1);
    let target = mount(&mut gui, projection.spec().clone(), 10);
    assert_eq!(target.window, window);
    gui.observer_mut().driver_mut().focus(window, true).unwrap();
    gui.settle().unwrap();
    let frame = inspect(&mut gui, &target);
    assert_eq!(frame.leaves.len(), 2);
    assert_eq!(frame.splitters.len(), 1);
    assert!(
        gui.observer_mut()
            .simulate(&frame, Input::Click("play-v2".into()))
            .is_err()
    );
    let leaf = frame
        .leaves
        .iter()
        .find(|l| l.views().contains(&id(2)))
        .unwrap();
    let [x, y] = center(leaf.headers()[1]);
    send(&mut gui, &target, Input::MouseDown { x, y });
    assert!(inspect(&mut gui, &target).captured);
    send(
        &mut gui,
        &target,
        Input::MouseMove {
            x: x + 8.,
            y,
            held: true,
        },
    );
    send(&mut gui, &target, Input::Key("escape".into()));
    assert!(!inspect(&mut gui, &target).captured);
    assert_eq!(gui.drain_intents().len(), 0);
    let [x, y] = center(frame.splitters[0].1);
    send(&mut gui, &target, Input::MouseDown { x, y });
    assert!(inspect(&mut gui, &target).captured);
    send(
        &mut gui,
        &target,
        Input::MouseMove {
            x: x / 2.,
            y,
            held: true,
        },
    );
    assert_eq!(gui.drain_intents().len(), 0);
    send(&mut gui, &target, Input::MouseUp { x: x / 2., y });
    assert!(!inspect(&mut gui, &target).captured);
    assert_eq!(gui.drain_intents().len(), 1);
}

#[test]
fn focus_text_and_selection_stay_in_the_requested_window() {
    let mut gui = GpuiGuiTest::new();
    let spec: ViewSpec = serde_json::from_value(serde_json::json!({
        "root":{"type":"input", "key":"name", "label":"Song", "target":"editor", "action":"rename", "param":"title", "value":{"kind":"text"},"visual":{},"a11y":{}}
    })).unwrap();
    let target = mount(&mut gui, spec.clone(), 1);
    let other = mount(&mut gui, spec, 2);
    gui.observer_mut()
        .driver_mut()
        .focus(target.window, true)
        .unwrap();
    gui.settle().unwrap();
    let key = ComponentKey::from("name");
    send(&mut gui, &target, Input::Click(key.clone()));
    assert_eq!(inspect(&mut gui, &target).focused, Some(key));
    send(&mut gui, &target, Input::Character('G'));
    send(&mut gui, &target, Input::Character('7'));
    for (t, expected) in [(&target, "G7"), (&other, "")] {
        let draw = gui.observer().drawn(t.window).unwrap();
        let ruviform_ui_gpui::DrawnPlan::Input { text, .. } = &draw.components[0].plan else {
            panic!("expected text")
        };
        assert_eq!(text, expected);
    }
    assert_eq!(gui.drain_intents().len(), 0);
    send(&mut gui, &target, Input::Key("enter".into()));
    assert_eq!(gui.drain_intents().len(), 1);
    assert_eq!(
        gui.observer().intents()[0].params["intent"]["params"]["title"],
        "G7"
    );
}

#[test]
fn disabled_input_and_nonfinite_scroll_are_rejected() {
    let mut gui = GpuiGuiTest::new();
    let spec: ViewSpec = serde_json::from_value(serde_json::json!({
        "root":{"type":"table", "key":"read", "columns":["name"],"rows":[["A"]],"visual":{},"a11y":{}}
    })).unwrap();
    let target = mount(&mut gui, spec, 1);
    let frame = inspect(&mut gui, &target);
    let key = ComponentKey::from("read");
    assert!(!frame.components[&key].enabled);
    assert!(
        gui.observer_mut()
            .simulate(&frame, Input::Click(key))
            .is_err()
    );
    send(
        &mut gui,
        &target,
        Input::Scroll {
            x: 1.,
            y: 1.,
            delta: [0., -2.],
        },
    );
    assert_eq!(gui.drain_intents().len(), 0);
}

mod fixed_theme {
    use super::*;
    use ruviform_ui_gpui::{AppearanceThemes, FixedThemeTarget};
    use ruviform_ui_theme::{ResolvedTheme, ThemeResolver, TokenDocument};
    use std::{cell::Cell, rc::Rc};

    fn theme() -> ResolvedTheme {
        let doc = TokenDocument::from_json(include_str!(
            "../../ruviform-ui-test/fixtures/themes/audiolens-dark.dtcg.json"
        ))
        .unwrap();
        ThemeResolver::resolve(&[doc], "dark").unwrap()
    }

    fn pin(target: &ScenarioTarget) -> FixedThemeTarget {
        FixedThemeTarget::new(
            target.window,
            target.view,
            target.attach_epoch,
            target.generation,
        )
    }

    fn enqueue(gui: &GpuiGuiTest, pins: Vec<FixedThemeTarget>) -> Rc<Cell<Option<bool>>> {
        let reply = Rc::new(Cell::new(None));
        let out = reply.clone();
        let driver = gui.observer().driver().clone();
        gui.observer()
            .driver()
            .queue_fixed_theme(pins, theme(), move |result| {
                // The callback must not run under the driver's mutable borrow.
                let _ = driver.destroyed();
                assert!(out.replace(Some(result.is_ok())).is_none());
            });
        assert_eq!(reply.get(), None);
        reply
    }

    #[test]
    fn fixed_theme_preserves_live_input_focus_and_acknowledges_after_application() {
        let mut gui = GpuiGuiTest::new();
        let a = mount(&mut gui, button(), 1);
        let b = mount(&mut gui, button(), 2);
        send(&mut gui, &a, click());
        assert_eq!(gui.drain_intents().len(), 1);
        let before = inspect(&mut gui, &a);
        assert_eq!(before.focused, Some("transport_play".into()));
        let reply = enqueue(&gui, vec![pin(&a), pin(&b)]);
        assert!(gui.observer_mut().simulate(&before, click()).is_err());
        gui.settle().unwrap();
        assert_eq!(reply.get(), Some(true));
        let after = inspect(&mut gui, &a);
        assert_eq!(after.focused, before.focused);
        assert_eq!(after.semantic, before.semantic);
        assert_eq!(inspect(&mut gui, &b).target(), &b);
        assert_eq!(
            gui.drain_intents(),
            [] as [ruviform_ui_test::MintedIntent; 0]
        );
        send(&mut gui, &a, click());
        assert_eq!(gui.drain_intents().len(), 1);
    }

    #[test]
    fn fixed_theme_rechecks_pins_and_rejects_non_fixed_or_dead_targets() {
        let mut gui = GpuiGuiTest::new();
        let a = mount(&mut gui, button(), 1);
        let p = pin(&a);
        let bare = gui
            .observer_mut()
            .driver_mut()
            .create_window(&WindowSpec::default())
            .unwrap();
        let mut host = ViewHost::new(id(2), AttachEpoch::new(2));
        host.mount(button()).unwrap();
        let generation = host.generation();
        let follows = gui
            .observer_mut()
            .driver_mut()
            .create_appearance_view_window(
                &WindowSpec::default(),
                host,
                AppearanceThemes {
                    light: theme(),
                    dark: theme(),
                },
            )
            .unwrap();
        gui.settle().unwrap();
        let follow = FixedThemeTarget::new(follows, id(2), AttachEpoch::new(2), generation);
        for pins in [
            vec![],
            vec![p, p],
            vec![p, follow],
            vec![FixedThemeTarget { window: bare, ..p }],
            vec![FixedThemeTarget { view: id(7), ..p }],
            vec![FixedThemeTarget {
                window: WindowId::new(9900).unwrap(),
                ..p
            }],
            vec![FixedThemeTarget {
                attach_epoch: AttachEpoch::new(3),
                ..p
            }],
        ] {
            let reply = enqueue(&gui, pins);
            gui.settle().unwrap();
            assert_eq!(reply.get(), Some(false));
        }
        let stale = enqueue(&gui, vec![p]);
        gui.detach_view(p.window, "after enqueue").unwrap();
        gui.settle().unwrap();
        assert_eq!(stale.get(), Some(false));
        let b = mount(&mut gui, button(), 4);
        let closing = enqueue(&gui, vec![pin(&b)]);
        gui.observer_mut()
            .driver_mut()
            .destroy_window(b.window)
            .unwrap();
        gui.settle().unwrap();
        assert_eq!(closing.get(), Some(false));
        let retired = enqueue(&gui, vec![pin(&b)]);
        gui.settle().unwrap();
        assert_eq!(retired.get(), Some(false));
    }
}
