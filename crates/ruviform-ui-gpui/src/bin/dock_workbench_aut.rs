//! Test-only AUT. The wire selects fixed Rust cases, never coordinates.
//! This process uses a GPUI `TestAppContext`, not a real desktop window.
#[path = "../../examples/dock_workbench/app.rs"]
#[expect(
    dead_code,
    reason = "test-only process does not opt into real client measurements"
)]
mod app;
use app::{Workbench, id};
use ruviform_ui::behavior::CommandPhase;
use ruviform_ui::{
    DriverEvent, ErrorBody, WindowDriver, WindowId, WindowLifecycle, WindowSpec, codes,
};
use ruviform_ui_gpui::{DrawnPlan, GpuiGuiTest, SimulatedInput};
use ruviform_ui_test::scenario::catalog::control::Catalog;
use ruviform_ui_test::{
    AgentConfig, AppMeta, BackendMeta, Capabilities, CleanupReport, FaultKind, FixtureReceipt,
    FixtureSpec, Notice, ReadyState, ReceiptPage, ScenarioCapability, ScenarioEntry, ScenarioError,
    ScenarioOutcome, ScenarioReport, ScenarioSpec, ScenarioSpecExtras, ScenarioTarget,
    ScenarioVerdict, Screenshot, SemanticGuiTest, ServeOutcome, ShutdownMode, TargetQuery, TestIo,
    WindowMeta, run_scenario, serve_from_env,
};
use serde_json::{Value, json};
use std::{cell::RefCell, process::ExitCode, rc::Rc, time::Duration};

struct Session {
    gui: GpuiGuiTest,
    app: Rc<RefCell<Workbench>>,
    main: WindowId,
}

fn settle(gui: &mut GpuiGuiTest, app: &Rc<RefCell<Workbench>>) {
    for _ in 0..4 {
        gui.observer_mut().settle(Workbench::handler(app));
    }
}

fn failure(detail: &str) -> ScenarioError {
    ScenarioError::Driver(detail.into())
}

fn click(
    gui: &mut GpuiGuiTest,
    app: &Rc<RefCell<Workbench>>,
    window: WindowId,
    key: &str,
) -> Result<(ScenarioTarget, String), ScenarioError> {
    let view = gui
        .observer()
        .observe(window)
        .ok_or_else(|| failure("no live Workbench view"))?
        .view;
    let target = gui.resolve_target(&TargetQuery::new(window, view))?;
    let frame = gui.observer_mut().inspect_frame(&target)?;
    let before = gui.observer().intents().len();
    gui.observer_mut()
        .simulate(&frame, SimulatedInput::Click(key.into()))?;
    settle(gui, app);
    let intents = gui.observer().intents();
    match &intents[before..] {
        [intent] if intent.params["intent"]["action"] == key => Ok((target, intent.id.clone())),
        _ => Err(failure("expected exactly one Workbench intent")),
    }
}

fn gain(
    gui: &GpuiGuiTest,
    app: &Rc<RefCell<Workbench>>,
    window: WindowId,
    expected: u32,
) -> Result<String, ScenarioError> {
    if app.borrow().dock.borrow().workspace().owner_of(id(4)) != Some(window) {
        return Err(failure("Mixer is owned by a different window"));
    }
    let expected = format!("Gain: +{expected} dB");
    gui.observer()
        .drawn(window)
        .and_then(|scene| {
            scene
                .components
                .into_iter()
                .find_map(|component| match component.plan {
                    DrawnPlan::Label { text } if component.key.0 == "gain" && text == expected => {
                        Some(text)
                    }
                    _ => None,
                })
        })
        .ok_or_else(|| failure("mounted Mixer gain is not what this case expects"))
}

fn raise(session: &mut Session, spec: &ScenarioSpec) -> ScenarioReport {
    let Session { gui, main, app } = session;
    run_scenario(gui, spec, |gui| {
        let before = gain(gui, app, *main, 0)?;
        let (target, command) = click(gui, app, *main, "raise")?;
        let after = gain(gui, app, *main, 1)?;
        let actual = gui.observe(&target, &"raise".into())?;
        if actual.phase != CommandPhase::Applied {
            return Err(failure("Workbench did not apply the raise intent"));
        }
        let mut result = ScenarioOutcome::new(ScenarioVerdict::Pass);
        result.targets.push(target);
        result.expected =
            Some(json!({"before":"Gain: +0 dB","after":"Gain: +1 dB","phase":"applied"}));
        result.observed =
            Some(json!({"before":before,"after":after,"phase":actual.phase,"intent":command}));
        Ok(result)
    })
}

fn redock(session: &mut Session, spec: &ScenarioSpec) -> ScenarioReport {
    let Session { gui, main, app } = session;
    run_scenario(gui, spec, |gui| {
        let before = gain(gui, app, *main, 1)?;
        let (original, float_intent) = click(gui, app, *main, "move")?;
        let floating = gui
            .windows()
            .into_iter()
            .find(|w| w != main)
            .ok_or_else(|| failure("no floating Mixer window"))?;
        let during = gain(gui, app, floating, 1)?;
        if gui.windows().len() != 2 || gui.observer_mut().inspect_frame(&original).is_ok() {
            return Err(failure("floating Mixer must invalidate old source frame"));
        }
        let (target, redock_intent) = click(gui, app, floating, "move")?;
        if !gui.observer().driver().destroyed().contains(&floating) {
            return Err(failure("empty floating window was not destroyed"));
        }
        let after = gain(gui, app, *main, 1)?;
        let current_view = gui
            .observer()
            .observe(*main)
            .ok_or_else(|| failure("no redocked Workbench"))?
            .view;
        let redocked = gui.resolve_target(&TargetQuery::new(*main, current_view))?;
        if gui.windows() != [*main] || gui.observer_mut().inspect_frame(&original).is_ok() {
            return Err(failure(
                "redock did not close the temporary window or repin the source",
            ));
        }
        let mut result = ScenarioOutcome::new(ScenarioVerdict::Pass);
        result.targets.extend([original, target, redocked]);
        result.observed = Some(
            json!({"before":before,"floating":during,"after":after,"intent_ids":[float_intent,redock_intent]}),
        );
        Ok(result)
    })
}

fn visual(session: &mut Session, spec: &ScenarioSpec) -> ScenarioReport {
    run_scenario(&mut session.gui, spec, |_| {
        Err(failure(
            "the simulated Workbench AUT has no visual capture case",
        ))
    })
}

const fn case(
    name: &'static str,
    required: &'static [ScenarioCapability],
    run: fn(&mut Session, &ScenarioSpec) -> ScenarioReport,
) -> ScenarioEntry<Session> {
    ScenarioEntry {
        scenario: "workbench",
        case: name,
        required,
        spec_extras: |_| ScenarioSpecExtras::none(),
        run,
    }
}

const INPUT: &[ScenarioCapability] = &[ScenarioCapability::SimulatedPointerOrKeyboard];
const CASES: [ScenarioEntry<Session>; 3] = [
    case("raise", INPUT, raise),
    case("redock", INPUT, redock),
    case("visual", &[ScenarioCapability::VisualCapture], visual),
];

fn unavailable() -> ErrorBody {
    ErrorBody::new(codes::UNAVAILABLE, "not supported by the Workbench AUT")
}

impl TestIo for Session {
    fn ready_state(&self) -> ReadyState {
        if self.gui.observer().observe(self.main).is_some() {
            ReadyState::Ready
        } else {
            ReadyState::Failed {
                reason: "Workbench did not mount".into(),
            }
        }
    }
    fn backend(&self) -> BackendMeta {
        BackendMeta {
            name: "gpui-simulated".into(),
            detail: Some("GPUI TestAppContext; no OS window or pixel readback".into()),
        }
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            fixture: false,
            clock_domains: vec![],
            faults: vec![],
            observation: vec!["windows".into()],
            screenshot: false,
            denied: ruviform_ui_test::DeniedCapabilities::default(),
        }
    }
    fn scenario_catalog(&mut self) -> Option<Catalog<'_>> {
        Catalog::new(self, &CASES).ok()
    }
    fn emit(&mut self, ev: DriverEvent) {
        if let DriverEvent::Windowed {
            window,
            event: WindowLifecycle::CloseRequested,
        } = ev
        {
            self.gui.observer_mut().driver_mut().request_close(window);
            settle(&mut self.gui, &self.app);
        }
    }
    fn emit_ipc_body(&mut self, _: WindowId, _: &str) {}
    fn windows(&self) -> Vec<WindowMeta> {
        self.gui
            .windows()
            .into_iter()
            .map(|window| {
                let observation = self.gui.observer().observe(window);
                WindowMeta {
                    id: window.get(),
                    title: None,
                    url: None,
                    // Only the fixed entry window has a known requested size.
                    width: if window == self.main { 960 } else { 0 },
                    height: if window == self.main { 640 } else { 0 },
                    ready: observation.is_some(),
                    close_pending: false,
                    ipc_down: false,
                }
            })
            .collect()
    }
    fn create_window(&mut self, _: &WindowSpec) -> Result<WindowId, ErrorBody> {
        Err(unavailable())
    }
    fn receipts(&self, since: u64, _: usize) -> ReceiptPage {
        ReceiptPage {
            entries: vec![],
            next_since: since,
            truncated: false,
        }
    }
    fn notices(&mut self) -> Vec<Notice> {
        vec![]
    }
    fn set_fault(&mut self, _: FaultKind, _: Option<WindowId>, _: bool) -> Result<(), ErrorBody> {
        Err(unavailable())
    }
    fn prepare_fixture(&mut self, _: &FixtureSpec) -> Result<FixtureReceipt, ErrorBody> {
        Err(unavailable())
    }
    fn screenshot(&mut self, _: WindowId) -> Result<Screenshot, ErrorBody> {
        Err(unavailable())
    }
    fn request_shutdown(&mut self, mode: ShutdownMode) -> CleanupReport {
        let windows = self.gui.windows();
        if matches!(mode, ShutdownMode::Graceful) {
            for &window in &windows {
                let _ = self.gui.observer_mut().driver_mut().destroy_window(window);
            }
            settle(&mut self.gui, &self.app);
        }
        let driver = self.gui.observer_mut().driver_mut();
        driver.exit();
        settle(&mut self.gui, &self.app);
        let driver = self.gui.observer().driver();
        CleanupReport {
            windows_open: windows.len(),
            windows_closed: windows
                .iter()
                .filter(|w| driver.destroyed().contains(w))
                .count(),
            exited: driver.exited(),
            app: Value::Null,
        }
    }
}

fn main() -> ExitCode {
    let mut gui = GpuiGuiTest::new();
    let app = Workbench::open(gui.observer_mut().driver_mut(), || Duration::ZERO);
    let main = app.borrow().main;
    settle(&mut gui, &app);
    let mut session = Session { gui, app, main };
    let config = AgentConfig::new(AppMeta {
        name: "dock_workbench_aut".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        revision: None,
    });
    let outcome = serve_from_env(&mut session, config);
    eprintln!("dock_workbench_aut: {outcome:?}");
    if matches!(
        outcome,
        ServeOutcome::Shutdown { .. } | ServeOutcome::DriverGone { .. }
    ) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
