//! One application definition shared by the desktop example and headless tests.
//! No toolkit entities, OS handles or test dependencies.
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ButtonSpec, ComponentKey, ComponentSpec, ComponentVisualState,
    LabelSpec, PanelSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    Axis, CloseDecision, DockDestination, DockMountReceipt, DockNode, DockOperation,
    DockRelocationError, DockRelocator, DockTarget, DockTree, DockView, DockWorkspace, DriverEvent,
    DropZone, ErrorBody, Event, Intent, LogicalSize, ViewInstanceId, WindowCloseDisposition,
    WindowDriver, WindowId, WindowLifecycle, WindowSpec,
};
use ruviform_ui_gpui::{COMMAND_INTENT_OP, DockDesktop, GpuiDriver, OsWindowGeometry, ViewMount};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

pub fn id(n: u64) -> ViewInstanceId {
    ViewInstanceId::new(n).unwrap()
}
const MIXER: u64 = 4;
const ANALYZER: u64 = 5;

fn layout() -> DockTree {
    fn tabs(views: &[u64]) -> DockNode {
        DockNode::tabs(views.iter().copied().map(id).collect(), 0).unwrap()
    }
    let edit = DockNode::split(Axis::Horizontal, 0.72, vec![tabs(&[2]), tabs(&[3])]).unwrap();
    let right = DockNode::split(
        Axis::Vertical,
        0.55,
        vec![edit, tabs(&[MIXER, ANALYZER, 6])],
    )
    .unwrap();
    DockTree::new(DockNode::split(Axis::Horizontal, 0.22, vec![tabs(&[1]), right]).unwrap())
        .unwrap()
}

fn label(key: &str, text: impl Into<String>) -> ComponentSpec {
    ComponentSpec::Label(LabelSpec {
        key: key.into(),
        text: text.into(),
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    })
}

fn button(name: &str, caption: &str) -> ComponentSpec {
    ComponentSpec::Button(ButtonSpec {
        key: name.into(),
        label: caption.into(),
        target: "workbench".into(),
        action: name.into(),
        params: None,
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    })
}

// Domain state stays here, not in the host that will be replaced on a move.
#[derive(Default)]
struct Project {
    gain: u32,
    take: u32,
}

impl Project {
    fn view(&self, view: ViewInstanceId) -> Option<DockView> {
        let (title, children) = match view.get() {
            1 => ("Browser", vec![label("clips", "Clips / Session A")]),
            2 => (
                "Editor",
                vec![
                    label("take", format!("Take {}", self.take)),
                    button("record", "New take"),
                ],
            ),
            3 => ("Inspector", vec![label("info", "Stereo / 48 kHz")]),
            MIXER => (
                "Mixer",
                vec![
                    label("gain", format!("Gain: +{} dB", self.gain)),
                    button("raise", "Raise gain"),
                    button("move", "Float / dock Mixer"),
                ],
            ),
            ANALYZER => ("Analyzer", vec![label("levels", "Spectrum")]),
            6 => ("Log", vec![label("log", "Session started")]),
            _ => return None,
        };
        Some(DockView {
            title: title.into(),
            body: ComponentSpec::Panel(PanelSpec {
                key: ComponentKey(format!("panel-{view}")),
                title: None,
                children,
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            }),
        })
    }
}

type ClientProbe = dyn Fn(&GpuiDriver, WindowId) -> Option<OsWindowGeometry>;

struct Clients {
    measure: Option<Box<ClientProbe>>,
    published: Option<BTreeMap<WindowId, OsWindowGeometry>>,
}

impl Clients {
    // No z-order or third-party occlusion info: require two fully
    // exposed clients and reject even partially overlapping rectangles.
    fn separate(first: OsWindowGeometry, second: OsWindowGeometry) -> bool {
        let ends_before = |a: i32, len: u32, b: i32| i64::from(a) + i64::from(len) <= i64::from(b);
        ends_before(first.origin_x, first.width, second.origin_x)
            || ends_before(second.origin_x, second.width, first.origin_x)
            || ends_before(first.origin_y, first.height, second.origin_y)
            || ends_before(second.origin_y, second.height, first.origin_y)
    }

    fn sync(&mut self, driver: &GpuiDriver) -> Result<bool, DockRelocationError> {
        // Linux can now use exact per-window XIDs and the active EWMH
        // work area. The SDK retains capture when the measurement is
        // unchanged; missing/ambiguous geometry disables the route.
        #[cfg(target_os = "linux")]
        if self.measure.is_none() {
            match driver.refresh_x11_dock_desktop(Some(WindowSpec {
                title: "Ruviform / Floating".into(),
                logical_size: LogicalSize::new(480, 320),
                ..WindowSpec::default()
            })) {
                Ok(desktop) => {
                    if self.published.as_ref() != Some(&desktop.clients) {
                        eprintln!("Measured all exposed X11 clients and EWMH work area");
                    }
                    self.published = Some(desktop.clients);
                    return Ok(true);
                }
                Err(error) => {
                    if self.published.take().is_some() {
                        eprintln!("Cross-window routing disabled: {error}");
                    }
                    return Ok(false);
                }
            }
        }
        let Some(measure) = self.measure.as_ref() else {
            return Err(DockRelocationError::Driver(
                ruviform_ui::UiError::unsupported(
                    "dock_desktop",
                    "no measured client provider for this platform",
                ),
            ));
        };
        let windows = driver.windows();
        // A successful desktop drop can create a third window. Briefly
        // losing a client or seeing any overlap disables the entire snapshot.
        let next = (windows.len() >= 2)
            .then(|| {
                let mut clients = BTreeMap::new();
                for window in windows {
                    let measured = measure(driver, window)?;
                    if !clients
                        .values()
                        .all(|&known| Self::separate(known, measured))
                    {
                        return None;
                    }
                    clients.insert(window, measured);
                }
                Some(clients)
            })
            .flatten();
        // Republish only changed measurements. Even setting an identical
        // desktop explicitly cancels an active capture and any pending drop.
        if self.published != next {
            self.published = None;
            driver
                .set_dock_desktop(next.clone().map(|clients| DockDesktop {
                    clients,
                    work_areas: vec![],
                    floating: None,
                }))
                .map_err(DockRelocationError::Driver)?;
            if next.is_some() {
                #[cfg(windows)]
                driver.enable_measured_dock_floating(WindowSpec {
                    title: "Ruviform / Floating".into(),
                    logical_size: LogicalSize::new(480, 320),
                    ..WindowSpec::default()
                });
                eprintln!("Measured all exposed clients");
            } else {
                eprintln!("Cross-window routing disabled");
            }
            self.published = next;
        }
        Ok(self.published.is_some())
    }
}

pub struct Workbench {
    pub main: WindowId,
    pub dock: Rc<RefCell<DockRelocator>>,
    driver: GpuiDriver,
    epochs: AttachEpochAllocator,
    project: Project,
    waiting: Option<DockMountReceipt>,
    clients: Option<Clients>,
    now: Rc<dyn Fn() -> Duration>,
}

impl Workbench {
    pub fn open(
        driver: &mut GpuiDriver,
        now: impl Fn() -> Duration + 'static,
    ) -> Rc<RefCell<Self>> {
        let mut epochs = AttachEpochAllocator::new();
        // Window ids are issued on reservation. Queue the actual projection
        // as soon as that id is known, before the first driver turn.
        let mut host = ViewHost::new(id(101), epochs.mint());
        host.mount(ViewSpec {
            root: label("startup", "Opening…"),
        })
        .unwrap();
        let main = driver
            .create_view_window(
                &WindowSpec {
                    title: "Ruviform / Dock workbench".into(),
                    logical_size: LogicalSize {
                        width: 960,
                        height: 640,
                    },
                    ..WindowSpec::default()
                },
                ViewMount { host, theme: None },
            )
            .unwrap();
        let mut workspace = DockWorkspace::new();
        workspace.register_window(main);
        workspace.attach_tree(main, layout()).unwrap();
        let coordinator =
            DockRelocator::new(workspace, "bench").with_interaction(|_, _| Some([96., 96.]));
        let app = Self {
            main,
            dock: Rc::new(RefCell::new(coordinator)),
            driver: driver.clone(),
            epochs,
            project: Project::default(),
            waiting: None,
            clients: None,
            now: Rc::new(now),
        };
        app.refresh(main).unwrap();
        Rc::new(RefCell::new(app))
    }

    pub fn definition(&self, view: ViewInstanceId) -> Option<DockView> {
        self.project.view(view)
    }

    fn refresh(&self, window: WindowId) -> Result<(), DockRelocationError> {
        if let Some(p) = self
            .dock
            .borrow_mut()
            .project(window, |view| self.definition(view))?
        {
            self.driver
                .update_view(window, p.spec().clone())
                .map_err(DockRelocationError::Driver)?;
        }
        Ok(())
    }

    fn visible(&self, window: WindowId, view: u64) -> bool {
        let dock = self.dock.borrow();
        let Some(tree) = dock.workspace().tree(window) else {
            return false;
        };
        let Some(loc) = tree.locate(id(view)) else {
            return false;
        };
        matches!(tree.node(&loc.leaf), Some(DockNode::Tabs {active,..}) if *active == loc.tab)
    }

    pub fn enable_cross_window(
        &mut self,
        measure: Option<impl Fn(&GpuiDriver, WindowId) -> Option<OsWindowGeometry> + 'static>,
    ) {
        self.clients = Some(Clients {
            measure: measure.map(|probe| Box::new(probe) as Box<ClientProbe>),
            published: None,
        });
    }

    fn busy(&self) -> bool {
        let dock = self.dock.borrow();
        let ws = dock.workspace();
        ws.windows()
            .into_iter()
            .filter_map(|w| ws.tree(w))
            .any(|tree| tree.views().any(|view| ws.is_transferring(view)))
    }

    fn pointer_turn(&mut self) -> Result<(), DockRelocationError> {
        if self.clients.is_none() || self.busy() {
            return Ok(());
        }
        let Some(clients) = self.clients.as_mut() else {
            return Ok(());
        };
        if clients.sync(&self.driver)? {
            let now = (self.now)();
            let op = self.driver.begin_dock_drop(
                &mut self.dock.borrow_mut(),
                now + Duration::from_secs(5),
                |v| self.project.view(v),
            )?;
            if let Some(op) = op {
                self.stage(op, now)?;
            }
        }
        Ok(())
    }

    fn relocate(&mut self, from: WindowId) -> Result<(), DockRelocationError> {
        let destination = if from != self.main {
            let anchor = id(ANALYZER);
            let target = if self.dock.borrow().workspace().owner_of(anchor) == Some(self.main) {
                DockTarget::Zone {
                    window: self.main,
                    anchor,
                    zone: DropZone::Tab,
                }
            } else {
                DockTarget::Window(self.main)
            };
            DockDestination::Redock(target)
        } else if let Some(other) = self.driver.windows().into_iter().find(|w| *w != self.main) {
            DockDestination::Redock(DockTarget::Window(other))
        } else {
            DockDestination::Detach(WindowSpec {
                title: if self.clients.is_some() {
                    "Ruviform / Floating"
                } else {
                    "Ruviform / Mixer"
                }
                .into(),
                ..WindowSpec::default()
            })
        };
        let now = (self.now)();
        let op = self.dock.borrow_mut().begin(
            &mut self.driver,
            id(MIXER),
            destination,
            now + Duration::from_secs(5),
            |v| self.project.view(v),
        )?;
        self.stage(op, now)
    }

    fn stage(&mut self, op: DockOperation, now: Duration) -> Result<(), DockRelocationError> {
        let mut dock = self.dock.borrow_mut();
        // A window with no rendered panes is not a valid drag target.
        if op.source() == self.main
            && dock
                .workspace()
                .tree(self.main)
                .is_some_and(|tree| tree.views().count() == 1)
        {
            dock.cancel(&mut self.driver, op)?;
            return Err(DockRelocationError::Unsupported);
        }
        self.waiting = Some(dock.mount(
            &mut self.driver,
            op,
            now,
            |window| ViewHost::new(id(100 + window.get()), self.epochs.mint()),
            |v| self.project.view(v),
        )?);
        Ok(())
    }

    fn reduce(&mut self, window: WindowId, intent: &Intent) -> Result<(), DockRelocationError> {
        // Do not let ordinary edits invalidate an already staged pair of hosts.
        if self.busy() {
            return Err(DockRelocationError::Busy);
        }
        let command: CommandIntent = serde_json::from_value(intent.params["intent"].clone())
            .map_err(|_| DockRelocationError::Stale)?;
        if self
            .dock
            .borrow_mut()
            .apply_action(window, &command)?
            .is_some()
        {
            return self.refresh(window);
        }
        let CommandIntent::Action {
            target,
            action,
            control_id,
            ..
        } = command
        else {
            return Err(DockRelocationError::Stale);
        };
        if target != "workbench" || control_id != action {
            return Err(DockRelocationError::Stale);
        }
        match action.as_str() {
            "record" if self.visible(window, 2) => {
                self.project.take = self.project.take.saturating_add(1);
            }
            "raise" if self.visible(window, MIXER) => {
                self.project.gain = self.project.gain.saturating_add(1);
            }
            "move" if self.visible(window, MIXER) => return self.relocate(window),
            _ => return Err(DockRelocationError::Stale),
        }
        self.refresh(window)
    }

    fn event(&mut self, ev: DriverEvent) -> Result<(), DockRelocationError> {
        if matches!(ev, DriverEvent::Tick) {
            self.pointer_turn()?;
        } else if matches!(
            ev,
            DriverEvent::Windowed {
                event: WindowLifecycle::Created
                    | WindowLifecycle::Moved { .. }
                    | WindowLifecycle::Resized { .. }
                    | WindowLifecycle::ScaleFactorChanged { .. }
                    | WindowLifecycle::Destroyed
                    | WindowLifecycle::CloseRequested,
                ..
            }
        ) && let Some(clients) = self.clients.as_mut()
        {
            clients.published = None;
            self.driver
                .set_dock_desktop(None)
                .map_err(DockRelocationError::Driver)?;
        }
        let observed = self.dock.borrow_mut().observe(&mut self.driver, &ev);
        if observed.is_err() {
            self.waiting = None;
        }
        if let DriverEvent::Windowed { window, event } = ev {
            match event {
                WindowLifecycle::Action(intent) if intent.op == COMMAND_INTENT_OP => {
                    let result = self.reduce(window, &intent);
                    // This receipt acknowledges the action only. A queued move
                    // is not proof of publication, let alone proof of paint.
                    let reply = match &result {
                        Ok(()) => Event::result_ok(
                            intent.id,
                            serde_json::json!({"status": if self.waiting.is_some() {"queued"} else {"applied"}}),
                        ),
                        Err(e) => {
                            Event::result_err(intent.id, ErrorBody::new("workbench", e.to_string()))
                        }
                    };
                    self.driver.post_event(window, &reply);
                    result?;
                }
                WindowLifecycle::CloseRequested => {
                    let busy = self.busy();
                    // In opt-in mode a secondary may contain several views
                    // or no Mixer. Recover all on Destroyed, not just Mixer.
                    let approve = !busy && (window == self.main || self.clients.is_some());
                    self.driver
                        .respond_close(
                            window,
                            if approve {
                                CloseDecision::Approve
                            } else {
                                CloseDecision::Veto
                            },
                        )
                        .map_err(DockRelocationError::Driver)?;
                    if !busy && !approve {
                        self.relocate(window)?;
                    }
                }
                WindowLifecycle::Destroyed if window == self.main => self.driver.exit(),
                WindowLifecycle::Destroyed => {
                    // Relocate the entire secondary, including unexpected close.
                    let mut dock = self.dock.borrow_mut();
                    if dock.workspace().is_registered(window) {
                        let moved = dock
                            .workspace_mut()
                            .remove_window(
                                window,
                                WindowCloseDisposition::RelocateTo { target: self.main },
                            )
                            .map_err(DockRelocationError::Model)?;
                        drop(dock);
                        if !moved.is_empty() {
                            self.refresh(self.main)?;
                        }
                    }
                }
                _ => {}
            }
        }
        observed?;
        self.dock
            .borrow_mut()
            .expire(&mut self.driver, (self.now)())
            .inspect_err(|_| self.waiting = None)
    }

    pub fn handler(
        app: &Rc<RefCell<Self>>,
    ) -> impl FnMut(DriverEvent, &mut dyn WindowDriver) + 'static {
        // The driver retains this closure. Keep just a weak back-reference.
        let weak = Rc::downgrade(app);
        move |ev, _| {
            let Some(rc) = weak.upgrade() else { return };
            let mut app = rc.borrow_mut();
            if let Err(e) = app.event(ev) {
                eprintln!("Dock: {e}");
            }
            for event in app.dock.borrow_mut().workspace_mut().drain_events() {
                eprintln!("Dock: {event:?}");
            }
            let Some(receipt) = app.waiting.filter(|r| app.dock.borrow().ready(*r)) else {
                return;
            };
            app.waiting = None;
            let now = app.now.clone();
            let owner = weak.clone();
            app.driver.queue_dock_commit(
                app.dock.clone(),
                receipt,
                move || now(),
                move |result| {
                    let Some(rc) = owner.upgrade() else { return };
                    let mut app = rc.borrow_mut();
                    match result {
                        Ok(moved) => {
                            if let Some(source) = moved.from
                                && source != app.main
                                && app.dock.borrow().workspace().tree(source).is_none()
                                && let Err(e) = app.driver.destroy_window(source)
                            {
                                eprintln!("Close empty window: {e}");
                            }
                        }
                        Err(e) => eprintln!("Publish: {e}"),
                    }
                },
            );
        }
    }
}
