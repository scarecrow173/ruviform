//! Public GPUI mock path: actually mount both projections and inspect the
//! active drawing plan. Simulated client geometry and pointer capture,
//! not real OS windows, pixels, global drag-and-drop or native plugins.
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

mod desktop {
    use super::*;
    use ruviform_ui::{DockOperation, DropZone, LogicalPosition, LogicalSize};
    use ruviform_ui_gpui::{
        DockDesktop, DockWorkArea, OsWindowGeometry, SimulatedFrame, SimulatedInput as Input,
    };
    use ruviform_ui_test::ScenarioTarget;

    impl Session {
        fn frame(&mut self, window: WindowId) -> SimulatedFrame {
            let v = self.observer.observe(window).unwrap();
            self.observer
                .inspect_frame(&ScenarioTarget {
                    window,
                    view: v.view,
                    attach_epoch: v.attach_epoch,
                    generation: v.generation,
                    component: None,
                })
                .unwrap()
        }

        fn input(&mut self, w: WindowId, input: Input) {
            let frame = self.frame(w);
            self.observer.simulate(&frame, input).unwrap();
            self.settle();
        }

        fn desktop(&mut self) -> DockDesktop {
            let clients = self
                .observer
                .driver()
                .windows()
                .into_iter()
                .map(|w| {
                    let [width, height] = self.frame(w).viewport;
                    let (origin_x, scale_factor) = if w == self.main {
                        (1000, 1.5)
                    } else {
                        (-4096, 1.)
                    };
                    // GPUI TestAppContext provides small finite viewport sizes.
                    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let g = OsWindowGeometry {
                        width: (width * scale_factor).round() as u32,
                        height: (height * scale_factor).round() as u32,
                        origin_x,
                        origin_y: 0,
                        scale_factor,
                    };
                    (w, g)
                })
                .collect();
            DockDesktop {
                clients,
                work_areas: vec![DockWorkArea {
                    physical: OsWindowGeometry {
                        origin_x: 10000,
                        origin_y: 2000,
                        width: 600,
                        height: 600,
                        scale_factor: 2.,
                    },
                    logical_origin: LogicalPosition::new(6000, 200),
                }],
                floating: Some(WindowSpec {
                    logical_size: LogicalSize::new(180, 420),
                    ..WindowSpec::default()
                }),
            }
        }

        fn press(&mut self, w: WindowId) {
            let frame = self.frame(w);
            let leaf = &frame.leaves[0];
            let r = leaf.headers()[leaf.views().iter().position(|v| *v == id(2)).unwrap()];
            self.input(
                w,
                Input::MouseDown {
                    x: r.x + r.width / 2.,
                    y: r.y + r.height / 2.,
                },
            );
            assert!(self.frame(w).captured);
        }

        fn two() -> (Self, WindowId, [f64; 2]) {
            let mut app = Self::open_interactive();
            let receipt = app.prepare(DockDestination::Detach(WindowSpec::default()));
            let source = receipt.operation().target();
            app.settle();
            app.publish(receipt, Duration::ZERO).unwrap();
            app.settle();
            let geometry = app.desktop();
            app.observer
                .driver()
                .set_dock_desktop(Some(geometry))
                .unwrap();
            let rect = app.frame(app.main).leaves[0].body();
            // Source client starts at -4096, target at +1000, scale 1 → 1.5.
            let at = [
                5096. + (rect.x + rect.width / 2.) * 1.5,
                (rect.y + rect.height / 2.) * 1.5,
            ];
            (app, source, at)
        }

        fn begin(&mut self) -> Result<Option<DockOperation>, DockRelocationError> {
            self.observer.driver_mut().begin_dock_drop(
                &mut self.dock.borrow_mut(),
                Duration::from_secs(3),
                |v| Some(definition(v)),
            )
        }

        fn stage(&mut self, op: DockOperation) -> DockMountReceipt {
            self.dock
                .borrow_mut()
                .mount(
                    self.observer.driver_mut(),
                    op,
                    Duration::ZERO,
                    |w| ViewHost::new(id(100 + w.get()), self.epochs.mint()),
                    |v| Some(definition(v)),
                )
                .unwrap()
        }
    }

    #[test]
    fn captured_tab_moves_between_live_renderers_on_distinct_scales() {
        let (mut app, source, [x, y]) = Session::two();
        let other = app.main;
        app.press(source);
        app.input(source, Input::CapturedMove { x, y });
        assert_eq!(
            app.observer.driver().dock_preview(),
            Some(DockDestination::Redock(DockTarget::Zone {
                window: other,
                anchor: id(1),
                zone: DropZone::Tab
            }))
        );
        let frame = app.frame(other);
        assert_eq!(frame.dock_highlight, Some(frame.leaves[0].body()));
        assert_eq!(app.dock.borrow().workspace().owner_of(id(2)), Some(source));
        app.input(source, Input::CapturedUp { x, y });
        assert!(!app.frame(source).captured);
        let op = app.begin().unwrap().unwrap();
        assert_eq!((op.source(), op.target()), (source, other));
        assert_eq!(app.begin().unwrap(), None);
        assert_eq!(app.frame(other).dock_highlight, None);
        let receipt = app.stage(op);
        assert!(app.dock.borrow().ready(receipt));
        app.publish(receipt, Duration::ZERO).unwrap();
        app.check(other, 2);
        assert!(app.observer.observe(source).unwrap().components.is_empty());
    }

    #[test]
    fn empty_desktop_drop_uses_clamped_monitor_local_offsets_and_ready() {
        let mut app = Session::open_interactive();
        let source = app.main;
        let desktop = app.desktop();
        app.observer
            .driver()
            .set_dock_desktop(Some(desktop))
            .unwrap();
        app.press(source);
        let (x, y) = ((10500. - 1000.) / 1.5, 2550. / 1.5);
        app.input(source, Input::CapturedMove { x, y });
        let Some(DockDestination::Detach(spec)) = app.observer.driver().dock_preview() else {
            panic!("floating preview");
        };
        assert_eq!(spec.position, Some(LogicalPosition::new(6120, 200)));
        assert_eq!(spec.logical_size, LogicalSize::new(180, 300));
        assert_eq!(app.observer.driver().windows(), [source]);
        app.input(source, Input::CapturedUp { x, y });
        assert_eq!(app.observer.driver().windows(), [source]);
        let op = app.begin().unwrap().unwrap();
        assert_eq!(app.begin().unwrap(), None);
        let receipt = app.stage(op);
        assert!(!app.dock.borrow().ready(receipt));
        app.settle();
        assert!(app.dock.borrow().ready(receipt));
        app.publish(receipt, Duration::ZERO).unwrap();
        app.check(source, 1);
        app.check(op.target(), 2);
    }

    #[test]
    fn desktop_release_requires_the_same_physical_area_even_with_equal_logical_placement() {
        let mut app = Session::open_interactive();
        let source = app.main;
        let mut snapshot = app.desktop();
        let first = &mut snapshot.work_areas[0];
        first.physical.origin_x = -10_000;
        first.logical_origin = LogicalPosition::new(-5000, 1000);
        let second = DockWorkArea {
            physical: OsWindowGeometry {
                origin_x: -5000,
                origin_y: 1000,
                width: 300,
                height: 300,
                scale_factor: 1.,
            },
            logical_origin: first.logical_origin,
        };
        snapshot.work_areas.push(second);
        app.observer
            .driver()
            .set_dock_desktop(Some(snapshot))
            .unwrap();
        // Same monitor-local offsets on two physically disjoint mixed-DPI
        // work areas. Both proposed window specs deliberately compare equal.
        let a = [(-9500. - 1000.) / 1.5, 2500. / 1.5];
        let b = [(-4750. - 1000.) / 1.5, 1250. / 1.5];
        app.press(source);
        app.input(source, Input::CapturedMove { x: a[0], y: a[1] });
        let preview = app.observer.driver().dock_preview();
        assert!(matches!(preview, Some(DockDestination::Detach(_))));
        app.input(source, Input::CapturedMove { x: b[0], y: b[1] });
        assert_eq!(app.observer.driver().dock_preview(), preview);
        app.input(source, Input::CapturedUp { x: a[0], y: a[1] });
        assert_eq!(app.begin().unwrap(), None);
        assert_eq!(app.observer.driver().windows(), [source]);
        assert_eq!(app.dock.borrow().workspace().owner_of(id(2)), Some(source));

        // Releasing on the very same display still goes through once.
        app.press(source);
        app.input(source, Input::CapturedMove { x: b[0], y: b[1] });
        app.input(source, Input::CapturedUp { x: b[0], y: b[1] });
        let op = app.begin().unwrap().expect("same work area must reserve");
        assert_eq!(app.begin().unwrap(), None);
        let receipt = app.stage(op);
        app.settle();
        app.publish(receipt, Duration::ZERO).unwrap();
        assert_eq!(
            app.dock.borrow().workspace().owner_of(id(2)),
            Some(op.target())
        );
    }

    #[test]
    fn adjacent_zone_preview_must_match_release() {
        let (mut app, source, [cx, cy]) = Session::two();
        let other = app.main;
        let body = app.frame(other).leaves[0].body();
        for (dx, dy, zone) in [
            (-0.45, 0., DropZone::Left),
            (0.45, 0., DropZone::Right),
            (0., -0.45, DropZone::Top),
            (0., 0.45, DropZone::Bottom),
        ] {
            app.press(source);
            let x = cx + dx * body.width * 1.5;
            let y = cy + dy * body.height * 1.5;
            app.input(source, Input::CapturedMove { x, y });
            assert_eq!(
                app.observer.driver().dock_preview(),
                Some(DockDestination::Redock(DockTarget::Zone {
                    window: other,
                    anchor: id(1),
                    zone
                }))
            );
            app.input(source, Input::CapturedUp { x: cx, y: cy });
            assert_eq!(app.begin().unwrap(), None);
            app.check(source, 2);
        }
    }

    #[test]
    fn geometry_change_or_escape_clears_the_target_and_releases_capture() {
        let (mut app, source, [x, y]) = Session::two();
        let other = app.main;
        app.press(source);
        app.input(source, Input::CapturedMove { x, y });
        app.input(source, Input::Key("escape".into()));
        assert!(!app.frame(source).captured);
        assert_eq!(app.frame(other).dock_highlight, None);
        app.press(source);
        app.input(source, Input::CapturedMove { x, y });
        let mut moved = app.desktop();
        moved.clients.get_mut(&other).unwrap().origin_x += 1;
        app.observer.driver().set_dock_desktop(Some(moved)).unwrap();
        app.settle();
        assert!(!app.frame(source).captured);
        assert_eq!(app.frame(other).dock_highlight, None);
        let mut frame = app.frame(source);
        frame.captured = true; // A mutable inspection does not confer capture.
        assert!(
            app.observer
                .simulate(&frame, Input::CapturedUp { x, y })
                .is_err()
        );
        assert_eq!(app.begin().unwrap(), None);
        app.press(source);
        let stale = app.frame(source);
        assert!(
            app.observer
                .simulate(&stale, Input::CapturedMove { x: f64::MAX, y })
                .is_err()
        );
        app.input(source, Input::Key("escape".into()));
        app.check(source, 2);
    }

    #[test]
    fn release_is_local_one_shot_and_cannot_outlive_either_host_or_generation() {
        let (mut twin, _, _) = Session::two();
        for mutation in 0..6 {
            let (mut app, source, [x, y]) = Session::two();
            let target = app.main;
            app.press(source);
            app.input(source, Input::CapturedMove { x, y });
            app.input(source, Input::CapturedUp { x, y });
            assert_eq!(twin.begin().unwrap(), None);
            match mutation {
                0 => {
                    app.observer
                        .detach_view(target, "invalidate target")
                        .unwrap();
                }
                1 => {
                    app.observer
                        .detach_view(source, "invalidate source")
                        .unwrap();
                }
                2 => {
                    app.dock
                        .borrow_mut()
                        .project(target, |v| Some(definition(v)))
                        .unwrap();
                }
                3 => app.observer.driver_mut().destroy_window(target).unwrap(),
                4 => app.observer.driver().set_dock_desktop(None).unwrap(),
                _ => app.input(source, Input::Key("escape".into())),
            }
            assert!(
                matches!(
                    app.begin(),
                    Ok(None) | Err(DockRelocationError::LayoutChanged)
                ),
                "mutation {mutation}"
            );
            assert_eq!(app.begin().unwrap(), None);
            assert_eq!(app.dock.borrow().workspace().owner_of(id(2)), Some(source));
        }
    }

    #[test]
    fn invalid_client_map_and_ambiguous_work_area_are_not_a_desktop() {
        let (mut app, source, [x, y]) = Session::two();
        let mut snapshot = app.desktop();
        snapshot.clients.remove(&app.main);
        assert!(
            app.observer
                .driver()
                .set_dock_desktop(Some(snapshot))
                .is_err()
        );
        let mut snapshot = app.desktop();
        snapshot.clients.get_mut(&app.main).unwrap().scale_factor = f64::NAN;
        assert!(
            app.observer
                .driver()
                .set_dock_desktop(Some(snapshot))
                .is_err()
        );
        let mut snapshot = app.desktop();
        snapshot.work_areas.push(snapshot.work_areas[0].clone());
        app.observer
            .driver()
            .set_dock_desktop(Some(snapshot))
            .unwrap();
        app.press(source);
        for (dx, dy) in [(14596., 2550.), (-1000., -900.)] {
            app.input(source, Input::CapturedMove { x: dx, y: dy });
            assert_eq!(app.observer.driver().dock_preview(), None);
        }
        app.input(source, Input::CapturedUp { x, y });
        assert_eq!(app.begin().unwrap(), None);
        assert_eq!(app.observer.driver().windows(), [app.main, source]);
    }

    #[test]
    fn cancelled_desktop_release_rolls_back_provisional_window() {
        let mut app = Session::open_interactive();
        let source = app.main;
        let desktop = app.desktop();
        app.observer
            .driver()
            .set_dock_desktop(Some(desktop))
            .unwrap();
        app.press(source);
        let (x, y) = ((10500. - 1000.) / 1.5, 2550. / 1.5);
        app.input(source, Input::CapturedMove { x, y });
        app.input(source, Input::CapturedUp { x, y });
        let op = app.begin().unwrap().unwrap();
        let _prepared = app.stage(op);
        app.dock
            .borrow_mut()
            .cancel(app.observer.driver_mut(), op)
            .unwrap();
        app.settle();
        assert_eq!(app.observer.driver().windows(), [source]);
        assert_eq!(app.dock.borrow().workspace().owner_of(id(2)), Some(source));
        app.check(source, 2);
    }

    #[test]
    fn splitter_tabs_to_measured_range_and_keyboard_commit_preserves_focus() {
        use ruviform_ui::{Axis, DockChange};
        for (zone, axis, wrong, positive) in [
            (DropZone::Right, Axis::Horizontal, "up", "right"),
            (DropZone::Bottom, Axis::Vertical, "right", "down"),
        ] {
            let (mut app, _, _) = Session::two();
            let main = app.main;
            let receipt = app.prepare(DockDestination::Redock(DockTarget::Zone {
                window: main,
                anchor: id(1),
                zone,
            }));
            app.publish(receipt, Duration::ZERO).unwrap();
            app.settle();
            let frame = app.frame(main);
            let (key, rect) = frame.splitters[0].clone();
            let range = frame.splitter_ranges[&key];
            assert_eq!(range.axis, axis);
            assert!((range.minimum - 40.).abs() < 1e-6);
            assert!((range.maximum + 40. - range.extent).abs() < 1e-6);
            let center = if axis == Axis::Horizontal {
                rect.x + rect.width / 2.
            } else {
                rect.y + rect.height / 2.
            };
            assert!((center - range.current).abs() < 1.0);
            for _ in 0..4 {
                app.input(main, Input::Key("tab".into()));
                if app.frame(main).focused.as_ref() == Some(&key) {
                    break;
                }
            }
            assert_eq!(app.frame(main).focused, Some(key.clone()));
            app.input(main, Input::Key(wrong.into()));
            app.input(main, Input::Key(format!("shift-{positive}")));
            assert_eq!(app.observer.intents().len(), 0);
            app.input(main, Input::Key(positive.into()));
            let intents = app.observer.intents();
            assert_eq!(intents.len(), 1);
            let action = serde_json::from_value(intents[0].params["intent"].clone()).unwrap();
            let mut dock = app.dock.borrow_mut();
            let Some(DockChange::Resized(ratio)) = dock.apply_action(main, &action).unwrap() else {
                panic!("missing resize")
            };
            assert!((ratio * range.extent - range.current - 8.).abs() < 1e-6);
            let spec = dock
                .project(main, |v| Some(definition(v)))
                .unwrap()
                .unwrap()
                .spec()
                .clone();
            app.observer.driver().update_view(main, spec).unwrap();
            drop(dock);
            app.settle();
            let frame = app.frame(main);
            assert_eq!(frame.focused, Some(key.clone()));
            assert!((frame.splitter_ranges[&key].current - range.current - 8.).abs() < 1e-6);
            app.input(main, Input::Key("tab".into()));
            assert_ne!(app.frame(main).focused, Some(key));
            app.input(main, Input::Key(positive.into()));
            // Any child intent belongs to the tab itself, never a resize.
            assert!(
                !app.observer
                    .intents()
                    .iter()
                    .skip(1)
                    .any(|i| i.params["intent"]["action"] == "dock.resize")
            );
        }
    }
}

#[path = "dock_relocation/external.rs"]
mod external;
