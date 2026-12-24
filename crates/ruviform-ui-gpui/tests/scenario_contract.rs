//! Issue #464 consumer-neutral Scenario Contract — GPUI adapter side.
//!
//! Runs the same `ruviform_ui_test::scenario` surface against
//! `GpuiGuiTest` (`GpuiObserver` under the hood, `gpui-test` feature).
//! The parity scenario function is shared with the Fake adapter test —
//! this file proves the same ordinary-Rust scenario executes on both.

use std::collections::BTreeSet;

use ruviform_ui::behavior::{CommandIntent, CommandPhase, ValueInput};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, ControlSpec, Orientation,
    ViewHost, ViewSpec,
};
use ruviform_ui::{Event, WindowSpec};
use ruviform_ui_gpui::{GpuiGuiTest, ViewMount};
use ruviform_ui_test::golden::{BaselineStore, GoldenKey, GoldenVerdict};
use ruviform_ui_test::scenario::visual::VisualGuiTest;
use ruviform_ui_test::{
    RunId, ScenarioCapability, ScenarioDriver, ScenarioError, ScenarioId, ScenarioReport,
    ScenarioVerdict, SemanticGuiTest, TargetQuery, begin, parity_gesture_scenario,
    record_golden_step,
};
use serde_json::json;

fn key(name: &str) -> ComponentKey {
    ComponentKey(name.to_string())
}

fn fader(name: &str) -> ComponentSpec {
    ComponentSpec::Fader(ControlSpec {
        key: key(name),
        control_id: None,
        target: Some(format!("mixer.{name}")),
        descriptor: ruviform_ui::behavior::ValueDescriptor {
            min: 0.0,
            max: 1.0,
            default_value: Some(0.5),
            step: Some(0.05),
            ..ruviform_ui::behavior::ValueDescriptor::ranged(0.0, 1.0)
        },
        orientation: Orientation::Vertical,
        detach_policy: ruviform_ui::behavior::DetachPolicy::Cancel,
        unsupported: false,
        visual: ComponentVisualState::default(),
        a11y: ruviform_ui::view::A11ySpec::default(),
    })
}

fn panel(children: Vec<ComponentSpec>) -> ComponentSpec {
    ComponentSpec::Panel(ruviform_ui::view::PanelSpec {
        key: key("panel"),
        title: None,
        children,
        visual: ComponentVisualState::default(),
        a11y: ruviform_ui::view::A11ySpec::default(),
    })
}

fn fader_view() -> ViewSpec {
    ViewSpec {
        root: panel(vec![fader("fader-ch1"), fader("fader-ch2")]),
    }
}

/// Adapter with the shared fader view mounted in one window, settled
/// once so the window opens and the view renders.
fn mounted() -> (GpuiGuiTest, ruviform_ui_test::ScenarioTarget) {
    let mut gui = GpuiGuiTest::new();
    let target = mount_faders(&mut gui, 464, 1);
    (gui, target)
}

fn mount_faders(gui: &mut GpuiGuiTest, id: u64, epoch: u64) -> ruviform_ui_test::ScenarioTarget {
    let view = ViewInstanceId::new(id).expect("nonzero");
    let mut host = ViewHost::new(view, AttachEpoch::new(epoch));
    host.mount(fader_view()).expect("mount");
    host.drain_events();
    let window = gui
        .observer_mut()
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .expect("create_view_window");
    gui.settle().expect("settle mount");
    gui.resolve_target(&TargetQuery::new(window, view))
        .expect("resolve")
}

#[test]
fn gpui_parity_gesture_mints_intents_and_commits_value() {
    let (mut gui, target) = mounted();
    let k = key("fader-ch1");

    let (intents, snapshot) =
        parity_gesture_scenario(&mut gui, &target, &k, "g1", ValueInput::Plain(0.8))
            .expect("parity scenario");

    let kinds: Vec<&'static str> = intents
        .iter()
        .map(|m| match m.intent {
            CommandIntent::Begin { .. } => "begin",
            CommandIntent::Preview { .. } => "preview",
            CommandIntent::Commit { .. } => "commit",
            CommandIntent::Cancel { .. } => "cancel",
            CommandIntent::Action { .. } => "action",
            _ => "other",
        })
        .collect();
    assert!(kinds.contains(&"begin"), "kinds: {kinds:?}");
    assert!(kinds.contains(&"commit"), "kinds: {kinds:?}");
    assert!(snapshot.mounted);
    assert_eq!(
        snapshot.committed.map(|v| v.normalized),
        Some(0.8),
        "commit promotes the previewed value"
    );
}

#[test]
fn gpui_stale_generation_and_unknown_component_are_explicit() {
    let (mut gui, target) = mounted();
    let k = key("fader-ch1");

    // Detach bumps the host generation → pinned target goes stale.
    gui.detach_view(target.window, "test").expect("detach");

    let err = gui
        .dispatch_input(&target, &k, begin("g-stale"))
        .expect_err("stale generation must fail");
    assert!(
        matches!(err, ScenarioError::StaleGeneration { .. }),
        "expected StaleGeneration, got {err:?}"
    );

    let target = gui
        .resolve_target(&TargetQuery::new(target.window, target.view))
        .expect("re-resolve");
    let err = gui
        .observe(&target, &key("nope"))
        .expect_err("unmounted component must fail");
    assert!(matches!(err, ScenarioError::UnknownComponent { .. }));

    let err = gui
        .resolve_target(&TargetQuery::new(
            target.window,
            ViewInstanceId::new(999).unwrap(),
        ))
        .expect_err("missing view must fail");
    assert!(matches!(err, ScenarioError::NoSuchView { .. }));
}

#[test]
fn gpui_capability_preflight_distinguishes_simulation_from_os_and_pixels() {
    let (gui, _target) = mounted();
    assert_eq!(gui.driver(), ScenarioDriver::GpuiSimulated);
    assert_eq!(
        gui.capabilities(),
        BTreeSet::from([
            ScenarioCapability::SemanticAction,
            ScenarioCapability::SemanticTextEntry,
            ScenarioCapability::MultiWindow,
            ScenarioCapability::SimulatedPointerOrKeyboard,
        ])
    );
    gui.require_capabilities(&BTreeSet::from([
        ScenarioCapability::SimulatedPointerOrKeyboard,
    ]))
    .expect("GPUI provides measured toolkit events");
    for unsupported in [
        ScenarioCapability::VisualCapture,
        ScenarioCapability::RealOsPointerOrKeyboard,
    ] {
        let err = gui
            .require_capabilities(&BTreeSet::from([unsupported]))
            .expect_err("mock GPUI backend provides neither pixels nor OS events");
        assert!(matches!(err, ScenarioError::Unsupported { .. }));
    }
}

// ---------------------------------------------------------------------
// Issue #314 slice 2 — visual/golden step on the GPUI adapter
// (parity with the Fake adapter's `visual_*` tests)
// ---------------------------------------------------------------------

fn golden_key() -> GoldenKey {
    GoldenKey {
        story_id: "scenario-fader".to_string(),
        theme: "test-dark".to_string(),
        state: "idle".to_string(),
        driver_class: "gpui-test".to_string(),
        os_class: "test-os".to_string(),
        gpu_class: None,
        scale_factor: 1.0,
        font_class: None,
        revision: "test-rev".to_string(),
    }
}

fn golden_store() -> (std::path::PathBuf, BaselineStore) {
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-scenario-golden-gpui-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    (dir.clone(), BaselineStore::new(dir))
}

#[test]
fn gpui_visual_golden_check_returns_unsupported_report_not_pass() {
    let (mut gui, target) = mounted();
    let (_dir, store) = golden_store();

    let comparison = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect("golden_check returns a report, not an error");

    // Same verdict vocabulary as the Fake adapter — `unsupported`,
    // never `pass`/`fail` without a measured pixel comparison.
    assert_eq!(comparison.report.verdict, GoldenVerdict::Unsupported);
    assert_ne!(comparison.report.reason, "");
    assert!(comparison.report.stats.is_none());
    assert!(comparison.diff_image.is_none());
    assert_eq!(
        ScenarioVerdict::from(comparison.report.verdict),
        ScenarioVerdict::Unsupported
    );
    // `GpuiObserver::drawn()` is a draw plan, not a screenshot — the
    // adapter must not have produced pixels for it.
    assert!(
        !gui.capabilities()
            .contains(&ScenarioCapability::VisualCapture),
        "gpui-test must not claim VisualCapture without a capture backend"
    );
}

#[test]
fn gpui_visual_golden_check_stale_target_is_contract_error() {
    let (mut gui, target) = mounted();
    let (_dir, store) = golden_store();

    gui.detach_view(target.window, "test").expect("detach");
    let err = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect_err("stale generation must fail before any capture claim");
    assert!(
        matches!(err, ScenarioError::StaleGeneration { .. }),
        "expected StaleGeneration, got {err:?}"
    );
}

#[test]
fn gpui_visual_record_golden_step_matches_fake_evidence_shape() {
    let (mut gui, target) = mounted();
    let (_dir, store) = golden_store();

    let mut report = ScenarioReport::new(
        RunId::new("run-visual-gpui"),
        ScenarioId::new("scenario-visual"),
        None,
        gui.driver(),
    );
    report.required.insert(ScenarioCapability::VisualCapture);
    report.capabilities = gui.capabilities();

    let comparison = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect("golden_check");
    record_golden_step(&mut report, &comparison);

    // Identical evidence/observed shape to the Fake adapter's
    // `visual_record_golden_step_writes_scenario_report`.
    assert_eq!(
        report.evidence,
        vec![format!("golden:{}", comparison.report.key.canonical())]
    );
    let observed = report.observed.as_ref().expect("observed recorded");
    assert_eq!(observed["golden"]["verdict"], "unsupported");
    assert_eq!(report.driver, ScenarioDriver::GpuiSimulated);
}

#[test]
fn gpui_post_event_routes_receipt_and_projection() {
    let (mut gui, target) = mounted();
    let k = key("fader-ch1");

    let (intents, _snapshot) =
        parity_gesture_scenario(&mut gui, &target, &k, "g2", ValueInput::Plain(0.7))
            .expect("parity scenario");
    let commit = intents
        .iter()
        .find(|m| matches!(m.intent, CommandIntent::Commit { .. }))
        .expect("commit intent");
    let control_id = match &commit.intent {
        CommandIntent::Commit { control_id, .. } => control_id.clone(),
        _ => unreachable!(),
    };

    gui.post_event(
        &target,
        &Event::result_ok(
            commit.command_id.clone(),
            json!({"status": "applied", "revision": 1}),
        ),
    )
    .expect("post receipt");
    gui.settle().expect("settle receipt");
    let snapshot = gui.observe(&target, &k).expect("observe");
    assert_eq!(snapshot.phase, CommandPhase::Applied);

    gui.post_event(
        &target,
        &Event::Notify {
            seq: 1,
            data: json!({
                "control_id": control_id,
                "revision": 2,
                "value": {"normalized": 0.25},
            }),
        },
    )
    .expect("post projection");
    gui.settle().expect("settle projection");
    let snapshot = gui.observe(&target, &k).expect("observe");
    assert!(snapshot.observed.is_some(), "projection observed");
    assert_eq!(snapshot.phase, CommandPhase::Observed);
}

fn pending_commit(
    gui: &mut GpuiGuiTest,
    target: &ruviform_ui_test::ScenarioTarget,
    gesture: &str,
) -> (Event, String) {
    let (intents, snapshot) = parity_gesture_scenario(
        gui,
        target,
        &key("fader-ch1"),
        gesture,
        ValueInput::Plain(0.7),
    )
    .expect("real mounted gesture");
    assert_eq!(snapshot.phase, CommandPhase::Pending);
    let commit = intents
        .iter()
        .find(|m| matches!(m.intent, CommandIntent::Commit { .. }))
        .expect("commit intent");
    let CommandIntent::Commit { control_id, .. } = &commit.intent else {
        unreachable!()
    };
    (
        Event::result_ok(
            commit.command_id.clone(),
            json!({"status": "applied", "revision": 1}),
        ),
        control_id.clone(),
    )
}

fn post_burst(gui: &mut GpuiGuiTest, target: &ruviform_ui_test::ScenarioTarget, first: &Event) {
    gui.post_event(target, first).unwrap();
    // No settle or render between these posts. Unknown controls are
    // deliberately unrouted, but must not evict an earlier receipt.
    for seq in 1..=48 {
        gui.post_event(
            target,
            &Event::Notify {
                seq,
                data: json!({
                    "control_id": "unrelated-telemetry",
                    "revision": seq,
                    "value": {"normalized": 0.1},
                }),
            },
        )
        .unwrap();
    }
}

fn projection(control_id: &str, revision: u64, normalized: f64) -> Event {
    Event::Notify {
        seq: revision,
        data: json!({
            "control_id": control_id,
            "revision": revision,
            "value": {"normalized": normalized},
        }),
    }
}

#[test]
fn gpui_ready_event_burst_preserves_receipts_and_projection_order_between_windows() {
    let (mut gui, first) = mounted();
    let second = mount_faders(&mut gui, 465, 2);
    let control = key("fader-ch1");
    let (receipt_a, id_a) = pending_commit(&mut gui, &first, "burst-a");
    let (receipt_b, id_b) = pending_commit(&mut gui, &second, "burst-b");

    // No projection can manufacture the receipt's Applied state.
    post_burst(&mut gui, &first, &receipt_a);
    // A receipt from a different host (same component key) must not
    // settle the second host's pending command.
    post_burst(&mut gui, &second, &receipt_a);
    gui.settle().unwrap();
    let a = gui.observe(&first, &control).unwrap();
    assert_eq!(a.phase, CommandPhase::Applied, "first ready receipt lost");
    assert!(a.observed.is_none());
    assert_eq!(
        gui.observe(&second, &control).unwrap().phase,
        CommandPhase::Pending
    );

    // Applied precedes the projection in a single turn. The binding
    // retires a terminal head on projection; reversed delivery would
    // leave phase Applied instead of Observed.
    post_burst(&mut gui, &second, &receipt_b);
    gui.post_event(&second, &projection(&id_b, 2, 0.25))
        .unwrap();
    gui.post_event(&second, &projection(&id_b, 1, 0.95))
        .unwrap();
    gui.settle().unwrap();
    let b = gui.observe(&second, &control).unwrap();
    assert_eq!(b.phase, CommandPhase::Observed);
    assert_eq!(b.observed.unwrap().value, json!({"normalized": 0.25}));
    assert_eq!(
        gui.observe(&first, &control).unwrap().phase,
        CommandPhase::Applied
    );

    // A normal projection to the first host remains independently
    // routable; retirement of one window must not touch the other.
    gui.post_event(&first, &projection(&id_a, 2, 0.75)).unwrap();
    gui.settle().unwrap();
    assert_eq!(
        gui.observe(&first, &control).unwrap().phase,
        CommandPhase::Observed
    );
    let driver = gui.observer_mut().driver_mut();
    ruviform_ui::WindowDriver::destroy_window(driver, first.window).unwrap();
    ruviform_ui::WindowDriver::post_event(driver, first.window, &receipt_b);
    gui.settle().unwrap();
    assert!(gui.observe(&first, &control).is_err());
    let b = gui.observe(&second, &control).unwrap();
    assert_eq!(b.phase, CommandPhase::Observed);
    assert_eq!(b.observed.unwrap().value, json!({"normalized": 0.25}));
}

#[path = "../../ruviform-ui-test/tests/support/submit_text.rs"]
mod text_fixture;

#[test]
fn submit_text_reject_does_not_replace_pending() {
    let view = ViewInstanceId::new(1324).unwrap();
    let mut gui = GpuiGuiTest::new();
    let mut host = ViewHost::new(view, AttachEpoch::new(1));
    host.mount(text_fixture::spec()).unwrap();
    host.drain_events();
    let window = gui
        .observer_mut()
        .driver_mut()
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    gui.settle().unwrap();
    let target = gui.resolve_target(&TargetQuery::new(window, view)).unwrap();
    text_fixture::exercise(&mut gui, &target);
}

#[path = "../../ruviform-ui-test/tests/support/transport.rs"]
mod transport;

#[test]
fn transport_structure_and_semantic_command_are_reproducible() {
    let run = |reject| {
        let view = ViewInstanceId::new(7).unwrap();
        let mut gui = GpuiGuiTest::new();
        let mut host = ViewHost::new(view, AttachEpoch::new(1));
        host.mount(transport::spec()).unwrap();
        host.drain_events();
        let spec = WindowSpec {
            logical_size: ruviform_ui::LogicalSize::new(320, 200),
            ..WindowSpec::default()
        };
        let w = gui
            .observer_mut()
            .driver_mut()
            .create_view_window(&spec, ViewMount { host, theme: None })
            .unwrap();
        gui.settle().unwrap();
        let q = TargetQuery::new(w, view);
        let old = gui.resolve_target(&q).unwrap();
        let trace = transport::exercise(&mut gui, &q, reject);
        gui.observer().detach_view(w, "transfer").unwrap();
        assert!(matches!(
            gui.invoke(&old, &key("transport_play")),
            Err(ScenarioError::StaleGeneration { .. })
        ));
        gui.settle().unwrap();
        assert_eq!(gui.drain_intents().len(), 0);
        trace
    };
    for reject in [false, true] {
        assert_eq!(run(reject), run(reject));
    }
}

#[test]
fn component_pin_refuses_another_mounted_fader() {
    let (mut gui, target) = mounted();
    let ch1 = key("fader-ch1");
    let ch2 = key("fader-ch2");
    let pinned = gui
        .resolve_target(&TargetQuery::new(target.window, target.view).component(ch1.clone()))
        .expect("resolve first fader");
    let observed = gui.observe(&pinned, &ch2);
    let dispatch = gui.dispatch_input(&pinned, &ch2, begin("wrong-target"));
    gui.settle().expect("settle");
    let expected = ScenarioError::WrongComponent {
        expected: ch1.clone(),
        got: ch2.clone(),
    };
    assert_eq!(observed.unwrap_err(), expected);
    assert_eq!(dispatch.unwrap_err(), expected);
    assert_eq!(
        gui.perform(
            &pinned,
            ruviform_ui_test::GuiAction::Invoke { key: ch2.clone() }
        ),
        Err(expected)
    );
    assert_eq!(gui.drain_intents().len(), 0);
    let mut old = pinned.clone();
    old.generation += 1;
    assert!(matches!(
        gui.observe(&old, &ch2),
        Err(ScenarioError::StaleGeneration { .. })
    ));
    gui.dispatch_input(&pinned, &ch1, begin("right-target"))
        .expect("pinned key still accepted");
    gui.settle().expect("settle accepted action");
    // View-scoped queries intentionally retain access to both components.
    assert!(gui.observe(&target, &ch1).expect("first").mounted);
    assert!(gui.observe(&target, &ch2).expect("second").mounted);
}

#[path = "../../ruviform-ui-test/tests/support/structure.rs"]
mod structure;

#[test]
fn gpui_visible_semantic_tree_agrees_with_fake_on_tab_switch() {
    let view = ViewInstanceId::new(1637).unwrap();
    let mut fake = ruviform_ui_test::FakeGuiTest::new();
    let fake_window = fake.open_window();
    fake.mount_view(fake_window, view, structure::spec())
        .unwrap();
    let expected = structure::check(&mut fake, fake_window, view);
    for _ in 0..2 {
        let mut gui = GpuiGuiTest::new();
        let mut host = ViewHost::new(view, AttachEpoch::new(1));
        host.mount(structure::spec()).unwrap();
        host.drain_events();
        let window = gui
            .observer_mut()
            .driver_mut()
            .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
            .unwrap();
        gui.settle().unwrap();
        assert_eq!(structure::check(&mut gui, window, view), expected);
    }
}
