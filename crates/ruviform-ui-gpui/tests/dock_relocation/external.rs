use super::*;
use ruviform_ui::{
    DockExternalAuthority, DockExternalDecision, DockExternalFailure, DockExternalMount,
    DockExternalRelocator, DockExternalRequest, DockExternalRollback, DockHostStamp, UiError,
};
use std::cell::Cell;

type Publication = Rc<RefCell<Option<Result<MoveReport, DockExternalFailure>>>>;

const END: Duration = Duration::from_secs(1);

struct Authority {
    workspace: DockWorkspace,
    dock: DockExternalRelocator,
}

impl Authority {
    fn decide(
        &mut self,
        permit: DockExternalAuthority,
    ) -> Result<DockExternalDecision, DockRelocationError> {
        match permit {
            DockExternalAuthority::Commit(permit) => self
                .dock
                .commit(&mut self.workspace, permit)
                .map(DockExternalDecision::Committed),
            DockExternalAuthority::Abort(permit) => self
                .dock
                .abort(&mut self.workspace, permit)
                .map(DockExternalDecision::Aborted),
            _ => Err(DockRelocationError::Stale),
        }
    }
}

struct External {
    observer: GpuiObserver,
    authority: Rc<RefCell<Authority>>,
    epochs: AttachEpochAllocator,
    source: WindowId,
    destination: WindowId,
}

fn initial(
    observer: &mut GpuiObserver,
    epochs: &mut AttachEpochAllocator,
    view: u64,
    root: ComponentSpec,
) -> WindowId {
    let mut host = ViewHost::new(id(view), epochs.mint());
    host.mount(ViewSpec { root }).unwrap();
    observer
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap()
}

impl External {
    fn new(native: bool, provisional: bool) -> Self {
        let mut observer = GpuiObserver::new();
        let mut epochs = AttachEpochAllocator::new();
        let source = initial(&mut observer, &mut epochs, 101, definition(id(2)).body);
        let destination = if native {
            initial(
                &mut observer,
                &mut epochs,
                102,
                ComponentSpec::NativeSlot(NativeSlotSpec {
                    key: ComponentKey("guard".into()),
                    min_size: None,
                    visual: ComponentVisualState::default(),
                    a11y: A11ySpec::default(),
                }),
            )
        } else if provisional {
            observer
                .driver_mut()
                .create_window(&WindowSpec::default())
                .unwrap()
        } else {
            initial(&mut observer, &mut epochs, 102, definition(id(3)).body)
        };
        let mut workspace = DockWorkspace::new();
        let mut dock = DockExternalRelocator::new("external").with_interaction_limits(|_, _| None);
        for window in [source, destination] {
            workspace.register_window(window);
            if window == source || !native && !provisional {
                let root = if window == source {
                    DockNode::tabs(vec![id(1), id(2)], 1).unwrap()
                } else {
                    DockNode::tabs(vec![id(3)], 0).unwrap()
                };
                workspace
                    .attach_tree(window, DockTree::new(root).unwrap())
                    .unwrap();
                let projection = dock
                    .project(&workspace, window, |v| Some(definition(v)))
                    .unwrap()
                    .unwrap();
                observer
                    .driver()
                    .update_view(window, projection.spec().clone())
                    .unwrap();
            }
        }
        observer.settle(|_, _| {});
        let app = Self {
            observer,
            epochs,
            source,
            destination,
            authority: Rc::new(RefCell::new(Authority { workspace, dock })),
        };
        app.check(source, 2);
        app
    }

    fn stamp(&self, window: WindowId) -> Option<DockHostStamp> {
        self.observer.observe(window).map(|v| DockHostStamp {
            epoch: v.attach_epoch,
            generation: v.generation,
        })
    }

    fn prepare(&mut self, provisional: bool) -> DockExternalMount {
        let endpoints = [self.stamp(self.source), self.stamp(self.destination)];
        let Authority { workspace, dock } = &mut *self.authority.borrow_mut();
        let token = workspace
            .begin_move(id(2), DockTarget::Window(self.destination))
            .unwrap();
        dock.prepare(
            workspace,
            DockExternalRequest {
                token,
                deadline: END,
                provisional,
                endpoints,
            },
            |w| ViewHost::new(id(100 + w.get()), self.epochs.mint()),
            |v| Some(definition(v)),
        )
        .unwrap()
    }

    fn check(&self, window: WindowId, n: u64) {
        let components = self.observer.drawn(window).unwrap().components;
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].key, ComponentKey(format!("body-v{n}")));
        assert_eq!(
            components[0].plan,
            DrawnPlan::Label {
                text: format!("state-v{n}:42")
            }
        );
        assert!(
            self.observer
                .observe(window)
                .unwrap()
                .components
                .iter()
                .any(|c| c.key == components[0].key && c.snapshot.mounted)
        );
    }

    fn queue(
        &self,
        mount: DockExternalMount,
        now: Duration,
        reject: bool,
    ) -> (Publication, Rc<Cell<usize>>) {
        let result = Rc::new(RefCell::new(None));
        let sink = result.clone();
        let authority = self.authority.clone();
        let attempts = Rc::new(Cell::new(0));
        let count = attempts.clone();
        let source = self.source;
        self.observer.driver().queue_external_dock_commit(
            mount,
            move || now,
            move |op| {
                if matches!(op, DockExternalAuthority::Commit(_)) {
                    count.set(count.get() + 1);
                    assert_eq!(authority.borrow().workspace.owner_of(id(2)), Some(source));
                    if reject {
                        return Err(DockRelocationError::Busy);
                    }
                }
                authority.borrow_mut().decide(op)
            },
            move |r| assert!(sink.replace(Some(r)).is_none()),
        );
        (result, attempts)
    }

    fn publish(
        &mut self,
        mount: DockExternalMount,
        now: Duration,
        reject: bool,
    ) -> (Result<MoveReport, DockExternalFailure>, usize) {
        let (result, attempts) = self.queue(mount, now, reject);
        assert!(result.borrow().is_none());
        self.observer.settle(|_, _| {});
        (result.take().unwrap(), attempts.get())
    }
}

#[test]
fn external_authority_commit_publishes_two_real_gpui_roots_in_one_turn() {
    let mut app = External::new(false, false);
    let mount = app.prepare(false);
    let expected = mount.receipt();
    let old_stamps = [app.stamp(app.source), app.stamp(app.destination)];
    let (result, attempts) = app.queue(mount, Duration::ZERO, false);
    assert!(result.borrow().is_none());
    app.check(app.source, 2);
    app.check(app.destination, 3);
    assert_eq!(
        app.authority.borrow().workspace.owner_of(id(2)),
        Some(app.source)
    );
    app.observer.settle(|_, _| {});
    let report = result.take().unwrap().unwrap();
    assert_eq!(
        (report.from, report.to),
        (Some(app.source), app.destination)
    );
    assert_eq!(attempts.get(), 1);
    app.check(app.source, 1);
    app.check(app.destination, 2);
    let final_target = app.stamp(app.destination).unwrap();
    assert_eq!(
        (final_target.epoch, final_target.generation),
        (expected.epoch(), expected.generation())
    );
    assert_ne!(
        [app.stamp(app.source), app.stamp(app.destination)],
        old_stamps
    );
    assert!(
        !app.observer
            .observe(app.source)
            .unwrap()
            .components
            .iter()
            .any(|c| c.key.0 == "body-v2")
    );
    assert_eq!(
        app.authority.borrow().workspace.owner_of(id(2)),
        Some(app.destination)
    );
}

#[test]
fn external_authority_rejection_keeps_exact_old_roots_and_stamps() {
    let mut app = External::new(false, false);
    let mount = app.prepare(false);
    let before = [app.stamp(app.source), app.stamp(app.destination)];
    let (result, attempts) = app.publish(mount, Duration::ZERO, true);
    let failure = result.unwrap_err();
    assert_eq!(attempts, 1);
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    assert!(matches!(failure.cause, DockRelocationError::Busy));
    assert_eq!([app.stamp(app.source), app.stamp(app.destination)], before);
    app.check(app.source, 2);
    app.check(app.destination, 3);
    assert!(!app.authority.borrow().workspace.is_transferring(id(2)));
}

#[test]
fn native_target_stage_rejection_and_stale_spec_do_not_commit() {
    let mut app = External::new(true, false);
    let mount = app.prepare(false);
    let (result, attempts) = app.publish(mount, Duration::ZERO, false);
    assert_eq!(attempts, 0);
    let failure = result.unwrap_err();
    assert!(matches!(
        failure.cause,
        DockRelocationError::Driver(UiError::Unsupported { .. })
    ));
    assert!(matches!(
        failure.rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    app.check(app.source, 2);
    assert_eq!(
        app.observer.observe(app.destination).unwrap().components[0]
            .key
            .0,
        "guard"
    );

    let mut app = External::new(false, false);
    let mount = app.prepare(false);
    let before = app.stamp(app.destination);
    let mut new = definition(id(3)).body;
    let ComponentSpec::Label(label) = &mut new else {
        unreachable!()
    };
    label.text = "new generation".into();
    app.observer
        .driver()
        .update_view(app.destination, ViewSpec { root: new })
        .unwrap();
    app.observer.settle(|_, _| {});
    let stamp = app.stamp(app.destination);
    assert_eq!(
        stamp, before,
        "normal update retains epoch/generation; spec must be checked too"
    );
    let (result, attempts) = app.publish(mount, Duration::ZERO, false);
    assert_eq!(attempts, 0);
    assert!(matches!(
        result.unwrap_err().rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    assert_eq!(app.stamp(app.destination), stamp);
    assert_eq!(
        app.observer.drawn(app.destination).unwrap().components[0].plan,
        DrawnPlan::Label {
            text: "new generation".into()
        }
    );
    app.check(app.source, 2);
}

#[test]
fn external_expiry_retires_only_empty_provisional_window() {
    let mut app = External::new(false, true);
    let mount = app.prepare(true);
    let (result, attempts) = app.publish(mount, END, false);
    assert_eq!(attempts, 0);
    let failure = result.unwrap_err();
    assert_eq!(failure.cleanup_window(), Some(app.destination));
    assert!(failure.cleanup_error.is_none());
    app.observer.settle(|_, _| {});
    assert_eq!(app.observer.driver().windows(), [app.source]);
    app.check(app.source, 2);
    assert_eq!(
        app.authority.borrow().workspace.owner_of(id(2)),
        Some(app.source)
    );
    assert!(!app.authority.borrow().workspace.is_transferring(id(2)));
}

// This is actual GPUI element capture and simulated desktop geometry, not
// an OS pointer or a physical multi-monitor claim.
#[test]
fn captured_release_uses_external_model_and_exact_target_once() {
    use ruviform_ui::DropZone;
    use ruviform_ui_gpui::{
        DockDesktop, OsWindowGeometry, SimulatedFrame, SimulatedInput as Input,
    };
    use ruviform_ui_test::ScenarioTarget;

    fn frame(app: &mut External, window: WindowId) -> SimulatedFrame {
        let v = app.observer.observe(window).unwrap();
        app.observer
            .inspect_frame(&ScenarioTarget {
                window,
                view: v.view,
                attach_epoch: v.attach_epoch,
                generation: v.generation,
                component: None,
            })
            .unwrap()
    }

    fn input(app: &mut External, window: WindowId, op: Input) {
        let f = frame(app, window);
        app.observer.simulate(&f, op).unwrap();
        app.observer.settle(|_, _| {});
    }

    let mut app = External::new(false, false);
    let (source, destination) = (app.source, app.destination);
    let clients = [(source, 0), (destination, 4096)]
        .into_iter()
        .map(|(window, x)| {
            let [width, height] = frame(&mut app, window).viewport;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let g = OsWindowGeometry {
                origin_x: x,
                origin_y: 0,
                width: width.round() as u32,
                height: height.round() as u32,
                scale_factor: 1.,
            };
            (window, g)
        })
        .collect();
    app.observer
        .driver()
        .set_dock_desktop(Some(DockDesktop {
            clients,
            work_areas: vec![],
            floating: None,
        }))
        .unwrap();
    let leaf = &frame(&mut app, source).leaves[0];
    let press = leaf.headers()[leaf.views().iter().position(|v| *v == id(2)).unwrap()];
    let body = frame(&mut app, destination).leaves[0].body();
    let (x, y) = (4096. + body.x + body.width / 2., body.y + body.height / 2.);
    input(
        &mut app,
        source,
        Input::MouseDown {
            x: press.x + press.width / 2.,
            y: press.y + press.height / 2.,
        },
    );
    assert!(frame(&mut app, source).captured);
    input(&mut app, source, Input::CapturedMove { x, y });
    let expected = DockTarget::Zone {
        window: destination,
        anchor: id(3),
        zone: DropZone::Tab,
    };
    assert_eq!(
        app.observer.driver().dock_preview(),
        Some(DockDestination::Redock(expected))
    );
    input(&mut app, source, Input::CapturedUp { x, y });
    let endpoints = [app.stamp(source), app.stamp(destination)];
    let mount = {
        let Authority { workspace, dock } = &mut *app.authority.borrow_mut();
        app.observer
            .driver_mut()
            .begin_external_dock_drop(|_, proposal| {
                let release = dock.validate_drop(workspace, proposal)?;
                assert_eq!(release.destination(), &DockDestination::Redock(expected));
                let token = workspace
                    .begin_move(release.view(), expected)
                    .map_err(DockRelocationError::Model)?;
                dock.prepare_drop(
                    workspace,
                    release,
                    DockExternalRequest {
                        token,
                        deadline: END,
                        provisional: false,
                        endpoints,
                    },
                    |w| ViewHost::new(id(100 + w.get()), app.epochs.mint()),
                    |v| Some(definition(v)),
                )
            })
            .unwrap()
            .unwrap()
    };
    assert!(
        app.observer
            .driver_mut()
            .begin_external_dock_drop(|_, _| unreachable!())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.authority.borrow().workspace.owner_of(id(2)),
        Some(source)
    );
    let (result, attempts) = app.publish(mount, Duration::ZERO, false);
    assert_eq!(attempts, 1);
    assert_eq!(result.unwrap().to, destination);
    app.check(source, 1);
    app.check(destination, 2);
}

#[test]
fn retired_endpoint_generation_cannot_commit() {
    let mut app = External::new(false, false);
    let mount = app.prepare(false);
    let before = app.stamp(app.destination);
    app.observer
        .detach_view(app.destination, "retire old endpoint")
        .unwrap();
    app.observer.settle(|_, _| {});
    assert_ne!(app.stamp(app.destination), before);
    let (result, attempts) = app.publish(mount, Duration::ZERO, false);
    assert_eq!(attempts, 0);
    assert!(matches!(
        result.unwrap_err().rollback,
        DockExternalRollback::Aborted { cleanup: None }
    ));
    app.check(app.source, 2);
    assert!(!app.authority.borrow().workspace.is_transferring(id(2)));
}

#[test]
fn actual_closing_or_destroyed_target_keeps_source_and_never_calls_commit() {
    use ruviform_ui::{CloseDecision, DriverEvent, WindowLifecycle};
    for defer in [true, false] {
        let mut app = External::new(false, false);
        let mount = app.prepare(false);
        let target = app.destination;
        if defer {
            app.observer.driver_mut().request_close(target);
            app.observer.settle(move |event, driver| {
                if matches!(event, DriverEvent::Windowed { window, event: WindowLifecycle::CloseRequested } if window == target) {
                    driver.respond_close(target, CloseDecision::Defer).unwrap();
                }
            });
            app.check(target, 3);
        } else {
            app.observer.driver_mut().destroy_window(target).unwrap();
            app.observer.settle(|_, _| {});
            assert!(!app.observer.driver().windows().contains(&target));
        }
        let (result, attempts) = app.publish(mount, Duration::ZERO, false);
        assert_eq!(attempts, 0);
        assert!(matches!(
            result.unwrap_err().rollback,
            DockExternalRollback::Aborted { cleanup: None }
        ));
        app.check(app.source, 2);
        assert_eq!(
            app.authority.borrow().workspace.owner_of(id(2)),
            Some(app.source)
        );
        assert!(!app.authority.borrow().workspace.is_transferring(id(2)));
        if defer {
            app.check(target, 3);
        }
    }
}

#[test]
fn provisional_publication_before_ready_is_not_a_commit() {
    let mut app = External::new(false, false);
    let pending = app
        .observer
        .driver_mut()
        .create_window(&WindowSpec::default())
        .unwrap();
    app.authority
        .borrow_mut()
        .workspace
        .register_window(pending);
    app.destination = pending;
    let mount = app.prepare(true);
    let (result, attempts) = app.publish(mount, Duration::ZERO, false);
    assert_eq!(attempts, 0);
    let error = result.unwrap_err();
    assert_eq!(error.cleanup_window(), Some(pending));
    app.observer.settle(|_, _| {});
    assert!(!app.observer.driver().windows().contains(&pending));
    app.check(app.source, 2);
}
