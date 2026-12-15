use ruviform_ui_test::scenario::catalog::control::Selector;
use ruviform_ui_test::{
    FakeGuiTest, RunId, ScenarioCapability, ScenarioDriver, ScenarioSpec, ScenarioVerdict,
    ShutdownMode, TestDriver, run_scenario,
};
use serde_json::json;
use std::{process::Command, time::Duration};

fn select(case: &str) -> Selector {
    Selector {
        scenario: "workbench".into(),
        case: case.into(),
    }
}

#[test]
fn headless_gpui_subprocess_run_uses_real_workbench_and_measured_gpui_input() {
    let mut app = Command::new(env!("CARGO_BIN_EXE_dock_workbench_aut"));
    app.env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY");
    let mut driver = TestDriver::spawn_stdio(&mut app).unwrap();
    let welcome = driver.welcome().clone();
    assert_eq!(welcome.backend.name, "gpui-simulated");
    assert_eq!(welcome.windows.len(), 1);
    assert!(welcome.windows[0].ready);
    assert!(!welcome.capabilities.screenshot);
    assert!(!welcome.capabilities.denied.input_injection);
    assert!(!welcome.capabilities.denied.dom_access);

    let catalog = driver.scenario_cases().unwrap();
    assert_eq!(catalog.len(), 3);
    assert!(
        catalog[0]
            .required
            .contains(&ScenarioCapability::SimulatedPointerOrKeyboard)
    );
    assert!(driver.run_case(&select("unknown")).is_err());
    let before_raise = driver.run_case(&select("redock")).unwrap();
    assert_eq!(before_raise.verdict, ScenarioVerdict::Fail);
    let unsupported = driver.run_case(&select("visual")).unwrap();
    assert_eq!(unsupported.verdict, ScenarioVerdict::Unsupported);
    assert_eq!(
        unsupported.targets,
        [] as [ruviform_ui_test::ScenarioTarget; 0]
    );

    let raised = driver.run_case(&select("raise")).unwrap();
    let redocked = driver.run_case(&select("redock")).unwrap();
    for report in [&raised, &redocked] {
        assert_eq!(report.verdict, ScenarioVerdict::Pass, "{report:?}");
        assert_eq!(report.driver, ScenarioDriver::GpuiSimulated);
        assert_eq!(report.run_id.as_str(), welcome.run_id);
        assert!(
            report
                .capabilities
                .contains(&ScenarioCapability::SimulatedPointerOrKeyboard)
        );
        assert!(
            !report
                .capabilities
                .contains(&ScenarioCapability::VisualCapture)
        );
        assert!(
            !report
                .capabilities
                .contains(&ScenarioCapability::RealOsPointerOrKeyboard)
        );
    }
    let raised = raised.observed.unwrap();
    assert_eq!(raised["after"], json!("Gain: +1 dB"));
    assert_eq!(raised["phase"], json!("applied"));
    assert_eq!(
        redocked.observed.as_ref().unwrap()["after"],
        raised["after"]
    );
    assert_eq!(redocked.targets.len(), 3);
    assert_eq!(redocked.targets[0].window.get(), welcome.windows[0].id);
    assert_ne!(redocked.targets[0].window, redocked.targets[1].window);
    assert_eq!(redocked.targets[0].window, redocked.targets[2].window);
    assert_ne!(
        redocked.targets[0].attach_epoch,
        redocked.targets[2].attach_epoch
    );
    let cleanup = driver.shutdown(ShutdownMode::Graceful).unwrap();
    assert_eq!((cleanup.windows_open, cleanup.windows_closed), (1, 1));
    assert!(cleanup.exited);
    assert!(driver.wait_exit(Duration::from_secs(5)).unwrap().success());
}

#[test]
fn fake_does_not_execute_a_case_requiring_toolkit_input() {
    let mut fake = FakeGuiTest::new();
    let spec = ScenarioSpec::new(RunId::from("test"), "workbench".into()).required(
        [ScenarioCapability::SimulatedPointerOrKeyboard]
            .into_iter()
            .collect(),
    );
    let report = run_scenario(&mut fake, &spec, |_| {
        panic!("Fake cannot dispatch toolkit input")
    });
    assert_eq!(report.driver, ScenarioDriver::Fake);
    assert_eq!(report.verdict, ScenarioVerdict::Unsupported);
}
