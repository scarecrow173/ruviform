//! Exercise the real CLI and a test consumer's registered Rust callbacks.
use ruviform_ui::{DriverEvent, Event, WindowDriver, codes};
use ruviform_ui_test::{
    AgentConfig, AppMeta, HeadlessIo, RunId, ScenarioCapability, ScenarioDriver, ScenarioEntry,
    ScenarioReport, ScenarioSpecExtras, ScenarioVerdict, TestAgent, TestApp, ops,
};
use serde_json::{Value, json};
use std::process::Command;

const IDLE: &str = r#"scenario.run={"scenario":"transport","case":"idle"}"#;
const PLAY: &str = r#"scenario.run={"scenario":"transport","case":"play"}"#;
const APPLIED: &str = r#"scenario.run={"scenario":"transport","case":"applied"}"#;
const VISUAL: &str = r#"scenario.run={"scenario":"transport","case":"visual"}"#;

fn cli(args: &[&str], code: i32) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_rvf-ctl"))
        .arg(args[0])
        .args(["--app", env!("CARGO_BIN_EXE_dummy_app")])
        .args(&args[1..])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    if code == 2 {
        assert_eq!(output.stdout, [] as [u8; 0]);
        return Value::Null;
    }
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    if result["dry_run"] != true {
        assert_eq!(result["child_exit"]["success"], true);
        assert_eq!(result["cleanup"]["exited"], true);
        assert_eq!(
            result["cleanup"]["windows_open"],
            result["cleanup"]["windows_closed"]
        );
    }
    result
}

#[test]
fn external_cli_runs_live_semantic_cases_and_starts_clean() {
    for transport in ["stdio", "tcp"] {
        let doctor = cli(
            &[
                "doctor",
                "--transport",
                transport,
                "--app-args",
                "--scenarios",
            ],
            0,
        );
        assert_eq!(doctor["verdict"], "pass");
        assert_eq!(doctor["capabilities"]["scenario"], true);
        assert_eq!(doctor["capabilities"]["input_injection"], false);
        assert_eq!(doctor["capabilities"]["dom_access"], false);
        let mut runs = Vec::new();
        for _ in 0..2 {
            let result = cli(
                &[
                    "drive",
                    "--transport",
                    transport,
                    "--app-args",
                    "--scenarios",
                    "scenario.list",
                    IDLE,
                    PLAY,
                    r#"clock.advance={"domain":"host_tick","ticks":1}"#,
                    APPLIED,
                ],
                0,
            );
            assert_eq!(result["verdict"], "pass");
            let steps = &result["steps"];
            assert_eq!(steps[0]["reply"].as_array().unwrap().len(), 4);
            assert_eq!(steps[0]["reply"][3]["required"], json!(["visual-capture"]));
            let idle = &steps[1]["reply"];
            let play = &steps[2]["reply"];
            let applied = &steps[4]["reply"];
            assert_eq!(idle["observed"]["phase"], "idle");
            assert_eq!(
                idle["observed"]["tree"]["visible"]["id"]["key"],
                "transport_play"
            );
            assert_eq!(play["observed"]["intent"]["action"], "play");
            assert_eq!(play["receipts"][0]["status"], "applied");
            assert_eq!(applied["observed"]["phase"], "applied");
            assert_eq!(applied["observed"]["intent"], Value::Null);
            assert_eq!(applied["receipts"], json!([]));
            for report in [idle, play, applied] {
                assert_eq!(report["run_id"], result["welcome"]["run_id"]);
                assert_eq!(report["verdict"], "pass");
                assert_eq!(report["driver"], "fake");
                assert_eq!(report["targets"], idle["targets"]);
                assert_eq!(
                    report["targets"][0]["window"],
                    result["welcome"]["windows"][0]["id"]
                );
                assert_eq!(report["required"], json!(["semantic-action"]));
            }
            runs.push(result["welcome"]["run_id"].clone());
        }
        assert_ne!(runs[0], runs[1]);
    }
}

#[test]
fn failed_or_unsupported_scenario_stops_dependents_without_breaking_cleanup() {
    let disabled = cli(&["drive", "scenario.list", PLAY], 1);
    assert_eq!(disabled["steps"][0]["verdict"], "unsupported");
    assert_eq!(disabled["steps"][1]["verdict"], "not_run");
    for (step, verdict) in [
        (APPLIED, "fail"),
        (VISUAL, "unsupported"),
        (
            r#"scenario.run={"case":"missing","scenario":"transport"}"#,
            "fail",
        ),
    ] {
        let r = cli(&["drive", "--app-args", "--scenarios", step, PLAY], 1);
        assert_eq!(r["verdict"], "fail");
        assert_eq!(r["steps"][0]["verdict"], verdict);
        assert_eq!(r["steps"][1]["verdict"], "not_run");
        if step == APPLIED {
            let report = &r["steps"][0]["reply"];
            assert_eq!(report["expected"]["phase"], "applied");
            assert_eq!(report["observed"]["phase"], "idle");
        }
        if step == VISUAL {
            assert_eq!(r["steps"][0]["reply"]["verdict"], "unsupported");
            assert_eq!(r["steps"][0]["reply"]["targets"], json!([]));
        }
    }
    let probe = cli(&["drive", r#"observe.screenshot={"window":"last"}"#], 0);
    assert_eq!(probe["steps"][0]["verdict"], "unsupported");
}

#[test]
fn closing_target_invalidates_case_even_if_a_new_window_exists() {
    let r = cli(
        &[
            "drive",
            "--app-args",
            "--scenarios",
            PLAY,
            r#"window.request_close={"window":1}"#,
            r#"fixture.prepare={"name":"windows","params":{"count":1}}"#,
            "observe.windows",
            APPLIED,
        ],
        1,
    );
    assert_ne!(r["steps"][3]["reply"]["windows"][0]["id"], 1);
    assert_eq!(r["steps"][4]["reply"]["verdict"], "fail");
    assert_eq!(
        r["steps"][4]["reply"]["detail"],
        "driver error: initial view is not live"
    );
}

#[test]
fn invalid_scenario_params_never_spawn() {
    for step in [
        "scenario.run",
        r#"scenario.run={"scenario":" ","case":"play"}"#,
        r#"scenario.run={"scenario":"transport","case":"play","input":{}}"#,
        r#"scenario.run={"scenario":"transport","case":1}"#,
        r#"scenario.list={"unknown":true}"#,
    ] {
        cli(&["drive", step, "--dry-run"], 2);
    }
    let plan = cli(&["drive", PLAY, "--dry-run"], 0);
    assert_eq!(plan["steps"][0]["op"], "test.scenario.run");
    assert!(plan.get("welcome").is_none());
}

#[derive(Default)]
struct Counter(usize);
impl TestApp for Counter {
    fn on_event(&mut self, _dev: DriverEvent, _drv: &mut dyn WindowDriver) {}
}

fn entry(case: &'static str) -> ScenarioEntry<Counter> {
    ScenarioEntry {
        scenario: "test",
        case,
        required: &[ScenarioCapability::SemanticAction],
        spec_extras: |_| ScenarioSpecExtras::none(),
        run: |ctx, spec| {
            ctx.0 += 1;
            let mut report = ScenarioReport::new(
                spec.run_id.clone(),
                spec.scenario.clone(),
                spec.case.clone(),
                ScenarioDriver::Fake,
            );
            report.required.clone_from(&spec.required);
            report.capabilities = report.required.clone();
            report.verdict = ScenarioVerdict::Pass;
            match spec.case.as_ref().unwrap().as_str() {
                "wrong" => report.run_id = RunId::from("another"),
                "missing" => report.capabilities.clear(),
                "oversized" => {
                    report.observed = Some(json!("x".repeat(ruviform_ui::ipc::MAX_INTENT_BYTES)));
                }
                "blocked" => report.verdict = ScenarioVerdict::Blocked,
                "not_run" => report.verdict = ScenarioVerdict::NotRun,
                _ => {}
            }
            report
        },
    }
}

fn call(agent: &mut TestAgent, io: &mut HeadlessIo<Counter>, op: &str, params: &Value) -> Value {
    let request = json!({"v":1,"kind":"intent","op":op,"id":"rpc","params":params});
    let events = agent.handle(io, &request.to_string());
    assert!(matches!(events.first(), Some(Event::Result { .. })));
    serde_json::to_value(&events[0]).unwrap()
}

#[test]
fn server_checks_opt_in_auth_identity_and_output_bounds_independent_of_cli() {
    let mut io = HeadlessIo::new(Counter::default());
    let mut agent = TestAgent::new(
        AgentConfig::new(AppMeta {
            name: "consumer".into(),
            version: "1".into(),
            revision: None,
        }),
        Some("token".into()),
    );
    let run = |a: &mut TestAgent, io: &mut HeadlessIo<Counter>, case: &str| {
        call(
            a,
            io,
            ops::SCENARIO_RUN,
            &json!({"scenario":"test","case":case}),
        )
    };
    io.set_scenarios(&[entry("ok")]).unwrap();
    assert_eq!(
        run(&mut agent, &mut io, "ok")["error"]["code"],
        "unauthenticated"
    );
    assert_eq!(
        call(
            &mut agent,
            &mut io,
            ops::HELLO,
            &json!({"run_id":"x","secret":"token"})
        )["ok"],
        true
    );
    assert!(io.set_scenarios(&[entry("ok"), entry("ok")]).is_err());
    assert!(io.set_scenarios(&[entry("")]).is_err());
    assert!(io.set_scenarios(&vec![entry("ok"); 257]).is_err());
    for params in [
        json!({"scenario":"test","case":"ok","args":[]}),
        json!({"scenario":"test","case":"unknown"}),
        json!({"scenario":"other","case":"ok"}),
    ] {
        assert_eq!(
            call(&mut agent, &mut io, ops::SCENARIO_RUN, &params)["error"]["code"],
            codes::INVALID_PARAMS
        );
    }
    assert_eq!(io.app().0, 0);
    assert_eq!(run(&mut agent, &mut io, "ok")["data"]["verdict"], "pass");
    assert_eq!(io.app().0, 1);
    io.set_scenarios(&[
        entry("wrong"),
        entry("missing"),
        entry("oversized"),
        entry("blocked"),
        entry("not_run"),
    ])
    .unwrap();
    for case in ["wrong", "missing"] {
        assert_eq!(
            run(&mut agent, &mut io, case)["error"]["code"],
            codes::SERVICE_ERROR
        );
    }
    assert_eq!(
        run(&mut agent, &mut io, "oversized")["error"]["code"],
        codes::MESSAGE_TOO_LARGE
    );
    for case in ["blocked", "not_run"] {
        assert_eq!(run(&mut agent, &mut io, case)["data"]["verdict"], case);
    }
    io.set_scenarios(&[]).unwrap();
    assert_eq!(
        run(&mut agent, &mut io, "ok")["error"]["code"],
        codes::UNAVAILABLE
    );
}
