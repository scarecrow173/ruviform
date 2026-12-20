//! Issue #464 consumer-neutral Scenario Contract — Fake adapter side.
//!
//! Exercises `ruviform_ui_test::scenario` against `FakeGuiTest`: the
//! same `SemanticGuiTest` surface the GPUI adapter implements under
//! `gpui-test`. Covers target resolution, stale epoch/generation
//! errors, capability pre-flight, intent drain, and receipt/projection
//! delivery through `ViewHost::deliver_event`.

use std::collections::BTreeSet;

use ruviform_ui::behavior::{CommandIntent, CommandPhase, InteractionEvent, ValueInput};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    AttachEpoch, ComponentKey, ComponentSpec, ComponentVisualState, ControlSpec, Orientation,
    ViewEvent, ViewSpec,
};
use ruviform_ui::{Event, WindowId};
use ruviform_ui_test::driver_lab;
use ruviform_ui_test::golden::{BaselineStore, GoldenKey, GoldenVerdict};
use ruviform_ui_test::lab_story::{self, StoryFixture};
use ruviform_ui_test::{
    FakeGuiTest, RunId, ScenarioCapability, ScenarioDriver, ScenarioError, ScenarioId,
    ScenarioOutcome, ScenarioReport, ScenarioSpec, ScenarioTarget, ScenarioVerdict,
    SemanticGuiTest, TargetQuery, VisualGuiTest, begin, cancel, parity_gesture_scenario,
    record_golden_outcome, record_golden_step, run_scenario,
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

/// Mounted adapter + resolved target for the shared fader view.
fn mounted() -> (FakeGuiTest, WindowId, ViewInstanceId, ScenarioTarget) {
    let mut gui = FakeGuiTest::new();
    let window = gui.open_window();
    let view = ViewInstanceId::new(464).expect("nonzero");
    gui.mount_view(window, view, fader_view()).expect("mount");
    let target = gui
        .resolve_target(&TargetQuery::new(window, view))
        .expect("resolve");
    (gui, window, view, target)
}

#[test]
fn fake_parity_gesture_mints_intents_and_commits_value() {
    let (mut gui, _window, _view, target) = mounted();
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
fn fake_event_and_intent_drains_are_independent_in_either_order() {
    for events_first in [true, false] {
        let (mut gui, _, _, target) = mounted();
        let k = key("fader-ch1");
        gui.dispatch_input(&target, &k, begin("g1")).expect("begin");
        gui.dispatch_input(&target, &k, cancel("g1"))
            .expect("cancel");

        let (events, intents) = if events_first {
            let events = gui.drain_view_events();
            assert!(gui.drain_view_events().is_empty());
            (events, gui.drain_intents())
        } else {
            let intents = gui.drain_intents();
            assert_eq!(gui.drain_intents(), []);
            (gui.drain_view_events(), intents)
        };

        assert_eq!(intents.len(), 2, "events_first={events_first}");
        assert!(matches!(intents[0].intent, CommandIntent::Begin { .. }));
        assert!(matches!(intents[1].intent, CommandIntent::Cancel { .. }));
        assert!(matches!(events.first(), Some(ViewEvent::Op(_))));
        assert!(
            events
                .iter()
                .all(|e| !matches!(e, ViewEvent::Intent { .. }))
        );
        let gestures: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ViewEvent::Gesture { key, event } => Some((key, event)),
                _ => None,
            })
            .collect();
        assert!(matches!(gestures.as_slice(), [
            (first, InteractionEvent::Begin { .. }),
            (last, InteractionEvent::Cancel { .. })
        ] if *first == &k && *last == &k));
        assert_eq!(gui.drain_intents(), []);
        assert!(gui.drain_view_events().is_empty());
    }
}

#[test]
fn stale_generation_and_epoch_are_explicit_errors() {
    let (mut gui, window, view, target) = mounted();
    let k = key("fader-ch1");

    // Generation bump: detach advances generation → pinned target stale.
    gui.detach_view(window, view, "test").expect("detach");
    let err = gui
        .dispatch_input(&target, &k, begin("g-stale"))
        .expect_err("stale generation must fail");
    assert!(
        matches!(err, ScenarioError::StaleGeneration { .. }),
        "expected StaleGeneration, got {err:?}"
    );

    // Epoch bump: remounting the same view id mints a new attach epoch.
    gui.mount_view(window, view, fader_view()).expect("remount");
    let err = gui.observe(&target, &k).expect_err("stale epoch must fail");
    assert!(
        matches!(err, ScenarioError::StaleEpoch { .. }),
        "expected StaleEpoch, got {err:?}"
    );
}

#[test]
fn resolve_target_honours_query_pins() {
    let (mut gui, window, view, target) = mounted();

    let err = gui
        .resolve_target(
            &TargetQuery::new(window, view)
                .attach_epoch(AttachEpoch::new(999))
                .generation(target.generation),
        )
        .expect_err("wrong epoch pin must fail");
    assert!(matches!(err, ScenarioError::StaleEpoch { .. }));

    let err = gui
        .resolve_target(&TargetQuery::new(window, view).generation(target.generation + 1))
        .expect_err("wrong generation pin must fail");
    assert!(matches!(err, ScenarioError::StaleGeneration { .. }));
}

#[test]
fn unknown_window_view_and_component_are_explicit() {
    let (mut gui, window, view, _target) = mounted();

    let err = gui
        .resolve_target(&TargetQuery::new(window, ViewInstanceId::new(999).unwrap()))
        .expect_err("missing view must fail");
    assert!(matches!(err, ScenarioError::NoSuchView { .. }));

    let err = gui
        .resolve_target(&TargetQuery::new(WindowId::new(999).unwrap(), view))
        .expect_err("missing window must fail");
    assert!(matches!(err, ScenarioError::NoSuchWindow { .. }));

    let target = gui
        .resolve_target(&TargetQuery::new(window, view).component(key("nope")))
        .expect_err("unmounted component must fail");
    assert!(matches!(target, ScenarioError::UnknownComponent { .. }));

    let target = gui
        .resolve_target(&TargetQuery::new(window, view))
        .expect("resolve");
    let err = gui
        .observe(&target, &key("nope"))
        .expect_err("observe of unmounted key must fail");
    assert!(matches!(err, ScenarioError::UnknownComponent { .. }));
}

#[test]
fn capability_preflight_rejects_unsupported_levels() {
    let (gui, _window, _view, _target) = mounted();

    assert_eq!(
        gui.capabilities(),
        BTreeSet::from([
            ScenarioCapability::SemanticAction,
            ScenarioCapability::SemanticTextEntry,
            ScenarioCapability::MultiWindow,
        ])
    );
    assert_eq!(gui.driver(), ScenarioDriver::Fake);

    gui.require_capabilities(&BTreeSet::from([ScenarioCapability::SemanticAction]))
        .expect("semantic action is supported");

    let err = gui
        .require_capabilities(&BTreeSet::from([
            ScenarioCapability::SemanticAction,
            ScenarioCapability::SimulatedPointerOrKeyboard,
        ]))
        .expect_err("simulated pointer is not a fake capability");
    assert!(matches!(
        err,
        ScenarioError::Unsupported {
            capability: ScenarioCapability::SimulatedPointerOrKeyboard
        }
    ));
}

#[test]
fn post_event_routes_receipt_and_projection_to_binding() {
    let (mut gui, _window, _view, target) = mounted();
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

    // Receipt for the minted command id settles the binding phase.
    gui.post_event(
        &target,
        &Event::result_ok(
            commit.command_id.clone(),
            json!({"status": "applied", "revision": 1}),
        ),
    )
    .expect("post receipt");
    gui.settle().expect("settle");
    let snapshot = gui.observe(&target, &k).expect("observe");
    assert_eq!(snapshot.phase, CommandPhase::Applied);

    // Authoritative projection lands through the same deliver_event path.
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
    gui.settle().expect("settle");
    let snapshot = gui.observe(&target, &k).expect("observe");
    assert!(snapshot.observed.is_some(), "projection observed");
    assert_eq!(snapshot.phase, CommandPhase::Observed);
}

#[test]
fn cancel_and_set_helpers_are_plain_control_inputs() {
    let (mut gui, _window, _view, target) = mounted();
    let k = key("fader-ch1");

    gui.dispatch_input(&target, &k, begin("g3")).expect("begin");
    gui.dispatch_input(&target, &k, cancel("g3"))
        .expect("cancel");
    gui.settle().expect("settle");
    let snapshot = gui.observe(&target, &k).expect("observe");
    assert_eq!(snapshot.phase, CommandPhase::Idle);

    // Report skeleton keeps the evidence level honest.
    let report = ScenarioReport::new(
        RunId::new("run-1"),
        ScenarioId::new("scenario-parity"),
        None,
        gui.driver(),
    );
    assert_eq!(report.verdict, ScenarioVerdict::NotRun);
    assert_eq!(report.driver, ScenarioDriver::Fake);
}

// ---------------------------------------------------------------------
// Issue #314 slice 2 — visual/golden step on the Fake adapter
// ---------------------------------------------------------------------

fn golden_key() -> GoldenKey {
    GoldenKey {
        story_id: "scenario-fader".to_string(),
        theme: "test-dark".to_string(),
        state: "idle".to_string(),
        driver_class: "fake".to_string(),
        os_class: "test-os".to_string(),
        gpu_class: None,
        scale_factor: 1.0,
        font_class: None,
        revision: "test-rev".to_string(),
    }
}

fn golden_store() -> (std::path::PathBuf, BaselineStore) {
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-scenario-golden-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    (dir.clone(), BaselineStore::new(dir))
}

#[test]
fn visual_capability_is_not_claimed_and_preflight_rejects() {
    let (gui, _window, _view, _target) = mounted();
    assert!(
        !gui.capabilities()
            .contains(&ScenarioCapability::VisualCapture),
        "fake must not claim VisualCapture without a capture backend"
    );
    let err = gui
        .require_capabilities(&BTreeSet::from([ScenarioCapability::VisualCapture]))
        .expect_err("visual capture is not a fake capability");
    assert!(matches!(
        err,
        ScenarioError::Unsupported {
            capability: ScenarioCapability::VisualCapture
        }
    ));
}

#[test]
fn visual_golden_check_returns_unsupported_report_not_pass() {
    let (mut gui, _window, _view, target) = mounted();
    let (_dir, store) = golden_store();

    let comparison = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect("golden_check returns a report, not an error");

    assert_eq!(comparison.report.verdict, GoldenVerdict::Unsupported);
    assert_ne!(comparison.report.reason, "");
    assert!(comparison.report.stats.is_none());
    assert!(comparison.diff_image.is_none());
    // The report folds into the scenario vocabulary without upgrade.
    assert_eq!(
        ScenarioVerdict::from(comparison.report.verdict),
        ScenarioVerdict::Unsupported
    );
}

#[test]
fn visual_golden_check_stale_target_is_contract_error() {
    let (mut gui, window, view, target) = mounted();
    let (_dir, store) = golden_store();

    gui.detach_view(window, view, "test").expect("detach");
    let err = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect_err("stale generation must fail before any capture claim");
    assert!(
        matches!(err, ScenarioError::StaleGeneration { .. }),
        "expected StaleGeneration, got {err:?}"
    );
}

#[test]
fn visual_record_golden_step_writes_scenario_report() {
    let (mut gui, _window, _view, target) = mounted();
    let (_dir, store) = golden_store();

    let mut report = ScenarioReport::new(
        RunId::new("run-visual"),
        ScenarioId::new("scenario-visual"),
        None,
        gui.driver(),
    );
    report.required.insert(ScenarioCapability::VisualCapture);
    report.capabilities = gui.capabilities();
    report.verdict = ScenarioVerdict::Unsupported;

    let comparison = gui
        .golden_check(&target, &golden_key(), None, &store)
        .expect("golden_check");
    record_golden_step(&mut report, &comparison);

    assert_eq!(
        report.evidence,
        vec![format!("golden:{}", comparison.report.key.canonical())]
    );
    let observed = report.observed.as_ref().expect("observed recorded");
    assert_eq!(observed["golden"]["verdict"], "unsupported");
    // The lane vocabulary keeps `blocked` = `not_run` + reason.
    assert_eq!(ScenarioVerdict::Blocked.lane_status(), "not_run");
    assert_eq!(ScenarioVerdict::Unsupported.lane_status(), "unsupported");
}

/// Issue #314 slice 5 — `run_scenario` body composition: a golden
/// step inside the body folds into `ScenarioOutcome` via
/// `record_golden_outcome`, and the Fake adapter's measured
/// `Unsupported` lands on the report without being upgraded.
#[test]
fn run_scenario_body_golden_step_records_unsupported_outcome() {
    let (mut gui, _window, _view, target) = mounted();
    let (_dir, store) = golden_store();
    let spec = ScenarioSpec::new(
        RunId::new("run-golden-scenario"),
        ScenarioId::new("scenario-golden"),
    );

    let report = run_scenario(&mut gui, &spec, |gui| {
        let comparison = gui.golden_check(&target, &golden_key(), None, &store)?;
        // The consumer maps the golden verdict into its own outcome
        // verdict; record_golden_outcome only folds evidence.
        let mut outcome = ScenarioOutcome::new(ScenarioVerdict::from(comparison.report.verdict));
        outcome
            .observed
            .get_or_insert_with(|| json!({"semantic": {"ok": true}}));
        record_golden_outcome(&mut outcome, &comparison);
        Ok(outcome)
    });

    assert_eq!(report.verdict, ScenarioVerdict::Unsupported);
    assert_eq!(
        report.evidence,
        vec![format!("golden:{}", golden_key().canonical())]
    );
    let observed = report.observed.as_ref().expect("observed recorded");
    assert_eq!(observed["semantic"]["ok"], true);
    assert_eq!(observed["golden"]["verdict"], "unsupported");
    assert!(
        observed["golden"]["reason"]
            .as_str()
            .is_some_and(|r| !r.is_empty()),
        "unsupported reason must be recorded: {observed}"
    );
}

#[test]
fn multi_window_targets_resolve_independently() {
    let mut gui = FakeGuiTest::new();
    let w1 = gui.open_window();
    let w2 = gui.open_window();
    let v1 = ViewInstanceId::new(1).unwrap();
    let v2 = ViewInstanceId::new(2).unwrap();
    gui.mount_view(w1, v1, fader_view()).expect("mount w1");
    gui.mount_view(w2, v2, fader_view()).expect("mount w2");

    let t1 = gui
        .resolve_target(&TargetQuery::new(w1, v1))
        .expect("resolve w1");
    let t2 = gui
        .resolve_target(&TargetQuery::new(w2, v2))
        .expect("resolve w2");
    assert_ne!(t1.attach_epoch, t2.attach_epoch);

    gui.dispatch_input(&t2, &key("fader-ch1"), begin("g4"))
        .expect("dispatch w2");
    gui.settle().expect("settle");
    // Every minted intent belongs to w2's view namespace — w1 minted none.
    let intents = gui.drain_intents();
    assert!(!intents.is_empty(), "w2 gesture minted intents");
    assert!(
        intents.iter().all(|m| m.command_id.contains("view-2:")),
        "intents: {:?}",
        intents.iter().map(|m| &m.command_id).collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------
// Issue #426 — shared lab story walk on the Fake adapter
// ---------------------------------------------------------------------

/// Adapter with the story fixture's canonical spec mounted and a
/// resolved target — the same mount the GPUI adapter performs through
/// `create_view_window`.
fn story_mounted(
    fixture: &StoryFixture,
) -> (FakeGuiTest, WindowId, ViewInstanceId, ScenarioTarget) {
    let mut gui = FakeGuiTest::new();
    let window = gui.open_window();
    let view = ViewInstanceId::new(426).expect("nonzero");
    gui.mount_view(window, view, fixture.spec.clone())
        .expect("mount story spec");
    let target = gui
        .resolve_target(&TargetQuery::new(window, view))
        .expect("resolve");
    (gui, window, view, target)
}

/// Runs the shared [`lab_story::lab_story_walk`] on the Fake adapter —
/// the trace must equal `expected_lab_story_trace()`, the same oracle
/// the GPUI-simulated layer asserts.
fn assert_fake_story_oracle(fixture: &StoryFixture) {
    let (mut gui, window, view, target) = story_mounted(fixture);
    let walk_key = fixture.walk_key.clone();
    let teardown = fixture.teardown_spec.clone();
    let trace = lab_story::lab_story_walk(&mut gui, &target, &walk_key, move |gui| {
        gui.update_view(window, view, teardown)
    })
    .expect("story walk");
    assert_eq!(
        trace,
        lab_story::expected_lab_story_trace(),
        "{} story trace diverged from the shared oracle",
        fixture.story_id,
    );
    driver_lab::emit_evidence(
        fixture.story_id,
        "fake",
        "pass",
        "pass",
        "cargo-test:ruviform-ui-test/scenario_contract",
        "shared SemanticGuiTest story oracle (7 states) via FakeGuiTest",
    );
}

#[test]
fn lab_story_sv_fader_dock_fake_matches_shared_oracle() {
    assert_fake_story_oracle(&lab_story::sv_fader_dock_fixture());
}

#[test]
fn lab_story_al_waveform_seek_fake_matches_shared_oracle() {
    assert_fake_story_oracle(&lab_story::al_waveform_seek_fixture());
}

/// Story-keyed golden check on the Fake adapter: `golden_check`
/// honestly reports `Unsupported` (no pixel pipeline) and
/// `record_golden_step` still lands the story `GoldenKey` in the
/// scenario evidence — the #314 link shape every layer shares.
#[test]
fn lab_story_golden_check_records_story_key_as_unsupported() {
    for fixture in [
        lab_story::sv_fader_dock_fixture(),
        lab_story::al_waveform_seek_fixture(),
    ] {
        let (mut gui, _window, _view, target) = story_mounted(&fixture);
        let (_dir, store) = golden_store();
        let key = GoldenKey {
            story_id: fixture.story_id.to_string(),
            theme: fixture.theme.to_string(),
            state: "idle".to_string(),
            driver_class: "fake".to_string(),
            os_class: "test-os".to_string(),
            gpu_class: None,
            scale_factor: 1.0,
            font_class: None,
            revision: "test-rev".to_string(),
        };
        let mut report = ScenarioReport::new(
            RunId::new(format!("run-{}", fixture.story_id)),
            ScenarioId::new("lab-story-golden"),
            None,
            gui.driver(),
        );
        let comparison = gui
            .golden_check(&target, &key, None, &store)
            .expect("golden_check returns a report, not an error");
        assert_eq!(comparison.report.verdict, GoldenVerdict::Unsupported);
        assert_ne!(comparison.report.reason, "");
        record_golden_step(&mut report, &comparison);
        assert_eq!(report.evidence.len(), 1);
        let evidence = &report.evidence[0];
        assert!(evidence.contains(fixture.story_id), "{evidence}");
        assert!(evidence.contains(fixture.theme), "{evidence}");
        assert!(evidence.contains("/idle/"), "{evidence}");
    }
}

/// Issue #631 plugin-dock contract pieces: the declarative
/// `NativeSlot` view spec mounts and resolves on the Fake adapter,
/// `plugin_dock_spec` declares the `NativePluginDock` +
/// `VisualCapture` requirement set, and `PluginArtifactEvidence`
/// serializes the binary identity a case ran against.
#[test]
fn plugin_dock_spec_declares_native_slot_and_required_capabilities() {
    use ruviform_ui_test::{
        PLUGIN_DOCK_SCENARIO, PLUGIN_DOCK_SLOT_KEY, PluginArtifactEvidence, plugin_dock_spec,
        plugin_dock_view_spec,
    };

    // The view spec mounts and its NativeSlot component resolves —
    // semantic conformance only, not dock evidence.
    let mut gui = FakeGuiTest::new();
    let window = gui.open_window();
    let view = ViewInstanceId::new(631).expect("nonzero");
    gui.mount_view(window, view, plugin_dock_view_spec())
        .expect("plugin-dock view mounts");
    let mut query = TargetQuery::new(window, view);
    query.component = Some(key(PLUGIN_DOCK_SLOT_KEY));
    let target = gui.resolve_target(&query).expect("slot resolves");
    let snapshot = gui.observe(&target, &key(PLUGIN_DOCK_SLOT_KEY));
    assert!(snapshot.is_ok(), "slot component is observable");

    // The scenario spec requires the two evidence levels a real dock
    // needs and records artifact identity under environment.
    let artifact = PluginArtifactEvidence {
        path: "target/debug/deps/libtest.dll".to_string(),
        sha256: "ab".repeat(32),
        plugin_id: "pid".to_string(),
        name: "test_gain".to_string(),
        vendor: "Ruviform Test".to_string(),
        version: "0.0.0".to_string(),
    };
    let spec = plugin_dock_spec(
        RunId::new("run-631"),
        ruviform_ui_test::CaseId::new("dock-pixels"),
        Some(&artifact),
    );
    assert_eq!(spec.scenario.as_str(), PLUGIN_DOCK_SCENARIO);
    assert_eq!(
        spec.case.as_ref().map(ruviform_ui_test::CaseId::as_str),
        Some("dock-pixels")
    );
    assert!(
        spec.required
            .contains(&ScenarioCapability::NativePluginDock)
    );
    assert!(spec.required.contains(&ScenarioCapability::VisualCapture));
    let environment = spec.environment.expect("artifact environment recorded");
    assert_eq!(environment["plugin_artifact"]["name"], "test_gain");
    assert_eq!(
        environment["plugin_artifact"]["sha256"], artifact.sha256,
        "digest lands verbatim"
    );
}

#[test]
fn wait_observation_errors_keep_the_original_pin_failure() {
    use ruviform_ui_test::try_settle_until;
    let (mut gui, window, view, target) = mounted();
    let observe = |g: &FakeGuiTest| g.observe(&target, &key("fader-ch1")).map(|_| false);
    assert!(matches!(
        try_settle_until(
            &mut gui,
            |g| g.observe(&target, &key("missing")).map(|_| true),
            3
        ),
        Err(ScenarioError::UnknownComponent { .. })
    ));
    gui.detach_view(window, view, "test").unwrap();
    assert!(matches!(
        try_settle_until(&mut gui, observe, 3),
        Err(ScenarioError::StaleGeneration { .. })
    ));
    gui.mount_view(window, view, fader_view()).unwrap();
    assert!(matches!(
        try_settle_until(&mut gui, observe, 3),
        Err(ScenarioError::StaleEpoch { .. })
    ));
}

#[test]
fn golden_retries_preserve_first_failure_and_scenario_verdict() {
    use ruviform_ui_test::{GoldenLogError, GoldenStepLog};
    let (mut gui, ..) = mounted();
    let spec = ScenarioSpec::new(RunId::new("trial"), ScenarioId::new("retries"));
    let first = sample(GoldenVerdict::Fail, "first", "idle");
    let last = sample(GoldenVerdict::Pass, "second", "idle");
    let log = || {
        let mut log = GoldenStepLog::default();
        log.push(&first);
        log.push(&last);
        log
    };
    let from_runner = run_scenario(&mut gui, &spec, |_| {
        let mut outcome = ScenarioOutcome::new(ScenarioVerdict::Fail);
        outcome.observed = Some(json!({"semantic": true}));
        log().attach_outcome(&mut outcome).unwrap();
        Ok(outcome)
    });
    let mut report = ScenarioReport::new(
        RunId::new("trial"),
        ScenarioId::new("retries"),
        None,
        ScenarioDriver::Fake,
    );
    report.observed = Some(json!({"semantic": true}));
    report.verdict = ScenarioVerdict::Fail;
    log().attach_report(&mut report).unwrap();
    assert_eq!(from_runner.observed, report.observed);
    assert_eq!(from_runner.evidence, report.evidence);
    assert_eq!(from_runner.verdict, ScenarioVerdict::Fail);
    assert_eq!(
        report.evidence,
        vec![format!("golden:{}", golden_key().canonical()); 2]
    );
    let val = report.observed.as_ref().unwrap();
    assert_eq!(val["semantic"], true);
    assert_eq!(val["golden_steps"][0]["result"]["reason"], "first");
    assert_eq!(val["golden_steps"][1]["result"]["reason"], "second");
    assert_eq!(val["golden_steps"][1]["index"], 1);
    assert_eq!(val["golden"], val["golden_steps"][1]["result"]);
    assert_eq!(
        log().attach_report(&mut report),
        Err(GoldenLogError::ReservedKey)
    );
    assert_eq!(report.observed, from_runner.observed);
    assert_eq!(report.evidence, from_runner.evidence);
    for (observed, expected) in [
        (json!([]), GoldenLogError::NonObject),
        (json!(12), GoldenLogError::NonObject),
        (json!({"golden":null}), GoldenLogError::ReservedKey),
        (json!({"golden_steps":[]}), GoldenLogError::ReservedKey),
    ] {
        report.observed = Some(observed.clone());
        assert_eq!(log().attach_report(&mut report), Err(expected));
        assert_eq!(report.observed, Some(observed));
        assert_eq!(report.evidence, from_runner.evidence);
        assert_eq!(report.verdict, ScenarioVerdict::Fail);
    }
    report.observed = None;
    assert_eq!(
        GoldenStepLog::default().attach_report(&mut report),
        Err(GoldenLogError::Empty)
    );
    assert!(report.observed.is_none());
    let mut distinct = GoldenStepLog::default();
    let variants = [
        (GoldenVerdict::NotRun, "one"),
        (GoldenVerdict::Unsupported, "two"),
        (GoldenVerdict::Blocked, "three"),
    ];
    report.evidence.clear();
    for (v, s) in variants {
        distinct.push(&sample(v, s, s));
    }
    distinct.attach_report(&mut report).unwrap();
    let steps = &report.observed.as_ref().unwrap()["golden_steps"];
    for (i, (v, s)) in variants.into_iter().enumerate() {
        assert_eq!(steps[i]["result"]["verdict"], v.as_str());
        assert_eq!(steps[i]["result"]["reason"], s);
        assert_eq!(
            report.evidence[i],
            format!("golden:{}", sample(v, s, s).report.key.canonical())
        );
    }
    let mut single = GoldenStepLog::default();
    single.push(&first);
    report.observed = None;
    single.attach_report(&mut report).unwrap();
    let expected = report.observed.take().unwrap()["golden"].clone();
    record_golden_step(&mut report, &first);
    assert_eq!(expected, report.observed.unwrap()["golden"]);
}

fn sample(
    verdict: GoldenVerdict,
    reason: &str,
    state: &str,
) -> ruviform_ui_test::golden::GoldenComparison {
    use ruviform_ui_test::golden::{self, GoldenComparison};
    let mut key = golden_key();
    key.state = state.into();
    let mut report = golden::unsupported(&key, None, reason);
    report.verdict = verdict;
    GoldenComparison {
        report,
        diff_image: None,
    }
}

#[path = "support/submit_text.rs"]
mod text_fixture;

#[test]
fn submit_text_reject_does_not_replace_pending() {
    let view = ViewInstanceId::new(1324).unwrap();
    let mut gui = FakeGuiTest::new();
    let window = gui.open_window();
    gui.mount_view(window, view, text_fixture::spec()).unwrap();
    gui.settle().unwrap();
    let target = gui.resolve_target(&TargetQuery::new(window, view)).unwrap();
    text_fixture::exercise(&mut gui, &target);
}

#[path = "support/transport.rs"]
mod transport;

#[test]
fn transport_structure_and_semantic_command_are_reproducible() {
    let run = |reject| {
        let view = ViewInstanceId::new(7).unwrap();
        let mut gui = FakeGuiTest::new();
        let w = gui.open_window();
        gui.mount_view(w, view, transport::spec()).unwrap();
        gui.settle().unwrap();
        let q = TargetQuery::new(w, view);
        let old = gui.resolve_target(&q).unwrap();
        let trace = transport::exercise(&mut gui, &q, reject);
        let key = key("transport_play");
        gui.detach_view(w, view, "transfer").unwrap();
        assert!(matches!(
            gui.invoke(&old, &key),
            Err(ScenarioError::StaleGeneration { .. })
        ));
        gui.mount_view(w, view, transport::spec()).unwrap();
        assert!(matches!(
            gui.invoke(&old, &key),
            Err(ScenarioError::StaleEpoch { .. })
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
    let (mut gui, _, _, target) = mounted();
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

#[path = "support/structure.rs"]
mod structure;

#[test]
fn fake_visible_tree_excludes_inactive_tab_content_without_dropping_mounts() {
    let run = || {
        let mut gui = FakeGuiTest::new();
        let window = gui.open_window();
        let view = ViewInstanceId::new(1637).unwrap();
        gui.mount_view(window, view, structure::spec()).unwrap();
        structure::check(&mut gui, window, view)
    };
    assert_eq!(run(), run());
}
