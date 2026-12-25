use std::cell::{Cell, RefCell};
use std::rc::Rc;

use ruviform_ui::view::{A11ySpec, ComponentVisualState, PanelSpec, ViewError};
use ruviform_ui::{CloseDecision, DriverEvent, UiError, WindowLifecycle};
use ruviform_ui_gpui::{DrawnPlan, ViewMountPin, ViewUpdateError};

use super::{
    AttachEpoch, ComponentKey, ComponentSpec, GpuiGuiTest, ScenarioTarget, SemanticGuiTest,
    TargetQuery, ViewSpec, WindowDriver, WindowId, WindowSpec,
};
use super::{button, click, id, inspect, mount, send};

type Reply = Rc<Cell<Option<Result<(), ViewUpdateError>>>>;

fn pin(target: &ScenarioTarget) -> ViewMountPin {
    ViewMountPin::new(
        target.window,
        target.view,
        target.attach_epoch,
        target.generation,
    )
}

fn labelled(label: &str) -> ViewSpec {
    let mut spec = button();
    let ComponentSpec::Button(b) = &mut spec.root else {
        panic!("expected transport button");
    };
    b.label = label.into();
    spec
}

fn drawn_label(gui: &GpuiGuiTest, window: WindowId) -> String {
    let draw = gui.observer().drawn(window).expect("mounted render plan");
    let key = ComponentKey::from("transport_play");
    let component = draw
        .components
        .into_iter()
        .find(|component| component.key == key)
        .expect("transport button plan");
    let DrawnPlan::Button { label, .. } = component.plan else {
        panic!("expected button plan");
    };
    label
}

fn enqueue(gui: &GpuiGuiTest, pin: ViewMountPin, spec: ViewSpec) -> Reply {
    let reply = Reply::default();
    let out = reply.clone();
    gui.observer()
        .driver()
        .queue_view_update(pin, spec, move |result| {
            assert!(out.replace(Some(result)).is_none());
        });
    reply
}

#[test]
fn view_update_waits_for_apply_and_preserves_pin_focus_and_input() {
    let mut gui = GpuiGuiTest::new();
    let target = mount(&mut gui, labelled("A"), 1);
    send(&mut gui, &target, click());
    assert_eq!(gui.drain_intents().len(), 1);
    let before = inspect(&mut gui, &target);
    assert_eq!(before.focused, Some("transport_play".into()));

    let reply = enqueue(&gui, pin(&target), labelled("B"));
    assert!(reply.take().is_none());
    assert_eq!(drawn_label(&gui, target.window), "A");
    gui.settle().unwrap();
    assert_eq!(reply.take(), Some(Ok(())));
    assert_eq!(drawn_label(&gui, target.window), "B");
    let after = inspect(&mut gui, &target);
    assert_eq!(after.target(), &target);
    assert_eq!(after.focused, before.focused);
    assert_eq!(
        gui.drain_intents(),
        [] as [ruviform_ui_test::MintedIntent; 0]
    );
    send(&mut gui, &target, click());
    assert_eq!(gui.drain_intents().len(), 1);
    assert!(reply.take().is_none());
}

#[test]
fn view_update_fifo_includes_one_reentrant_enqueue_after_driver_borrows_end() {
    let mut gui = GpuiGuiTest::new();
    let target = mount(&mut gui, labelled("start"), 1);
    let pin = pin(&target);
    let seq = Rc::new(RefCell::new(Vec::new()));
    let first = seq.clone();
    let second = seq.clone();
    let third = seq.clone();
    let driver = gui.observer().driver().clone();
    let reentrant = driver.clone();
    driver.queue_view_update(pin, labelled("A"), move |result| {
        assert!(result.is_ok());
        first.borrow_mut().push("A");
        assert!(reentrant.destroyed().is_empty());
        reentrant.queue_view_update(pin, labelled("C"), move |result| {
            assert!(result.is_ok());
            third.borrow_mut().push("C");
        });
    });
    driver.queue_view_update(pin, labelled("B"), move |result| {
        assert!(result.is_ok());
        second.borrow_mut().push("B");
    });
    assert!(seq.borrow().is_empty());
    gui.settle().unwrap();
    assert_eq!(*seq.borrow(), ["A", "B", "C"]);
    assert_eq!(drawn_label(&gui, target.window), "C");
    gui.settle().unwrap();
    assert_eq!(*seq.borrow(), ["A", "B", "C"]);
}

#[test]
fn view_update_invalid_spec_is_typed_and_old_projection_stays_operable() {
    let mut gui = GpuiGuiTest::new();
    let target = mount(&mut gui, labelled("kept"), 1);
    send(&mut gui, &target, click());
    assert_eq!(gui.drain_intents().len(), 1);
    let before = inspect(&mut gui, &target);
    let repeated = labelled("must not replace").root;
    let invalid = ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: "panel".into(),
            title: None,
            children: vec![repeated.clone(), repeated],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    };
    let reply = enqueue(&gui, pin(&target), invalid);
    assert!(reply.take().is_none());
    gui.settle().unwrap();
    assert!(matches!(
        reply.take(),
        Some(Err(ViewUpdateError::Rejected(
            ViewError::InvalidSpec { .. }
        )))
    ));
    assert_eq!(drawn_label(&gui, target.window), "kept");
    let after = inspect(&mut gui, &target);
    assert_eq!(after.target(), &target);
    assert_eq!(after.focused, before.focused);
    assert_eq!(after.semantic, before.semantic);
    assert_eq!(
        gui.drain_intents(),
        [] as [ruviform_ui_test::MintedIntent; 0]
    );
    send(&mut gui, &target, click());
    assert_eq!(gui.drain_intents().len(), 1);
}

#[test]
fn view_update_old_generation_or_sibling_pin_never_retargets() {
    let mut gui = GpuiGuiTest::new();
    let a = mount(&mut gui, labelled("one"), 1);
    let b = mount(&mut gui, labelled("two"), 2);
    let target = pin(&a);
    let wrong_view = enqueue(
        &gui,
        ViewMountPin {
            view: id(2),
            ..target
        },
        labelled("wrong view"),
    );
    let wrong_epoch = enqueue(
        &gui,
        ViewMountPin {
            attach_epoch: AttachEpoch::new(2),
            ..target
        },
        labelled("wrong epoch"),
    );
    let crossed = enqueue(
        &gui,
        ViewMountPin {
            window: b.window,
            ..target
        },
        labelled("crossed"),
    );
    gui.settle().unwrap();
    for reply in [wrong_view, wrong_epoch, crossed] {
        assert_eq!(reply.take(), Some(Err(ViewUpdateError::MountMismatch)));
    }

    let old = enqueue(&gui, target, labelled("stale"));
    let generation = gui.detach_view(a.window, "after enqueue").unwrap();
    assert_ne!(generation, a.generation);
    gui.settle().unwrap();
    assert_eq!(old.take(), Some(Err(ViewUpdateError::MountMismatch)));
    assert_eq!(drawn_label(&gui, a.window), "one");
    assert_eq!(drawn_label(&gui, b.window), "two");
    let current = gui
        .resolve_target(&TargetQuery::new(a.window, a.view))
        .unwrap();
    assert_eq!(current.generation, generation);
    let fresh = enqueue(&gui, pin(&current), labelled("fresh"));
    gui.settle().unwrap();
    assert_eq!(fresh.take(), Some(Ok(())));
    assert_eq!(drawn_label(&gui, a.window), "fresh");
    assert_eq!(drawn_label(&gui, b.window), "two");
}

#[test]
fn view_update_distinguishes_unknown_bare_and_destroyed_from_live_sibling() {
    let mut gui = GpuiGuiTest::new();
    let a = mount(&mut gui, labelled("retiring"), 1);
    let b = mount(&mut gui, labelled("sibling"), 2);
    let bare = gui
        .observer_mut()
        .driver_mut()
        .create_window(&WindowSpec::default())
        .unwrap();
    gui.settle().unwrap();
    let unknown = WindowId::new(u64::MAX).unwrap();
    let no_window = enqueue(
        &gui,
        ViewMountPin {
            window: unknown,
            ..pin(&a)
        },
        button(),
    );
    let no_view = enqueue(
        &gui,
        ViewMountPin {
            window: bare,
            ..pin(&a)
        },
        button(),
    );
    let driver = gui.observer().driver();
    assert!(matches!(
        driver.update_view(unknown, button()),
        Err(UiError::Host { .. })
    ));
    assert!(matches!(
        driver.update_view(bare, button()),
        Err(UiError::Unsupported { capability, message })
            if capability == "update_mounted_window" && message == "window has no mounted view"
    ));
    let cancelled = enqueue(&gui, pin(&a), labelled("cancelled"));
    let sibling = enqueue(&gui, pin(&b), labelled("only sibling updated"));
    gui.observer_mut()
        .driver_mut()
        .destroy_window(a.window)
        .unwrap();
    gui.settle().unwrap();
    assert_eq!(
        no_window.take(),
        Some(Err(ViewUpdateError::WindowUnavailable))
    );
    assert_eq!(no_view.take(), Some(Err(ViewUpdateError::ViewNotMounted)));
    assert!(gui.observer().drawn(bare).is_none());
    assert_eq!(
        cancelled.take(),
        Some(Err(ViewUpdateError::WindowUnavailable))
    );
    assert_eq!(sibling.take(), Some(Ok(())));
    assert!(gui.observer().driver().destroyed().contains(&a.window));
    assert_eq!(drawn_label(&gui, b.window), "only sibling updated");

    assert!(matches!(
        gui.observer().driver().update_view(a.window, button()),
        Err(UiError::Host { .. })
    ));
    let retired = enqueue(&gui, pin(&a), button());
    gui.settle().unwrap();
    assert_eq!(
        retired.take(),
        Some(Err(ViewUpdateError::WindowUnavailable))
    );
    assert_eq!(drawn_label(&gui, b.window), "only sibling updated");
}

#[test]
fn view_update_rejects_queued_and_deferred_close_but_can_apply_after_veto() {
    let mut gui = GpuiGuiTest::new();
    let a = mount(&mut gui, labelled("open"), 1);
    let b = mount(&mut gui, labelled("independent"), 2);
    let p = pin(&a);
    let queued = enqueue(&gui, p, labelled("queued close"));
    gui.observer_mut().driver_mut().request_close(a.window);
    let sibling = enqueue(&gui, pin(&b), labelled("still independent"));
    gui.observer_mut().settle(move |event, driver| {
        if matches!(
            event,
            DriverEvent::Windowed { window, event: WindowLifecycle::CloseRequested }
                if window == p.window
        ) {
            driver
                .respond_close(p.window, CloseDecision::Defer)
                .unwrap();
        }
    });
    assert_eq!(queued.take(), Some(Err(ViewUpdateError::WindowClosing)));
    assert_eq!(sibling.take(), Some(Ok(())));
    let deferred = enqueue(&gui, p, labelled("not yet"));
    gui.settle().unwrap();
    assert_eq!(deferred.take(), Some(Err(ViewUpdateError::WindowClosing)));
    assert_eq!(drawn_label(&gui, a.window), "open");
    assert_eq!(drawn_label(&gui, b.window), "still independent");

    gui.observer_mut()
        .driver_mut()
        .respond_close(a.window, CloseDecision::Veto)
        .unwrap();
    let live = enqueue(&gui, p, labelled("vetoed; now open"));
    gui.settle().unwrap();
    assert_eq!(live.take(), Some(Ok(())));
    assert_eq!(drawn_label(&gui, a.window), "vetoed; now open");
}
