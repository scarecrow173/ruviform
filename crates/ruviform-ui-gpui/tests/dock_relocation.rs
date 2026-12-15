//! Public GPUI mock path: actually mount both projections and inspect the
//! active drawing plan. No real OS window, pixels, drag-and-drop or native plugin.
#![cfg(feature = "gpui-test")]

use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState, LabelSpec,
    NativeSlotSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    DockDestination, DockMountReceipt, DockNode, DockProjection, DockRelocationError,
    DockRelocator, DockTarget, DockTree, DockView, DockWorkspace, MoveReport, ViewInstanceId,
    WindowDriver, WindowId, WindowSpec,
};
use ruviform_ui_gpui::{DrawnPlan, GpuiObserver, ViewMount};
use std::{cell::RefCell, rc::Rc, time::Duration};

fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}
fn definition(view: ViewInstanceId) -> DockView {
    DockView {
        title: format!("Tab {view}"),
        body: ComponentSpec::Label(LabelSpec {
            key: ComponentKey(format!("body-{view}")),
            text: format!("state-{view}:42"),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

struct Session {
    epochs: AttachEpochAllocator,
    observer: GpuiObserver,
    dock: Rc<RefCell<DockRelocator>>,
    main: WindowId,
}

impl Session {
    fn open() -> Self {
        Self::open_with(false)
    }

    fn open_interactive() -> Self {
        Self::open_with(true)
    }

    fn open_with(interactive: bool) -> Self {
        let mut epochs = AttachEpochAllocator::new();
        let mut host = ViewHost::new(id(101), epochs.mint());
        host.mount(ViewSpec {
            root: definition(id(1)).body,
        })
        .unwrap();
        let mut observer = GpuiObserver::new();
        let main = observer
            .driver_mut()
            .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
            .unwrap();
        let mut workspace = DockWorkspace::new();
        workspace.register_window(main);
        workspace
            .attach_tree(
                main,
                DockTree::new(DockNode::tabs(vec![id(1), id(2)], 1).unwrap()).unwrap(),
            )
            .unwrap();
        let mut dock = DockRelocator::new(workspace, "demo");
        let spec = if interactive {
            dock = dock.with_interaction(|_, _| Some([40., 40.]));
            dock.project(main, |v| Some(definition(v)))
                .unwrap()
                .unwrap()
                .spec()
                .clone()
        } else {
            DockProjection::build(dock.workspace(), main, "demo", |v| Some(definition(v)))
                .unwrap()
                .unwrap()
                .spec()
                .clone()
        };
        observer.driver().update_view(main, spec).unwrap();
        let dock = Rc::new(RefCell::new(dock));
        let mut session = Self {
            epochs,
            observer,
            dock,
            main,
        };
        session.settle();
        session.check(main, 2);
        session
    }

    fn settle(&mut self) {
        let dock = self.dock.clone();
        self.observer.settle(move |event, driver| {
            dock.borrow_mut().observe(driver, &event).unwrap();
        });
    }

    fn prepare(&mut self, destination: DockDestination) -> DockMountReceipt {
        let mut dock = self.dock.borrow_mut();
        let driver = self.observer.driver_mut();
        let op = dock
            .begin(driver, id(2), destination, Duration::from_secs(3), |v| {
                Some(definition(v))
            })
            .unwrap();
        dock.mount(
            driver,
            op,
            Duration::ZERO,
            |w| ViewHost::new(id(100 + w.get()), self.epochs.mint()),
            |v| Some(definition(v)),
        )
        .unwrap()
    }

    fn check(&self, window: WindowId, view: u64) {
        let key = ComponentKey(format!("body-v{view}"));
        let mounted = self.observer.observe(window).unwrap();
        assert!(
            mounted
                .components
                .iter()
                .any(|c| c.key == key && c.snapshot.mounted)
        );
        let visible = self.observer.drawn(window).unwrap().components;
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].key, key);
        assert_eq!(
            visible[0].plan,
            DrawnPlan::Label {
                text: format!("state-v{view}:42")
            }
        );
    }

    fn publish(
        &mut self,
        receipt: DockMountReceipt,
        now: Duration,
    ) -> Result<MoveReport, DockRelocationError> {
        let result = Rc::new(RefCell::new(None));
        let callback = result.clone();
        self.observer.driver().queue_dock_commit(
            self.dock.clone(),
            receipt,
            move || now,
            move |r| {
                assert!(callback.replace(Some(r)).is_none());
            },
        );
        assert!(result.borrow().is_none());
        self.settle();
        result.take().unwrap()
    }
}

#[test]
fn ordinary_views_move_between_two_mounted_gpui_roots() {
    let mut app = Session::open();
    let receipt = app.prepare(DockDestination::Detach(WindowSpec::default()));
    let floating = receipt.operation().target();
    assert!(!app.dock.borrow().ready(receipt));
    app.settle();
    assert!(app.dock.borrow().ready(receipt));
    assert!(
        app.observer.observe(floating).is_none(),
        "no provisional view"
    );
    app.check(app.main, 2);
    let report = app.publish(receipt, Duration::ZERO).unwrap();
    assert_eq!(
        (report.view, report.from, report.to),
        (id(2), Some(app.main), floating)
    );
    app.check(app.main, 1);
    app.check(floating, 2);
    let actual = app.observer.observe(floating).unwrap();
    assert_eq!(actual.attach_epoch, receipt.epoch());
    assert_eq!(actual.generation, receipt.generation());
    assert!(
        !app.observer
            .observe(app.main)
            .unwrap()
            .components
            .iter()
            .any(|c| c.key.0 == "body-v2")
    );

    let back = app.prepare(DockDestination::Redock(DockTarget::Window(app.main)));
    assert!(
        app.dock.borrow().ready(back),
        "reuse previously observed readiness"
    );
    assert!(matches!(
        app.publish(receipt, Duration::ZERO),
        Err(DockRelocationError::Stale)
    ));
    app.check(floating, 2);
    assert_eq!(app.publish(back, Duration::ZERO).unwrap().to, app.main);
    app.check(app.main, 2);
    assert_eq!(app.observer.observe(floating).unwrap().components.len(), 0);
    assert!(app.observer.drawn(floating).is_none());
    assert_eq!(app.observer.driver().windows(), [app.main, floating]);
    assert!(!app.observer.driver().exited());
}

#[test]
fn queued_publication_samples_deadline_at_drain_and_keeps_the_source() {
    let mut app = Session::open();
    let old_epoch = app.observer.observe(app.main).unwrap().attach_epoch;
    let receipt = app.prepare(DockDestination::Detach(WindowSpec::default()));
    app.settle();
    assert!(matches!(
        app.publish(receipt, Duration::from_secs(3)),
        Err(DockRelocationError::Expired)
    ));
    app.settle();
    app.check(app.main, 2);
    assert_eq!(
        app.observer.observe(app.main).unwrap().attach_epoch,
        old_epoch
    );
    assert_eq!(app.observer.driver().windows(), [app.main]);
    assert_eq!(
        app.dock.borrow().workspace().owner_of(id(2)),
        Some(app.main)
    );
}

#[test]
fn live_native_target_is_not_replaced_even_if_the_caller_omits_its_slot() {
    let mut app = Session::open();
    let mut native = ViewHost::new(id(102), app.epochs.mint());
    native
        .mount(ViewSpec {
            root: ComponentSpec::NativeSlot(NativeSlotSpec {
                key: ComponentKey("guard".into()),
                min_size: None,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
        .unwrap();
    let other = app
        .observer
        .driver_mut()
        .create_view_window(
            &WindowSpec::default(),
            ViewMount {
                host: native,
                theme: None,
            },
        )
        .unwrap();
    app.dock.borrow_mut().workspace_mut().register_window(other);
    app.settle();
    let receipt = app.prepare(DockDestination::Redock(DockTarget::Window(other)));
    assert!(matches!(
        app.publish(receipt, Duration::ZERO),
        Err(DockRelocationError::Driver(
            ruviform_ui::UiError::Unsupported { .. }
        ))
    ));
    app.check(app.main, 2);
    assert_eq!(
        app.observer.observe(other).unwrap().components[0].key.0,
        "guard"
    );
    assert_eq!(app.observer.driver().windows(), [app.main, other]);
    assert_eq!(
        app.dock.borrow().workspace().owner_of(id(2)),
        Some(app.main)
    );
}

#[test]
fn keyboard_selection_after_interactive_redock_reaches_the_same_model() {
    use ruviform_ui::DockChange;
    let mut app = Session::open_interactive();
    let receipt = app.prepare(DockDestination::Detach(WindowSpec::default()));
    app.settle();
    app.publish(receipt, Duration::ZERO).unwrap();
    let back = app.prepare(DockDestination::Redock(DockTarget::Window(app.main)));
    app.publish(back, Duration::ZERO).unwrap();
    let key = {
        let dock = app.dock.borrow();
        let ComponentSpec::DockTabs { tabs, .. } = &dock.projection(app.main).unwrap().spec().root
        else {
            panic!("interactive projection lost");
        };
        tabs.key.clone()
    };
    app.check(app.main, 2);
    app.observer.press_tab_key(app.main, &key, "left").unwrap();
    app.settle();
    let events = app.observer.intents();
    assert_eq!(events.len(), 1);
    let action = serde_json::from_value(events[0].params["intent"].clone()).unwrap();
    let mut dock = app.dock.borrow_mut();
    assert_eq!(
        dock.apply_action(app.main, &action).unwrap(),
        Some(DockChange::Selected(id(1)))
    );
    let p = dock
        .project(app.main, |v| Some(definition(v)))
        .unwrap()
        .unwrap();
    app.observer
        .driver()
        .update_view(app.main, p.spec().clone())
        .unwrap();
    drop(dock);
    app.settle();
    app.check(app.main, 1);
}
