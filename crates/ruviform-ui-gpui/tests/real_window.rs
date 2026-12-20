//! Issue #314 slice 4 — `ScenarioDriver::RealOs` adapter
//! (`RealOsGuiTest`, `real-scenario` feature); slice 4 follow-up
//! adds the canonical `test-ui-real-scenario` mise lane and the
//! full {theme, scale} story matrix.
//!
//! Each canonical Driver Lab story mounts into a *real OS window*
//! (`RealOsGuiTest::run` → `GpuiDriver::create_view_window` on the
//! platform loop) once per matrix cell — both manifest themes
//! (`synvelis-dark`/`audiolens-dark`) × both declared scale factors
//! (1.0/2.0), mirroring `stories.json` and the Fake/GPUI-simulated
//! matrices — and walks the seven shared semantic states through
//! the `SemanticGuiTest` port — the same
//! `expected_lab_story_trace()` oracle the Fake and GPUI-simulated
//! layers assert. Semantic dispatch crosses the UI-thread job seam
//! into `App` context; it is still *semantic* evidence, never
//! pointer/OS-input evidence.
//!
//! The visual layer is the point of this slice: `capture_frame`
//! reads the real window's pixels through
//! `GpuiDriver::capture_window` — `PrintWindow` primary, screen
//! `BitBlt` fallback on Windows; X11 `GetImage` on Linux — and feeds
//! them to `golden_check`/`BaselineStore::compare`. On a fresh store
//! the verdict is `blocked`/`baseline_missing` — proof the pixels
//! reached the compare path — and a second capture after
//! candidate → promote must `pass`, the same loop
//! `golden_capture.rs` verifies at the driver level.
//!
//! Interactive display required: on Windows an interactive desktop
//! session; on Linux an X display — the CI offscreen lane runs this
//! target under `xvfb-run` (virtual framebuffer, no GPU/physical
//! display) via `mise run test-ui-offscreen-xvfb`. On a headless
//! host the window cannot open and `run` reports `UiError::Host` —
//! the cell records `observed="environment_blocked"` in the
//! driver-lab evidence JSONL and panics with an
//! `environment_blocked:` tag, a distinct classification from a
//! GUI/test failure (the same verdict split the Issue #552
//! `os_input::preflight` lanes use — this lane injects no OS input,
//! so the preflight itself does not apply). This target is gated on
//! `real-scenario`, which `gpui-test` deliberately does not enable
//! (the test platform stubs OS capture), so it runs as an
//! auxiliary lane: `mise run test-ui-real-scenario` (manual, never
//! CI — Windows interactive desktop) or
//! `mise run test-ui-offscreen-xvfb` (Linux Xvfb — the RF-GT-05 CI
//! lane), or `cargo test -p ruviform-ui-gpui --features
//! real-scenario --test real_window`.

#![cfg(all(any(windows, target_os = "linux"), feature = "real-scenario"))]

#[path = "real_window/application.rs"]
mod application;
#[path = "real_window/receipts.rs"]
mod receipts;
#[path = "real_window/semantic_tree.rs"]
mod semantic_tree;

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::{Mutex, MutexGuard};

use ruviform_ui::behavior::{
    CommandIntent, CommandPhase, CommandReceipt, DetachPolicy, ValueDescriptor,
};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{
    A11yRole, A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState,
    ControlSpec, Orientation, PanelSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{Event, UiError, WindowId, WindowSpec};
use ruviform_ui_gpui::os_input::{self, OsInputOutcome, OsKey, PreflightReport, PreflightScope};
use ruviform_ui_gpui::{
    CaptureMeta, OsForegroundState, RealOsGuiTest, RealWindowMount, RealWindowOptions, ViewMount,
};
#[cfg(windows)]
use ruviform_ui_gpui::{OsWindowGeometry, PaintedComponent};
use ruviform_ui_test::driver_lab;
use ruviform_ui_test::golden::{
    BaselineApproval, BaselineStore, CapturePath, ChannelTolerance, DiffPolicy, EnvironmentMeta,
    GoldenKey, GoldenVerdict,
};
use ruviform_ui_test::lab_story::{self, StoryFixture};
use ruviform_ui_test::scenario::visual::{CaptureOutcome, VisualGuiTest};
use ruviform_ui_test::{
    RunId, ScenarioCapability, ScenarioError, ScenarioId, ScenarioOutcome, ScenarioReport,
    ScenarioSpec, ScenarioTarget, ScenarioVerdict, SemanticGuiTest, TargetQuery,
    record_golden_step, run_scenario, try_settle_until,
};
use ruviform_ui_theme::{ResolvedTheme, ScaleContext, ThemeResolver, TokenDocument};
use serde_json::{Value, json};

/// Story matrix axes — both product themes × both declared scale
/// factors, mirroring `stories.json` (`themes` + `scaleFactor`) and
/// the Fake/GPUI-simulated matrices in `tests/lab_story.rs`.
const THEMES: [&str; 2] = ["synvelis-dark", "audiolens-dark"];
const SCALES: [f64; 2] = [1.0, 2.0];

/// Mechanism tag written into driver-lab evidence rows — names the
/// canonical mise lane that owns this test target on each OS.
#[cfg(windows)]
const EVIDENCE_MECHANISM: &str = "mise-task:test-ui-real-scenario";
#[cfg(target_os = "linux")]
const EVIDENCE_MECHANISM: &str = "mise-task:test-ui-offscreen-xvfb";

/// `drain` boundaries waited before `body` — the driver default
/// (30 ticks ≈ 0.5 s) covers Windows' first-paint settle. Linux
/// needs far more: under the CI lane the renderer is Mesa
/// lavapipe/llvmpipe on Xvfb, whose first-frame shader compilation
/// takes seconds per window, so captures before ~9.6 s (600 ticks)
/// read a still-black drawable.
#[cfg(windows)]
const STARTUP_SETTLE_TICKS: u32 = 30;
#[cfg(target_os = "linux")]
const STARTUP_SETTLE_TICKS: u32 = 600;

/// Loads a theme fixture from the shared `ruviform-ui-test` theme
/// JSON — identical to the Fake/GPUI-simulated matrix.
fn resolve_theme(name: &str) -> ResolvedTheme {
    let path = format!(
        "{}/../ruviform-ui-test/fixtures/themes/{name}.dtcg.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let json = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {path}: {e}"));
    let doc = TokenDocument::from_json(&json).unwrap_or_else(|e| panic!("parse {name}: {e}"));
    ThemeResolver::resolve(&[doc], "dark").unwrap_or_else(|e| panic!("resolve {name}: {e}"))
}

/// Runs `body` inside one real-window session for `fixture` at the
/// `{theme_name, scale_factor}` matrix cell — mounts the canonical
/// spec as a real OS window, waits the startup settle, then hands
/// the adapter to `body` on the caller thread. The theme scale
/// enters as `ResolvedTheme::with_scale` `ScaleContext` (a
/// mapper-side hint): tokens must be invariant under it, the same
/// guard the Fake/GPUI-simulated matrices apply per cell.
fn run_story_session(
    fixture: &StoryFixture,
    theme_name: &str,
    scale_factor: f64,
    body: impl FnOnce(&mut RealOsGuiTest, WindowId, ScenarioTarget) -> Result<(), ScenarioError>,
) {
    // Surface gpui/wgpu platform logs when RUST_LOG is set — the
    // real-window lane depends on the host GPU/X11 stack, so CI
    // failures need the renderer's own diagnostics, not just the
    // capture verdict.
    let _ = env_logger::builder().is_test(false).try_init();
    let base = resolve_theme(theme_name);
    let themed = base.with_scale(ScaleContext {
        scale_factor,
        rem_base_px: 16.0,
    });
    assert_eq!(themed.scale().scale_factor, scale_factor);
    assert_eq!(
        themed.tokens().collect::<Vec<_>>(),
        base.tokens().collect::<Vec<_>>(),
        "{theme_name} tokens must not depend on scale context"
    );
    let view = ViewInstanceId::new(426).expect("nonzero");
    let mut epochs = AttachEpochAllocator::new();
    let mut host = ViewHost::new(view, epochs.mint());
    host.mount(fixture.spec.clone()).expect("mount story spec");
    host.drain_events();

    let outcome = RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount {
                host,
                theme: Some(themed),
            },
        }],
        RealWindowOptions {
            startup_settle_ticks: STARTUP_SETTLE_TICKS,
            ..RealWindowOptions::default()
        },
        |gui| {
            let window = gui
                .windows()
                .into_iter()
                .next()
                .expect("one mounted window");
            let target = gui
                .resolve_target(&TargetQuery::new(window, view))
                .expect("resolve story target");
            body(gui, window, target)
        },
    );
    match outcome {
        Ok(result) => result.expect("scenario body"),
        Err(error) => session_failure(fixture, theme_name, scale_factor, error),
    }
}

/// Classifies a `RealOsGuiTest::run` session-level failure. `Host`/
/// `BackendUnavailable` mean the real-window session itself could
/// not be established (headless host, session-0, no interactive
/// desktop, platform loop failure) — an *environment* condition,
/// recorded as `observed="environment_blocked"` in the driver-lab
/// evidence JSONL and panicked with an `environment_blocked:` tag so
/// it is never mistaken for a GUI/test failure. Every other
/// `UiError` (`Internal`/`Unsupported`/unknown) stays an ordinary
/// failure — `environment_blocked` is never claimed for it.
fn session_failure(
    fixture: &StoryFixture,
    theme_name: &str,
    scale_factor: f64,
    error: UiError,
) -> ! {
    let cell = format!("{} @ {theme_name} x scale {scale_factor}", fixture.story_id);
    match error {
        UiError::Host { message } | UiError::BackendUnavailable { message } => {
            driver_lab::emit_evidence(
                fixture.story_id,
                "real-os",
                "pass",
                "environment_blocked",
                EVIDENCE_MECHANISM,
                &format!("{cell}: real-window session could not start — {message}"),
            );
            panic!("environment_blocked: {cell} real-window session could not start: {message}");
        }
        other => panic!("{cell} real-window session failed: {other}"),
    }
}

/// The story `GoldenKey` — real story/theme ids, the declared state,
/// and the *measured* scale factor. `theme` is the cell's actual
/// mount theme (not necessarily the story's declared theme);
/// `driver_class` is `real-os`: only pixels from `capture_frame`
/// can produce a `pass`/`fail` verdict on this key.
fn story_golden_key(
    fixture: &StoryFixture,
    theme_name: &str,
    state: &str,
    meta: CaptureMeta,
) -> GoldenKey {
    GoldenKey {
        story_id: fixture.story_id.to_string(),
        theme: theme_name.to_string(),
        state: state.to_string(),
        driver_class: "real-os".to_string(),
        os_class: std::env::consts::OS.to_string(),
        gpu_class: None,
        scale_factor: meta.scale_factor,
        font_class: None,
        revision: env!("CARGO_PKG_VERSION").to_string(),
    }
}

/// `EnvironmentMeta` from the *measured* capture — backend tag and
/// scale factor come from the frame, never assumed.
fn story_environment(meta: CaptureMeta) -> EnvironmentMeta {
    EnvironmentMeta {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        os_version: None,
        backend: "gpui".to_string(),
        backend_detail: Some(format!(
            "OsCapturedFrame.backend = {} ({})",
            meta.backend,
            capture_backend_note()
        )),
        gpu: None,
        scale_factor: meta.scale_factor,
        font_set: None,
        capture: CapturePath::RealWindow,
        ruviform_revision: env!("CARGO_PKG_VERSION").to_string(),
        tool_revision: None,
    }
}

/// Human-readable note for the OS capture path that produced
/// `meta.backend` — kept beside the measured tag so baseline
/// sidecars record *which* mechanism ran, per OS.
#[cfg(windows)]
fn capture_backend_note() -> &'static str {
    "PrintWindow preferred, screen BitBlt fallback"
}

/// On Linux the pixels come from `GetImage` on the X11 window
/// drawable — under the CI lane that drawable lives on an Xvfb
/// virtual framebuffer (no GPU, no physical display).
#[cfg(target_os = "linux")]
fn capture_backend_note() -> &'static str {
    "X11 GetImage on the window drawable (Xvfb virtual display in CI)"
}

/// Fresh per-run store dir — baselines never persist between runs,
/// so `baseline_missing` → candidate → promote → `pass` is exercised
/// every time.
fn golden_store(tag: &str) -> BaselineStore {
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-real-window-golden-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    BaselineStore::new(dir)
}

/// Resolves `RUVIFORM_REAL_WINDOW_PNG_DIR` — relative paths anchor
/// at the workspace root (`CARGO_MANIFEST_DIR/../..`), the same
/// rule `driver_lab::evidence_target` applies to the JSONL evidence
/// env vars, so `cargo test`'s package-root CWD cannot leak outputs
/// into the crate directory.
fn png_evidence_dir() -> Option<PathBuf> {
    let raw = std::env::var("RUVIFORM_REAL_WINDOW_PNG_DIR").ok()?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    })
}

/// Optional durable pixel evidence: `RUVIFORM_REAL_WINDOW_PNG_DIR`
/// names a directory that receives `<story>-<theme>-scale<N>-
/// {idle,teardown}.png` and a `<story>-<theme>-scale<N>-meta.jsonl`
/// line — cell-qualified names so matrix cells never overwrite each
/// other. Unset → no artifacts (same env-gate convention as the
/// driver-lab/golden evidence channels).
fn dump_png_evidence(
    fixture: &StoryFixture,
    theme_name: &str,
    scale_factor: f64,
    idle: &ruviform_ui_test::golden::RgbaImage,
    teardown: &ruviform_ui_test::golden::RgbaImage,
    meta: Option<CaptureMeta>,
) {
    let Some(dir) = png_evidence_dir() else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("png evidence dir");
    let cell = format!("{}-{theme_name}-scale{scale_factor:.1}", fixture.story_id);
    for (name, img) in [("idle", idle), ("teardown", teardown)] {
        let png = img.to_png().expect("encode evidence png");
        std::fs::write(dir.join(format!("{cell}-{name}.png")), png).expect("write evidence png");
    }
    if let Some(meta) = meta {
        let line = format!(
            "{{\"story\":\"{}\",\"theme\":\"{theme_name}\",\"scale\":{scale_factor:.1},\"state\":\"teardown\",\"width\":{},\"height\":{},\"scale_factor\":{},\"backend\":\"{}\"}}\n",
            fixture.story_id, meta.width, meta.height, meta.scale_factor, meta.backend
        );
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{cell}-meta.jsonl")))
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()))
            .expect("write evidence meta");
    }
}

/// One `{theme, scale}` matrix cell: real-window session → shared
/// oracle walk → idle/teardown pixel capture → story-keyed
/// `golden_check` promote→pass loop → driver-lab evidence row.
fn real_window_cell(fixture: &StoryFixture, theme_name: &str, scale_factor: f64) {
    let staging_root = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-real-window-staging-{}-{}-{}-{}",
        fixture.story_id,
        theme_name,
        scale_factor,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&staging_root).expect("staging dir");

    run_story_session(fixture, theme_name, scale_factor, |gui, window, target| {
        // Pixel layer, idle state: the populated story UI must
        // produce real, non-uniform OS pixels before any gesture.
        let idle_image = match gui.capture_frame(&target)? {
            CaptureOutcome::Captured(image) => image,
            other => panic!(
                "{} @ {theme_name} x scale {scale_factor} idle capture must produce real pixels on a desktop session, got {other:?}",
                fixture.story_id
            ),
        };
        assert!(idle_image.width() > 0 && idle_image.height() > 0);
        let mut distinct = std::collections::BTreeSet::new();
        for y in (0..idle_image.height()).step_by(16) {
            for x in (0..idle_image.width()).step_by(16) {
                if let Some(px) = idle_image.pixel(x, y) {
                    distinct.insert([px[0], px[1], px[2]]);
                }
            }
        }
        assert!(
            distinct.len() > 1,
            "idle frame looks uniform — not real window pixels"
        );

        // Semantic layer: the shared seven-state oracle — identical
        // evidence shape to the Fake/GPUI-simulated layers, asserted
        // per matrix cell.
        let walk_key = fixture.walk_key.clone();
        let teardown = fixture.teardown_spec.clone();
        let trace = lab_story::lab_story_walk(gui, &target, &walk_key, move |g| {
            g.update_view(window, teardown)
        })?;
        assert_eq!(
            trace,
            lab_story::expected_lab_story_trace(),
            "{} story trace diverged @ {theme_name} x scale {scale_factor}",
            fixture.story_id,
        );

        // Pixel layer, teardown state: the target pins survive the
        // spec swap (generation stays stable), so capture measures
        // the post-teardown window — real OS pixels, never a draw
        // plan. (The fader story's teardown spec is an empty panel —
        // uniform pixels are legitimate here; the non-uniform check
        // lives on the populated idle frame above.)
        let image = match gui.capture_frame(&target)? {
            CaptureOutcome::Captured(image) => image,
            other => panic!(
                "{} @ {theme_name} x scale {scale_factor} teardown capture must produce real pixels on a desktop session, got {other:?}",
                fixture.story_id
            ),
        };
        assert!(image.width() > 0 && image.height() > 0);
        dump_png_evidence(
            fixture,
            theme_name,
            scale_factor,
            &idle_image,
            &image,
            gui.last_capture_meta(),
        );
        golden_loop(
            gui,
            &target,
            fixture,
            theme_name,
            scale_factor,
            &image,
            &staging_root,
        )
    });
}

/// Story-keyed golden loop for one cell: `golden_check` on a fresh
/// store → `blocked`/`baseline_missing` (proof the pixels reached
/// `BaselineStore::compare`) → candidate → promote → second
/// `golden_check` `pass` — the promote→compare loop proves
/// repeatability, not a one-off framebuffer read — then the
/// driver-lab evidence row.
fn golden_loop(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
    fixture: &StoryFixture,
    theme_name: &str,
    scale_factor: f64,
    image: &ruviform_ui_test::golden::RgbaImage,
    staging_root: &Path,
) -> Result<(), ScenarioError> {
    let meta = gui.last_capture_meta().expect("capture meta");
    let key = story_golden_key(fixture, theme_name, "teardown", meta);
    let env = story_environment(meta);
    let store = golden_store(&format!("{}-{theme_name}-{scale_factor}", fixture.story_id));
    let policy = DiffPolicy {
        channel_tolerance: ChannelTolerance::uniform(2),
        mask: Vec::new(),
    };
    let approval = BaselineApproval {
        approved_by: "real-window-test".to_string(),
        note: Some("self-approved e2e baseline for slice 4 verification".to_string()),
    };
    let mut report = ScenarioReport::new(
        RunId::new(format!(
            "run-{}-{theme_name}-{scale_factor}",
            fixture.story_id
        )),
        ScenarioId::new("lab-story-real-window"),
        None,
        gui.driver(),
    );

    // Golden layer step 1: story-keyed `golden_check` on a fresh
    // store → `blocked`/`baseline_missing` — proof the pixels
    // reached `BaselineStore::compare` (an `Unsupported`/
    // `NotRun` outcome would name a different verdict).
    let comparison = gui.golden_check(target, &key, Some(&env), &store)?;
    assert_eq!(comparison.report.verdict, GoldenVerdict::Blocked);
    assert_eq!(comparison.report.reason, "baseline_missing");
    record_golden_step(&mut report, &comparison);

    // Candidate → promote with the *same* measured pixels, then
    // a second `golden_check` captures fresh pixels and must
    // `pass`.
    store
        .write_candidate(staging_root, &key, image, Some(&env), &policy)
        .map_err(|e| ScenarioError::Driver(format!("write_candidate: {e}")))?;
    store
        .promote(staging_root, &key, &approval)
        .map_err(|e| ScenarioError::Driver(format!("promote: {e}")))?;
    gui.settle()?;
    let comparison = gui.golden_check(target, &key, Some(&env), &store)?;
    assert_eq!(
        comparison.report.verdict,
        GoldenVerdict::Pass,
        "second compare must pass against promoted baseline @ {theme_name} x scale {scale_factor}, got {:?}",
        comparison.report.stats
    );
    record_golden_step(&mut report, &comparison);

    // Story-keyed evidence: semantic + pixel layers both `pass`,
    // mechanism names the real-window lane honestly.
    assert_eq!(report.evidence.len(), 2);
    for evidence in &report.evidence {
        assert!(evidence.contains(fixture.story_id), "{evidence}");
        assert!(evidence.contains("real-os"), "{evidence}");
    }
    driver_lab::emit_evidence(
        fixture.story_id,
        "real-os",
        "pass",
        "pass",
        EVIDENCE_MECHANISM,
        &format!(
            "RealOsGuiTest: 7-state shared oracle + real OS-window pixel capture → golden_check (baseline_missing → promote → pass) @ {theme_name} x scale {scale_factor}"
        ),
    );
    Ok(())
}

/// The story matrix for one fixture: every {theme, scale} cell —
/// the residual scale-2.0 and second-theme cells included — runs
/// its own real-window session.
fn real_window_story(fixture: &StoryFixture) {
    for theme_name in THEMES {
        for scale_factor in SCALES {
            real_window_cell(fixture, theme_name, scale_factor);
        }
    }
}

#[test]
fn lab_story_sv_fader_dock_real_window() {
    real_window_story(&lab_story::sv_fader_dock_fixture());
}

#[test]
fn lab_story_al_waveform_seek_real_window() {
    real_window_story(&lab_story::al_waveform_seek_fixture());
}

// ---------------------------------------------------------------------
// Issue #313 — `RealOsPointerOrKeyboard` OS-injection scenario.
//
// This lane is the honest OS-input chain, distinct from every other
// layer: `RealOsGuiTest::os_*` ops drive `os_input` (Win32 `SendInput`
// — OS automation injection, *not* physical manual input and *not* the
// GPUI `dispatch_keystroke`/`simulate_*` or `dispatch_input` semantic
// paths). Every op is gated by the Issue #552 `os_input::preflight`
// effect probe; a host where `SendInput` accepts events that never
// take effect records `environment_blocked`, never a pass.
//
// Chain proven on Windows: open real window → `request_focus` →
// observed `Focused(true)` → `os_press_key` (Tab/Right/Tab/Left) →
// `os_pointer_move_to`/`os_mouse_down`/`os_mouse_up` (measured
// `painted_input_target` × `window_geometry` aim + cursor read-back) →
// IPC intents minted by the real bindings → receipt posted back →
// `observe` `CommandPhase::Applied` → teardown. `run_scenario`
// supplies capability pre-flight + report assembly.
//
// On Linux/macOS the capability is not claimed, `require_capabilities`
// fails honestly, and the lane records `unsupported` — the same test
// runs under the Xvfb lane and must not pretend input happened.
// ---------------------------------------------------------------------

/// Env var gating the capability-matrix verdict JSON — same
/// relative-to-workspace anchor as `png_evidence_dir`.
const OS_INPUT_VERDICT_ENV: &str = "RUVIFORM_REAL_OS_INPUT_VERDICT";

/// Driver-lab mechanism tag for this lane.
#[cfg(windows)]
const OS_INPUT_MECHANISM: &str = "mise-task:test-ui-real-os-scenario";
#[cfg(target_os = "linux")]
const OS_INPUT_MECHANISM: &str = "mise-task:test-ui-offscreen-xvfb";

fn key(name: &str) -> ComponentKey {
    ComponentKey(name.to_string())
}

fn a11y_slider(label: &str, o: Orientation) -> A11ySpec {
    A11ySpec {
        role: Some(A11yRole::Slider),
        label: Some(label.to_string()),
        orientation: Some(o),
        value_min: Some(0.0),
        value_max: Some(1.0),
        value_text: None,
    }
}

fn os_input_control(name: &str, label: &str, o: Orientation) -> ControlSpec {
    ControlSpec {
        key: key(name),
        control_id: None,
        target: Some(format!("mixer.{name}")),
        descriptor: ValueDescriptor {
            default_value: Some(0.5),
            step: Some(0.05),
            ..ValueDescriptor::ranged(0.0, 1.0)
        },
        orientation: o,
        detach_policy: DetachPolicy::Cancel,
        unsupported: false,
        visual: ComponentVisualState::default(),
        a11y: a11y_slider(label, o),
    }
}

/// The input spec — same two-control panel the `SendInput` smoke
/// examples drive: Tab traverses `gain` → `seek`, arrows step the
/// focused control (#479 convention), pointer drags/clicks aim at
/// painted bounds.
fn os_input_spec() -> ViewSpec {
    ViewSpec {
        root: ComponentSpec::Panel(PanelSpec {
            key: key("root"),
            title: Some("RF313 OS input scenario".to_string()),
            children: vec![
                ComponentSpec::Fader(os_input_control("gain", "Gain", Orientation::Vertical)),
                ComponentSpec::Seek(os_input_control("seek", "Seek", Orientation::Horizontal)),
            ],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

/// Resolves `RUVIFORM_REAL_OS_INPUT_VERDICT` relative to the
/// workspace root — `None` disables the file (env-gate convention).
fn os_input_verdict_path() -> Option<PathBuf> {
    let raw = std::env::var(OS_INPUT_VERDICT_ENV).ok()?;
    if raw.is_empty() {
        return None;
    }
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    })
}

/// Host OS/GPU metadata for the verdict record — PowerShell probe on
/// Windows (same approach as the smoke examples), unavailable tags
/// elsewhere.
#[cfg(windows)]
fn os_input_host_env() -> Value {
    let script = "$os = Get-CimInstance Win32_OperatingSystem | Select-Object -ExpandProperty Caption; $gpu = Get-CimInstance Win32_VideoController | Select-Object -First 1 -ExpandProperty Name; [pscustomobject]@{ os_version = $os; gpu = $gpu } | ConvertTo-Json -Compress";
    let parsed = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .ok()
        .and_then(|out| serde_json::from_slice::<Value>(&out.stdout).ok());
    parsed.unwrap_or_else(|| json!({"os_version": "unavailable", "gpu": "unavailable"}))
}

#[cfg(target_os = "linux")]
fn os_input_host_env() -> Value {
    json!({"os_version": "unavailable", "gpu": "unavailable"})
}

fn git_output(args: &[&str]) -> String {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map_or_else(
            || "unknown".to_string(),
            |output| String::from_utf8_lossy(&output.stdout).trim().to_string(),
        )
}

/// Generation provenance for the real-OS verdict. The evidence outputs are
/// excluded from the dirty bit for the same reason as the rf1245 artifact:
/// regenerating them always dirties the worktree without saying anything
/// about the code under test.
fn real_os_generation_provenance(test: &str, scope: &str) -> Value {
    let commit = git_output(&["rev-parse", "HEAD"]);
    let root = git_output(&["rev-parse", "--show-toplevel"]);
    let dirty = if root == "unknown" {
        true
    } else {
        !git_output(&[
            "-C",
            &root,
            "status",
            "--porcelain",
            "--",
            ".",
            ":(exclude)evidence/rf313-os-capability-matrix/",
            ":(exclude)evidence/rf1248/",
            ":(exclude)evidence/issue-314-real-scenario/driver-lab-evidence.jsonl",
        ])
        .is_empty()
    };
    json!({
        "lane": OS_INPUT_MECHANISM,
        "test": test,
        "scope": scope,
        "api_under_test": "GpuiDriver::painted_input_target",
        "commit": commit,
        "worktree_dirty_at_generation": dirty,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })
}

/// Whether this run directly exercised the aim path at a non-1.0 window
/// scale factor. A measured 1.0 host is honest `not_run`, never a pass.
fn non_1_scale_coverage(environment: &Value) -> Value {
    let Some(scale) = environment["scale_factor"].as_f64() else {
        return json!({
            "verdict": "not_run",
            "observed_scale_factor": null,
            "reason": "no scale factor was measured before the lane stopped",
        });
    };
    if (scale - 1.0).abs() < f64::EPSILON {
        json!({
            "verdict": "not_run",
            "observed_scale_factor": scale,
            "reason": "the host window measured scale_factor 1.0; rerun on a non-1.0 DPI monitor for real-OS non-1 coverage",
        })
    } else {
        json!({
            "verdict": "pass",
            "observed_scale_factor": scale,
            "reason": "the same run measured a non-1.0 scale factor through window_geometry",
        })
    }
}

/// Writes the `rf313-real-os-input-scenario/v2` verdict JSON when
/// the env gate names a path. `verdict` uses the task vocabulary
/// (`pass`/`fail`/`not_run`/`unsupported`/`environment_blocked`).
fn write_os_input_verdict(
    verdict: &str,
    reasons: &[String],
    environment: &Value,
    preflight: Option<&PreflightReport>,
    run_log: &[Value],
    report: Option<&ScenarioReport>,
) {
    let Some(path) = os_input_verdict_path() else {
        return;
    };
    let doc = json!({
        "schema": "rf313-real-os-input-scenario/v2",
        "issue": 313,
        "hardening_issue": 1248,
        "lane": "windows-sendinput-scenario",
        "driver": "real-os",
        "capability": "real-os-pointer-or-keyboard",
        "input_method": "win32-SendInput",
        "input_method_note": "OS automation injection through the real foreground path — not physical manual input; distinct from GPUI dispatch_keystroke/simulate_* and from ViewHost semantic dispatch",
        "generator": real_os_generation_provenance(
            "real_os_input_scenario",
            "this artifact covers only real_os_input_scenario; it does not aggregate other tests matched by the lane's real_os_input filter",
        ),
        "target_oracle_provenance": {
            "aim_api": "GpuiDriver::painted_input_target",
            "coordinate_path": "painted window_logical bounds + window_geometry physical client origin/scale factor -> Win32 SendInput physical screen pixels",
            "capture_physical_used": false,
            "capture_physical_note": "this lane does not validate capture_physical; the headless rf1245 artifact records a derived conversion check with an independent scale oracle, not OS pixel readback",
            "aimed_components": [
                {"component": "gain", "kind": "fader"},
                {"component": "seek", "kind": "seek"}
            ],
            "button_table_aim": {
                "verdict": "not_run",
                "reason": "this fixture mounts no Button or Table component",
            },
            "scale_factor_non_1": non_1_scale_coverage(environment),
            "transport_oracle": "cursor position read-back verifies SendInput effectiveness only; it shares the computed target coordinate and is not independent component-geometry evidence",
            "independent_effect_oracles": [
                "IPC command intents and receipt phase produced by the real bindings"
            ],
        },
        "verdict": verdict,
        "reasons": reasons,
        "environment": environment,
        "preflight": preflight.map(|p| json!({
            "effective": p.effective,
            "checks": p.checks.iter().map(|c| json!({
                "family": c.family,
                "effective": c.effective,
                "detail": c.detail,
            })).collect::<Vec<_>>(),
        })),
        "run": run_log,
        "scenario_report": report.map(|r| json!({
            "driver": format!("{:?}", r.driver),
            "verdict": r.verdict.as_str(),
            "detail": r.detail,
            "required": r.required.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>(),
            "capabilities": r.capabilities.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>(),
            "timeout": r.timeout.map(|t| json!({"budget_ms": t.budget_ms, "elapsed_ms": t.elapsed_ms, "timed_out": t.timed_out})),
        })),
    });
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("verdict dir");
    }
    std::fs::write(
        &path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&doc).expect("verdict json")
        ),
    )
    .unwrap_or_else(|e| panic!("write verdict {}: {e}", path.display()));
}

/// `(control_id, normalized, atomic, gesture_id)` projections of the
/// commit intents the run log analysis needs.
fn commit_rows(intents: &[ruviform_ui_test::MintedIntent]) -> Vec<(String, f64, bool, String)> {
    intents
        .iter()
        .filter_map(|m| match &m.intent {
            CommandIntent::Commit {
                control_id,
                value,
                atomic,
                gesture_id,
                ..
            } => Some((
                control_id.clone(),
                value.normalized,
                *atomic,
                format!("{gesture_id:?}"),
            )),
            _ => None,
        })
        .collect()
}

/// `(control_id, normalized, atomic, gesture_id)` for Begin intents —
/// a keyboard step pairs Begin+Commit `atomic: true`; a pointer
/// gesture pairs non-atomic Begin+Commit on one `gesture_id`.
fn begin_rows(intents: &[ruviform_ui_test::MintedIntent]) -> Vec<(String, f64, bool, String)> {
    intents
        .iter()
        .filter_map(|m| match &m.intent {
            CommandIntent::Begin {
                control_id,
                value,
                atomic,
                gesture_id,
                ..
            } => Some((
                control_id.clone(),
                value.normalized,
                *atomic,
                format!("{gesture_id:?}"),
            )),
            _ => None,
        })
        .collect()
}

/// The `RealOsPointerOrKeyboard` E2E scenario — Windows measures the
/// full OS-injection chain; other OSes verify the capability is
/// honestly unclaimed.
#[test]
fn real_os_input_scenario() {
    #[cfg(windows)]
    let _real_os_input_guard = real_os_input_lock();
    let _ = env_logger::builder().is_test(false).try_init();
    let view = ViewInstanceId::new(313).expect("nonzero");
    let mut epochs = AttachEpochAllocator::new();
    let mut host = ViewHost::new(view, epochs.mint());
    host.mount(os_input_spec()).expect("mount input spec");
    host.drain_events();

    let outcome = RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount {
                host,
                theme: Some(resolve_theme("synvelis-dark")),
            },
        }],
        RealWindowOptions {
            startup_settle_ticks: STARTUP_SETTLE_TICKS,
            ..RealWindowOptions::default()
        },
        |gui| os_input_session(gui, view),
    );
    if let Err(error) = outcome {
        let message = error.to_string();
        let environment = os_input_environment(None);
        write_os_input_verdict(
            "environment_blocked",
            &[format!("real-window session could not start: {message}")],
            &environment,
            None,
            &[],
            None,
        );
        driver_lab::emit_evidence(
            "rf313-real-os-input",
            "real-os",
            "pass",
            "environment_blocked",
            OS_INPUT_MECHANISM,
            &format!("real-window session could not start: {message}"),
        );
    }
}

/// Same-process exclusion for real OS input tests on Windows. Cargo's
/// default parallel test threads otherwise let two foreground-targeted
/// windows race each other; the canonical lane also passes
/// `--test-threads=1` so the serialization is visible at the command
/// line, not only implicit in this guard. Non-Windows builds do not
/// inject input, so they do not acquire this guard.
#[cfg(windows)]
fn real_os_input_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(windows)]
#[test]
#[expect(clippy::too_many_lines)]
fn real_os_input_widget() {
    let _real_os_input_guard = real_os_input_lock();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../ruviform-ui-test/fixtures/driver-lab/parity/input-command.json"
    ))
    .expect("input fixture");
    let view = ViewInstanceId::new(1112).expect("nonzero");
    let mut host = ViewHost::new(view, AttachEpochAllocator::new().mint());
    host.mount(serde_json::from_value(fixture["view"].clone()).expect("view spec"))
        .expect("mount input");
    host.drain_events();
    RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount { host, theme: None },
        }],
        RealWindowOptions::default(),
        |gui| {
            let window = gui.windows()[0];
            let target = gui
                .resolve_target(&TargetQuery::new(window, view))
                .expect("input target");
            let initial_foreground = gui
                .os_foreground_state(window)
                .expect("initial foreground measurement");
            let foreground = acquire_os_foreground(gui, window).expect("measure foreground");
            let mut cases_completed = 0usize;
            if !foreground.is_target {
                write_widget_input_verdict(
                    "not_run",
                    "foreground_unavailable",
                    &[format!(
                        "test window did not become foreground: {foreground:?}"
                    )],
                    Some(&initial_foreground),
                    Some(&foreground),
                    gui.os_foreground_state(window).ok().as_ref(),
                    cases_completed,
                );
                return;
            }
            let preflight = gui.os_input_preflight(PreflightScope::Keyboard);
            if !preflight.effective {
                write_widget_input_verdict(
                    "not_run",
                    "environment_blocked",
                    &[format!("keyboard preflight ineffective: {preflight:?}")],
                    Some(&initial_foreground),
                    Some(&foreground),
                    gui.os_foreground_state(window).ok().as_ref(),
                    cases_completed,
                );
                return;
            }
            macro_rules! inject_probe {
                ($op:expr) => {{
                    let outcome = $op;
                    let halt = matches!(
                        outcome,
                        Ok(OsInputOutcome::NotRun { .. }
                            | OsInputOutcome::EnvironmentBlocked { .. }
                            | OsInputOutcome::Unsupported { .. },)
                    );
                    if halt {
                        let final_foreground = gui.os_foreground_state(window).ok();
                        let (verdict, cause) = match &outcome {
                            Ok(OsInputOutcome::NotRun { .. })
                                if final_foreground.is_some_and(|state| !state.is_target) =>
                            {
                                ("not_run", "foreground_lost")
                            }
                            Ok(OsInputOutcome::NotRun { .. }) => ("not_run", "input_not_run"),
                            Ok(OsInputOutcome::EnvironmentBlocked { .. }) => {
                                ("not_run", "environment_blocked")
                            }
                            Ok(OsInputOutcome::Unsupported { .. }) => {
                                ("unsupported", "unsupported_backend")
                            }
                            _ => unreachable!(),
                        };
                        write_widget_input_verdict(
                            verdict,
                            cause,
                            &[format!("{outcome:?}")],
                            Some(&initial_foreground),
                            Some(&foreground),
                            final_foreground.as_ref(),
                            cases_completed,
                        );
                        return;
                    }
                    assert_injected(outcome);
                }};
            }
            inject_probe!(gui.os_press_key(&target, OsKey::Tab));
            gui.settle().expect("settle focus");
            gui.settle().expect("paint focused input");

            let key = key("resolution");
            let mut draft: &str = "";
            for case in fixture["cases"].as_array().expect("cases").iter().take(3) {
                for _ in draft.chars() {
                    inject_probe!(gui.os_press_key(&target, OsKey::Backspace));
                }
                draft = case["text"].as_str().expect("draft");
                inject_probe!(gui.os_type_text(&target, draft));
                let expected = Some((draft.to_string(), None));
                assert!(
                    try_settle_until(
                        gui,
                        |g| g.input_state(&target, &key).map(|value| value == expected),
                        40
                    )
                    .expect("observe or settle until draft"),
                    "OS text did not reach the focused field: {draft}",
                );
                assert!(gui.drain_intents().is_empty(), "editing must not submit");
                inject_probe!(gui.os_press_key(&target, OsKey::Enter));
                gui.settle().expect("settle submit");
                gui.settle().expect("drain submit");
                assert_eq!(
                    gui.input_state(&target, &key).expect("input state"),
                    Some((
                        draft.to_string(),
                        case["error"].as_str().map(str::to_string)
                    )),
                );
                let actions: Vec<_> = gui
                    .drain_intents()
                    .into_iter()
                    .map(|i| {
                        let v = serde_json::to_value(i.intent).expect("intent");
                        json!({
                            "kind": v["kind"], "target": v["target"], "controlId": v["control_id"],
                            "action": v["action"], "params": v["params"],
                        })
                    })
                    .collect();
                assert_eq!(Value::Array(actions), case["intents"]);
                cases_completed += 1;
            }

            write_widget_input_verdict(
                "pass",
                "none",
                &[],
                Some(&initial_foreground),
                Some(&foreground),
                gui.os_foreground_state(window).ok().as_ref(),
                cases_completed,
            );

            let ime = std::env::var_os("RUVIFORM_RF1112_IME").as_deref() == Some("1".as_ref());
            let clipboard =
                std::env::var_os("RUVIFORM_RF1112_CLIPBOARD").as_deref() == Some("1".as_ref());
            if ime || clipboard {
                focus_name_input(gui, &target);
            }
            if ime {
                assert_os_ime_commit(gui, &target);
            }
            if clipboard {
                assert_os_clipboard_paste(gui, &target);
            }
        },
    )
    .expect("real Input session");
}

/// Env var gating the Button/Table painted-aim verdict JSON — same
/// relative-to-workspace anchor as the other real-OS verdicts.
#[cfg(windows)]
const OS_INPUT_BUTTON_TABLE_VERDICT_ENV: &str = "RUVIFORM_REAL_OS_INPUT_BUTTON_TABLE_VERDICT";

/// Physical-px tolerance for cursor read-back vs commanded aim point —
/// covers `round()` + sub-pixel DPI mapping while catching real drift.
#[cfg(windows)]
const OS_AIM_TOLERANCE_PX: i32 = 2;

/// The rf1248 painted-bounds aim lane — Windows-only like the widget
/// lane (`os_pointer_move_to` injects through Win32 `SendInput`, which
/// has no backend off Windows). The mounted spec is the canonical
/// `selection-command.json` driver-lab parity view — a selectable
/// `jobs` table, a `run` button, and selectable tabs — the same
/// fixture the Fake and GPUI-simulated drivers verify semantically;
/// here every click is real OS input aimed through
/// `painted_input_target` + `window_geometry`.
#[cfg(windows)]
#[test]
fn real_os_input_button_table() {
    let _real_os_input_guard = real_os_input_lock();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json"
    ))
    .expect("selection fixture");
    let view = ViewInstanceId::new(1248).expect("nonzero");
    let mut host = ViewHost::new(view, AttachEpochAllocator::new().mint());
    host.mount(serde_json::from_value(fixture["view"].clone()).expect("view spec"))
        .expect("mount selection fixture");
    host.drain_events();
    let outcome = RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount { host, theme: None },
        }],
        RealWindowOptions::default(),
        |gui| os_button_table_session(gui, view),
    );
    if let Err(error) = outcome {
        write_button_table_verdict(
            "environment_blocked",
            "session_start",
            &[format!("real-window session could not start: {error}")],
            None,
            None,
            None,
            None,
            &[],
        );
        driver_lab::emit_evidence(
            "rf1248-real-os-button-table-aim",
            "real-os",
            "pass",
            "environment_blocked",
            OS_INPUT_MECHANISM,
            &format!("real-window session could not start: {error}"),
        );
    }
}

/// Result of one painted-bounds aim + click leg: the machine-readable
/// record, the intents the click minted, the honest lane verdict the
/// mechanics produced (`pass`/`fail`/`not_run`/`environment_blocked`/
/// `unsupported`), and the problems found so far.
#[cfg(windows)]
struct OsButtonTableLeg {
    record: Value,
    intents: Vec<ruviform_ui_test::MintedIntent>,
    mechanics: &'static str,
    /// `false` when the post-click cursor read-back diverged from the
    /// commanded aim point — the click's landing is then unattributable
    /// to the painted-bounds oracle and intent mismatches stay
    /// `not_run`, never `fail`.
    transport_conclusive: bool,
    problems: Vec<String>,
}

/// `(kind, target, control_id, action, params)` projections of every
/// minted intent — the fields a click's semantic effect is asserted
/// on; sequence/origin/receipt metadata stays out of the comparison.
#[cfg(windows)]
fn action_rows(intents: &[ruviform_ui_test::MintedIntent]) -> Vec<Value> {
    intents
        .iter()
        .map(|m| {
            let v = serde_json::to_value(&m.intent).expect("intent json");
            json!({
                "kind": v["kind"],
                "target": v["target"],
                "control_id": v["control_id"],
                "action": v["action"],
                "params": v["params"],
            })
        })
        .collect()
}

/// JSON projection of one minted intent for the leg record — keeps
/// command id and receipt expectation next to the semantic fields.
#[cfg(windows)]
fn minted_intent_json(minted: &ruviform_ui_test::MintedIntent) -> Value {
    let v = serde_json::to_value(&minted.intent).expect("intent json");
    json!({
        "command_id": minted.command_id,
        "expect_receipt": minted.expect_receipt,
        "kind": v["kind"],
        "target": v["target"],
        "control_id": v["control_id"],
        "action": v["action"],
        "params": v["params"],
    })
}

/// JSON projection of the painted-component oracle record — the exact
/// bounds/status/scale the aim path resolved against.
#[cfg(windows)]
fn painted_target_json(painted: &PaintedComponent) -> Value {
    json!({
        "component": painted.component.0,
        "window": painted.window.get(),
        "status": painted.status.as_str(),
        "visible": painted.visible,
        "enabled": painted.enabled,
        "scale_factor": painted.scale_factor,
        "coordinate_space": painted.coordinate_space.as_str(),
        "capture_coordinate_space": painted.capture_coordinate_space.as_str(),
        "bounds": painted.bounds.map(|b| json!({
            "window_logical": {
                "x": b.window_logical.x,
                "y": b.window_logical.y,
                "width": b.window_logical.width,
                "height": b.window_logical.height,
            },
            "capture_physical": {
                "x": b.capture_physical.x,
                "y": b.capture_physical.y,
                "width": b.capture_physical.width,
                "height": b.capture_physical.height,
            },
        })),
    })
}

/// JSON projection of the OS window geometry the aim conversion used.
#[cfg(windows)]
fn os_geometry_json(geometry: &OsWindowGeometry) -> Value {
    json!({
        "origin_x": geometry.origin_x,
        "origin_y": geometry.origin_y,
        "width": geometry.width,
        "height": geometry.height,
        "scale_factor": geometry.scale_factor,
    })
}

/// Records one `os_mouse_*` outcome into the leg record shape and
/// appends a problem when the button event did not inject.
#[cfg(windows)]
fn record_os_button_outcome(
    tag: &str,
    op: &str,
    result: Result<OsInputOutcome, ScenarioError>,
    problems: &mut Vec<String>,
) -> Value {
    match result {
        Ok(OsInputOutcome::Injected {
            action,
            commanded,
            cursor,
            detail,
        }) => json!({
            "op": op,
            "outcome": "injected",
            "action": action,
            "commanded": commanded,
            "cursor": cursor,
            "detail": detail,
        }),
        Ok(other) => {
            problems.push(format!("{tag}: {op} did not inject — {other:?}"));
            json!({"op": op, "outcome": format!("{other:?}")})
        }
        Err(error) => {
            problems.push(format!("{tag}: {op} failed — {error}"));
            json!({"op": op, "error": error.to_string()})
        }
    }
}

/// One painted-bounds aim + OS click leg: reads the paint oracle and
/// window geometry, injects the absolute pointer move, clicks
/// down/up, settles two drain boundaries, and drains the intents the
/// click minted. `mechanics` carries the honest lane verdict the
/// injection produced; semantic checks run afterwards through
/// [`settle_button_table_leg`].
#[cfg(windows)]
#[expect(clippy::too_many_lines)]
fn os_button_table_leg(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
    window: WindowId,
    tag: &str,
    component: &str,
    frac: (f64, f64),
) -> OsButtonTableLeg {
    let key = key(component);
    let mut record = json!({
        "leg": tag,
        "component": component,
        "frac": [frac.0, frac.1],
    });
    let mut problems: Vec<String> = Vec::new();
    let mut mechanics = "pass";
    let painted = match gui.painted_component(target, &key) {
        Ok(painted) => {
            record["painted"] = painted_target_json(&painted);
            Some(painted)
        }
        Err(error) => {
            record["painted_error"] = json!(error.to_string());
            problems.push(format!("{tag}: painted_component failed — {error}"));
            mechanics = "fail";
            None
        }
    };
    let geometry = match gui.window_geometry(window) {
        Ok(geometry) => {
            record["geometry"] = os_geometry_json(&geometry);
            Some(geometry)
        }
        Err(error) => {
            record["geometry_error"] = json!(error.to_string());
            problems.push(format!("{tag}: window_geometry failed — {error}"));
            mechanics = "fail";
            None
        }
    };
    let mut intents = Vec::new();
    let mut transport_conclusive = false;
    // Verify-and-retry aim: `os_pointer_move_to` reports `Injected`
    // with the cursor read-back, but `SendInput` can accept events the
    // OS later drops (Issue #552) — a click is only attributable to
    // the painted-bounds aim once the read-back lands on the commanded
    // point. Up to three absolute moves; persistent divergence is
    // transport evidence (`not_run`), never a product `fail`.
    let mut move_attempts: Vec<Value> = Vec::new();
    let mut landed: Option<(i32, i32)> = None;
    let mut move_honest: Option<&'static str> = None;
    for attempt in 1..=3 {
        match gui.os_pointer_move_to(target, &key, frac) {
            Ok(OsInputOutcome::Injected {
                commanded, cursor, ..
            }) => {
                let on_target = match (commanded, cursor) {
                    (Some((cx, cy)), Some((ux, uy))) => {
                        (cx - ux).abs() <= OS_AIM_TOLERANCE_PX
                            && (cy - uy).abs() <= OS_AIM_TOLERANCE_PX
                    }
                    _ => false,
                };
                move_attempts.push(json!({
                    "attempt": attempt,
                    "commanded": commanded,
                    "cursor": cursor,
                    "on_target": on_target,
                }));
                if on_target {
                    landed = commanded;
                    break;
                }
            }
            Ok(OsInputOutcome::NotRun { reason }) => {
                move_attempts
                    .push(json!({"attempt": attempt, "outcome": "not_run", "reason": reason}));
                move_honest = Some("not_run");
                problems.push(format!("{tag}: pointer move not_run — {reason}"));
                break;
            }
            Ok(OsInputOutcome::EnvironmentBlocked { detail }) => {
                move_attempts.push(json!({
                    "attempt": attempt,
                    "outcome": "environment_blocked",
                    "detail": detail,
                }));
                move_honest = Some("environment_blocked");
                problems.push(format!(
                    "{tag}: pointer move environment_blocked — {detail}"
                ));
                break;
            }
            Ok(OsInputOutcome::Unsupported { reason }) => {
                move_attempts
                    .push(json!({"attempt": attempt, "outcome": "unsupported", "reason": reason}));
                move_honest = Some("unsupported");
                problems.push(format!("{tag}: pointer move unsupported — {reason}"));
                break;
            }
            Ok(other) => {
                move_attempts.push(json!({"attempt": attempt, "outcome": format!("{other:?}")}));
                move_honest = Some("fail");
                problems.push(format!(
                    "{tag}: pointer move unexpected outcome — {other:?}"
                ));
                break;
            }
            Err(error) => {
                move_attempts.push(json!({"attempt": attempt, "error": error.to_string()}));
                move_honest = Some("fail");
                problems.push(format!("{tag}: pointer move failed — {error}"));
                break;
            }
        }
    }
    record["move_attempts"] = Value::Array(move_attempts);
    if let Some(reason) = move_honest {
        mechanics = reason;
    } else if landed.is_none() {
        mechanics = "not_run";
        problems.push(format!(
            "{tag}: pointer move never landed on the commanded point (transport)"
        ));
    }
    if let Some((cx, cy)) = landed {
        // Consistency check: recompute the physical point the aim
        // path must have used from the recorded painted bounds and
        // geometry — divergence means the injection did not aim at
        // the oracle's rectangle.
        if let (Some(painted), Some(geometry)) = (painted.as_ref(), geometry)
            && let Some(bounds) = painted.bounds
        {
            let rect = bounds.window_logical;
            let expected = (
                f64::from(geometry.origin_x)
                    + (rect.x + rect.width * frac.0) * geometry.scale_factor,
                f64::from(geometry.origin_y)
                    + (rect.y + rect.height * frac.1) * geometry.scale_factor,
            );
            let delta = (
                (expected.0 - f64::from(cx)).abs(),
                (expected.1 - f64::from(cy)).abs(),
            );
            record["aim_recompute"] = json!({
                "expected": [expected.0, expected.1],
                "commanded": [cx, cy],
                "delta_px": [delta.0, delta.1],
                "consistent": delta.0 <= 1.0 && delta.1 <= 1.0,
            });
            if delta.0 > 1.0 || delta.1 > 1.0 {
                problems.push(format!(
                    "{tag}: commanded ({cx}, {cy}) diverges from painted-bounds recompute ({:.1}, {:.1})",
                    expected.0, expected.1
                ));
                mechanics = "fail";
            }
        }
        let down = record_os_button_outcome(tag, "down", gui.os_mouse_down(target), &mut problems);
        record["down"] = down;
        if record["down"]["outcome"] == "injected" {
            record["up"] =
                record_os_button_outcome(tag, "up", gui.os_mouse_up(target), &mut problems);
        }
        // Post-click cursor read-back: the click does not move the
        // cursor, so divergence from the landed point means external
        // pointer motion raced the click — the leg's intent evidence
        // is then unattributable (`not_run`), not a product `fail`.
        let post_click = os_input::cursor_position().ok();
        record["post_click_cursor"] = json!(post_click);
        transport_conclusive = post_click.is_some_and(|(px, py)| {
            (px - cx).abs() <= OS_AIM_TOLERANCE_PX && (py - cy).abs() <= OS_AIM_TOLERANCE_PX
        });
        gui.settle().expect("settle leg click");
        gui.settle().expect("settle leg intent drain");
        intents = gui.drain_intents();
        record["intents"] = intents.iter().map(minted_intent_json).collect();
        for outcome in [record["down"].clone(), record["up"].clone()] {
            if let Some(reason) = outcome["outcome"].as_str()
                && reason != "injected"
            {
                mechanics = match reason {
                    r if r.starts_with("NotRun") => "not_run",
                    r if r.starts_with("EnvironmentBlocked") => "environment_blocked",
                    r if r.starts_with("Unsupported") => "unsupported",
                    _ => "fail",
                };
            }
        }
    }
    OsButtonTableLeg {
        record,
        intents,
        mechanics,
        transport_conclusive,
        problems,
    }
}

/// Semantic check for one completed leg: compares the drained intents
/// against `expected` (the `(kind, target, control_id, action, params)`
/// projection), optionally checks `observe().selected`/`phase` for the
/// component, writes `effect`/`leg_verdict`/`problems` into the record,
/// and returns the final leg verdict plus its problems.
#[cfg(windows)]
fn settle_button_table_leg(
    mut leg: OsButtonTableLeg,
    gui: &RealOsGuiTest,
    target: &ScenarioTarget,
    expected_intents: &Value,
    selected: Option<(&str, Option<usize>)>,
) -> (Value, &'static str, Vec<String>) {
    let tag = leg.record["leg"].as_str().unwrap_or("?").to_string();
    let rows = action_rows(&leg.intents);
    let intents_value = Value::Array(rows);
    leg.record["effect"] = json!({"action_intents": intents_value});
    let mut problems = leg.problems;
    let mut verdict = leg.mechanics;
    // Semantic assertions only downgrade a completed click chain
    // (`pass` mechanics). When the click could not be transported to a
    // verified on-target point, an intent mismatch is transport
    // evidence (`not_run`), and when mechanics already recorded an
    // honest non-pass the mismatch is noted without reclassifying it.
    if intents_value != *expected_intents {
        let detail = format!("{tag}: intents {intents_value} != expected {expected_intents}");
        if verdict == "pass" {
            if leg.transport_conclusive {
                problems.push(detail);
                verdict = "fail";
            } else {
                problems.push(format!(
                    "{detail} — post-click cursor diverged; transport inconclusive"
                ));
                verdict = "not_run";
            }
        } else {
            problems.push(format!("{detail} (leg mechanics: {verdict})"));
        }
    }
    if let Some((observe_key, want)) = selected {
        let snapshot = gui
            .observe(target, &key(observe_key))
            .expect("observe leg component");
        leg.record["effect"]["selected"] = json!(snapshot.selected);
        leg.record["effect"]["phase"] = json!(format!("{:?}", snapshot.phase));
        if verdict == "pass" && snapshot.selected != want {
            if leg.transport_conclusive {
                problems.push(format!(
                    "{tag}: selected {:?} != expected {want:?}",
                    snapshot.selected
                ));
                verdict = "fail";
            } else {
                problems.push(format!(
                    "{tag}: selected {:?} != expected {want:?} — transport inconclusive",
                    snapshot.selected
                ));
                verdict = "not_run";
            }
        }
    }
    leg.record["leg_verdict"] = json!(verdict);
    leg.record["problems"] = json!(problems);
    (leg.record, verdict, problems)
}

/// Session body for [`real_os_input_button_table`]: capability gate →
/// foreground → pointer preflight → four painted-bounds aim/click legs
/// → verdict JSON + driver-lab evidence. Honest early exits write
/// `unsupported`/`not_run`/`environment_blocked` and return; a
/// completed run writes `pass` or `fail`, and `fail` also panics so
/// the cargo lane reports the failure.
#[cfg(windows)]
#[expect(clippy::too_many_lines)]
fn os_button_table_session(gui: &mut RealOsGuiTest, view: ViewInstanceId) {
    let window = gui
        .windows()
        .into_iter()
        .next()
        .expect("one mounted window");
    let target = gui
        .resolve_target(&TargetQuery::new(window, view))
        .expect("resolve button/table target");
    let mut legs: Vec<Value> = Vec::new();
    let mut problems: Vec<String> = Vec::new();
    let mut scale_factor = None;
    let mut initial_foreground = None;
    let mut acquired_foreground = None;

    macro_rules! finish {
        ($verdict:expr, $cause:expr, $reasons:expr) => {{
            write_button_table_verdict(
                $verdict,
                $cause,
                $reasons,
                scale_factor,
                initial_foreground.as_ref(),
                acquired_foreground.as_ref(),
                gui.os_foreground_state(window).ok().as_ref(),
                &legs,
            );
            driver_lab::emit_evidence(
                "rf1248-real-os-button-table-aim",
                "real-os",
                "pass",
                $verdict,
                OS_INPUT_MECHANISM,
                &$reasons.join("; "),
            );
            if $verdict == "fail" {
                panic!(
                    "rf1248 button/table aim lane failed: {}",
                    $reasons.join("; ")
                );
            }
            return;
        }};
    }

    if !gui
        .capabilities()
        .contains(&ScenarioCapability::RealOsPointerOrKeyboard)
    {
        finish!(
            "unsupported",
            "unsupported_backend",
            &["adapter does not claim real-os-pointer-or-keyboard on this OS".to_string()]
        );
    }

    initial_foreground = gui.os_foreground_state(window).ok();
    let foreground = acquire_os_foreground(gui, window).expect("measure foreground");
    acquired_foreground = Some(foreground);
    if !foreground.is_target {
        finish!(
            "not_run",
            "foreground_unavailable",
            &[format!(
                "test window did not become foreground: {foreground:?}"
            )]
        );
    }

    let preflight = gui.os_input_preflight(PreflightScope::Pointer);
    if !preflight.effective {
        let reasons: Vec<String> = preflight
            .checks
            .iter()
            .filter(|c| !c.effective)
            .map(|c| format!("{}: {}", c.family, c.detail))
            .collect();
        finish!("environment_blocked", "preflight_ineffective", &reasons);
    }

    scale_factor = gui.window_geometry(window).ok().map(|g| g.scale_factor);

    // Preserve the user's cursor — restored on every exit path below.
    let saved_cursor = os_input::cursor_position().ok();

    // Baseline drain — mount/settle must not leak intents into a leg.
    gui.settle().expect("settle before legs");
    gui.settle().expect("settle before legs");
    let _ = gui.drain_intents();

    // Button leg — center aim must mint the spec's Action intent.
    let button = os_button_table_leg(gui, &target, window, "button-run", "run", (0.5, 0.5));
    let (record, verdict, leg_problems) = settle_button_table_leg(
        button,
        gui,
        &target,
        &json!([{
            "kind": "action",
            "target": "run.start",
            "control_id": "run",
            "action": "start",
            "params": {"dataset": "ds-1"},
        }]),
        Some(("run", None)),
    );
    legs.push(record);
    problems.extend(leg_problems);
    let mut worst = verdict;

    // Table header leg — a click inside the painted bounds but on the
    // non-interactive header band must mint zero intents (negative
    // control proving the aim lands precisely, not just inside the
    // component rect).
    let header = os_button_table_leg(gui, &target, window, "table-header", "jobs", (0.5, 0.125));
    let (record, verdict, leg_problems) =
        settle_button_table_leg(header, gui, &target, &json!([]), None);
    legs.push(record);
    problems.extend(leg_problems);
    worst = worst_verdict(worst, verdict);

    // Table row legs — row-band centers of the 4-band column
    // (header + 3 data rows at frac y = 0.125/0.375/0.625/0.875).
    // params.row is the component's own hit-test oracle, independent
    // of the computed aim point.
    for (tag, frac, row) in [("table-row0", 0.375, 0usize), ("table-row2", 0.875, 2usize)] {
        let leg = os_button_table_leg(gui, &target, window, tag, "jobs", (0.5, frac));
        let (record, verdict, leg_problems) = settle_button_table_leg(
            leg,
            gui,
            &target,
            &json!([{
                "kind": "action",
                "target": "jobs.select",
                "control_id": "jobs",
                "action": "select",
                "params": {"row": row},
            }]),
            Some(("jobs", Some(row))),
        );
        legs.push(record);
        problems.extend(leg_problems);
        worst = worst_verdict(worst, verdict);
    }

    // Best-effort cursor restore — evidence already records it.
    if let Some((x, y)) = saved_cursor {
        let _ = os_input::move_to(x, y);
    }

    finish!(worst, "none", &problems);
}

/// Worst-of aggregation for leg verdicts — `fail` dominates honest
/// non-pass classes, which dominate `pass`.
#[cfg(windows)]
fn worst_verdict<'a>(a: &'a str, b: &'a str) -> &'a str {
    const ORDER: [&str; 5] = [
        "pass",
        "unsupported",
        "not_run",
        "environment_blocked",
        "fail",
    ];
    let rank = |v: &str| ORDER.iter().position(|o| *o == v).unwrap_or(0);
    if rank(a) >= rank(b) { a } else { b }
}

/// Writes the `rf1248-real-os-button-table-aim/v1` verdict JSON when
/// the env gate names a path (or the default `evidence/rf1248/` lane
/// path). `verdict`/`failure_cause` use the task vocabulary
/// (`pass`/`fail`/`not_run`/`unsupported`/`environment_blocked`).
#[cfg(windows)]
#[expect(clippy::too_many_arguments)]
fn write_button_table_verdict(
    verdict: &str,
    failure_cause: &str,
    reasons: &[String],
    scale_factor: Option<f64>,
    initial_foreground: Option<&OsForegroundState>,
    acquired_foreground: Option<&OsForegroundState>,
    final_foreground: Option<&OsForegroundState>,
    legs: &[Value],
) {
    let path = std::env::var_os(OS_INPUT_BUTTON_TABLE_VERDICT_ENV).map_or_else(
        || PathBuf::from("evidence/rf1248/verdict-real-os-input-button-table-windows.json"),
        PathBuf::from,
    );
    let path = if path.is_absolute() {
        path
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create button/table verdict directory");
    }
    let environment = os_input_environment(scale_factor);
    let payload = json!({
        "schema": "rf1248-real-os-button-table-aim/v1",
        "issue": 1248,
        "scope": ["real_os_input_button_table"],
        "lane": "windows-sendinput-button-table-aim",
        "driver": "real-os",
        "input_method": "win32-SendInput",
        "input_method_note": "OS automation injection through the real foreground path — not physical manual input; distinct from GPUI simulate_* and ViewHost semantic dispatch",
        "fixture": {
            "manifest": "rvf.driver-lab.parity/v1",
            "file": "crates/ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json",
            "note": "canonical Fake/GPUI-simulated parity view (Issue #448): selectable jobs table with 3 data rows, run button, selectable tabs. This lane clicks only the table and button — the tabs strip stays mounted but unexercised.",
        },
        "generator": real_os_generation_provenance(
            "real_os_input_button_table",
            "this artifact covers only real_os_input_button_table; it does not aggregate other tests matched by the lane's real_os_input filter",
        ),
        "target_oracle_provenance": {
            "aim_api": "GpuiDriver::painted_input_target",
            "observation_api": "RealOsGuiTest::painted_component + RealOsGuiTest::window_geometry",
            "coordinate_path": "painted window_logical bounds + window_geometry physical client origin/scale factor -> Win32 SendInput physical screen pixels",
            "capture_physical_used": false,
            "aimed_components": [
                {"component": "run", "kind": "button", "frac": [0.5, 0.5]},
                {"component": "jobs", "kind": "table", "frac": [0.5, 0.125], "aim": "header band — negative control, must mint no intent"},
                {"component": "jobs", "kind": "table", "frac": [0.5, 0.375], "aim": "data row 0"},
                {"component": "jobs", "kind": "table", "frac": [0.5, 0.875], "aim": "data row 2"},
            ],
            "table_row_model": "header + 3 data rows share one borderless-gap flex column of equal row heights; band centers sit at frac y = 0.125/0.375/0.625/0.875. params.row in the minted intent is the component's own hit-test oracle — independent of the computed aim point.",
            "independent_effect_oracles": [
                "Action intents minted by the real OS click path (button target/action/params; table select row index)",
                "ComponentSnapshot.selected observed through the semantic port after each row click",
                "header-band click minting zero intents inside the same painted bounds",
            ],
            "transport_oracle": "cursor position read-back verifies SendInput effectiveness only; it shares the computed target coordinate and is not independent component-geometry evidence",
            "scale_factor_non_1": non_1_scale_coverage(&environment),
        },
        "verdict": verdict,
        "failure_cause": failure_cause,
        "reasons": reasons,
        "environment": environment,
        "foreground": {
            "initial": initial_foreground.map(foreground_json),
            "acquired": acquired_foreground.map(foreground_json),
            "final": final_foreground.map(foreground_json),
        },
        "legs": legs,
    });
    std::fs::write(
        &path,
        format!(
            "{}\n",
            serde_json::to_string_pretty(&payload).expect("verdict json")
        ),
    )
    .unwrap_or_else(|e| panic!("write button/table verdict {}: {e}", path.display()));
}

#[cfg(windows)]
fn focus_name_input(gui: &mut RealOsGuiTest, target: &ScenarioTarget) {
    for _ in 0..2 {
        assert_injected(gui.os_press_key(target, OsKey::Tab));
        gui.settle().expect("settle focus");
    }
}

#[cfg(windows)]
fn assert_os_clipboard_paste(gui: &mut RealOsGuiTest, target: &ScenarioTarget) {
    const TEXT: &str = "rvf1112";
    let key = key("name");
    let (draft, _) = gui
        .input_state(target, &key)
        .expect("draft")
        .expect("rendered Input");
    assert_injected(gui.os_paste(target));
    let expected = Some((format!("{draft}{TEXT}"), None));
    assert!(
        try_settle_until(
            gui,
            |g| g.input_state(target, &key).map(|value| value == expected),
            40
        )
        .expect("observe or settle until paste"),
        "expected the prepared clipboard text {TEXT:?} in {key}",
    );
    assert!(gui.drain_intents().is_empty(), "paste must not submit");
}

#[cfg(windows)]
fn assert_os_ime_commit(gui: &mut RealOsGuiTest, target: &ScenarioTarget) {
    let text = "\u{3042}";
    let (outcome, delivery) = gui.os_compose_input(target, text).expect("IME drive");
    assert!(
        matches!(
            outcome,
            ruviform_ui_gpui::os_ime::OsImeOutcome::Injected { .. }
        ),
        "{outcome:?}",
    );
    assert!(delivery.commit_confirmed(), "{delivery:?}");
    assert_eq!(
        gui.input_state(target, &ComponentKey::from("name"))
            .expect("IME draft"),
        Some((text.to_string(), None)),
    );
    assert!(gui.drain_intents().is_empty(), "IME commit must not submit");
    assert_injected(gui.os_press_key(target, OsKey::Enter));
    gui.settle().expect("settle IME submit");
    let intents = gui.drain_intents();
    assert_eq!(intents.len(), 1);
    let result = serde_json::to_value(&intents[0].intent).expect("IME action");
    assert_eq!(result["params"], json!({ "title": text }));
}

#[cfg(windows)]
fn foreground_json(state: &OsForegroundState) -> Value {
    json!({
        "window": state.window.to_string(),
        "target_os_handle": state.target_os_handle,
        "foreground_os_handle": state.foreground_os_handle,
        "foreground_process_id": state.foreground_process_id,
        "is_target": state.is_target,
    })
}

/// Machine-readable widget-lane verdict, deliberately separate from the
/// rf313/rf1248 scenario artifact whose declared scope is only
/// `real_os_input_scenario`.
#[cfg(windows)]
fn write_widget_input_verdict(
    verdict: &str,
    failure_cause: &str,
    reasons: &[String],
    initial_foreground: Option<&OsForegroundState>,
    acquired_foreground: Option<&OsForegroundState>,
    final_foreground: Option<&OsForegroundState>,
    cases_completed: usize,
) {
    let path = std::env::var_os("RUVIFORM_REAL_OS_INPUT_WIDGET_VERDICT").map_or_else(
        || {
            PathBuf::from(
                "evidence/rf313-os-capability-matrix/verdict-real-os-input-widget-windows.json",
            )
        },
        PathBuf::from,
    );
    let path = if path.is_absolute() {
        path
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path)
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create widget verdict directory");
    }
    let payload = json!({
        "schema": "rf1252-real-os-input-widget/v1",
        "issue": 1252,
        "scope": ["real_os_input_widget"],
        "lane": "windows-sendinput-input-widget",
        "driver": "real-os",
        "input_method": "win32-SendInput",
        "generator": real_os_generation_provenance(
            "real_os_input_widget",
            "this artifact covers only real_os_input_widget; the scenario verdict remains in verdict-real-os-input-windows.json",
        ),
        "verdict": verdict,
        "failure_cause": failure_cause,
        "reasons": reasons,
        "serialization": {
            "same_process": "static mutex in real_window.rs",
            "cargo_lane": "--test-threads=1",
        },
        "environment": os_input_environment(None),
        "foreground": {
            "initial": initial_foreground.map(foreground_json),
            "acquired": acquired_foreground.map(foreground_json),
            "final": final_foreground.map(foreground_json),
        },
        "cases_completed": cases_completed,
    });
    std::fs::write(
        &path,
        serde_json::to_string_pretty(&payload).expect("verdict json"),
    )
    .expect("write widget verdict");
}

/// Acquires OS foreground at most once. When the window is already
/// foreground (the normal case after creation) no activation request is
/// issued: on Windows `activate_window` queues an asynchronous
/// foreground workaround, and issuing it against an already-foreground
/// test window can race the lane's first injected keystroke. If the OS
/// refuses activation this returns the measured non-target state; the
/// caller classifies it as `not_run` rather than retrying.
fn acquire_os_foreground(
    gui: &mut RealOsGuiTest,
    window: WindowId,
) -> Result<OsForegroundState, ScenarioError> {
    if gui.window_os_foreground(window)? {
        return gui.os_foreground_state(window);
    }
    gui.request_focus(window, true)?;
    try_settle_until(gui, |g| g.window_os_foreground(window), 120)?;
    gui.os_foreground_state(window)
}

#[cfg(windows)]
fn assert_injected(outcome: Result<OsInputOutcome, ScenarioError>) {
    let outcome = outcome.expect("OS input injection");
    assert!(
        matches!(outcome, OsInputOutcome::Injected { .. }),
        "{outcome:?}"
    );
}

/// Environment record for the verdict JSON — measured values only;
/// `scale_factor` comes from the real capture meta when available.
fn os_input_environment(scale_factor: Option<f64>) -> Value {
    let host = os_input_host_env();
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "os_version": host["os_version"],
        "gpu": host["gpu"],
        "scale_factor": scale_factor,
        "revision": env!("CARGO_PKG_VERSION"),
        "timestamp_unix": std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    })
}

/// One early-out lane record: verdict JSON + driver-lab evidence row.
fn os_input_lane_result(
    verdict: &str,
    reasons: &[String],
    environment: &Value,
    preflight: Option<&PreflightReport>,
) {
    write_os_input_verdict(verdict, reasons, environment, preflight, &[], None);
    driver_lab::emit_evidence(
        "rf313-real-os-input",
        "real-os",
        "pass",
        verdict,
        OS_INPUT_MECHANISM,
        &reasons.join("; "),
    );
}

/// Session body: capability gate → focus → preflight → `run_scenario`
/// → verdict JSON + driver-lab evidence + the test's own assertion.
fn os_input_session(gui: &mut RealOsGuiTest, view: ViewInstanceId) {
    let window = gui
        .windows()
        .into_iter()
        .next()
        .expect("one mounted window");
    let target = gui
        .resolve_target(&TargetQuery::new(window, view))
        .expect("resolve input target");
    let environment = os_input_environment(None);

    // Capability honesty: no backend → require fails → `unsupported`.
    if !gui
        .capabilities()
        .contains(&ScenarioCapability::RealOsPointerOrKeyboard)
    {
        os_input_lane_result(
            "unsupported",
            &["adapter does not claim real-os-pointer-or-keyboard on this OS".to_string()],
            &environment,
            None,
        );
        return;
    }

    // Foreground window is a hard precondition for keyboard/button
    // delivery — refuse to inject at an unfocused window.
    let foreground = acquire_os_foreground(gui, window).expect("measure foreground");
    if !foreground.is_target {
        let reasons = vec![format!(
            "window {window} is not the foreground window: target hwnd {:?}, foreground hwnd {:?}, foreground pid {:?}",
            foreground.target_os_handle,
            foreground.foreground_os_handle,
            foreground.foreground_process_id,
        )];
        os_input_lane_result("not_run", &reasons, &environment, None);
        return;
    }

    // Issue #552 gate: injection acceptance ≠ effect.
    let preflight = gui.os_input_preflight(PreflightScope::PointerAndKeyboard);
    if !preflight.effective {
        let reasons: Vec<String> = preflight
            .checks
            .iter()
            .filter(|c| !c.effective)
            .map(|c| format!("{}: {}", c.family, c.detail))
            .collect();
        os_input_lane_result(
            "environment_blocked",
            &reasons,
            &environment,
            Some(&preflight),
        );
        return;
    }

    // Preserve the user's cursor — the session restores it on exit.
    let saved_cursor = os_input::cursor_position().ok();

    let spec = ScenarioSpec::new(
        RunId::new("run-rf313-os-input"),
        ScenarioId::new("rf313-real-os-input"),
    )
    .require(ScenarioCapability::RealOsPointerOrKeyboard)
    .require(ScenarioCapability::SemanticAction)
    .timeout_ms(60_000);
    let report = run_scenario(gui, &spec, |gui| os_input_scenario_body(gui, &target));

    // Best-effort cursor restore — evidence already records it.
    if let Some((x, y)) = saved_cursor {
        let _ = os_input::move_to(x, y);
    }

    let verdict = match report.verdict {
        ScenarioVerdict::Blocked => "environment_blocked",
        other => other.as_str(),
    };
    let reasons: Vec<String> = report.detail.iter().cloned().collect();
    let run_log: Vec<Value> = report
        .observed
        .as_ref()
        .and_then(|v| v.get("run_log").and_then(Value::as_array))
        .cloned()
        .unwrap_or_default();
    write_os_input_verdict(
        verdict,
        &reasons,
        &os_input_environment(gui.last_capture_meta().map(|m| m.scale_factor)),
        Some(&preflight),
        &run_log,
        Some(&report),
    );
    driver_lab::emit_evidence(
        "rf313-real-os-input",
        "real-os",
        "pass",
        verdict,
        OS_INPUT_MECHANISM,
        &format!(
            "RealOsPointerOrKeyboard OS-injection scenario: {}",
            report.detail.clone().unwrap_or_else(|| verdict.to_string())
        ),
    );
    match report.verdict {
        ScenarioVerdict::Pass
        | ScenarioVerdict::NotRun
        | ScenarioVerdict::Unsupported
        | ScenarioVerdict::Blocked => {}
        other => panic!(
            "OS-injection scenario failed on an unblocked Windows host ({other:?}): {:?}",
            report.detail
        ),
    }
}

/// Records one `os_*` outcome into the run log. `Err` propagates —
/// contract failures are `fail`. `Ok(non-Injected)` records the
/// honest lane verdict the sequence must halt with.
fn record_os_step(
    tag: &str,
    result: Result<OsInputOutcome, ScenarioError>,
    log: &mut Vec<Value>,
    problems: &mut Vec<String>,
) -> Result<Option<ScenarioVerdict>, ScenarioError> {
    match result? {
        OsInputOutcome::Injected {
            action,
            commanded,
            cursor,
            detail,
        } => {
            log.push(json!({
                "channel": "os-injection", "op": tag, "action": action,
                "commanded": commanded, "cursor": cursor, "detail": detail,
            }));
            Ok(None)
        }
        OsInputOutcome::EnvironmentBlocked { detail } => {
            log.push(json!({"channel": "os-injection", "op": tag, "outcome": "environment_blocked", "detail": detail}));
            problems.push(format!("{tag}: environment_blocked — {detail}"));
            Ok(Some(ScenarioVerdict::Blocked))
        }
        OsInputOutcome::Unsupported { reason } => {
            log.push(json!({"channel": "os-injection", "op": tag, "outcome": "unsupported", "detail": reason}));
            problems.push(format!("{tag}: unsupported — {reason}"));
            Ok(Some(ScenarioVerdict::Unsupported))
        }
        OsInputOutcome::NotRun { reason } => {
            log.push(json!({"channel": "os-injection", "op": tag, "outcome": "not_run", "detail": reason}));
            problems.push(format!("{tag}: not_run — {reason}"));
            Ok(Some(ScenarioVerdict::NotRun))
        }
        other => {
            log.push(
                json!({"channel": "os-injection", "op": tag, "outcome": format!("{other:?}")}),
            );
            problems.push(format!("{tag}: unexpected outcome {other:?}"));
            Ok(Some(ScenarioVerdict::Fail))
        }
    }
}

/// The scenario body run by `run_scenario`: keyboard traversal +
/// step commits, a pointer drag on `gain`, a click on `seek`, then
/// the receipt/display leg. Returns the honest verdict —
/// `EnvironmentBlocked`/`NotRun`/`Unsupported` outcomes never reach
/// `Err` (they are evidence, not contract failures).
fn os_input_scenario_body(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
) -> Result<ScenarioOutcome, ScenarioError> {
    let mut run_log: Vec<Value> = vec![];
    let mut problems: Vec<String> = vec![];
    let mut stop: Option<ScenarioVerdict> = None;

    // Run the op, record its outcome, settle two drain boundaries so
    // the OS-delivered event lands before the next injection.
    macro_rules! os_step {
        ($gui:expr, $tag:literal, $result:expr) => {{
            let result = $result;
            if stop.is_none()
                && let Some(v) = record_os_step($tag, result, &mut run_log, &mut problems)?
            {
                stop = Some(v);
            }
            $gui.settle()?;
            $gui.settle()?;
        }};
    }

    // Keyboard leg — Issue #451 traversal + #479 step commits.
    os_step!(gui, "tab-1", gui.os_press_key(target, OsKey::Tab));
    os_step!(gui, "right", gui.os_press_key(target, OsKey::Right));
    os_step!(gui, "tab-2", gui.os_press_key(target, OsKey::Tab));
    os_step!(gui, "left", gui.os_press_key(target, OsKey::Left));

    // Pointer leg — drag `gain` down-to-up, click `seek` near 0.8.
    os_step!(
        gui,
        "gain-move",
        gui.os_pointer_move_to(target, &key("gain"), (0.5, 0.75))
    );
    os_step!(gui, "gain-down", gui.os_mouse_down(target));
    os_step!(
        gui,
        "gain-drag",
        gui.os_pointer_move_to(target, &key("gain"), (0.5, 0.25))
    );
    os_step!(gui, "gain-up", gui.os_mouse_up(target));
    os_step!(
        gui,
        "seek-move",
        gui.os_pointer_move_to(target, &key("seek"), (0.8, 0.5))
    );
    os_step!(gui, "seek-down", gui.os_mouse_down(target));
    os_step!(gui, "seek-up", gui.os_mouse_up(target));

    if let Some(verdict) = stop {
        let mut outcome = ScenarioOutcome::new(verdict);
        outcome.observed = Some(json!({"run_log": run_log}));
        outcome.detail = Some(problems.join("; "));
        return Ok(outcome);
    }

    // IPC leg — the real bindings minted intents from OS input.
    let intents = gui.drain_intents();
    let commits = commit_rows(&intents);
    run_log.push(json!({
        "channel": "ipc",
        "intents": intents.iter().map(|m| json!({
            "command_id": m.command_id,
            "expect_receipt": m.expect_receipt,
            "intent": format!("{:?}", m.intent),
        })).collect::<Vec<_>>(),
    }));
    problems.extend(check_os_input_intents(&intents, &commits));

    let receipts = os_input_receipt_leg(gui, target, &intents, &mut run_log, &mut problems)?;

    // Display leg — a real OS capture proves the window is live
    // (capture is #314 evidence; here it documents the display end).
    match gui.capture_frame(target)? {
        CaptureOutcome::Captured(_) => {
            run_log.push(json!({"channel": "os-capture", "outcome": "captured"}));
        }
        other => {
            run_log.push(json!({"channel": "os-capture", "outcome": format!("{other:?}")}));
            problems.push(format!("capture_frame did not produce pixels: {other:?}"));
        }
    }

    let mut outcome = ScenarioOutcome::new(if problems.is_empty() {
        ScenarioVerdict::Pass
    } else {
        ScenarioVerdict::Fail
    });
    outcome.targets = vec![target.clone()];
    outcome.receipts = receipts;
    outcome.expected = Some(json!({
        "gain": {"keyboard_commit": 0.55, "pointer_commit": 0.75},
        "seek": {"keyboard_commit": 0.45, "pointer_commit": 0.80},
        "receipt_phase": "Applied",
        "channels": ["os-injection", "ipc", "os-capture"],
    }));
    outcome.observed = Some(json!({
        "run_log": run_log,
        "commits": commits.iter().map(|(c, v, a, g)| json!({
            "control_id": c, "normalized": v, "atomic": a, "gesture": g,
        })).collect::<Vec<_>>(),
    }));
    outcome
        .evidence
        .push("verdict:rf313-real-os-input-scenario".to_string());
    outcome.detail = if problems.is_empty() {
        Some(
            "keyboard + pointer OS-injection chain, intents, receipt and display legs verified"
                .to_string(),
        )
    } else {
        Some(problems.join("; "))
    };
    Ok(outcome)
}

/// Verifies the minted intents against the input oracle: keyboard
/// steps are atomic Begin+Commit pairs (gain 0.55, seek 0.45);
/// pointer gestures are non-atomic Begin+Commit on one `gesture_id`
/// (gain ≈0.75, seek ≈0.80). Returns the problems found.
fn check_os_input_intents(
    intents: &[ruviform_ui_test::MintedIntent],
    commits: &[(String, f64, bool, String)],
) -> Vec<String> {
    let begins = begin_rows(intents);
    let mut problems = Vec::new();
    let approx = |v: f64, want: f64| (v - want).abs() <= 0.02;
    for (control, want) in [("gain", 0.55), ("seek", 0.45)] {
        let Some((_, got, atomic, _)) = commits.iter().find(|(c, _, _, _)| c == control) else {
            problems.push(format!("no commit intent observed for {control}"));
            continue;
        };
        if !approx(*got, want) {
            problems.push(format!("{control} commit {got} != expected {want}"));
        }
        if !atomic {
            problems.push(format!("{control} keyboard commit not atomic"));
        }
        if !begins.iter().any(|(c, _, a, _)| c == control && *a) {
            problems.push(format!("{control} keyboard begin missing/not atomic"));
        }
    }
    for (control, want) in [("gain", 0.75), ("seek", 0.80)] {
        let commit = commits
            .iter()
            .rev()
            .find(|(c, _, atomic, _)| c == control && !atomic);
        let Some((_, got, _, gesture)) = commit else {
            problems.push(format!("no non-atomic commit observed for {control}"));
            continue;
        };
        if !approx(*got, want) {
            problems.push(format!("{control} pointer commit {got} != expected {want}"));
        }
        if !begins
            .iter()
            .any(|(c, _, a, g)| c == control && !a && g == gesture)
        {
            problems.push(format!(
                "{control} pointer begin missing for gesture {gesture}"
            ));
        }
    }
    problems
}

/// Receipt leg — answers the binding's `expect_receipt` commit for
/// `seek`, then the view must observe `CommandPhase::Applied`.
/// Returns the receipts recorded onto the outcome.
fn os_input_receipt_leg(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
    intents: &[ruviform_ui_test::MintedIntent],
    run_log: &mut Vec<Value>,
    problems: &mut Vec<String>,
) -> Result<Vec<CommandReceipt>, ScenarioError> {
    let mut receipts = Vec::new();
    // The head record is the newest receipt-expecting command — the
    // receipt must answer it for the phase to read `Applied`.
    if let Some(minted) = intents.iter().rev().find(|m| {
        m.expect_receipt
            && matches!(&m.intent, CommandIntent::Commit { control_id, .. }
                if control_id == "seek")
    }) {
        let event = Event::result_ok(
            minted.command_id.clone(),
            json!({"status": "applied", "revision": 1}),
        );
        if let Some(receipt) = CommandReceipt::from_result(&event) {
            receipts.push(receipt);
        }
        gui.post_event(target, &event)?;
        gui.settle()?;
        gui.settle()?;
        let snapshot = gui.observe(target, &key("seek"))?;
        run_log.push(json!({
            "channel": "ipc",
            "receipt": "posted",
            "seek_phase": format!("{:?}", snapshot.phase),
        }));
        if snapshot.phase != CommandPhase::Applied {
            problems.push(format!(
                "seek phase after receipt is {:?}, expected Applied",
                snapshot.phase
            ));
        }
    } else {
        problems.push("no expect_receipt commit for seek — receipt leg unproven".to_string());
    }
    Ok(receipts)
}

/// Real keyboard only. Never substitute semantic actions when activation,
/// foreground or keyboard preflight is unavailable.
#[cfg(windows)]
#[test]
fn real_os_input_button_table_keyboard() {
    let _guard = real_os_input_lock();
    let fx: Value = serde_json::from_str(include_str!(
        "../../ruviform-ui-test/fixtures/driver-lab/parity/selection-command.json"
    ))
    .unwrap();
    let view = ViewInstanceId::new(1403).unwrap();
    let mut host = ViewHost::new(view, AttachEpochAllocator::new().mint());
    host.mount(serde_json::from_value(fx["view"].clone()).unwrap())
        .unwrap();
    host.drain_events();
    let record = |verdict: &str, note: &str| {
        driver_lab::emit_evidence(
            "rf1403-button-table-keyboard",
            "real-os",
            "pass",
            verdict,
            OS_INPUT_MECHANISM,
            note,
        );
    };
    let result = RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount { host, theme: None },
        }],
        RealWindowOptions::default(),
        move |gui| {
            let w = gui.windows()[0];
            let target = gui.resolve_target(&TargetQuery::new(w, view)).unwrap();
            if !gui
                .capabilities()
                .contains(&ScenarioCapability::RealOsPointerOrKeyboard)
            {
                return record("unsupported", "no real keyboard capability");
            }
            if !acquire_os_foreground(gui, w).is_ok_and(|fg| fg.is_target)
                || !gui.os_input_preflight(PreflightScope::Keyboard).effective
            {
                return record(
                    "environment_blocked",
                    "foreground or keyboard preflight unavailable",
                );
            }
            gui.settle().unwrap();
            assert_eq!(gui.drain_intents().len(), 0);
            let mut counts = [0; 6];
            let mut intents = Vec::new();
            for (count, k) in counts.iter_mut().zip([
                OsKey::Tab,
                OsKey::Down,
                OsKey::Enter,
                OsKey::Tab,
                OsKey::Space,
                OsKey::Enter,
            ]) {
                if !gui.window_os_foreground(w).unwrap_or(false) {
                    return record("not_run", "foreground lost");
                }
                match gui.os_press_key(&target, k).expect("OS key transport") {
                    OsInputOutcome::Injected { .. } => {}
                    other => return record("not_run", &format!("{}: {other:?}", k.name())),
                }
                gui.settle().unwrap();
                gui.settle().unwrap();
                let step = gui.drain_intents();
                *count = step.len();
                intents.extend(step);
            }
            let observed = gui.observe(&target, &ComponentKey::from("jobs")).unwrap();
            let table = json!({"kind":"action","control_id":"jobs","target":"jobs.select","action":"select","params":{"row":1}});
            let button = json!({"kind":"action","control_id":"run","target":"run.start","action":"start","params":{"dataset":"ds-1"}});
            let ok = receipts::keyboard_counts_match(counts)
                && observed.selected == Some(1)
                && intents.iter().all(|i| i.expect_receipt)
                && action_rows(&intents) == [table, button.clone(), button];
            record(
                if ok { "pass" } else { "fail" },
                &format!(
                    "actions={} per_key={counts:?} selected={:?}",
                    intents.len(),
                    observed.selected
                ),
            );
            assert!(ok, "real keyboard did not produce the expected actions");
        },
    );
    if let Err(e) = result {
        record("environment_blocked", &format!("session unavailable: {e}"));
    }
}

/// Native-only lane. Each measurement has its own verdict; a missing IME,
/// second DPI or framebuffer must not be counted as a passing check.
#[cfg(windows)]
#[test]
fn real_os_input_text_area() {
    let _guard = real_os_input_lock();
    let view = ViewInstanceId::new(1352).unwrap();
    let mut epochs = AttachEpochAllocator::new();
    let mounts = (0..2)
        .map(|index| {
            let mut host = ViewHost::new(view, epochs.mint());
            host.mount(
                serde_json::from_value(json!({"root":{
                   "type":"text_area","key":"body","document_id":"doc","revision":1,
                   "text":"A😀\nあ","target":"doc","action":"write","read_only":false,
                   "label":"Script","a11y":{},"max_bytes":128,"history_bytes":1024
                }}))
                .unwrap(),
            )
            .unwrap();
            host.drain_events();
            RealWindowMount {
                window: WindowSpec {
                    title: format!("TextArea {index}"),
                    ..WindowSpec::default()
                },
                view: ViewMount { host, theme: None },
            }
        })
        .collect();
    let mut legs = receipts::TextAreaLegs::default();
    let result = RealOsGuiTest::run(mounts, RealWindowOptions::default(), |gui| {
        let windows = gui.windows();
        assert_eq!(windows.len(), 2);
        let targets = windows
            .iter()
            .map(|w| gui.resolve_target(&TargetQuery::new(*w, view)).unwrap())
            .collect::<Vec<_>>();
        let saved = os_input::cursor_position().ok();
        let result = drive_text_area(gui, &targets, &mut legs);
        if let Some((x, y)) = saved {
            let _ = os_input::move_to(x, y);
        }
        result
    });
    let (verdict, note) = match result {
        Ok(Ok(())) => (
            "pass",
            "two pinned windows; physical selection and exact Ctrl+Enter action".to_string(),
        ),
        Ok(Err(reason)) => ("not_run", reason),
        Err(error) => ("environment_blocked", error.to_string()),
    };
    for (leg, observed, detail) in legs.complete(&note) {
        text_area_evidence(leg, observed, &detail);
    }
    text_area_evidence("keyboard", verdict, &note);
}

#[cfg(windows)]
fn text_area_evidence(leg: &str, verdict: &str, note: &str) {
    driver_lab::emit_evidence(
        &format!("rf1352-text-area-{leg}"),
        "real-os",
        "pass",
        verdict,
        OS_INPUT_MECHANISM,
        note,
    );
}

#[cfg(windows)]
fn require_real_injection(outcome: Result<OsInputOutcome, ScenarioError>) -> Result<(), String> {
    match outcome.expect("OS input transport") {
        OsInputOutcome::Injected { .. } => Ok(()),
        other => Err(format!("OS input unavailable: {other:?}")),
    }
}

#[cfg(windows)]
fn measure_text_area_selection(
    gui: &mut RealOsGuiTest,
    targets: &[ScenarioTarget],
    key: &ComponentKey,
) -> Result<(&'static str, String), String> {
    let mut scales = Vec::new();
    for target in targets {
        if !acquire_os_foreground(gui, target.window).is_ok_and(|s| s.is_target)
            || !gui
                .os_input_preflight(PreflightScope::PointerAndKeyboard)
                .effective
        {
            return Err("foreground or input preflight unavailable".into());
        }
        gui.settle().unwrap();
        scales.push(
            gui.window_geometry(target.window)
                .map_err(|e| e.to_string())?
                .scale_factor,
        );
        // Right of the last glyph on the first row must collapse at byte 5.
        require_real_injection(gui.os_pointer_move_to(target, key, (0.75, 0.06)))?;
        require_real_injection(gui.os_mouse_down(target))?;
        require_real_injection(gui.os_mouse_up(target))?;
        assert!(
            try_settle_until(
                gui,
                |g| g
                    .text_area_state(target, key)
                    .map(|state| state.is_some_and(|s| s.painted
                        && s.selection == ruviform_ui::text_edit::TextSelection::caret(5))),
                40
            )
            .unwrap(),
            "pointer did not select first-line end"
        );
    }
    Ok(if scales[0].to_bits() == scales[1].to_bits() {
        ("not_run", format!("same measured scale: {scales:?}"))
    } else {
        ("pass", format!("both measured selections at {scales:?}"))
    })
}

#[cfg(windows)]
fn drive_text_area(
    gui: &mut RealOsGuiTest,
    targets: &[ScenarioTarget],
    legs: &mut receipts::TextAreaLegs,
) -> Result<(), String> {
    let key = ComponentKey::from("body");
    legs.dpi = Some(measure_text_area_selection(gui, targets, &key)?);
    let (sibling, target) = (&targets[0], &targets[1]);
    let before = gui
        .text_area_state(sibling, &key)
        .unwrap()
        .expect("sibling");
    let frame = gui.capture_frame(target).unwrap();
    require_real_injection(gui.os_press_key(target, OsKey::Enter))?;
    assert!(
        try_settle_until(
            gui,
            |g| g
                .text_area_state(target, &key)
                .map(|s| s.is_some_and(|s| s.text == "A😀\n\nあ" && s.selection.head == 6)),
            40
        )
        .unwrap(),
        "Enter must add a newline"
    );
    let (outcome, delivery) = gui.os_type_composition(target, "ka").unwrap();
    let (text, caret) = if matches!(
        outcome,
        ruviform_ui_gpui::os_ime::OsImeOutcome::Injected { .. }
    ) {
        assert!(delivery.commit_confirmed(), "{delivery:?}");
        let committed = try_settle_until(
            gui,
            |g| {
                g.text_area_state(target, &key).map(|s| {
                    s.is_some_and(|s| {
                        s.painted
                            && s.marked_updates > 0
                            && !s.composing
                            && s.text == "A😀\nか\nあ"
                            && s.selection.head == 9
                    })
                })
            },
            40,
        )
        .unwrap();
        let state = gui.text_area_state(target, &key).unwrap();
        assert!(
            committed,
            "composition and final draft not both observed: state={state:?} delivery={delivery:?}"
        );
        legs.ime = Some((
            "pass",
            "marked update, keystroke-driven IME delivery, committed draft and byte caret".into(),
        ));
        ("A😀\nか\nあ", 9)
    } else {
        legs.ime = Some(("not_run", format!("{outcome:?}")));
        ("A😀\n\nあ", 6)
    };
    gui.settle().unwrap();
    if let (CaptureOutcome::Captured(a), CaptureOutcome::Captured(b)) =
        (frame, gui.capture_frame(target).unwrap())
    {
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        assert_ne!(a.pixels(), b.pixels(), "no visual change");
        legs.pixels = Some((
            "pass",
            "equal-sized before/after frames differ; text and selection checked separately".into(),
        ));
    } else {
        legs.pixels = Some(("not_run", "one or both real captures unavailable".into()));
    }
    assert!(gui.drain_intents().is_empty(), "input must not submit");
    require_real_injection(gui.os_commit_text_area(target))?;
    gui.settle().unwrap();
    gui.settle().unwrap();
    let intents = gui.drain_intents();
    assert_eq!(intents.len(), 1);
    assert!(intents[0].expect_receipt);
    let intent = serde_json::to_value(&intents[0].intent).unwrap();
    assert_eq!(intent["kind"], "action");
    assert_eq!(intent["control_id"], "body");
    assert_eq!(intent["target"], "doc");
    assert_eq!(intent["action"], "write");
    assert_eq!(
        intent["params"],
        json!({"document_id":"doc","base_revision":"1","text":text,"anchor":caret,"head":caret})
    );
    assert_eq!(gui.text_area_state(sibling, &key).unwrap(), Some(before));
    Ok(())
}

/// Retire and re-create a captured control before releasing the actual
/// pointer. Semantic dispatch cannot prove focus traversal on the OS queue.
#[cfg(windows)]
#[test]
fn real_os_input_reconcile_drag() {
    let _guard = real_os_input_lock();
    let view = ViewInstanceId::new(1399).unwrap();
    let mut host = ViewHost::new(view, AttachEpochAllocator::new().mint());
    host.mount(os_input_spec()).unwrap();
    host.drain_events();
    let record = |verdict: &str, note: &str| {
        driver_lab::emit_evidence(
            "rf1399-reconcile-drag",
            "real-os",
            "pass",
            verdict,
            OS_INPUT_MECHANISM,
            note,
        );
    };
    let result = RealOsGuiTest::run(
        vec![RealWindowMount {
            window: WindowSpec::default(),
            view: ViewMount { host, theme: None },
        }],
        RealWindowOptions::default(),
        move |gui| {
            let window = gui.windows()[0];
            if !acquire_os_foreground(gui, window).is_ok_and(|fg| fg.is_target)
                || !gui
                    .os_input_preflight(PreflightScope::PointerAndKeyboard)
                    .effective
            {
                return record("not_run", "foreground or input preflight unavailable");
            }
            let target = gui.resolve_target(&TargetQuery::new(window, view)).unwrap();
            gui.settle().unwrap();
            let saved = os_input::cursor_position().ok();
            let result = retire_during_pointer_capture(gui, &target);
            if let Some((x, y)) = saved {
                let _ = os_input::move_to(x, y);
            }
            match result {
                Ok(()) => record(
                    "pass",
                    "gain: one drag begin; removed, restored, released without commit; one keyboard commit after Tab",
                ),
                Err(note) => record("not_run", &note),
            }
        },
    );
    if let Err(error) = result {
        record("environment_blocked", &error.to_string());
    }
}

#[cfg(windows)]
fn retire_during_pointer_capture(
    gui: &mut RealOsGuiTest,
    target: &ScenarioTarget,
) -> Result<(), String> {
    let mut replacement = os_input_spec();
    let ComponentSpec::Panel(panel) = &mut replacement.root else {
        unreachable!()
    };
    panel.children.remove(0);
    require_real_injection(gui.os_pointer_move_to(target, &key("gain"), (0.5, 0.6)))?;
    require_real_injection(gui.os_mouse_down(target))?;
    // Do not panic on a failed update/settle while the pointer is down.
    let mutation = (|| -> Result<(), ScenarioError> {
        gui.settle()?;
        gui.update_view(target.window, replacement)?;
        gui.settle()?;
        gui.update_view(target.window, os_input_spec())?;
        gui.settle()?;
        Ok(())
    })();
    let gesture = gui.drain_intents();
    require_real_injection(gui.os_mouse_up(target))?;
    mutation.expect("apply replacement and restore");
    gui.settle().unwrap();
    gui.settle().unwrap();
    assert!(
        gui.drain_intents().is_empty(),
        "release revived a retired operation"
    );
    let begins = begin_rows(&gesture);
    assert_eq!(begins.len(), 1);
    assert_eq!(begins[0].0, "gain");
    assert!(!begins[0].2);
    assert!(
        commit_rows(&gesture).is_empty(),
        "release revived stale drag"
    );
    require_real_injection(gui.os_press_key(target, OsKey::Tab))?;
    gui.settle().unwrap();
    assert!(gui.drain_intents().is_empty(), "Tab emitted a command");
    require_real_injection(gui.os_press_key(target, OsKey::Right))?;
    gui.settle().unwrap();
    gui.settle().unwrap();
    let keys = gui.drain_intents();
    let commits = commit_rows(&keys);
    let begins = begin_rows(&keys);
    assert_eq!(begins.len(), 1);
    assert_eq!(commits.len(), 1);
    assert_eq!(begins[0].0, "gain");
    assert!(begins[0].2);
    assert_eq!(begins[0].3, commits[0].3);
    assert!(commits[0].2);
    assert_eq!(commits[0].0, "gain");
    Ok(())
}
