//! External ordinary Dock moves using the public `FakeDriver` and `ViewHost`.
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, CellValue, ComponentKey, ComponentSpec, ComponentVisualState,
    LabelSpec, NativeSlotSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    Capability, CloseDecision, DockDestination, DockEvent, DockMountReceipt, DockNode,
    DockOperation, DockProjectionError, DockRelocationError as Error, DockRelocator, DockTarget,
    DockTree, DockView, DockWorkspace, DriverEvent, DropZone, Event, LayoutSnapshot, LogicalSize,
    MonitorInfo, UiError, ViewInstanceId, WindowCapabilities, WindowCloseDisposition, WindowDriver,
    WindowGeometry, WindowId, WindowLifecycle, WindowSpec,
};
use ruviform_ui_test::FakeDriver;
use std::time::Duration;

const NOW: Duration = Duration::from_secs(1);
const DEADLINE: Duration = Duration::from_secs(2);

fn view(id: u64) -> ViewInstanceId {
    ViewInstanceId::new(id).unwrap()
}
fn key(id: ViewInstanceId) -> ComponentKey {
    ComponentKey(format!("body-{id}"))
}
fn definition(id: ViewInstanceId) -> DockView {
    DockView {
        title: format!("Tab {id}"),
        body: ComponentSpec::Label(LabelSpec {
            key: key(id),
            text: format!("session-{id}"),
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}
fn native(id: ViewInstanceId) -> DockView {
    DockView {
        title: format!("Native {id}"),
        body: ComponentSpec::NativeSlot(NativeSlotSpec {
            key: key(id),
            min_size: None,
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}
fn ready(window: WindowId) -> DriverEvent {
    DriverEvent::Windowed {
        window,
        event: WindowLifecycle::Ready,
    }
}
fn new_window() -> DockDestination {
    DockDestination::Detach(WindowSpec::default())
}
fn existing(window: WindowId) -> DockDestination {
    DockDestination::Redock(DockTarget::Window(window))
}

struct Fixture {
    driver: FakeDriver,
    dock: DockRelocator,
    epochs: AttachEpochAllocator,
    main: WindowId,
}

impl Fixture {
    fn open() -> Self {
        let mut driver = FakeDriver::new();
        let main = driver.create_window(&WindowSpec::default()).unwrap();
        let mut ws = DockWorkspace::new();
        ws.register_window(main);
        ws.attach_tree(
            main,
            DockTree::new(DockNode::tabs(vec![view(1), view(2)], 1).unwrap()).unwrap(),
        )
        .unwrap();
        ws.drain_events();
        let mut fixture = Self {
            main,
            driver,
            dock: DockRelocator::new(ws, "demo"),
            epochs: AttachEpochAllocator::new(),
        };
        fixture.signal(main);
        fixture
    }
    fn signal(&mut self, window: WindowId) {
        self.driver.inject(ready(window));
        self.driver
            .pump(&mut |e, d| self.dock.observe(d, &e).unwrap());
    }
    fn begin(&mut self, destination: DockDestination) -> DockOperation {
        self.dock
            .begin(&mut self.driver, view(2), destination, DEADLINE, |id| {
                Some(definition(id))
            })
            .unwrap()
    }
    fn mount(&mut self, op: DockOperation, state: i32) -> DockMountReceipt {
        self.dock
            .mount(
                &mut self.driver,
                op,
                NOW,
                |w| ViewHost::new(view(100 + w.get()), self.epochs.mint()),
                |id| {
                    let mut def = definition(id);
                    if let ComponentSpec::Label(label) = &mut def.body {
                        label.text = format!("{id}:{state}");
                    }
                    Some(def)
                },
            )
            .unwrap()
    }
    fn source_unchanged(&mut self) {
        assert_eq!(self.dock.workspace().owner_of(view(2)), Some(self.main));
        assert!(!self.dock.workspace().is_transferring(view(2)));
        assert!(!self.driver.exited());
        assert!(
            !self
                .dock
                .workspace_mut()
                .drain_events()
                .iter()
                .any(|e| matches!(e, DockEvent::MoveCommitted { .. }))
        );
    }
}

fn assert_snapshot(dock: &DockRelocator, expected: &[&[u64]]) {
    let ws = dock.workspace();
    let windows = ws.windows();
    assert_eq!(windows.len(), expected.len());
    let geom = WindowGeometry {
        x: 0,
        y: 0,
        width: 800,
        height: 600,
        monitor: None,
    };
    let snapshot = LayoutSnapshot::capture(&windows, &vec![geom; windows.len()], ws).unwrap();
    let restored = LayoutSnapshot::from_json(&snapshot.to_json().unwrap())
        .unwrap()
        .restore(&[])
        .unwrap();
    assert_eq!(restored.detached, []);
    assert_eq!(restored.placements.len(), expected.len());
    for (placement, expected) in restored.placements.iter().zip(expected) {
        let actual = placement
            .tree
            .iter()
            .flat_map(DockTree::views)
            .map(ViewInstanceId::get)
            .collect::<Vec<_>>();
        assert_eq!(&actual, expected);
    }
}

#[test]
fn mount_first_and_redock_reuse_ready_without_recreating_a_window() {
    let mut f = Fixture::open();
    let op = f.begin(new_window());
    let floating = op.target();
    f.dock.observe(&mut f.driver, &ready(floating)).unwrap(); // before Created
    let receipt = f.mount(op, 42);
    assert!(!f.dock.ready(receipt));
    assert!(matches!(
        f.dock.commit(&mut f.driver, receipt, || NOW, Ok),
        Err(Error::NotReady)
    ));
    assert_snapshot(&f.dock, &[&[1, 2], &[]]);
    f.signal(f.main); // duplicate Ready on wrong window
    assert!(!f.dock.ready(receipt));
    f.signal(floating);
    f.signal(floating);
    assert!(f.dock.ready(receipt));
    assert_eq!(f.dock.workspace().owner_of(view(2)), Some(f.main));
    let (report, [main, floating_host]) =
        f.dock.commit(&mut f.driver, receipt, || NOW, Ok).unwrap();
    assert_eq!(
        (report.view, report.from, report.to),
        (view(2), Some(f.main), floating)
    );
    assert_eq!(floating_host.attach_epoch(), receipt.epoch());
    assert!(main.observe(&key(view(2))).is_none());
    assert_eq!(
        floating_host.a11y_node(&key(view(2))).unwrap().value,
        Some(CellValue::Text("v2:42".into()))
    );
    assert_snapshot(&f.dock, &[&[1], &[2]]);
    let back = f.begin(DockDestination::Redock(DockTarget::Zone {
        window: f.main,
        anchor: view(1),
        zone: DropZone::Tab,
    }));
    assert_eq!(f.driver.windows(), [f.main, floating]);
    let second = f.mount(back, 43);
    assert!(matches!(
        f.dock.commit(&mut f.driver, receipt, || NOW, Ok),
        Err(Error::Stale)
    ));
    assert!(matches!(
        f.dock.cancel(&mut f.driver, op),
        Err(Error::Stale)
    ));
    let (_, [empty, main]) = f.dock.commit(&mut f.driver, second, || NOW, Ok).unwrap();
    assert!(empty.spec().is_none());
    assert_eq!(
        main.a11y_node(&key(view(2))).unwrap().value,
        Some(CellValue::Text("v2:43".into()))
    );
    assert_snapshot(&f.dock, &[&[1, 2], &[]]);
    assert_eq!(f.driver.windows(), [f.main, floating]);
    assert_eq!(
        f.dock
            .workspace_mut()
            .drain_events()
            .iter()
            .filter(|e| matches!(e, DockEvent::MoveCommitted { .. }))
            .count(),
        2
    );
    assert!(!f.driver.exited());
}

#[test]
fn ready_first_needs_mount_and_wrong_or_old_ready_is_inert() {
    let mut f = Fixture::open();
    let first = f.begin(new_window());
    let old = f.mount(first, 1);
    f.dock.cancel(&mut f.driver, first).unwrap();
    let op = f.begin(new_window());
    f.dock
        .observe(&mut f.driver, &ready(first.target()))
        .unwrap();
    assert!(!f.dock.ready(old));
    f.signal(op.target());
    assert_eq!(f.dock.workspace().owner_of(view(2)), Some(f.main));
    assert!(f.dock.workspace().is_transferring(view(2)));
    let receipt = f.mount(op, 1);
    assert!(f.dock.ready(receipt));
    let (report, _) = f.dock.commit(&mut f.driver, receipt, || NOW, Ok).unwrap();
    assert_eq!(report.to, op.target());
    assert!(matches!(
        f.dock.commit(&mut f.driver, receipt, || NOW, Ok),
        Err(Error::Stale)
    ));
}

#[test]
fn creation_mount_and_driver_staging_failures_leave_no_provisional_owner() {
    let mut f = Fixture::open();
    let mut caps = f.driver.capabilities();
    let normal = caps.clone();
    caps.multi_window = Capability::Unsupported;
    f.driver.set_capabilities(caps);
    assert!(matches!(
        f.dock
            .begin(&mut f.driver, view(2), new_window(), DEADLINE, |v| Some(
                definition(v)
            )),
        Err(Error::Driver(UiError::Unsupported { .. }))
    ));
    f.source_unchanged();
    f.driver.set_capabilities(normal);
    let op = f.begin(new_window());
    assert!(matches!(
        f.dock.mount(
            &mut f.driver,
            op,
            NOW,
            |w| ViewHost::new(view(w.get()), f.epochs.mint()),
            |v| (v != view(2)).then(|| definition(v))
        ),
        Err(Error::Projection(DockProjectionError::MissingView(_)))
    ));
    f.source_unchanged();
    let op = f.begin(new_window());
    let receipt = f.mount(op, 2);
    f.signal(op.target());
    assert!(matches!(
        f.dock.commit(
            &mut f.driver,
            receipt,
            || NOW,
            |_| Err::<(), _>(UiError::host("target mount refused"))
        ),
        Err(Error::Driver(_))
    ));
    f.source_unchanged();
    assert_eq!(f.driver.windows(), [f.main]);
    assert_snapshot(&f.dock, &[&[1, 2]]);
}

#[test]
fn deadline_cancel_and_changed_layout_never_destroy_an_existing_target() {
    let mut f = Fixture::open();
    let provisional = f.begin(new_window());
    f.dock.expire(&mut f.driver, NOW).unwrap();
    assert!(matches!(
        f.dock.expire(&mut f.driver, DEADLINE),
        Err(Error::Expired)
    ));
    assert!(!f.driver.windows().contains(&provisional.target()));
    let other = f.driver.create_window(&WindowSpec::default()).unwrap();
    f.dock.workspace_mut().register_window(other);
    f.signal(other);
    let op = f.begin(existing(other));
    f.dock.cancel(&mut f.driver, op).unwrap();
    let op = f.begin(existing(other));
    let mount = f.mount(op, 3);
    f.dock.workspace_mut().activate_view(view(1)).unwrap();
    assert!(matches!(
        f.dock.commit(&mut f.driver, mount, || NOW, Ok),
        Err(Error::LayoutChanged)
    ));
    let op = f.begin(existing(other));
    let mount = f.mount(op, 4);
    f.dock
        .workspace_mut()
        .remove_window(other, WindowCloseDisposition::DetachViews)
        .unwrap();
    assert!(matches!(
        f.dock.commit(&mut f.driver, mount, || NOW, Ok),
        Err(Error::LayoutChanged)
    ));
    f.source_unchanged();
    assert_eq!(f.driver.windows(), [f.main, other]);
}

#[test]
fn destruction_of_either_end_aborts_before_caller_policy_and_veto_stays_with_caller() {
    for lost_source in [true, false] {
        let mut f = Fixture::open();
        let op = f.begin(new_window());
        f.signal(op.target());
        let receipt = f.mount(op, 7);
        f.driver.request_close(f.main);
        f.driver.pump(&mut |e, d| {
            f.dock.observe(d, &e).unwrap();
            if let DriverEvent::Windowed {
                window,
                event: WindowLifecycle::CloseRequested,
            } = e
            {
                d.respond_close(window, CloseDecision::Veto).unwrap();
            }
        });
        assert!(f.dock.ready(receipt));
        let lost = if lost_source { f.main } else { op.target() };
        f.driver.inject(DriverEvent::Windowed {
            window: lost,
            event: WindowLifecycle::Destroyed,
        });
        let mut aborted = false;
        f.driver.pump(&mut |e, d| {
            if let Err(err) = f.dock.observe(d, &e) {
                assert!(matches!(err,Error::WindowLost(window) if window==lost));
                assert!(!aborted);
                aborted = true;
            }
        });
        assert!(aborted);
        assert!(!f.dock.ready(receipt));
        f.source_unchanged();
        assert!(!f.dock.workspace().is_registered(op.target()));
        assert!(
            f.dock.workspace().is_registered(f.main),
            "source close disposition belongs to caller"
        );
        assert_eq!(f.driver.windows().contains(&f.main), !lost_source);
    }
}

#[test]
fn native_slot_in_source_inactive_tab_or_target_refuses_before_any_transition() {
    let mut f = Fixture::open();
    let other = f.driver.create_window(&WindowSpec::default()).unwrap();
    let ws = f.dock.workspace_mut();
    ws.register_window(other);
    ws.attach_tree(
        other,
        DockTree::new(DockNode::tabs(vec![view(3)], 0).unwrap()).unwrap(),
    )
    .unwrap();
    ws.drain_events();
    for (destination, slot) in [(new_window(), view(1)), (existing(other), view(3))] {
        assert!(matches!(
            f.dock
                .begin(&mut f.driver, view(2), destination, DEADLINE, |v| Some(
                    if v == slot { native(v) } else { definition(v) }
                )),
            Err(Error::Unsupported)
        ));
        assert_eq!(f.dock.workspace_mut().drain_events(), []);
        assert_eq!(f.driver.windows(), [f.main, other]);
        f.source_unchanged();
    }
}

// Only the first explicit destroy is rejected; everything else is the
// existing FakeDriver contract, including its live-window inventory.
struct RejectOnce(FakeDriver, bool);
impl WindowDriver for RejectOnce {
    fn capabilities(&self) -> WindowCapabilities {
        self.0.capabilities()
    }
    fn create_window(&mut self, s: &WindowSpec) -> Result<WindowId, UiError> {
        self.0.create_window(s)
    }
    fn create_mounted_window(
        &mut self,
        s: &WindowSpec,
        host: ViewHost,
    ) -> Result<WindowId, UiError> {
        self.0.create_mounted_window(s, host)
    }
    fn update_mounted_window(&mut self, w: WindowId, spec: ViewSpec) -> Result<(), UiError> {
        self.0.update_mounted_window(w, spec)
    }
    fn resize(&mut self, w: WindowId, s: LogicalSize) -> Result<(), UiError> {
        self.0.resize(w, s)
    }
    fn focus(&mut self, w: WindowId, f: bool) -> Result<(), UiError> {
        self.0.focus(w, f)
    }
    fn request_close(&mut self, w: WindowId) {
        self.0.request_close(w);
    }
    fn respond_close(&mut self, w: WindowId, d: CloseDecision) -> Result<(), UiError> {
        self.0.respond_close(w, d)
    }
    fn destroy_window(&mut self, w: WindowId) -> Result<(), UiError> {
        if !std::mem::replace(&mut self.1, true) {
            return Err(UiError::host("destroy refused"));
        }
        self.0.destroy_window(w)
    }
    fn post_event(&mut self, w: WindowId, e: &Event) {
        self.0.post_event(w, e);
    }
    fn windows(&self) -> Vec<WindowId> {
        self.0.windows()
    }
    fn monitors(&self) -> Vec<MonitorInfo> {
        self.0.monitors()
    }
    fn exit(&mut self) {
        self.0.exit();
    }
}

#[test]
fn rejected_cleanup_retains_the_exact_window_until_a_successful_retry() {
    let mut f = Fixture::open();
    let op = f.begin(new_window());
    let mut driver = RejectOnce(f.driver, false);
    assert!(
        matches!(f.dock.cancel(&mut driver,op),Err(Error::Cleanup{window,..}) if window==op.target())
    );
    assert_eq!(driver.windows(), [f.main, op.target()]);
    assert!(!f.dock.workspace().is_transferring(view(2)));
    assert!(matches!(
        f.dock
            .begin(&mut driver, view(2), new_window(), DEADLINE, |v| Some(
                definition(v)
            )),
        Err(Error::Busy)
    ));
    f.dock.retry_cleanup(&mut driver).unwrap();
    f.dock.retry_cleanup(&mut driver).unwrap();
    assert_eq!(driver.windows(), [f.main]);
    assert_eq!(f.dock.workspace().windows(), [f.main]);
    assert!(!driver.0.exited());
}

#[test]
fn expiry_during_adapter_staging_discards_both_mounts() {
    let mut f = Fixture::open();
    let op = f.begin(new_window());
    let receipt = f.mount(op, 1);
    f.signal(op.target());
    let time = std::cell::Cell::new(NOW);
    assert!(matches!(
        f.dock.commit(
            &mut f.driver,
            receipt,
            || time.get(),
            |pair| {
                time.set(DEADLINE);
                Ok(pair)
            }
        ),
        Err(Error::Expired)
    ));
    f.source_unchanged();
    assert_eq!(f.driver.windows(), [f.main]);
}

fn select(host: &mut ViewHost, index: usize) -> ruviform_ui::behavior::CommandIntent {
    let key = host.spec().unwrap().root.key().clone();
    host.select_tab(host.generation(), &key, index).unwrap();
    next_action(host)
}

fn next_action(host: &mut ViewHost) -> ruviform_ui::behavior::CommandIntent {
    host.drain_events()
        .into_iter()
        .find_map(|event| match event {
            ruviform_ui::view::ViewEvent::Intent { intent, .. } => Some(intent),
            _ => None,
        })
        .unwrap()
}

fn interactive() -> (Fixture, ViewHost) {
    let mut f = Fixture::open();
    f.dock = f.dock.with_interaction(|_, _| Some([40., 60.]));
    let p = f
        .dock
        .project(f.main, |id| Some(definition(id)))
        .unwrap()
        .unwrap();
    let mut host = ViewHost::new(view(101), f.epochs.mint());
    host.mount(p.spec().clone()).unwrap();
    assert!(matches!(p.spec().root, ComponentSpec::DockTabs { .. }));
    (f, host)
}

#[test]
fn local_actions_survive_two_window_moves_and_reject_old_projection() {
    use ruviform_ui::{Axis, DockChange};
    let (mut f, mut original) = interactive();
    let stale = select(&mut original, 0);
    let op = f.begin(new_window());
    let target = op.target();
    let receipt = f.mount(op, 42);
    f.signal(target);
    assert!(f.dock.projection(target).is_none());
    assert!(matches!(
        f.dock.apply_action(f.main, &stale),
        Err(Error::Busy)
    ));
    let (_, [mut source, mut moved]) = f.dock.commit(&mut f.driver, receipt, || NOW, Ok).unwrap();
    for (window, host) in [(f.main, &mut source), (target, &mut moved)] {
        let p = f.dock.projection(window).unwrap();
        assert_eq!(host.spec(), Some(p.spec()));
        let action = select(host, 0);
        assert_eq!(
            f.dock.apply_action(window, &action).unwrap(),
            Some(DockChange::Selected(if window == f.main {
                view(1)
            } else {
                view(2)
            }))
        );
        assert_eq!(f.dock.apply_action(window, &action).unwrap(), None);
        f.dock.project(window, |id| Some(definition(id))).unwrap();
    }
    let back = f.begin(DockDestination::Redock(DockTarget::Zone {
        window: f.main,
        anchor: view(1),
        zone: DropZone::Right,
    }));
    let receipt = f.mount(back, 43);
    let (_, [empty, mut live]) = f.dock.commit(&mut f.driver, receipt, || NOW, Ok).unwrap();
    assert!(f.dock.projection(target).is_none() && empty.spec().is_none());
    assert_eq!(f.dock.apply_action(target, &stale).unwrap(), None);
    assert!(matches!(
        f.dock.apply_action(f.main, &stale),
        Err(Error::Projection(_))
    ));
    let ComponentSpec::DockSplit { split, splitter } =
        &f.dock.projection(f.main).unwrap().spec().root
    else {
        panic!()
    };
    assert_eq!(split.axis, Axis::Horizontal);
    assert!(
        split
            .children
            .iter()
            .all(|child| matches!(child, ComponentSpec::DockTabs { .. }))
    );
    let ticket = live
        .begin_splitter(live.generation(), &split.key, splitter, 0., 200.)
        .unwrap();
    ticket.release(&mut live, 10.).unwrap();
    let resize = next_action(&mut live);
    assert_eq!(
        f.dock.apply_action(f.main, &resize).unwrap(),
        Some(DockChange::Resized(0.2))
    );
    assert_snapshot(&f.dock, &[&[1, 2], &[]]);
}

#[test]
fn aborted_projection_never_publishes_and_identical_rebuild_rejects_aba() {
    use ruviform_ui::DockChange;
    let (mut f, mut original) = interactive();
    let before = select(&mut original, 0);
    let late = select(&mut original, 1);
    let op = f.begin(new_window());
    f.mount(op, 42);
    f.dock.cancel(&mut f.driver, op).unwrap();
    assert!(f.dock.projection(op.target()).is_none());
    assert_eq!(
        f.dock.apply_action(f.main, &before).unwrap(),
        Some(DockChange::Selected(view(1)))
    );
    f.dock.project(f.main, |id| Some(definition(id))).unwrap();
    assert!(matches!(
        f.dock.apply_action(f.main, &late),
        Err(Error::Projection(DockProjectionError::StaleSelection))
    ));
    assert!(matches!(
        f.dock.workspace().tree(f.main).unwrap().root(),
        DockNode::Tabs { active: 0, .. }
    ));
}

#[test]
fn invalid_minima_on_the_new_split_roll_back_without_losing_active_bindings() {
    let mut f = Fixture::open();
    f.dock = f.dock.with_interaction(|_, _| Some([f64::NAN, 42.]));
    let op = f.begin(new_window());
    let target = op.target();
    let receipt = f.mount(op, 42);
    f.signal(target);
    f.dock.commit(&mut f.driver, receipt, || NOW, Ok).unwrap();
    let back = f.begin(DockDestination::Redock(DockTarget::Zone {
        window: f.main,
        anchor: view(1),
        zone: DropZone::Left,
    }));
    let result = f.dock.mount(
        &mut f.driver,
        back,
        NOW,
        |w| ViewHost::new(view(100 + w.get()), f.epochs.mint()),
        |id| Some(definition(id)),
    );
    assert!(matches!(
        result,
        Err(Error::Projection(DockProjectionError::InvalidView(_)))
    ));
    assert_eq!(f.dock.workspace().owner_of(view(2)), Some(target));
    assert!(!f.dock.workspace().is_transferring(view(2)));
    assert!(f.dock.projection(target).is_some() && f.dock.projection(f.main).is_some());
}
