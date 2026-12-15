//! One application definition shared by the desktop example and headless tests.
//! No toolkit entities, OS handles or test dependencies.
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ButtonSpec, ComponentKey, ComponentSpec, ComponentVisualState,
    LabelSpec, PanelSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{
    Axis, CloseDecision, DockDestination, DockMountReceipt, DockNode, DockRelocationError,
    DockRelocator, DockTarget, DockTree, DockView, DockWorkspace, DriverEvent, DropZone, ErrorBody,
    Event, Intent, LogicalSize, ViewInstanceId, WindowCloseDisposition, WindowDriver, WindowId,
    WindowLifecycle, WindowSpec,
};
use ruviform_ui_gpui::{COMMAND_INTENT_OP, GpuiDriver, ViewMount};
use std::cell::RefCell;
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

pub struct Workbench {
    pub main: WindowId,
    pub dock: Rc<RefCell<DockRelocator>>,
    driver: GpuiDriver,
    epochs: AttachEpochAllocator,
    project: Project,
    waiting: Option<DockMountReceipt>,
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

    fn relocate(&mut self, from: WindowId) -> Result<(), DockRelocationError> {
        let destination = if from == self.main {
            DockDestination::Detach(WindowSpec {
                title: "Ruviform / Mixer".into(),
                ..WindowSpec::default()
            })
        } else {
            DockDestination::Redock(DockTarget::Zone {
                window: self.main,
                anchor: id(ANALYZER),
                zone: DropZone::Tab,
            })
        };
        let mut dock = self.dock.borrow_mut();
        let now = (self.now)();
        let op = dock.begin(
            &mut self.driver,
            id(MIXER),
            destination,
            now + Duration::from_secs(5),
            |v| self.project.view(v),
        )?;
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
        if self.dock.borrow().workspace().is_transferring(id(MIXER)) {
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
                    let busy = self.dock.borrow().workspace().is_transferring(id(MIXER));
                    let approve = !busy && window == self.main;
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
                    if !busy && window != self.main {
                        self.relocate(window)?;
                    }
                }
                WindowLifecycle::Destroyed if window == self.main => self.driver.exit(),
                WindowLifecycle::Destroyed => {
                    // If the platform bypassed CloseRequested recover the Mixer.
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
