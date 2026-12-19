//! RF#1726 B0 isolated direct-attach `PoC`.
//!
//! This module is the test-only comparison lane for a scoped exception to
//! the production cross-process parentage ban. It measures explicit
//! arms against the same `test_editor` logical instance contract:
//!
//! - `a0-l0-dock`: the existing in-process L0 dock arm;
//! - `d-l1-floating`: the production independent L1 floating arm,
//!   including explicit focus delivery and ownerless host
//!   minimize/restore/z-order evidence;
//! - `b0-l1-direct`: the B0 test-only runner's direct standard embedded
//!   attach beneath the real GPUI dock `NativeSlot` container;
//! - `b1-l1-detach-input`: the same direct attach, followed by an
//!   orchestrator-side `AttachThreadInput(..., FALSE)` experiment and
//!   focus/popup re-attachment probes.
//!
//! The production runner and production capability contract are not
//! modified. Evidence is JSONL and deliberately separates the requirement
//! verdict from the runtime observation; a hang propagation or a refusal
//! is data, never a silent skip. All OS input rows record their injection
//! provenance. Nothing in this module is a production API.

#![cfg(windows)]
#![expect(unsafe_code)]
#![expect(clippy::cast_possible_truncation)]
#![expect(clippy::cast_precision_loss)]
#![expect(clippy::cast_sign_loss)]
#![expect(clippy::too_many_lines)]

use std::collections::VecDeque;
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_clap::host::ClapLibrary;
use ruviform_plugin_core::wire;
use ruviform_plugin_core::{
    AdapterIdentity, Event as PluginEvent, EventKind, EventList, HostInput, HostOutput,
    LifecycleState, ParamEvent, ParamId, ParamValue, PluginDescriptor, PluginFactory,
    ProcessConfig,
};
use ruviform_plugin_host::{
    AttachMode, AudioCounterSnapshot, EditorCapabilities, EditorOpError, EditorSessionError,
    EditorSessionOps, EditorSize, EndpointBounds, GuiFocusTarget, GuiKeyDirection, GuiKeyEvent,
    GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind, GuiPopupKind, HostCommand,
    HostError, HostNotification, HostReply, InProcessEditorOps, InProcessHost, L1ArtifactLauncher,
    L1EditorOps, MonitoredCommandError, OutOfProcessIsolation, OutOfProcessSpec, ParentLease,
    ParentSlotLease, PluginEditorSessionId, PluginEditorSessions, PluginEndpoint, PluginHandle,
    PluginHost, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability, ResponsivenessPolicy, RestartPolicy, RestartRecipe,
    SupervisedId, SupervisionEvent,
};
use ruviform_plugin_vst3::host::Vst3Library;
use ruviform_ui::dock::{Axis, ViewInstanceId};
use ruviform_ui::native_slot::{
    LeaseRetirementOutcome, LogicalRect, SlotCapabilities, SlotGeometry, SlotLease, SlotSpec,
    SlotVisibility, Support, SurfaceSlotId,
};
use ruviform_ui::view::{
    A11ySpec, AttachEpochAllocator, ComponentKey, ComponentSpec, ComponentVisualState,
    NativeSlotSpec, PanelSpec, SplitSpec, TabSpec, TabsSpec, ViewHost, ViewSpec,
};
use ruviform_ui::{LogicalPosition, WindowId, WindowSpec};
use ruviform_ui_gpui::{
    OsForegroundState, RealOsGuiTest, RealWindowMount, RealWindowOptions, ViewMount,
};
use ruviform_ui_test::scenario::plugin_dock::{PLUGIN_DOCK_SLOT_KEY, PluginArtifactEvidence};
use ruviform_ui_test::{SemanticGuiTest, try_settle_until};
use serde_json::{Value, json};

use crate::artifact;
use crate::b2::{
    Completion, CompletionKind, Dispatcher, ReplyVerdict, SubmitOutcome, classify_reply,
};
use crate::b2_host::{B2BackendConfig, B2HostBackend, B2Op, B2Output};
use crate::c2_poc::win32;
use crate::ospix::{self, PixelCapture};

#[cfg(feature = "c4-device")]
pub mod rf1733;
mod uia;

/// Evidence schema version. Consumers must compare the whole string.
pub const SCHEMA: &str = "rf1726-b0/v1";
/// VST3 editor child class.
const VST3_EDITOR_CLASS: &str = "RuviformTestEditor";
/// CLAP editor child class.
const CLAP_EDITOR_CLASS: &str = "RuviformClapTestEditor";
/// Production VST3 fixture runner executable stem.
const PRODUCTION_VST3_RUNNER_STEM: &str = "ruviform-plugin-test-vst3-l1-runner";
/// Production CLAP fixture runner executable stem.
const PRODUCTION_CLAP_RUNNER_STEM: &str = "ruviform-plugin-test-clap-l1-runner";
/// Production generic VST3 artifact runner executable stem.
const PRODUCTION_VST3_ARTIFACT_RUNNER_STEM: &str = "ruviform-plugin-vst3-artifact-runner";
/// Production generic CLAP artifact runner executable stem.
const PRODUCTION_CLAP_ARTIFACT_RUNNER_STEM: &str = "ruviform-plugin-clap-artifact-runner";
/// The explicit B0 test-only runner executable stem.
const B0_RUNNER_STEM: &str = "plugin-dock-b0-l1-runner";
/// Shared fixture fault parameter id.
const FAULT_PARAM: ParamId = ParamId(0);
/// Audio block used by the lane. Small enough to bound one wedged call.
const BLOCK_FRAMES: usize = 128;
const BLOCK_FRAMES_U32: u32 = 128;
/// Fixture normalized fault values.
const FAULT_HANG: f64 = 0.375;
const FAULT_ABORT: f64 = 0.125;
/// Synthetic input key (`A` / `VK_A`).
const KEY_A: i16 = 0x41;
/// VST3-only editor-UI-thread wedge trigger (`X` / `VK_X`).
const KEY_X: i16 = 0x58;
/// Bounded post-mutation settle used by GUI observations.
const GUI_SETTLE: Duration = Duration::from_millis(250);
/// Bounded wait for editor-child creation/destruction.
const WINDOW_WAIT: Duration = Duration::from_millis(2500);
/// Observer sample cadence.
const OBSERVER_CADENCE: Duration = Duration::from_millis(50);
/// Observer probe timeout. A healthy window normally answers in single ms.
const OBSERVER_PROBE_TIMEOUT_MS: u32 = 100;

/// Which fixture ABI a row exercises.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Abi {
    /// VST3 `ruviform_plugin_test_vst3`.
    Vst3,
    /// CLAP `ruviform_plugin_test_clap`.
    Clap,
}

impl Abi {
    fn name(self) -> &'static str {
        match self {
            Self::Vst3 => "vst3",
            Self::Clap => "clap",
        }
    }

    fn lib_name(self) -> String {
        match self {
            Self::Vst3 => artifact::fixture_lib_name(),
            Self::Clap => artifact::fixture_lib_name_clap(),
        }
    }

    fn path_env(self) -> &'static str {
        match self {
            Self::Vst3 => artifact::PLUGIN_PATH_ENV,
            Self::Clap => artifact::PLUGIN_PATH_ENV_CLAP,
        }
    }

    fn editor_class(self) -> &'static str {
        match self {
            Self::Vst3 => VST3_EDITOR_CLASS,
            Self::Clap => CLAP_EDITOR_CLASS,
        }
    }

    fn color_name(self) -> &'static str {
        match self {
            Self::Vst3 => "green",
            Self::Clap => "blue",
        }
    }

    fn color_predicate(self) -> fn(u8, u8, u8) -> bool {
        match self {
            Self::Vst3 => |r, g, b| g >= 160 && r <= 96 && b <= 96,
            Self::Clap => |r, g, b| b >= 160 && r <= 96 && g <= 96,
        }
    }
}

/// One measured topology arm.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// Existing L0 in-process docked control.
    A0,
    /// Existing independent L1 floating control.
    Floating,
    /// Test-only direct cross-process embedded attach.
    B0,
    /// B0 direct attach plus a bounded input-queue detach experiment.
    B1,
    /// RF#1731 B2: every dangerous GUI-plane operation is submitted to a
    /// dedicated non-RT dispatcher thread owning the host object graph;
    /// the orchestrator never blocks inside open/resize/focus/close.
    B2,
    /// RF#1731 B3: the B2 dispatcher plus independent supervisor
    /// monitoring, operation gating, generation-checked retirement, and
    /// bounded checkpointed recovery.
    B3,
    /// Production direct cross-process embedded attach through the
    /// generic artifact runner — the rf#1735 integration arm.
    Production,
}

impl Arm {
    fn name(self) -> &'static str {
        match self {
            Self::A0 => "a0-l0-dock",
            Self::Floating => "d-l1-floating",
            Self::B0 => "b0-l1-direct",
            Self::B1 => "b1-l1-detach-input",
            Self::B2 => "b2-l1-async-dispatch",
            Self::B3 => "b3-l1-supervised-recovery",
            Self::Production => "prod-l1-direct",
        }
    }

    fn mode(self) -> AttachMode {
        match self {
            Self::A0 | Self::B0 | Self::B1 | Self::B2 | Self::B3 | Self::Production => {
                AttachMode::Docked
            }
            Self::Floating => AttachMode::Floating,
        }
    }

    fn uses_b0_runner(self) -> bool {
        matches!(self, Self::B0 | Self::B1 | Self::B2 | Self::B3)
    }

    fn is_direct_cross_process(self) -> bool {
        matches!(
            self,
            Self::B0 | Self::B1 | Self::B2 | Self::B3 | Self::Production
        )
    }
}

/// CLI options for the orchestrator. Defaults measure everything.
#[expect(clippy::struct_excessive_bools)]
pub struct Options {
    /// JSONL output path.
    pub out: PathBuf,
    /// Run normal-operation arms.
    pub normal: bool,
    /// Run fault-injection arms.
    pub faults: bool,
    /// Run boundary/negative controls.
    pub controls: bool,
    /// Run only process/wire controls and exit before opening the real GPUI window.
    pub controls_only: bool,
    /// ABIs to measure.
    pub abis: Vec<Abi>,
    /// Arms to measure.
    pub arms: Vec<Arm>,
    /// Whether real OS mouse/key injection is allowed. It still only
    /// runs inside this explicit lane and is always provenance-tagged.
    pub physical_input: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            out: PathBuf::from("evidence/rf1726/b0-poc.jsonl"),
            normal: true,
            faults: true,
            controls: true,
            controls_only: false,
            abis: vec![Abi::Vst3, Abi::Clap],
            arms: vec![Arm::A0, Arm::Floating, Arm::B0, Arm::B1, Arm::B2, Arm::B3],
            physical_input: false,
        }
    }
}

impl Options {
    /// Parses `--out`, `--only`, `--format`, `--arm`, and the physical-input
    /// toggles. Unknown switches are errors rather than silently narrowing
    /// the required matrix. Physical OS input is opt-in; wire input is
    /// always measured and labeled separately.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--out" => {
                    i += 1;
                    options.out = args
                        .get(i)
                        .ok_or_else(|| "--out requires a path".to_string())?
                        .into();
                }
                "--only" => {
                    i += 1;
                    let value = args
                        .get(i)
                        .ok_or_else(|| "--only requires normal|faults|controls".to_string())?;
                    options.normal = false;
                    options.faults = false;
                    options.controls = false;
                    for part in value.split(',') {
                        match part {
                            "normal" => options.normal = true,
                            "faults" => options.faults = true,
                            "controls" => options.controls = true,
                            other => return Err(format!("unknown --only arm {other}")),
                        }
                    }
                }
                "--format" => {
                    i += 1;
                    let value = args
                        .get(i)
                        .ok_or_else(|| "--format requires vst3|clap|all".to_string())?;
                    options.abis = match value.as_str() {
                        "vst3" => vec![Abi::Vst3],
                        "clap" => vec![Abi::Clap],
                        "all" => vec![Abi::Vst3, Abi::Clap],
                        other => return Err(format!("unknown --format {other}")),
                    };
                }
                "--arm" => {
                    i += 1;
                    let value = args.get(i).ok_or_else(|| {
                        "--arm requires a0|floating|b0|b1|b2|b3|production|all".to_string()
                    })?;
                    options.arms = match value.as_str() {
                        "a0" => vec![Arm::A0],
                        "floating" | "d" => vec![Arm::Floating],
                        "b0" => vec![Arm::B0],
                        "b1" => vec![Arm::B1],
                        "b2" => vec![Arm::B2],
                        "b3" => vec![Arm::B3],
                        "production" | "prod" => vec![Arm::Production],
                        "all" => vec![
                            Arm::A0,
                            Arm::Floating,
                            Arm::B0,
                            Arm::B1,
                            Arm::B2,
                            Arm::B3,
                            Arm::Production,
                        ],
                        other => return Err(format!("unknown --arm {other}")),
                    };
                }
                "--physical-input" => options.physical_input = true,
                "--no-physical-input" => options.physical_input = false,
                "--controls-only" => {
                    options.normal = false;
                    options.faults = false;
                    options.controls = true;
                    options.controls_only = true;
                }
                other => return Err(format!("unknown argument {other}")),
            }
            i += 1;
        }
        Ok(options)
    }
}

/// JSONL recorder. Every row is complete even when a step errors.
struct Recorder {
    out: BufWriter<File>,
    pass: u32,
    fail: u32,
    unsupported: u32,
    not_run: u32,
}

impl Recorder {
    fn create(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create evidence dir {}: {e}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("create evidence {}: {e}", path.display()))?;
        Ok(Self {
            out: BufWriter::new(file),
            pass: 0,
            fail: 0,
            unsupported: 0,
            not_run: 0,
        })
    }

    fn row(&mut self, case: &str, verdict: &str, mut value: Value) {
        match verdict {
            "Pass" => self.pass += 1,
            "Fail" => self.fail += 1,
            "Unsupported" => self.unsupported += 1,
            "NotRun" => self.not_run += 1,
            _ => {}
        }
        if let Some(object) = value.as_object_mut() {
            object.insert("schema".into(), json!(SCHEMA));
            object.insert("case".into(), json!(case));
            object.insert("verification_verdict".into(), json!(verdict));
            object.insert("recorded_unix_ms".into(), json!(unix_ms()));
        } else {
            value = json!({
                "schema": SCHEMA,
                "case": case,
                "verification_verdict": verdict,
                "recorded_unix_ms": unix_ms(),
                "payload": value,
            });
        }
        let line = serde_json::to_string(&value).unwrap_or_else(|_| {
            "{\"schema\":\"rf1726-b0/v1\",\"serialization\":\"failed\"}".into()
        });
        let _ = self.out.write_all(line.as_bytes());
        let _ = self.out.write_all(b"\n");
        let _ = self.out.flush();
    }

    fn finish(mut self) -> (u32, u32, u32, u32) {
        let counts = (self.pass, self.fail, self.unsupported, self.not_run);
        self.row(
            "run-summary",
            "Info",
            json!({
                "pass_rows": counts.0,
                "fail_rows": counts.1,
                "unsupported_rows": counts.2,
                "not_run_rows": counts.3,
            }),
        );
        let _ = self.out.flush();
        counts
    }
}

pub(super) fn b3_observation_ms() -> u64 {
    u64::try_from(unix_ms()).unwrap_or(0)
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

fn settle(ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        let _ = win32::pump_messages();
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(10)));
    }
}

/// Dynamic fixture library, kept alive for the whole GUI session.
enum FixtureLibrary {
    /// VST3 host bridge.
    Vst3(Vst3Library),
    /// CLAP host bridge.
    Clap(ClapLibrary),
}

impl FixtureLibrary {
    fn descriptors(&self) -> &[PluginDescriptor] {
        match self {
            Self::Vst3(library) => library.descriptors(),
            Self::Clap(library) => library.descriptors(),
        }
    }

    fn register_l0(&self, host: &mut InProcessHost) {
        match self {
            Self::Vst3(library) => {
                for factory in library.factories() {
                    host.register_factory(Box::new(factory) as Box<dyn PluginFactory>);
                }
            }
            Self::Clap(library) => {
                for factory in library.factories() {
                    host.register_factory(Box::new(factory) as Box<dyn PluginFactory>);
                }
            }
        }
    }

    fn register_composite_l0(&self, host: &mut PluginHost) {
        match self {
            Self::Vst3(library) => {
                for factory in library.factories() {
                    host.register_factory(Box::new(factory) as Box<dyn PluginFactory>);
                }
            }
            Self::Clap(library) => {
                for factory in library.factories() {
                    host.register_factory(Box::new(factory) as Box<dyn PluginFactory>);
                }
            }
        }
    }
}

/// Resolved artifact plus scanned editor descriptor.
struct Fixture {
    library: FixtureLibrary,
    evidence: PluginArtifactEvidence,
    descriptor: PluginDescriptor,
}

fn load_fixture(abi: Abi) -> Result<Fixture, String> {
    let explicit = env::var_os(abi.path_env()).map(PathBuf::from);
    let path = artifact::resolve_artifact_named(explicit.as_deref(), &abi.lib_name())?;
    let sha256 =
        artifact::sha256_hex(&path).map_err(|e| format!("hash fixture {}: {e}", path.display()))?;
    let library = match abi {
        Abi::Vst3 => FixtureLibrary::Vst3(
            Vst3Library::load(&path).map_err(|e| format!("load {}: {e}", path.display()))?,
        ),
        Abi::Clap => FixtureLibrary::Clap(
            ClapLibrary::load(&path).map_err(|e| format!("load {}: {e}", path.display()))?,
        ),
    };
    let descriptor = library
        .descriptors()
        .iter()
        .find(|descriptor| descriptor.name == "test_editor")
        .copied()
        .ok_or_else(|| format!("{} has no test_editor descriptor", path.display()))?;
    let evidence = PluginArtifactEvidence {
        path: path.display().to_string(),
        sha256,
        plugin_id: descriptor.id.to_string(),
        name: descriptor.name.to_string(),
        vendor: descriptor.vendor.to_string(),
        version: descriptor.version.to_string(),
    };
    Ok(Fixture {
        library,
        evidence,
        descriptor,
    })
}

fn runner_path(stem: &str) -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "current executable has no parent directory".to_string())?;
    let path = dir.join(format!("{stem}{}", env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!("runner executable missing: {}", path.display()))
    }
}

fn executable_evidence(path: &Path) -> Value {
    let sha256 = artifact::sha256_hex(path).ok();
    let len = std::fs::metadata(path).ok().map(|meta| meta.len());
    json!({
        "path": path.display().to_string(),
        "sha256": sha256,
        "len": len,
    })
}

fn runner_evidence(stem: &str) -> Value {
    match runner_path(stem) {
        Ok(path) => executable_evidence(&path),
        Err(error) => json!({"error": error}),
    }
}

fn with_spawn_env<T>(
    vars: &[(&str, String)],
    f: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let previous: Vec<Option<String>> = vars.iter().map(|(key, _)| env::var(key).ok()).collect();
    for (key, value) in vars {
        // SAFETY: this lane serializes child spawns on the caller thread;
        // the mutation window covers only that synchronous spawn.
        unsafe { env::set_var(key, value) };
    }
    let result = f();
    for ((key, _), previous) in vars.iter().zip(previous) {
        // SAFETY: same serialized mutation window as the set above.
        unsafe {
            if let Some(value) = previous {
                env::set_var(key, value);
            } else {
                env::remove_var(key);
            }
        }
    }
    result
}

trait AudioHost {
    fn execute(&mut self, command: HostCommand) -> Result<HostReply, HostError>;
    fn process(
        &mut self,
        handle: PluginHandle,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
    ) -> Result<ruviform_plugin_core::ProcessResult, HostError>;
}

impl AudioHost for InProcessHost {
    fn execute(&mut self, command: HostCommand) -> Result<HostReply, HostError> {
        Self::execute(self, command)
    }

    fn process(
        &mut self,
        handle: PluginHandle,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
    ) -> Result<ruviform_plugin_core::ProcessResult, HostError> {
        Self::process(self, handle, inputs, outputs, events, None)
    }
}

impl AudioHost for PluginHost {
    fn execute(&mut self, command: HostCommand) -> Result<HostReply, HostError> {
        Self::execute(self, command)
    }

    fn process(
        &mut self,
        handle: PluginHandle,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
    ) -> Result<ruviform_plugin_core::ProcessResult, HostError> {
        Self::process(self, handle, inputs, outputs, events, None)
    }
}

enum Backend {
    /// Existing L0 control surface.
    L0(InProcessHost),
    /// L1 child route — production-floating or the explicit B0 runner.
    L1(Box<PluginHost>),
}

impl Backend {
    fn execute(&mut self, command: HostCommand) -> Result<HostReply, HostError> {
        match self {
            Self::L0(host) => host.execute(command),
            Self::L1(host) => host.execute(command),
        }
    }

    fn lifecycle(&self, handle: PluginHandle) -> Option<LifecycleState> {
        match self {
            Self::L0(host) => host.lifecycle_state(handle),
            Self::L1(host) => host.lifecycle_state(handle),
        }
    }

    fn negotiated_gui_capabilities(&self, handle: PluginHandle) -> Option<Result<u32, HostError>> {
        match self {
            Self::L0(_) => None,
            Self::L1(host) => Some(host.negotiated_gui_capabilities(handle)),
        }
    }

    fn as_audio(&mut self) -> &mut dyn AudioHost {
        match self {
            Self::L0(host) => host,
            Self::L1(host) => host.as_mut(),
        }
    }

    fn kill_child(&mut self, handle: PluginHandle) -> Result<(), HostError> {
        match self {
            Self::L0(_) => Err(HostError::Unsupported),
            Self::L1(host) => host.kill_child(handle),
        }
    }
}

struct Instance {
    handle: PluginHandle,
    child_pid: Option<u32>,
}

fn instantiate(
    backend: &mut Backend,
    fixture: &Fixture,
    runner_name: Option<&str>,
    spawn_env: &[(&str, String)],
) -> Result<Instance, String> {
    with_spawn_env(spawn_env, || {
        let before = if let Some(name) = runner_name {
            win32::fixture_runners_named(name)?
        } else {
            Vec::new()
        };
        let reply = backend
            .execute(HostCommand::Instantiate {
                plugin_id: fixture.descriptor.id.to_string(),
            })
            .map_err(|e| format!("Instantiate: {e}"))?;
        let HostReply::Instantiated { handle } = reply else {
            return Err(format!("Instantiate replied {reply:?}"));
        };
        let child_pid = if let Some(name) = runner_name {
            let after = win32::fixture_runners_named(name)?;
            let mut new: Vec<u32> = after
                .into_iter()
                .filter(|pid| !before.contains(pid))
                .collect();
            if new.len() == 1 { new.pop() } else { None }
        } else {
            None
        };
        Ok(Instance { handle, child_pid })
    })
}

fn drive_to_processing(host: &mut dyn AudioHost, handle: PluginHandle) -> Result<(), String> {
    let rate = SampleRate::new(48_000).map_err(|e| format!("sample rate: {e}"))?;
    let config =
        ProcessConfig::new(rate, 1, BLOCK_FRAMES_U32).map_err(|e| format!("ProcessConfig: {e}"))?;
    for command in [
        HostCommand::Initialize { handle },
        HostCommand::Activate { handle, config },
        HostCommand::StartProcessing { handle },
    ] {
        host.execute(command)
            .map_err(|e| format!("lifecycle command: {e}"))?;
    }
    Ok(())
}

#[derive(Default)]
struct AudioSample {
    exact: bool,
    elapsed_ms: f64,
    error: Option<String>,
}

fn audio_block(
    host: &mut dyn AudioHost,
    handle: PluginHandle,
    events: EventList<'_>,
) -> AudioSample {
    let left = [0.5_f32; BLOCK_FRAMES];
    let right = [-0.25_f32; BLOCK_FRAMES];
    let input_channels = [&left[..], &right[..]];
    let input_view = PlanarBufferView::new(&input_channels[..]).expect("stereo input view");
    let inputs = [HostInput(&input_view)];
    let mut out_left = [0.0_f32; BLOCK_FRAMES];
    let mut out_right = [0.0_f32; BLOCK_FRAMES];
    let mut output_channels = [&mut out_left[..], &mut out_right[..]];
    let mut output_view =
        PlanarBufferViewMut::new(&mut output_channels).expect("stereo output view");
    let mut outputs = [HostOutput(&mut output_view)];
    let start = Instant::now();
    let result = host.process(handle, &inputs, &mut outputs, events);
    let elapsed = start.elapsed();
    let exact = result.is_ok()
        && out_left
            .iter()
            .zip(left.iter())
            .all(|(out, input)| out.to_bits() == input.to_bits())
        && out_right
            .iter()
            .zip(right.iter())
            .all(|(out, input)| out.to_bits() == input.to_bits());
    AudioSample {
        exact,
        elapsed_ms: elapsed.as_secs_f64() * 1000.0,
        error: result.err().map(|e| format!("{e}")),
    }
}

fn empty_events() -> EventList<'static> {
    EventList::empty(BLOCK_FRAMES_U32)
}

fn audio_series(host: &mut dyn AudioHost, handle: PluginHandle, blocks: u32) -> Value {
    let mut exact = 0_u32;
    let mut errors = Vec::<String>::new();
    let mut max_ms = 0.0_f64;
    for _ in 0..blocks {
        let sample = audio_block(host, handle, empty_events());
        exact += u32::from(sample.exact);
        max_ms = max_ms.max(sample.elapsed_ms);
        if let Some(error) = sample.error {
            errors.push(error);
        }
        thread::sleep(Duration::from_millis(2));
    }
    json!({
        "blocks": blocks,
        "exact_pass_through_blocks": exact,
        "max_call_ms": max_ms,
        "errors": errors,
    })
}

fn endpoint_audio_series(host: &mut PluginHost, handle: PluginHandle, blocks: u32) -> Value {
    let bounds = EndpointBounds {
        max_frames: BLOCK_FRAMES_U32,
        channels: 2,
    };
    let mut endpoint = match host.prepare_endpoint(handle, bounds) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            return json!({
                "blocks": blocks,
                "measurement_model": "L1 RT endpoint proof requested but endpoint preparation failed",
                "prepare_error": format!("{error}"),
                "observed_exact_pass_through_blocks": 0,
                "errors": [format!("prepare_endpoint: {error}")],
            });
        }
    };
    // Drain the endpoint queue's initial lookahead before the measured rows.
    for seq in 1..=4 {
        let _ = endpoint_block(&mut endpoint, empty_events(), seq);
        thread::sleep(Duration::from_millis(5));
    }
    let mut exact = 0_u32;
    let mut observed = 0_u32;
    let mut observed_exact = 0_u32;
    let mut errors = Vec::<String>::new();
    let mut max_ms = 0.0_f64;
    let mut provenance_counts = serde_json::Map::new();
    for seq in 5..u64::from(blocks) + 5 {
        let sample = endpoint_block(&mut endpoint, empty_events(), seq);
        exact += u32::from(sample.exact);
        observed += u32::from(sample.observed);
        observed_exact += u32::from(sample.exact && sample.observed);
        max_ms = max_ms.max(sample.elapsed_ms);
        let provenance_count = provenance_counts
            .get(&sample.provenance)
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        provenance_counts.insert(sample.provenance, Value::from(provenance_count));
        if let Some(error) = sample.error {
            errors.push(error);
        }
        thread::sleep(Duration::from_millis(5));
    }
    drop(endpoint);
    // Dropping the endpoint only enqueues the audio-leg return. One harmless
    // non-mutating control command makes the host drain that queue before the
    // GUI/state evidence and final teardown reuse the control plane.
    let drain_probe = host.execute(HostCommand::SaveState { handle });
    json!({
        "blocks": blocks,
        "measurement_model": "L1 RT endpoint proof: exact input bit identity is counted only when ProcessOutcomeProvenance::Observed proves the block was rendered by the child; fallback/substituted output is never counted as pass-through evidence",
        "exact_pass_through_blocks": exact,
        "observed_blocks": observed,
        "observed_exact_pass_through_blocks": observed_exact,
        "provenance_counts": provenance_counts,
        "max_call_ms": max_ms,
        "errors": errors,
        "endpoint_drop_leg_return_drained_by": format!("{drain_probe:?}"),
    })
}

fn fault_event(normalized: f64) -> PluginEvent {
    PluginEvent::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: FAULT_PARAM,
            value: ParamValue::new(normalized).expect("fixed normalized fault value"),
        }),
    )
}

// ---------------------------------------------------------------------
// RT-endpoint measurement pumps
// ---------------------------------------------------------------------

/// One endpoint-side audio observation. `observed` is provenance, not
/// bit equality: only `ProcessOutcomeProvenance::Observed` licenses the
/// output as a real child render. `output_submit_dropped` belongs to the
/// output block this call resolved (`seq - lookahead_blocks`), never to
/// the input block submitted by this same call.
#[derive(Clone, Debug)]
struct PumpSample {
    seq: u64,
    fault: Option<f64>,
    exact: bool,
    observed: bool,
    output_submit_dropped: bool,
    outcome_provenance: Option<ProcessOutcomeProvenance>,
    provenance: String,
    error: Option<String>,
    elapsed_ms: f64,
}

enum PumpCommand {
    ArmFault(f64),
    PermitFaultAttempt,
    Stop,
}

#[derive(Debug)]
enum PumpEvent {
    FaultAttemptReady {
        seq: u64,
        value: f64,
    },
    FaultAttemptCompleted {
        seq: u64,
        value: f64,
        submission_path_reached: bool,
    },
}

struct PumpHandle {
    command: mpsc::Sender<PumpCommand>,
    events: mpsc::Receiver<PumpEvent>,
    done: mpsc::Receiver<()>,
    samples: Arc<Mutex<VecDeque<PumpSample>>>,
    seq: Arc<AtomicU64>,
    join: Option<thread::JoinHandle<()>>,
}

impl PumpHandle {
    fn mark(&self) -> u64 {
        self.seq.load(Ordering::Acquire)
    }

    fn arm_fault(&self, normalized: f64) {
        let _ = self.command.send(PumpCommand::ArmFault(normalized));
    }

    fn permit_fault_attempt(&self) {
        let _ = self.command.send(PumpCommand::PermitFaultAttempt);
    }

    fn recv_event(&self, timeout: Duration) -> Result<PumpEvent, String> {
        self.events
            .recv_timeout(timeout)
            .map_err(|e| format!("fault pump handshake: {e}"))
    }

    fn all_samples(&self) -> Vec<PumpSample> {
        self.samples
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    fn has_sample_seq(&self, seq: u64) -> bool {
        self.samples
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|sample| sample.seq == seq)
    }

    fn snapshot_since(&self, mark: u64, carryover: u64) -> (Vec<PumpSample>, Vec<PumpSample>) {
        let samples = self
            .samples
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before: Vec<PumpSample> = samples
            .iter()
            .filter(|sample| sample.seq <= mark)
            .cloned()
            .collect();
        let after: Vec<PumpSample> = samples
            .iter()
            .filter(|sample| sample.seq > mark.saturating_add(carryover))
            .cloned()
            .collect();
        (before, after)
    }

    fn stop(mut self) -> bool {
        let _ = self.command.send(PumpCommand::Stop);
        if self.done.recv_timeout(Duration::from_secs(2)).is_err() {
            return false;
        }
        if let Some(join) = self.join.take() {
            join.join().is_ok()
        } else {
            false
        }
    }
}

fn endpoint_block(endpoint: &mut PluginEndpoint, events: EventList<'_>, seq: u64) -> PumpSample {
    let left = [0.5_f32; BLOCK_FRAMES];
    let right = [-0.25_f32; BLOCK_FRAMES];
    let input_channels = [&left[..], &right[..]];
    let input_view = PlanarBufferView::new(&input_channels[..]).expect("stereo input view");
    let inputs = [HostInput(&input_view)];
    let mut out_left = [0.0_f32; BLOCK_FRAMES];
    let mut out_right = [0.0_f32; BLOCK_FRAMES];
    let mut output_channels = [&mut out_left[..], &mut out_right[..]];
    let mut output_view =
        PlanarBufferViewMut::new(&mut output_channels).expect("stereo output view");
    let mut outputs = [HostOutput(&mut output_view)];
    let start = Instant::now();
    let result = endpoint.process_with_provenance(&inputs, &mut outputs, events, None);
    let elapsed = start.elapsed();
    match result {
        Ok(outcome) => {
            let exact = out_left
                .iter()
                .zip(left.iter())
                .all(|(out, input)| out.to_bits() == input.to_bits())
                && out_right
                    .iter()
                    .zip(right.iter())
                    .all(|(out, input)| out.to_bits() == input.to_bits());
            PumpSample {
                seq,
                fault: None,
                exact,
                observed: matches!(outcome.provenance, ProcessOutcomeProvenance::Observed),
                output_submit_dropped: matches!(
                    outcome.provenance,
                    ProcessOutcomeProvenance::Substituted(
                        ProcessOutcomeSubstitution::SubmitDropped
                    )
                ),
                outcome_provenance: Some(outcome.provenance),
                provenance: format!("{:?}", outcome.provenance),
                error: None,
                elapsed_ms: elapsed.as_secs_f64() * 1000.0,
            }
        }
        Err(error) => PumpSample {
            seq,
            fault: None,
            exact: false,
            observed: false,
            output_submit_dropped: false,
            outcome_provenance: None,
            provenance: "host-error".into(),
            error: Some(format!("{error}")),
            elapsed_ms: elapsed.as_secs_f64() * 1000.0,
        },
    }
}

fn pump_endpoint_block(endpoint: &mut PluginEndpoint, seq: u64, fault: Option<f64>) -> PumpSample {
    let mut sample = if let Some(value) = fault {
        let events = [fault_event(value)];
        let list = EventList::new(&events, BLOCK_FRAMES_U32).expect("fixed fault event list");
        endpoint_block(endpoint, list, seq)
    } else {
        endpoint_block(endpoint, empty_events(), seq)
    };
    sample.fault = fault;
    sample
}

/// Whether the endpoint call entered the block-submission path. The
/// lifecycle `Failed` arm returns before staging the current block, so a
/// zero dropped-submit counter delta there is absence of submission, not
/// delivery. Any other non-error outcome passes the lifecycle gate and
/// reaches the submit gate; the counter delta then decides dropped vs
/// delivered.
fn submission_path_reached(sample: &PumpSample) -> bool {
    sample.error.is_none()
        && !matches!(
            sample.outcome_provenance,
            Some(ProcessOutcomeProvenance::Substituted(
                ProcessOutcomeSubstitution::FailedConvergence
            ))
        )
}

fn push_pump_sample(samples: &Arc<Mutex<VecDeque<PumpSample>>>, sample: PumpSample) {
    let mut guard = samples
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.push_back(sample);
    while guard.len() > 4096 {
        guard.pop_front();
    }
}

fn start_pump(mut endpoint: PluginEndpoint) -> PumpHandle {
    let (tx, rx) = mpsc::channel::<PumpCommand>();
    let (event_tx, event_rx) = mpsc::channel::<PumpEvent>();
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let samples = Arc::new(Mutex::new(VecDeque::new()));
    let seq = Arc::new(AtomicU64::new(0));
    let thread_samples = Arc::clone(&samples);
    let thread_seq = Arc::clone(&seq);
    let join = thread::Builder::new()
        .name("rf1726-audio-pump".into())
        .spawn(move || {
            let mut next = 0_u64;
            let mut requested_fault: Option<f64> = None;
            let mut announced_fault: Option<(u64, f64)> = None;
            let mut fault_permitted = false;
            loop {
                while let Ok(command) = rx.try_recv() {
                    match command {
                        PumpCommand::ArmFault(value) => {
                            requested_fault = Some(value);
                            announced_fault = None;
                            fault_permitted = false;
                        }
                        PumpCommand::PermitFaultAttempt => fault_permitted = true,
                        PumpCommand::Stop => {
                            let _ = done_tx.send(());
                            return;
                        }
                    }
                }

                if let Some(value) = requested_fault {
                    let attempt_seq = next + 1;
                    if announced_fault != Some((attempt_seq, value)) {
                        let _ = event_tx.send(PumpEvent::FaultAttemptReady {
                            seq: attempt_seq,
                            value,
                        });
                        announced_fault = Some((attempt_seq, value));
                    }
                    if !fault_permitted {
                        thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    next = attempt_seq;
                    thread_seq.store(next, Ordering::Release);
                    let sample = pump_endpoint_block(&mut endpoint, next, Some(value));
                    let reached = submission_path_reached(&sample);
                    push_pump_sample(&thread_samples, sample);
                    let _ = event_tx.send(PumpEvent::FaultAttemptCompleted {
                        seq: next,
                        value,
                        submission_path_reached: reached,
                    });
                    requested_fault = None;
                    announced_fault = None;
                    fault_permitted = false;
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }

                next += 1;
                thread_seq.store(next, Ordering::Release);
                let sample = pump_endpoint_block(&mut endpoint, next, None);
                push_pump_sample(&thread_samples, sample);
                thread::sleep(Duration::from_millis(5));
            }
        });
    let Ok(join) = join else {
        return PumpHandle {
            command: tx,
            events: event_rx,
            done: done_rx,
            samples,
            seq,
            join: None,
        };
    };
    PumpHandle {
        command: tx,
        events: event_rx,
        done: done_rx,
        samples,
        seq,
        join: Some(join),
    }
}

fn wait_for_pump_sample_seq(pump: &PumpHandle, seq: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if pump.has_sample_seq(seq) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        settle(2);
    }
}

/// One authoritative fault submission attempt. `counter_dropped` is the
/// synchronous host counter delta measured around exactly this block;
/// `horizon_dropped` is the later output-horizon corroboration at
/// `seq + lookahead_blocks` when that output is still evaluable.
#[derive(Clone, Debug)]
struct FaultSubmissionEvidence {
    seq: u64,
    value: f64,
    submission_path_reached: bool,
    counter_dropped: bool,
    delivered: bool,
    counter_before: u64,
    counter_after: u64,
    evaluation_seq: u64,
    horizon_dropped: Option<bool>,
}

/// Classifies what the output-horizon provenance can prove about the
/// submission whose output is being resolved. `SubmitDropped` is the only
/// positive drop proof. Observed and the result-resolution unobservable
/// rows prove that the leg did not drop that submission; lifecycle early
/// exits, warmup, host errors, and unknown future rows prove nothing.
fn horizon_submission_dropped(provenance: Option<ProcessOutcomeProvenance>) -> Option<bool> {
    match provenance {
        Some(ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)) => {
            Some(true)
        }
        Some(
            ProcessOutcomeProvenance::Observed
            | ProcessOutcomeProvenance::Unobservable(
                ProcessOutcomeUnobservability::Missing
                | ProcessOutcomeUnobservability::Rejected
                | ProcessOutcomeUnobservability::Mismatch,
            ),
        ) => Some(false),
        _ => None,
    }
}

/// Evaluates the submission made at `submission_seq` from the output block
/// exactly `lookahead_blocks` later. Reading the fault-carrying sample
/// itself would inspect the older output block `submission_seq - lookahead`.
fn evaluate_fault_submission_horizon(
    samples: &[PumpSample],
    submission_seq: u64,
    lookahead_blocks: u64,
) -> Option<bool> {
    let evaluation_seq = submission_seq.checked_add(lookahead_blocks)?;
    samples
        .iter()
        .find(|sample| sample.seq == evaluation_seq)
        .and_then(|sample| horizon_submission_dropped(sample.outcome_provenance))
}

/// Infers the attached pipeline's lookahead from the initial warmup prefix
/// observed by this pump. This avoids treating endpoint latency frames as a
/// public lookahead contract: the warmup count is the horizon behavior the
/// evidence evaluator actually needs, and it remains correct if activation
/// frame capacity differs from the endpoint bound.
fn infer_lookahead_blocks(samples: &[PumpSample]) -> Option<u64> {
    if samples.first()?.seq != 1 {
        return None;
    }
    let warmup = samples
        .iter()
        .take_while(|sample| {
            matches!(
                sample.outcome_provenance,
                Some(ProcessOutcomeProvenance::Substituted(
                    ProcessOutcomeSubstitution::LatencyWarmup
                ))
            )
        })
        .count();
    if warmup == 0 || samples.get(warmup).is_none() {
        return None;
    }
    u64::try_from(warmup).ok()
}

const SIBLING_WINDOW_EVIDENCE_CAP: usize = 16;
/// Absolute slack added to the same-run pre-trigger non-observed share.
/// The pacing artifact is periodic, so the residual variance is scheduling
/// noise; 15 percentage points is roughly three binomial standard
/// deviations for the window lengths this lane measures (~100 rows at a
/// one-third healthy artifact share) and absorbs load bursts during fault
/// injection without letting a halved render rate through.
const SIBLING_SHARE_NOISE_MARGIN: f64 = 0.15;
/// Margin added to the baseline longest non-observed run. Healthy lanes
/// show isolated single-row artifact rows with occasional load-spike pairs,
/// so a run bound of baseline+2 still fails any stall of four or more
/// consecutive rows (~20ms at the 5ms pump cadence) while tolerating
/// artifact jitter.
const SIBLING_MAX_RUN_BASE_MARGIN: u64 = 2;
const SIBLING_MAX_RUN_FLOOR: u64 = 3;
const SIBLING_MIN_OBSERVED_ABSOLUTE: u64 = 8;

/// Healthy pre-trigger pacing statistics measured on the same pump in the
/// same run. The L1 latency budget (`lookahead x 128 frames` = 5.3ms at
/// 48kHz) is shorter than a Windows cross-process render roundtrip, so a
/// periodic share of blocks resolves to the deterministic pass-through
/// fallback even when nothing is wrong. That share is a property of the
/// machine, not of the fault, so the window verdict compares the fault
/// window against this baseline instead of requiring an unattainable
/// all-observed stream.
#[derive(Clone, Copy, Debug)]
struct SiblingPacingBaseline {
    rows: u64,
    observed_rows: u64,
    non_observed_rows: u64,
    non_observed_share: f64,
    max_consecutive_non_observed: u64,
}

impl SiblingPacingBaseline {
    fn json(&self) -> Value {
        json!({
            "rows": self.rows,
            "observed_rows": self.observed_rows,
            "non_observed_rows": self.non_observed_rows,
            "non_observed_share": self.non_observed_share,
            "max_consecutive_non_observed": self.max_consecutive_non_observed,
        })
    }
}

/// Measures the pre-trigger healthy pacing pattern. Rows up to
/// `end_input_mark` are used, excluding the initial latency-warmup prefix
/// (an endpoint latency property, not a pacing artifact). Because row N
/// resolves input N-lookahead, capping at the trigger input mark keeps
/// every baseline row strictly pre-trigger.
fn sibling_pacing_baseline(samples: &[PumpSample], end_input_mark: u64) -> SiblingPacingBaseline {
    let mut rows = 0_u64;
    let mut observed_rows = 0_u64;
    let mut max_consecutive = 0_u64;
    let mut consecutive = 0_u64;
    let mut past_warmup = false;
    for sample in samples.iter().filter(|sample| sample.seq <= end_input_mark) {
        if !past_warmup {
            if matches!(
                sample.outcome_provenance,
                Some(ProcessOutcomeProvenance::Substituted(
                    ProcessOutcomeSubstitution::LatencyWarmup
                ))
            ) {
                continue;
            }
            past_warmup = true;
        }
        rows += 1;
        if sample.observed {
            observed_rows += 1;
            consecutive = 0;
        } else {
            consecutive += 1;
            max_consecutive = max_consecutive.max(consecutive);
        }
    }
    let non_observed_rows = rows - observed_rows;
    SiblingPacingBaseline {
        rows,
        observed_rows,
        non_observed_rows,
        non_observed_share: if rows == 0 {
            0.0
        } else {
            non_observed_rows as f64 / rows as f64
        },
        max_consecutive_non_observed: max_consecutive,
    }
}

/// The two provenances the fixed-cadence pump/depth-(lookahead+1) ring
/// boundary can produce in healthy operation. Anything else — `Rejected`,
/// `Mismatch`, `FailedConvergence`, or a warmup row inside a measured window —
/// is render corruption or lifecycle breakage, not a pacing artifact, and
/// fails the window unconditionally.
fn is_pacing_boundary_provenance(provenance: Option<ProcessOutcomeProvenance>) -> bool {
    matches!(
        provenance,
        Some(
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
                | ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing),
        )
    )
}

#[derive(Clone, Debug)]
struct SiblingExactViolation {
    seq: u64,
    exact: bool,
    observed: bool,
    provenance: String,
    error: Option<String>,
}

#[derive(Debug)]
struct SiblingExactWindowVerdict {
    pass: bool,
    first_output_seq: Option<u64>,
    last_output_seq: Option<u64>,
    expected_samples: u64,
    matched_samples: u64,
    missing_samples: u64,
    observed_exact_samples: u64,
    min_observed_exact_required: u64,
    non_exact_samples: u64,
    non_observed_samples: u64,
    non_observed_share: f64,
    non_observed_share_ceiling: f64,
    hard_provenance_violations: u64,
    max_consecutive_non_observed: u64,
    max_consecutive_non_observed_bound: u64,
    host_error_samples: u64,
    violation_samples: u64,
    missing_seqs: Vec<u64>,
    violations: Vec<SiblingExactViolation>,
    unevaluable: Option<String>,
}

impl SiblingExactWindowVerdict {
    fn unevaluable(reason: impl Into<String>) -> Self {
        Self {
            pass: false,
            first_output_seq: None,
            last_output_seq: None,
            expected_samples: 0,
            matched_samples: 0,
            missing_samples: 0,
            observed_exact_samples: 0,
            min_observed_exact_required: 0,
            non_exact_samples: 0,
            non_observed_samples: 0,
            non_observed_share: 0.0,
            non_observed_share_ceiling: 0.0,
            hard_provenance_violations: 0,
            max_consecutive_non_observed: 0,
            max_consecutive_non_observed_bound: 0,
            violation_samples: 0,
            host_error_samples: 0,
            missing_seqs: Vec::new(),
            violations: Vec::new(),
            unevaluable: Some(reason.into()),
        }
    }

    fn json(&self) -> Value {
        json!({
            "pass": self.pass,
            "first_output_seq": self.first_output_seq,
            "last_output_seq": self.last_output_seq,
            "expected_samples": self.expected_samples,
            "matched_samples": self.matched_samples,
            "missing_samples": self.missing_samples,
            "observed_exact_samples": self.observed_exact_samples,
            "min_observed_exact_required": self.min_observed_exact_required,
            "non_exact_samples": self.non_exact_samples,
            "non_observed_samples": self.non_observed_samples,
            "non_observed_share": self.non_observed_share,
            "non_observed_share_ceiling": self.non_observed_share_ceiling,
            "hard_provenance_violations": self.hard_provenance_violations,
            "max_consecutive_non_observed": self.max_consecutive_non_observed,
            "max_consecutive_non_observed_bound": self.max_consecutive_non_observed_bound,
            "violation_samples": self.violation_samples,
            "host_error_samples": self.host_error_samples,
            "missing_seqs_preview": self.missing_seqs.as_slice(),
            "violations_preview": self.violations.iter().map(|violation| json!({
                "seq": violation.seq,
                "exact": violation.exact,
                "observed": violation.observed,
                "provenance": violation.provenance.as_str(),
                "error": violation.error.as_deref(),
            })).collect::<Vec<_>>(),
            "unevaluable": self.unevaluable.as_deref(),
            "boundary_model": "PumpSample seq N resolves the input submitted at N - lookahead. The input half-open interval (start_mark, end_mark] is therefore evaluated at output seqs start_mark+lookahead+1 through end_mark+lookahead inclusive. Every row inside that translated interval must exist, be bit-exact, and carry no host error. Because the deterministic fallback is itself a pass-through copy, bit-exactness alone cannot prove a live child render; continuity is therefore anchored on the provenance-observed stream. Rows whose provenance is SubmitDropped or Unobservable(Missing) are the pacing boundary of the fixed-cadence pump against the depth-(lookahead+1) ring: the L1 latency budget (lookahead x 128 frames, 5.3ms at 48kHz) is shorter than a Windows cross-process render roundtrip, so a periodic share of rows resolves to the bounded fallback even in healthy operation — visible in this run's own pre-trigger baseline. Those rows are tolerated only within baseline-relative continuity bounds: the window non-observed share may not exceed the baseline share plus 15 percentage points, no non-observed run may exceed max(3, baseline longest run + 2), and a minimum density of observed-exact rows must persist. Any other non-observed provenance (Rejected, Mismatch, FailedConvergence, warmup) fails unconditionally.",
        })
    }
}

fn evaluate_sibling_exact_window(
    samples: &[PumpSample],
    start_input_mark: u64,
    end_input_mark: u64,
    lookahead_blocks: u64,
    baseline: &SiblingPacingBaseline,
) -> SiblingExactWindowVerdict {
    if end_input_mark <= start_input_mark {
        return SiblingExactWindowVerdict::unevaluable(format!(
            "empty input interval: end mark {end_input_mark} is not after start mark {start_input_mark}"
        ));
    }
    let Some(first_output_seq) = start_input_mark
        .checked_add(lookahead_blocks)
        .and_then(|seq| seq.checked_add(1))
    else {
        return SiblingExactWindowVerdict::unevaluable("window start output seq overflowed u64");
    };
    let Some(last_output_seq) = end_input_mark.checked_add(lookahead_blocks) else {
        return SiblingExactWindowVerdict::unevaluable("window end output seq overflowed u64");
    };
    let expected_samples = end_input_mark - start_input_mark;
    let min_observed_exact_required = SIBLING_MIN_OBSERVED_ABSOLUTE
        .min(expected_samples)
        .max(expected_samples / 4);
    let non_observed_share_ceiling = baseline.non_observed_share + SIBLING_SHARE_NOISE_MARGIN;
    let max_consecutive_non_observed_bound = SIBLING_MAX_RUN_FLOOR.max(
        baseline
            .max_consecutive_non_observed
            .saturating_add(SIBLING_MAX_RUN_BASE_MARGIN),
    );
    let mut matched_samples = 0_u64;
    let mut missing_samples = 0_u64;
    let mut observed_exact_samples = 0_u64;
    let mut non_exact_samples = 0_u64;
    let mut non_observed_samples = 0_u64;
    let mut hard_provenance_violations = 0_u64;
    let mut max_consecutive_non_observed = 0_u64;
    let mut consecutive_non_observed = 0_u64;
    let mut violation_samples = 0_u64;
    let mut host_error_samples = 0_u64;
    let mut missing_seqs = Vec::new();
    let mut violations = Vec::new();
    for seq in first_output_seq..=last_output_seq {
        let Some(sample) = samples.iter().find(|sample| sample.seq == seq) else {
            missing_samples += 1;
            consecutive_non_observed += 1;
            max_consecutive_non_observed =
                max_consecutive_non_observed.max(consecutive_non_observed);
            if missing_seqs.len() < SIBLING_WINDOW_EVIDENCE_CAP {
                missing_seqs.push(seq);
            }
            continue;
        };
        matched_samples += 1;
        observed_exact_samples += u64::from(sample.observed && sample.exact);
        host_error_samples += u64::from(sample.error.is_some());
        non_exact_samples += u64::from(!sample.exact);
        if sample.observed {
            consecutive_non_observed = 0;
        } else {
            non_observed_samples += 1;
            consecutive_non_observed += 1;
            max_consecutive_non_observed =
                max_consecutive_non_observed.max(consecutive_non_observed);
            if !is_pacing_boundary_provenance(sample.outcome_provenance) {
                hard_provenance_violations += 1;
            }
        }
        let violation = sample.error.is_some()
            || !sample.exact
            || (!sample.observed && !is_pacing_boundary_provenance(sample.outcome_provenance));
        if violation {
            violation_samples += 1;
            if violations.len() < SIBLING_WINDOW_EVIDENCE_CAP {
                violations.push(SiblingExactViolation {
                    seq,
                    exact: sample.exact,
                    observed: sample.observed,
                    provenance: sample.provenance.clone(),
                    error: sample.error.clone(),
                });
            }
        }
    }
    let non_observed_share = if expected_samples == 0 {
        0.0
    } else {
        (non_observed_samples + missing_samples) as f64 / expected_samples as f64
    };
    let hard_fail = missing_samples > 0
        || host_error_samples > 0
        || non_exact_samples > 0
        || hard_provenance_violations > 0;
    let continuity_fail = max_consecutive_non_observed > max_consecutive_non_observed_bound
        || non_observed_share > non_observed_share_ceiling
        || observed_exact_samples < min_observed_exact_required;
    SiblingExactWindowVerdict {
        pass: matched_samples == expected_samples && !hard_fail && !continuity_fail,
        first_output_seq: Some(first_output_seq),
        last_output_seq: Some(last_output_seq),
        expected_samples,
        matched_samples,
        missing_samples,
        observed_exact_samples,
        min_observed_exact_required,
        non_exact_samples,
        non_observed_samples,
        non_observed_share,
        non_observed_share_ceiling,
        hard_provenance_violations,
        max_consecutive_non_observed,
        max_consecutive_non_observed_bound,
        violation_samples,
        host_error_samples,
        missing_seqs,
        violations,
        unevaluable: None,
    }
}

fn sibling_control_sample(seq: u64, exact: bool, observed: bool) -> PumpSample {
    let provenance = if observed {
        ProcessOutcomeProvenance::Observed
    } else {
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
    };
    sibling_control_sample_with_provenance(seq, exact, provenance)
}

fn sibling_control_sample_with_provenance(
    seq: u64,
    exact: bool,
    provenance: ProcessOutcomeProvenance,
) -> PumpSample {
    let observed = matches!(provenance, ProcessOutcomeProvenance::Observed);
    PumpSample {
        seq,
        fault: None,
        exact,
        observed,
        output_submit_dropped: matches!(
            provenance,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
        ),
        outcome_provenance: Some(provenance),
        provenance: format!("{provenance:?}"),
        error: None,
        elapsed_ms: 0.0,
    }
}

/// Control window geometry: input interval (10, 34] with lookahead 2
/// evaluates output seqs 13..=36 (24 rows). The synthetic healthy pattern
/// drops every fourth row both before the trigger (the baseline rows
/// 3..=10, after the two warmup rows) and inside the window, mirroring the
/// periodic pacing artifact measured on real lanes.
const SIBLING_CONTROL_START_MARK: u64 = 10;
const SIBLING_CONTROL_END_MARK: u64 = 34;
const SIBLING_CONTROL_LOOKAHEAD: u64 = 2;

fn sibling_control_healthy_row(seq: u64) -> PumpSample {
    if seq % 4 == 2 {
        sibling_control_sample(seq, true, false)
    } else {
        sibling_control_sample(seq, true, true)
    }
}

fn sibling_control_samples() -> (Vec<PumpSample>, SiblingPacingBaseline) {
    let mut samples: Vec<PumpSample> = vec![
        sibling_control_sample_with_provenance(
            1,
            false,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
        ),
        sibling_control_sample_with_provenance(
            2,
            false,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
        ),
    ];
    samples.extend((3..=36).map(sibling_control_healthy_row));
    let baseline = sibling_pacing_baseline(&samples, SIBLING_CONTROL_START_MARK);
    (samples, baseline)
}

fn sibling_exact_continuity_control() -> Value {
    let (positive_samples, baseline) = sibling_control_samples();
    let evaluate = |samples: &[PumpSample]| {
        evaluate_sibling_exact_window(
            samples,
            SIBLING_CONTROL_START_MARK,
            SIBLING_CONTROL_END_MARK,
            SIBLING_CONTROL_LOOKAHEAD,
            &baseline,
        )
    };
    let positive = evaluate(&positive_samples);

    // The task-required weakened shape: one interior sample whose output
    // bits no longer match the submitted input.
    let mut non_exact_samples = positive_samples.clone();
    let non_exact_index = non_exact_samples
        .iter()
        .position(|sample| sample.seq == 13)
        .expect("control row 13 exists");
    non_exact_samples[non_exact_index].exact = false;
    let non_exact = evaluate(&non_exact_samples);

    // A total render stall: every window row resolves to fallback. Bit
    // bits stay exact because the fallback is a pass-through copy, so only
    // the observed-stream continuity rules can catch this shape.
    let stall_samples: Vec<PumpSample> = positive_samples
        .iter()
        .map(|sample| {
            if (13..=36).contains(&sample.seq) {
                sibling_control_sample_with_provenance(
                    sample.seq,
                    true,
                    ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing),
                )
            } else {
                sample.clone()
            }
        })
        .collect();
    let stall = evaluate(&stall_samples);

    let missing_samples = positive_samples
        .iter()
        .filter(|sample| sample.seq != 20)
        .cloned()
        .collect::<Vec<_>>();
    let missing = evaluate(&missing_samples);

    // Render corruption evidence: Mismatch is never a pacing artifact, so
    // even a single row must fail unconditionally.
    let hard_samples: Vec<PumpSample> = positive_samples
        .iter()
        .map(|sample| {
            if sample.seq == 15 {
                sibling_control_sample_with_provenance(
                    15,
                    true,
                    ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch),
                )
            } else {
                sample.clone()
            }
        })
        .collect();
    let hard = evaluate(&hard_samples);

    // Degraded render rate: every second row drops (no long runs), pushing
    // the non-observed share far beyond the baseline noise margin.
    let degraded_samples: Vec<PumpSample> = positive_samples
        .iter()
        .map(|sample| {
            if (13..=36).contains(&sample.seq) && sample.seq % 2 == 0 {
                sibling_control_sample(sample.seq, true, false)
            } else {
                sample.clone()
            }
        })
        .collect();
    let degraded = evaluate(&degraded_samples);

    // A four-row consecutive substitution burst (~20ms without a confirmed
    // render) exceeds the run bound even though the overall share stays
    // close to the healthy pattern.
    let burst_samples: Vec<PumpSample> = positive_samples
        .iter()
        .map(|sample| {
            if (21..=24).contains(&sample.seq) {
                sibling_control_sample(sample.seq, true, false)
            } else {
                sample.clone()
            }
        })
        .collect();
    let burst = evaluate(&burst_samples);

    let negatives = [
        ("one_non_exact_sample", &non_exact, 13_u64),
        ("sibling_render_stall_exact_bits", &stall, 0),
        ("one_missing_sample", &missing, 20),
        ("one_hard_provenance_violation", &hard, 15),
        ("degraded_render_share_no_long_runs", &degraded, 0),
        ("four_row_substitution_burst", &burst, 0),
    ];
    let pass = positive.pass && negatives.iter().all(|(_, verdict, _)| !verdict.pass);
    json!({
        "pass": pass,
        "positive_control": {
            "classifier_verdict": if positive.pass { "Pass" } else { "Fail" },
            "window": positive.json(),
        },
        "baseline": baseline.json(),
        "negative_controls": Value::Object(negatives.iter().map(|(name, verdict, mutated_seq)| {
            (name.to_string(), json!({
                "classifier_verdict": if verdict.pass { "Pass" } else { "Fail" },
                "mutated_seq": mutated_seq,
                "window": verdict.json(),
            }))
        }).collect()),
        "interpretation": "the positive control proves the seq-translated window accepts the healthy periodic pacing pattern measured in the synthetic pre-trigger baseline; each weakened shape — non-exact bits, a fallback-only stall whose bits stay exact because the fallback copies input, a sequence gap, hard provenance corruption, a degraded render share without long runs, and a consecutive substitution burst — must produce classifier_verdict Fail, so the row passes only when every negative control is detected",
    })
}

fn counter_drop(before: AudioCounterSnapshot, after: AudioCounterSnapshot) -> Result<bool, String> {
    let delta = after.dropped_submits.saturating_sub(before.dropped_submits);
    match delta {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(format!(
            "fault submit counter delta must be 0 or 1 around one paused block, got {delta}"
        )),
    }
}

fn fault_counter_snapshot(
    host: &PluginHost,
    handle: PluginHandle,
) -> Result<AudioCounterSnapshot, String> {
    host.audio_counters(handle)
        .ok_or_else(|| "affected L1 audio counters unavailable".to_string())
}

/// Injects one fault under a paused pump handshake. The pump announces the
/// exact next seq before the block, the control thread snapshots the host's
/// synchronous dropped-submit counter, permits exactly one block, and then
/// snapshots the counter again. Because no other block of this instance can
/// run during the handshake, a delta of zero or one is attributable to that
/// seq itself rather than to the lookahead-delayed output block.
fn controlled_fault_submissions(
    host: &PluginHost,
    handle: PluginHandle,
    pump: &PumpHandle,
    normalized: f64,
    lookahead_blocks: u64,
) -> Result<Vec<FaultSubmissionEvidence>, String> {
    const RETRY_LIMIT: usize = 8;
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(750);

    let mut submissions = Vec::new();
    for _ in 0..RETRY_LIMIT {
        pump.arm_fault(normalized);
        let ready = pump.recv_event(HANDSHAKE_TIMEOUT)?;
        let (seq, value) = match ready {
            PumpEvent::FaultAttemptReady { seq, value } => (seq, value),
            other @ PumpEvent::FaultAttemptCompleted { .. } => {
                return Err(format!(
                    "fault pump expected attempt readiness, got {other:?}"
                ));
            }
        };
        if value.to_bits() != normalized.to_bits() {
            return Err(format!(
                "fault pump announced value {value}, expected {normalized}"
            ));
        }
        let before = fault_counter_snapshot(host, handle)?;
        pump.permit_fault_attempt();
        let completed = pump.recv_event(HANDSHAKE_TIMEOUT)?;
        let (completed_seq, completed_value, submission_path_reached) = match completed {
            PumpEvent::FaultAttemptCompleted {
                seq: completed_seq,
                value: completed_value,
                submission_path_reached,
            } => (completed_seq, completed_value, submission_path_reached),
            other @ PumpEvent::FaultAttemptReady { .. } => {
                return Err(format!(
                    "fault pump completion did not match attempt {seq}: {other:?}"
                ));
            }
        };
        if completed_seq != seq || completed_value.to_bits() != normalized.to_bits() {
            return Err(format!(
                "fault pump completion seq/value {completed_seq}/{completed_value} did not match attempt {seq}/{normalized}"
            ));
        }
        let after = fault_counter_snapshot(host, handle)?;
        let counter_dropped = counter_drop(before, after)?;
        let delivered = submission_path_reached && !counter_dropped;
        submissions.push(FaultSubmissionEvidence {
            seq,
            value,
            submission_path_reached,
            counter_dropped,
            delivered,
            counter_before: before.dropped_submits,
            counter_after: after.dropped_submits,
            evaluation_seq: seq + lookahead_blocks,
            horizon_dropped: None,
        });
        if delivered || !submission_path_reached {
            break;
        }
        // A dropped doorbell normally means the strict-alternation slot is
        // still occupied. Give the child one ordinary pump cadence to drain
        // it before the next one-block handshake instead of hammering the
        // producer-side drop gate.
        thread::sleep(Duration::from_millis(5));
    }
    Ok(submissions)
}

fn fault_submission_json(submission: &FaultSubmissionEvidence) -> Value {
    json!({
        "seq": submission.seq,
        "value": submission.value,
        "submission_path_reached": submission.submission_path_reached,
        "counter_dropped": submission.counter_dropped,
        "delivered": submission.delivered,
        "counter_before": submission.counter_before,
        "counter_after": submission.counter_after,
        "evaluation_seq": submission.evaluation_seq,
        "horizon_dropped": submission.horizon_dropped,
    })
}

fn fault_horizon_consistent(submission: &FaultSubmissionEvidence) -> bool {
    match submission.horizon_dropped {
        None => true,
        Some(horizon_dropped) => horizon_dropped == submission.counter_dropped,
    }
}

fn append_json_line(file: &mut BufWriter<File>, value: &Value) -> Result<(), String> {
    writeln!(file, "{value}").map_err(|e| format!("append pump evidence: {e}"))?;
    file.flush()
        .map_err(|e| format!("flush pump evidence: {e}"))
}

fn append_a0_sample(
    file: &mut BufWriter<File>,
    path_label: &str,
    seq: u64,
    sample: &AudioSample,
    trigger_active: bool,
) -> Result<(), String> {
    append_json_line(
        file,
        &json!({
            "schema": "rf1726-b0-a0-pump/v1",
            "event": "sample",
            "path": path_label,
            "seq": seq,
            "exact": sample.exact,
            "observed": sample.error.is_none(),
            "provenance": if sample.error.is_none() {
                "direct in-process Host::process returned Ok; L0 has no substituted endpoint provenance"
            } else {
                "direct in-process Host::process returned an error; no render output is claimed"
            },
            "error": &sample.error,
            "elapsed_ms": sample.elapsed_ms,
            "trigger_active": trigger_active,
            "t_unix_ms": unix_ms(),
        }),
    )
}

fn append_a0_fault_submit(
    file: &mut BufWriter<File>,
    path_label: &str,
    seq: u64,
    normalized: f64,
) -> Result<(), String> {
    append_json_line(
        file,
        &json!({
            "schema": "rf1726-b0-a0-pump/v1",
            "event": "fault-submit",
            "path": path_label,
            "seq": seq,
            "normalized_fault": normalized,
            "trigger_active": true,
            "t_unix_ms": unix_ms(),
            "provenance": "pre-submit marker written before the direct in-process process call; absence of a following sample row means the call did not return",
        }),
    )
}

struct A0SiblingPump {
    init: mpsc::Receiver<Result<(), String>>,
    stop: mpsc::Sender<()>,
    join: Option<thread::JoinHandle<()>>,
}

impl A0SiblingPump {
    fn wait_ready(&self, timeout: Duration) -> Result<(), String> {
        match self.init.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => Err("sibling pump did not report initialization before its deadline".into()),
        }
    }

    fn stop(mut self) -> bool {
        let _ = self.stop.send(());
        self.join.take().is_some_and(|join| join.join().is_ok())
    }
}

/// Starts the independent sibling audio lane for the disposable A0 host.
/// The fixture's ABI bridges deliberately do not offer `create_sendable`,
/// so one instance cannot be shared across audio/UI/control threads. The
/// sibling therefore owns its own host and instance entirely on this
/// dedicated thread; no unsafe Send wrapper and no logical-instance sharing
/// is invented.
fn start_a0_sibling_pump(
    abi: Abi,
    path: &Path,
    trigger_path: &Path,
) -> Result<A0SiblingPump, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create pump evidence dir {}: {e}", parent.display()))?;
    }
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| format!("create pump evidence {}: {e}", path.display()))?;
    let (init_tx, init_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let trigger_path = trigger_path.to_path_buf();
    let path_label = path.display().to_string();
    let join = thread::Builder::new()
        .name("rf1726-a0-sibling-audio".into())
        .spawn(move || {
            let initialized = (|| -> Result<(Fixture, InProcessHost, PluginHandle), String> {
                let fixture = load_fixture(abi)?;
                let mut host = InProcessHost::new();
                fixture.library.register_l0(&mut host);
                let handle = match host.execute(HostCommand::Instantiate {
                    plugin_id: fixture.descriptor.id.to_string(),
                }) {
                    Ok(HostReply::Instantiated { handle }) => handle,
                    other => return Err(format!("sibling Instantiate: {other:?}")),
                };
                drive_to_processing(&mut host, handle)?;
                Ok((fixture, host, handle))
            })();
            let Ok((_fixture, mut host, handle)) = initialized else {
                let error = initialized
                    .err()
                    .unwrap_or_else(|| "unknown sibling initialization failure".into());
                let _ = init_tx.send(Err(error));
                return;
            };
            let _ = init_tx.send(Ok(()));
            let mut file = BufWriter::new(file);
            let mut seq = 0_u64;
            loop {
                if stop_rx.try_recv().is_ok() {
                    break;
                }
                seq += 1;
                let sample = audio_block(&mut host, handle, empty_events());
                if append_a0_sample(&mut file, &path_label, seq, &sample, trigger_path.exists())
                    .is_err()
                {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let _ = host.execute(HostCommand::StopProcessing { handle });
            let _ = host.execute(HostCommand::Deactivate { handle });
            let _ = host.execute(HostCommand::Destroy { handle });
            let _ = file.flush();
        });
    let Ok(join) = join else {
        return Err("spawn rf1726-a0-sibling-audio thread failed".into());
    };
    Ok(A0SiblingPump {
        init: init_rx,
        stop: stop_tx,
        join: Some(join),
    })
}

fn summarize_samples(samples: &[PumpSample]) -> Value {
    let total = samples.len();
    let observed_exact = samples.iter().filter(|s| s.observed && s.exact).count();
    let observed = samples.iter().filter(|s| s.observed).count();
    let exact = samples.iter().filter(|s| s.exact).count();
    let errors = samples.iter().filter(|s| s.error.is_some()).count();
    let fault_submits = samples.iter().filter(|s| s.fault.is_some()).count();
    let output_submit_dropped = samples.iter().filter(|s| s.output_submit_dropped).count();
    let first_fault_seq = samples.iter().find_map(|s| s.fault.map(|_| s.seq));
    let max_ms = samples.iter().fold(0.0_f64, |max, s| max.max(s.elapsed_ms));
    let mut provenance = std::collections::BTreeMap::<String, u32>::new();
    for sample in samples {
        *provenance.entry(sample.provenance.clone()).or_default() += 1;
    }
    json!({
        "samples": total,
        "observed_samples": observed,
        "exact_samples": exact,
        "observed_exact_samples": observed_exact,
        "host_error_samples": errors,
        "fault_submits": fault_submits,
        "output_submit_dropped_samples": output_submit_dropped,
        "first_fault_seq": first_fault_seq,
        "max_call_ms": max_ms,
        "provenance": provenance,
        "last": samples.last().map(|s| json!({
            "seq": s.seq,
            "fault": s.fault,
            "exact": s.exact,
            "observed": s.observed,
            "provenance": s.provenance,
            "error": s.error,
            "elapsed_ms": s.elapsed_ms,
        })),
    })
}

fn encode_vst3_fault_blob(plain_or_normalized: f64) -> Vec<u8> {
    const FNV_OFFSET: u32 = 0x811C_9DC5;
    const FNV_PRIME: u32 = 0x0100_0193;
    let mut blob = Vec::with_capacity(20);
    blob.extend_from_slice(b"RFFD");
    blob.extend_from_slice(&1_u32.to_le_bytes());
    blob.extend_from_slice(&plain_or_normalized.to_bits().to_le_bytes());
    let mut hash = FNV_OFFSET;
    for byte in &blob {
        hash = (hash ^ u32::from(*byte)).wrapping_mul(FNV_PRIME);
    }
    blob.extend_from_slice(&hash.to_le_bytes());
    blob
}

fn encode_vst3_inert_state(plain: f64) -> Vec<u8> {
    // The VST3 host bridge frames `[u32 comp_len][component][u32 ctrl_len][controller]`.
    // The fixture's component payload is plain `Fault` domain while its
    // controller payload is normalized domain (`plain / 9.0` for the
    // declared `[0, 9]` range). Keep the payload inert (`plain < 1.0`)
    // while making the post-restore save byte-exactly reproducible.
    let component = encode_vst3_fault_blob(plain);
    let controller = encode_vst3_fault_blob(plain / 9.0);
    let mut frame = Vec::with_capacity(component.len() + controller.len() + 8);
    frame.extend_from_slice(&(component.len() as u32).to_le_bytes());
    frame.extend_from_slice(&component);
    frame.extend_from_slice(&(controller.len() as u32).to_le_bytes());
    frame.extend_from_slice(&controller);
    frame
}

fn encode_clap_bookmark(value: u32) -> Vec<u8> {
    let mut blob = Vec::with_capacity(12);
    blob.extend_from_slice(b"RCE1");
    blob.extend_from_slice(&value.to_le_bytes());
    blob.extend_from_slice(&(!value).to_le_bytes());
    blob
}

fn state_proof(host: &mut dyn AudioHost, handle: PluginHandle, abi: Abi) -> Value {
    let first = host.execute(HostCommand::SaveState { handle });
    let restore_bytes = match abi {
        Abi::Vst3 => encode_vst3_inert_state(0.5),
        Abi::Clap => encode_clap_bookmark(0x00B0_1726),
    };
    let restore = host.execute(HostCommand::RestoreState {
        handle,
        bytes: restore_bytes.clone(),
    });
    let second = host.execute(HostCommand::SaveState { handle });
    let identical = matches!(&second, Ok(HostReply::State { bytes }) if *bytes == restore_bytes);
    json!({
        "initial_save": first.as_ref().map_or_else(|e| json!({"ok": false, "error": format!("{e}")}), |reply| match reply {
            HostReply::State { bytes } => json!({"ok": true, "len": bytes.len(), "hex_prefix": hex_prefix(bytes)}),
            other => json!({"ok": true, "unexpected_reply": format!("{other:?}")}),
        }),
        "restore_len": restore_bytes.len(),
        "restore_result": restore.as_ref().map_or_else(|e| json!({"ok": false, "error": format!("{e}")}), |_| json!({"ok": true})),
        "post_restore_save": second.as_ref().map_or_else(|e| json!({"ok": false, "error": format!("{e}")}), |reply| match reply {
            HostReply::State { bytes } => json!({"ok": true, "len": bytes.len(), "hex_prefix": hex_prefix(bytes)}),
            other => json!({"ok": true, "unexpected_reply": format!("{other:?}")}),
        }),
        "post_restore_save_equals_restored_bytes": identical,
    })
}

fn status<T, E>(result: Result<&T, &E>) -> &'static str {
    if result.is_ok() { "ok" } else { "error" }
}

fn hex_prefix(bytes: &[u8]) -> String {
    bytes[..bytes.len().min(24)]
        .iter()
        .fold(String::new(), |mut out, b| {
            use std::fmt::Write as _;
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn real_slot_spec(window: WindowId, view: ViewInstanceId) -> SlotSpec {
    SlotSpec {
        window,
        view,
        geometry: SlotGeometry {
            rect: LogicalRect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
            scale_factor: 1.0,
        },
        visibility: SlotVisibility::Hidden,
        capabilities: SlotCapabilities {
            attach_parent: Support::Supported,
            hide_show: Support::Supported,
            focus: Support::Supported,
            clip: Support::Supported,
            z_order: Support::Supported,
            out_of_process_parent: if cfg!(target_os = "windows") {
                Support::Supported
            } else {
                Support::Unsupported
            },
            ..SlotCapabilities::default()
        },
    }
}

fn slot_projected(gui: &RealOsGuiTest, slot: SurfaceSlotId) -> bool {
    gui.native_slot_spec(slot)
        .ok()
        .flatten()
        .is_some_and(|spec| {
            matches!(spec.visibility, SlotVisibility::Visible)
                && spec.geometry.rect.width > 0.0
                && spec.geometry.rect.height > 0.0
        })
}

struct NativeLease {
    slot: SurfaceSlotId,
    lease: SlotLease,
    session: ParentSlotLease,
    container: u64,
}

fn lease_native_slot(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
) -> Result<NativeLease, String> {
    let key = ComponentKey(PLUGIN_DOCK_SLOT_KEY.to_string());
    let slot = gui
        .declare_native_slot(real_slot_spec(window, view))
        .map_err(|e| format!("declare_native_slot: {e}"))?;
    if let Err(error) = gui.bind_native_slot(window, key.clone(), slot) {
        let _ = gui.release_native_slot(slot);
        return Err(format!("bind_native_slot: {error}"));
    }
    let projected = match try_settle_until(gui, |g| Ok(slot_projected(g, slot)), 120) {
        Ok(projected) => projected,
        Err(error) => {
            let _ = gui.unbind_native_slot(window, key.clone());
            let _ = gui.release_native_slot(slot);
            return Err(format!("project_geometry: {error}"));
        }
    };
    if !projected {
        let _ = gui.unbind_native_slot(window, key.clone());
        let _ = gui.release_native_slot(slot);
        return Err("project_geometry: slot never became visible with non-empty geometry".into());
    }
    let lease = match gui.lease_native_slot(slot) {
        Ok(lease) => lease,
        Err(error) => {
            let _ = gui.unbind_native_slot(window, key.clone());
            let _ = gui.release_native_slot(slot);
            return Err(format!("lease_native_slot: {error}"));
        }
    };
    let token = match gui.redeem_native_lease(lease.raw()) {
        Ok(token) => token,
        Err(error) => {
            let _ = gui.unbind_native_slot(window, key.clone());
            let _ = gui.release_native_lease(lease);
            let _ = gui.release_native_slot(slot);
            return Err(format!("redeem_native_lease: {error}"));
        }
    };
    Ok(NativeLease {
        slot,
        lease,
        session: ParentSlotLease::new(lease.raw()),
        container: token,
    })
}

fn release_native_slot(gui: &RealOsGuiTest, window: WindowId, lease: &NativeLease) -> Value {
    let key = ComponentKey(PLUGIN_DOCK_SLOT_KEY.to_string());
    let unbind = gui.unbind_native_slot(window, key);
    let release_lease = gui.release_native_lease(lease.lease);
    let release_slot = gui.release_native_slot(lease.slot);
    json!({
        "unbind_native_slot": status(unbind.as_ref()),
        "unbind_error": unbind.err().map(|e| e.to_string()),
        "release_native_lease": status(release_lease.as_ref()),
        "release_lease_error": release_lease.err().map(|e| e.to_string()),
        "release_native_slot": status(release_slot.as_ref()),
        "release_slot_error": release_slot.err().map(|e| e.to_string()),
    })
}

fn class_is(hwnd: u64, class: &str) -> bool {
    let needle: Vec<u16> = class.encode_utf16().collect();
    win32::class_name_eq(hwnd, &needle)
}

fn direct_parent(hwnd: u64) -> u64 {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetParent;
    // SAFETY: query-only Win32 call; the handle is opaque and may be dead.
    unsafe { GetParent(hwnd as windows_sys::Win32::Foundation::HWND) as u64 }
}

fn owner_handle(hwnd: u64) -> u64 {
    win32::window_long(hwnd, -8) as u64
}

fn window_thread(hwnd: u64) -> u32 {
    win32::window_thread_id(hwnd)
}

fn dpi_awareness(pid: u32) -> Value {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::HiDpi::GetProcessDpiAwareness;
    if pid == 0 {
        return Value::Null;
    }
    // SAFETY: query-only process handle, closed on every path.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return json!({"error": "OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION) failed"});
        }
        let mut awareness = 0;
        let status = GetProcessDpiAwareness(process, &raw mut awareness);
        let _ = CloseHandle(process);
        if status == 0 {
            json!({"error": "GetProcessDpiAwareness failed"})
        } else {
            json!(match awareness {
                0 => "unaware",
                1 => "system",
                2 => "per-monitor",
                other => return json!({"unknown": other}),
            })
        }
    }
}

fn process_alive(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    // SAFETY: query-only process handle, closed on every path.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Some(false);
        }
        let mut code = 0_u32;
        let ok = GetExitCodeProcess(process, &raw mut code);
        let _ = CloseHandle(process);
        (ok != 0).then_some(code == STILL_ACTIVE as u32)
    }
}

fn hwnd_facts(hwnd: u64) -> Value {
    let rect = win32::window_rect(hwnd).ok();
    let client = win32::client_rect(hwnd).ok();
    let pid = win32::window_pid(hwnd);
    let tid = window_thread(hwnd);
    json!({
        "hwnd": hwnd,
        "alive": win32::is_window(hwnd),
        "visible": win32::is_visible(hwnd),
        "pid": pid,
        "tid": tid,
        "process_dpi_awareness": dpi_awareness(pid),
        "window_dpi": win32::dpi_for_window(hwnd),
        "parent": direct_parent(hwnd),
        "owner": owner_handle(hwnd),
        "root": win32::root_ancestor(hwnd),
        "rect": rect.map(|r| json!({"left": r.left, "top": r.top, "width": r.width(), "height": r.height()})),
        "client_rect": client.map(|r| json!({"left": r.left, "top": r.top, "width": r.width(), "height": r.height()})),
        "title": win32::window_text(hwnd),
    })
}

fn gui_thread_info_json(tid: u32) -> Value {
    if tid == 0 {
        return json!({"tid": tid, "error": "no thread id"});
    }
    match win32::gui_thread_info(tid) {
        Some(info) => json!({
            "tid": tid,
            "flags": info.flags,
            "hwnd_active": info.hwnd_active,
            "hwnd_focus": info.hwnd_focus,
            "hwnd_capture": info.hwnd_capture,
            "hwnd_menu_owner": info.hwnd_menu_owner,
            "hwnd_caret": info.hwnd_caret,
        }),
        None => json!({"tid": tid, "error": "GetGUIThreadInfo failed"}),
    }
}

fn input_queue_state(parent: u64, editor: u64) -> Value {
    let parent_tid = window_thread(parent);
    let editor_tid = window_thread(editor);
    let parent_info = gui_thread_info_json(parent_tid);
    let editor_info = gui_thread_info_json(editor_tid);
    let parent_focus = parent_info["hwnd_focus"].as_u64().unwrap_or(0);
    let editor_focus = editor_info["hwnd_focus"].as_u64().unwrap_or(0);
    json!({
        "calling_tid": win32::current_thread_id(),
        "parent_tid": parent_tid,
        "editor_tid": editor_tid,
        "caller_owns_parent_queue": win32::current_thread_id() == parent_tid,
        "parent_gui_thread_info": parent_info,
        "editor_gui_thread_info": editor_info,
        "same_nonzero_focus_hwnd": parent_focus != 0 && parent_focus == editor_focus,
        "same_nonzero_active_hwnd": parent_info["hwnd_active"].as_u64().unwrap_or(0) != 0
            && parent_info["hwnd_active"] == editor_info["hwnd_active"],
    })
}

fn attach_input_call_json(id_attach: u32, id_attach_to: u32, attach: bool) -> Value {
    let start = Instant::now();
    let (ok, last_error) = win32::attach_thread_input_pair(id_attach, id_attach_to, attach);
    json!({
        "id_attach": id_attach,
        "id_attach_to": id_attach_to,
        "attach": attach,
        "bool": ok,
        "last_error": last_error,
        "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
    })
}

fn input_queue_observation_probe(stage: &str, parent: u64, editor: u64) -> Value {
    json!({
        "schema": "rf1731-b1-input-queue/v1",
        "stage": stage,
        "detach_attempted": false,
        "reason": "B0 mutation control receives the same focus/popup activity but leaves the implicit input-queue attachment untouched",
        "parent_hwnd": parent,
        "editor_hwnd": editor,
        "state": input_queue_state(parent, editor),
    })
}

fn input_queue_mutation_probe(
    stage: &str,
    parent: u64,
    editor: u64,
    maintain_detach: bool,
) -> Value {
    if maintain_detach {
        input_queue_detach_probe(stage, parent, editor)
    } else {
        input_queue_observation_probe(stage, parent, editor)
    }
}

fn input_queue_detach_probe(stage: &str, parent: u64, editor: u64) -> Value {
    let before = input_queue_state(parent, editor);
    let parent_tid = before["parent_tid"].as_u64().unwrap_or(0) as u32;
    let editor_tid = before["editor_tid"].as_u64().unwrap_or(0) as u32;
    let exact = attach_input_call_json(parent_tid, editor_tid, false);
    let reverse = attach_input_call_json(editor_tid, parent_tid, false);
    let exact_ok = exact["bool"].as_bool() == Some(true);
    let reverse_ok = reverse["bool"].as_bool() == Some(true);
    json!({
        "schema": "rf1731-b1-input-queue/v1",
        "stage": stage,
        "detach_attempted": true,
        "parent_hwnd": parent,
        "editor_hwnd": editor,
        "before": before,
        "calls": {
            "attach_thread_input_host_tid_child_tid_false": exact,
            "attach_thread_input_child_tid_host_tid_false": reverse,
        },
        "either_false_call_succeeded": exact_ok || reverse_ok,
        "after": input_queue_state(parent, editor),
        "interpretation": "AttachThreadInput BOOL and GetGUIThreadInfo are raw observations only; input-state separation is judged by the focus/active contrast plus post-wedge host responsiveness, never by the BOOL alone",
    })
}

struct QueueControlThread {
    tid: u32,
    join: Option<thread::JoinHandle<()>>,
}

impl QueueControlThread {
    fn spawn(name: &str) -> Result<Self, String> {
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, TranslateMessage,
            WM_QUIT,
        };
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: `msg` is a valid out-param. PM_NOREMOVE is enough
                // to force this thread's USER message queue into existence.
                unsafe {
                    let _ = PeekMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
                }
                // SAFETY: pure query.
                let _ = ready_tx.send(unsafe { GetCurrentThreadId() });
                loop {
                    // SAFETY: `msg` remains a valid out-param owned by this
                    // thread; GetMessageW blocks only inside this disposable
                    // control thread.
                    let ret = unsafe { GetMessageW(&raw mut msg, std::ptr::null_mut(), 0, 0) };
                    if ret <= 0 || msg.message == WM_QUIT {
                        break;
                    }
                    // SAFETY: `msg` is fully populated by GetMessageW.
                    unsafe {
                        let _ = TranslateMessage(&raw const msg);
                        DispatchMessageW(&raw const msg);
                    }
                }
            })
            .map_err(|e| format!("spawn {name}: {e}"))?;
        let tid = ready_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| format!("{name} queue readiness: {e}"))?;
        Ok(Self {
            tid,
            join: Some(join),
        })
    }
}

impl Drop for QueueControlThread {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: posting WM_QUIT to the control thread is the paired
        // teardown for the message loop spawned above.
        unsafe {
            let _ = PostThreadMessageW(self.tid, WM_QUIT, 0, 0);
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn input_queue_api_control() -> Value {
    let first = match QueueControlThread::spawn("rf1731-queue-control-a") {
        Ok(thread) => thread,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    let second = match QueueControlThread::spawn("rf1731-queue-control-b") {
        Ok(thread) => thread,
        Err(error) => return json!({"pass": false, "error": error, "first_tid": first.tid}),
    };
    let a = first.tid;
    let b = second.tid;
    let detach_never_attached = attach_input_call_json(a, b, false);
    let attach_forward = attach_input_call_json(a, b, true);
    let detach_forward_first = attach_input_call_json(a, b, false);
    let detach_forward_repeat = attach_input_call_json(a, b, false);
    let attach_forward_again = attach_input_call_json(a, b, true);
    let detach_reverse_first = attach_input_call_json(b, a, false);
    let detach_reverse_repeat = attach_input_call_json(b, a, false);
    let cleanup_detach = if detach_reverse_first["bool"].as_bool() == Some(true) {
        Value::Null
    } else {
        attach_input_call_json(a, b, false)
    };
    let initial_false = detach_never_attached["bool"].as_bool() == Some(false);
    let attach_ok = attach_forward["bool"].as_bool() == Some(true)
        && attach_forward_again["bool"].as_bool() == Some(true);
    let first_detach_ok = detach_forward_first["bool"].as_bool() == Some(true);
    let repeat_false = detach_forward_repeat["bool"].as_bool() == Some(false);
    let repeat_probe_usable = initial_false && attach_ok && first_detach_ok && repeat_false;
    json!({
        "pass": repeat_probe_usable,
        "tids": {"a": a, "b": b},
        "calls": {
            "detach_never_attached": detach_never_attached,
            "attach_forward": attach_forward,
            "detach_forward_first": detach_forward_first,
            "detach_forward_repeat": detach_forward_repeat,
            "attach_forward_again": attach_forward_again,
            "detach_reverse_first": detach_reverse_first,
            "detach_reverse_repeat": detach_reverse_repeat,
            "cleanup_detach": cleanup_detach,
        },
        "repeat_detach_probe_usable": repeat_probe_usable,
        "reverse_direction_detached_forward_attachment": detach_reverse_first["bool"].as_bool() == Some(true),
        "meaning": "same-process two-queue control: establishes whether a repeated FALSE call can discriminate a re-added attachment edge; it says nothing by itself about cross-process parent/child reattachment",
        "oracle_rule": "when repeat_detach_probe_usable is true, a later TRUE result from the same FALSE probe after a focus/popup mutation is evidence that the mutation re-added an attachment edge; when false, that inference is unsupported",
    })
}

fn find_editor_child_excluding(
    parent: u64,
    class: &str,
    expected_pid: Option<u32>,
    require_same_pid: bool,
    exclude: &[u64],
) -> Option<u64> {
    if parent == 0 {
        return None;
    }
    win32::enum_children(parent).into_iter().find(|&child| {
        !exclude.contains(&child)
            && class_is(child, class)
            && direct_parent(child) == parent
            && expected_pid.is_none_or(|pid| win32::window_pid(child) == pid)
            && (!require_same_pid || win32::window_pid(child) == win32::window_pid(parent))
    })
}

fn wait_editor_child_excluding(
    parent: u64,
    class: &str,
    expected_pid: Option<u32>,
    require_same_pid: bool,
    exclude: &[u64],
) -> Option<u64> {
    let deadline = Instant::now() + WINDOW_WAIT;
    loop {
        if let Some(child) =
            find_editor_child_excluding(parent, class, expected_pid, require_same_pid, exclude)
        {
            return Some(child);
        }
        if Instant::now() >= deadline {
            return None;
        }
        settle(40);
    }
}

fn wait_editor_child(
    parent: u64,
    class: &str,
    expected_pid: Option<u32>,
    require_same_pid: bool,
) -> Option<u64> {
    wait_editor_child_excluding(parent, class, expected_pid, require_same_pid, &[])
}

fn wait_window_gone_within(hwnd: u64, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !win32::is_window(hwnd) {
            return true;
        }
        settle(40);
    }
    !win32::is_window(hwnd)
}

fn wait_window_gone(hwnd: u64) -> bool {
    wait_window_gone_within(hwnd, WINDOW_WAIT)
}

fn capture_editor_color(hwnd: u64, abi: Abi) -> Value {
    let rect = match ospix::window_screen_rect(hwnd) {
        Ok(rect) => rect,
        Err(error) => return json!({"ok": false, "error": error}),
    };
    let print_window = ospix::capture_print_window(hwnd).ok();
    let print_fraction = print_window
        .as_ref()
        .map(|capture| color_fraction(capture, abi.color_predicate()));
    let screen = match ospix::capture_screen_rect(rect) {
        Ok(capture) => capture,
        Err(error) => {
            return json!({
                "ok": false,
                "error": error,
                "rect": {"left": rect.left, "top": rect.top, "width": rect.width, "height": rect.height},
                "print_window_diagnostic_fraction": print_fraction,
                "capture_provenance": "screen-composited pixels are the verdict oracle; PrintWindow own-raster is diagnostic only and never substitutes for them",
            });
        }
    };
    let fraction = color_fraction(&screen, abi.color_predicate());
    json!({
        "ok": true,
        "backend": screen.backend,
        "capture_provenance": "BitBlt screen-DC screen-composited pixels at the editor rect; PrintWindow own-raster is diagnostic only",
        "rect": {"left": rect.left, "top": rect.top, "width": rect.width, "height": rect.height},
        "color": abi.color_name(),
        "fraction": fraction,
        "threshold": 0.5,
        "pass": fraction >= 0.5,
        "print_window_diagnostic_fraction": print_fraction,
    })
}

fn color_fraction(capture: &PixelCapture, predicate: impl Fn(u8, u8, u8) -> bool) -> f64 {
    if capture.width == 0 || capture.height == 0 {
        return 0.0;
    }
    let mut matched = 0_u64;
    let mut total = 0_u64;
    for px in capture.rgba.as_chunks::<4>().0 {
        total += 1;
        if predicate(px[0], px[1], px[2]) {
            matched += 1;
        }
    }
    matched as f64 / total as f64
}

fn editor_size(width: f64, height: f64) -> EditorSize {
    EditorSize { width, height }
}

fn key_a(direction: GuiKeyDirection) -> GuiKeyEvent {
    GuiKeyEvent {
        direction,
        key: 'a',
        key_code: KEY_A,
        modifiers: GuiModifiers::NONE,
    }
}

pub(super) fn fixture_pause_key() -> GuiKeyEvent {
    key_x(GuiKeyDirection::Down)
}

fn key_x(direction: GuiKeyDirection) -> GuiKeyEvent {
    GuiKeyEvent {
        direction,
        key: 'x',
        key_code: KEY_X,
        modifiers: GuiModifiers::NONE,
    }
}

fn os_mut_snapshot_json(snapshot: &crate::osmut::RootSnapshot) -> Value {
    json!({
        "supported": snapshot.supported,
        "root": snapshot.root,
        "exstyle": snapshot.exstyle.as_ref().map(|facts| facts.value),
        "topmost": snapshot.topmost,
        "above_count": snapshot.above_count,
        "above_hwnd": snapshot.above_hwnd,
        "below_hwnd": snapshot.below_hwnd,
        "foreground": snapshot.foreground,
        "truncated": snapshot.truncated,
    })
}

fn os_mut_mutation_json(outcome: &crate::osmut::MutationOutcome) -> Value {
    json!({
        "api": outcome.api,
        "applied": outcome.applied,
        "win32_error": outcome.win32_error,
        "after": os_mut_snapshot_json(&outcome.after),
    })
}

fn os_mut_restore_json(outcome: &crate::osmut::RestoreOutcome) -> Value {
    json!({
        "ops": outcome.ops.iter().map(os_mut_mutation_json).collect::<Vec<_>>(),
        "topmost_restored": outcome.topmost_restored,
        "zorder_before": {
            "above_count": outcome.zorder_before.0,
            "above_hwnd": outcome.zorder_before.1,
        },
        "zorder_after": {
            "above_count": outcome.zorder_after.0,
            "above_hwnd": outcome.zorder_after.1,
        },
        "foreground_before": outcome.foreground_before,
        "foreground_attempted": outcome.foreground_attempted,
        "foreground_final": outcome.foreground_final,
        "final_state": os_mut_snapshot_json(&outcome.final_state),
    })
}

fn capture_editor_color_observed(hwnd: u64, abi: Abi) -> Value {
    let baseline = crate::osmut::observe(hwnd);
    let root = baseline.root;
    let mut raise = None;
    let mut topmost = None;
    let mut topmost_retry = None;
    if let Some(root) = root {
        let raise_outcome = crate::osmut::raise_to_top(root);
        let topmost_outcome = crate::osmut::set_topmost(root);
        if !topmost_outcome.after.topmost {
            settle(100);
            topmost_retry = Some(crate::osmut::set_topmost(root));
        }
        raise = Some(raise_outcome);
        topmost = Some(topmost_outcome);
        settle(50);
    }
    let deadline = Instant::now() + Duration::from_millis(1200);
    let mut attempts = 0_u32;
    let mut capture = loop {
        attempts += 1;
        let capture = capture_editor_color(hwnd, abi);
        let pass = capture["pass"].as_bool() == Some(true);
        if pass || Instant::now() >= deadline {
            break capture;
        }
        settle(100);
    };
    let restore = root.map(|_| crate::osmut::restore(&baseline));
    capture["capture_attempts"] = json!(attempts);
    capture["zorder_control"] = json!({
        "baseline": os_mut_snapshot_json(&baseline),
        "raise": raise.as_ref().map(os_mut_mutation_json),
        "topmost": topmost.as_ref().map(os_mut_mutation_json),
        "topmost_retry": topmost_retry.as_ref().map(os_mut_mutation_json),
        "restore": restore.as_ref().map(os_mut_restore_json),
        "provenance": "lane-owned host root is raised and temporarily promoted to the topmost band with SWP_NOACTIVATE for the bounded screen-composited capture, then restored; the shared restore helper may reassert the baseline foreground owner, no physical input is used, and the restore evidence is recorded rather than claimed",
    });
    capture["capture_retry_oracle"] = json!(
        "the recorded row is the final screen-composited capture; earlier attempts are timing diagnostics only and never substitute own-raster output for the display oracle"
    );
    capture
}

fn physical_input_probe(editor: u64, abi: Abi, input_log: &Path) -> Value {
    if abi != Abi::Vst3 {
        return json!({
            "attempted": false,
            "verdict": "Unsupported",
            "reason": "the CLAP fixture has no independent raw Win32 input recorder; wire-injected key evidence remains separate",
            "provenance": "not injected",
        });
    }
    let before_log = std::fs::read_to_string(input_log).unwrap_or_default();
    let rect = match ospix::window_screen_rect(editor) {
        Ok(rect) => rect,
        Err(error) => {
            return json!({"attempted": false, "verdict": "NotRun", "reason": error, "provenance": "not injected"});
        }
    };
    if rect.width < 8 || rect.height < 8 {
        return json!({"attempted": false, "verdict": "NotRun", "reason": "editor rect too small", "provenance": "not injected"});
    }
    let x = rect.left + (rect.width / 2).cast_signed();
    let y = rect.top + (rect.height / 2).cast_signed();
    let before_cursor = win32::cursor_pos();
    let move_result = win32::move_cursor_exact(x, y);
    let down_count = win32::inject_mouse_button(win32::MouseButton::Left, true);
    let up_count = win32::inject_mouse_button(win32::MouseButton::Left, false);
    settle(80);
    let key_down_count = win32::inject_key(KEY_A as u16, true);
    let key_up_count = win32::inject_key(KEY_A as u16, false);
    settle(180);
    let after_cursor = win32::cursor_pos();
    let log = std::fs::read_to_string(input_log).unwrap_or_default();
    let editor_marker = format!("\"hwnd\":{editor}");
    let new_records: Vec<&str> = log
        .lines()
        .filter(|line| !before_log.lines().any(|old| old == *line) && line.contains(&editor_marker))
        .collect();
    let mouse = new_records
        .iter()
        .any(|line| line.contains("WM_LBUTTONDOWN"))
        && new_records.iter().any(|line| line.contains("WM_LBUTTONUP"));
    let key = new_records.iter().any(|line| line.contains("WM_KEYDOWN"))
        && new_records.iter().any(|line| line.contains("WM_KEYUP"));
    json!({
        "attempted": true,
        "verdict": if mouse && key { "Pass" } else { "Fail" },
        "provenance": "win32 SendInput absolute mouse move + left click + VK_A key down/up, injected by the orchestrator process; no physical input required",
        "target": {"x": x, "y": y, "rect": {"left": rect.left, "top": rect.top, "width": rect.width, "height": rect.height}},
        "cursor_before": before_cursor,
        "cursor_after": after_cursor,
        "move_result": move_result,
        "sendinput_counts": {"mouse_down": down_count, "mouse_up": up_count, "key_down": key_down_count, "key_up": key_up_count},
        "raw_records_for_editor": new_records.len(),
        "mouse_down_up_observed": mouse,
        "key_down_up_observed": key,
    })
}

/// One decoded raw window-message journal record relevant to pointer
/// delivery. The VST3 recorder stores names and hex strings; the CLAP c5
/// recorder stores numeric message/wparam/lparam fields. Both shapes are
/// normalized here rather than treated as interchangeable text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RawInputMsg {
    msg_id: u32,
    msg: String,
    wp: u32,
    lp: u32,
}

fn parse_hex_u32(value: &str) -> Option<u32> {
    u32::from_str_radix(value.strip_prefix("0x")?, 16).ok()
}

/// Keyboard/IME ids in the fixture journals. Mouse ids stay in
/// `input_lp::mouse_message_name` because the drag classifier's
/// interval grammar is pointer-specific; this helper is only the
/// wider input-oracle decode.
fn key_ime_message_name(msg: u32) -> Option<&'static str> {
    Some(match msg {
        0x0006 => "WM_ACTIVATE",
        0x0007 => "WM_SETFOCUS",
        0x0008 => "WM_KILLFOCUS",
        0x001C => "WM_ACTIVATEAPP",
        0x0100 => "WM_KEYDOWN",
        0x0101 => "WM_KEYUP",
        0x0102 => "WM_CHAR",
        0x0103 => "WM_DEADCHAR",
        0x0104 => "WM_SYSKEYDOWN",
        0x0105 => "WM_SYSKEYUP",
        0x0106 => "WM_SYSCHAR",
        0x0107 => "WM_SYSDEADCHAR",
        0x010D => "WM_IME_STARTCOMPOSITION",
        0x010E => "WM_IME_ENDCOMPOSITION",
        0x010F => "WM_IME_COMPOSITION",
        0x0281 => "WM_IME_SETCONTEXT",
        0x0282 => "WM_IME_NOTIFY",
        0x0283 => "WM_IME_CONTROL",
        0x0284 => "WM_IME_COMPOSITIONFULL",
        0x0285 => "WM_IME_SELECT",
        0x0286 => "WM_IME_CHAR",
        0x0288 => "WM_IME_REQUEST",
        0x0290 => "WM_IME_KEYDOWN",
        0x0291 => "WM_IME_KEYUP",
        _ => return None,
    })
}

fn input_message_name(msg: u32) -> Option<&'static str> {
    crate::input_lp::mouse_message_name(msg).or_else(|| key_ime_message_name(msg))
}

fn raw_input_msgs(path: &Path, abi: Abi, hwnd: u64, mark: usize) -> Vec<RawInputMsg> {
    let Ok(log) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    log.lines()
        .skip(mark)
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| record["hwnd"].as_u64() == Some(hwnd))
        .filter_map(|record| {
            let (msg_id, msg) = match abi {
                Abi::Vst3 => {
                    let msg = record["msg"].as_str()?.to_string();
                    let msg_id =
                        u32::from_str_radix(record["msg_id"].as_str()?.strip_prefix("0x")?, 16)
                            .ok()?;
                    (msg_id, msg)
                }
                Abi::Clap => {
                    let msg_id = u32::try_from(record["msg"].as_u64()?).ok()?;
                    (msg_id, input_message_name(msg_id)?.to_string())
                }
            };
            let wp = match abi {
                Abi::Vst3 => parse_hex_u32(record["wp"].as_str()?)?,
                Abi::Clap => u32::try_from(record["wp"].as_u64()?).ok()?,
            };
            let lp = match abi {
                Abi::Vst3 => parse_hex_u32(record["lp"].as_str()?)?,
                Abi::Clap => u32::try_from(record["lp"].as_u64()?).ok()?,
            };
            Some(RawInputMsg {
                msg_id,
                msg,
                wp,
                lp,
            })
        })
        .collect()
}

fn input_log_mark(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |log| log.lines().count())
}

/// Signed `MAKELPARAM` client coordinates packed into one mouse-message
/// `lParam` — low word x, high word y. Shared decode lives in
/// [`crate::input_lp`]; the `mouse_lp_*` names stay as thin aliases so
/// the probe call sites read in this lane's vocabulary.
fn mouse_lp_xy(lp: u32) -> (i32, i32) {
    crate::input_lp::lp_xy(lp)
}

fn mouse_lp_near(lp: u32, expected: (f64, f64), tolerance: i32) -> bool {
    crate::input_lp::lp_near(lp, expected, tolerance)
}

fn ordered_input_subsequence(msgs: &[RawInputMsg], expected: &[&str]) -> bool {
    crate::input_lp::ordered_subsequence(msgs, expected, |msg| msg.msg.as_str())
}

fn raw_input_msgs_json(msgs: &[RawInputMsg]) -> Value {
    json!(
        msgs.iter()
            .map(|msg| json!({
                "msg": msg.msg,
                "msg_id": format!("0x{:04x}", msg.msg_id),
                "wp": format!("0x{:08x}", msg.wp),
                "lp": format!("0x{:08x}", msg.lp),
                "lp_xy": mouse_lp_xy(msg.lp),
            }))
            .collect::<Vec<_>>()
    )
}

fn raw_input_summary(
    msgs: &[RawInputMsg],
    expected: &[&str],
    extra_pass: impl Fn(&[RawInputMsg]) -> bool,
) -> Value {
    json!({
        "pass": ordered_input_subsequence(msgs, expected) && extra_pass(msgs),
        "expected_ordered_messages": expected,
        "records": raw_input_msgs_json(msgs),
    })
}

fn b2_send_wire_pointer(
    lane: &mut B2Lane,
    handle: PluginHandle,
    kind: GuiPointerKind,
    x: f64,
    y: f64,
    modifiers: GuiModifiers,
) -> Result<(), String> {
    lane.control_host(
        "wire-pointer",
        HostCommand::SendGuiPointer {
            handle,
            event: GuiPointerEvent {
                kind,
                x,
                y,
                modifiers,
            },
        },
    )
    .map(|_| ())
}

/// Raw journal records for `hwnd` after `mark` lines — undecoded JSON,
/// so fixture-owned marker lines that are not window messages (capture
/// transitions) survive alongside the decoded message stream.
fn raw_journal_lines(path: &Path, hwnd: u64, mark: usize) -> Vec<Value> {
    let Ok(log) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    log.lines()
        .skip(mark)
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|record| record["hwnd"].as_u64() == Some(hwnd))
        .collect()
}

/// Capture-test protocol message ids (`WM_APP` range) — the same
/// values both fixtures implement. `wParam` carries the attempt id.
static ATTEMPT_COUNTER: AtomicU64 = AtomicU64::new(0);
const CAPTURE_TEST_START_MSG: u32 = 0x8040;
const CAPTURE_TEST_END_MSG: u32 = 0x8041;

/// Polls the fixture journal after `mark` for one record matching
/// `matches`, pumping this thread's messages while waiting. This is
/// the positive-confirmation primitive of the capture-test protocol:
/// no step completes on a synchronous send or a sleep alone — every
/// one waits for the editor thread's own journal record.
fn wait_journal_record(
    path: &Path,
    mark: usize,
    timeout_ms: u64,
    matches: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let _ = win32::pump_messages();
        if let Ok(log) = std::fs::read_to_string(path) {
            for line in log.lines().skip(mark) {
                if let Some(record) = serde_json::from_str::<Value>(line)
                    .ok()
                    .filter(|record| matches(record))
                {
                    return Some(record);
                }
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// One consistent read of the fixture journal at the measurement's
/// snapshot moment: the raw lines after `mark` — unparseable lines
/// preserved as explicit corruption, the interval validator's
/// completeness oracle needs the distinction — plus the byte/line
/// coordinates of the window, so the evidence can prove exactly which
/// bytes the verdict was computed from. The snapshot is taken before
/// any subsequent operation starts, so everything inside it belongs to
/// this measurement by construction and later probe traffic is outside
/// it structurally, never by coordinate filtering.
fn journal_snapshot(
    path: &Path,
    mark: usize,
) -> (Vec<crate::drag_classify::RawJournalLine>, usize, u64, u64) {
    let Ok(log) = std::fs::read_to_string(path) else {
        return (Vec::new(), mark, 0, 0);
    };
    let mut start_offset = log.len() as u64;
    let mut offset = 0u64;
    for (index, chunk) in log.split_inclusive('\n').enumerate() {
        if index == mark {
            start_offset = offset;
            break;
        }
        offset += chunk.len() as u64;
    }
    let end_line = log.lines().count();
    let end_offset = log.len() as u64;
    let lines = log
        .lines()
        .skip(mark)
        .map(|line| match serde_json::from_str::<Value>(line) {
            Ok(value) => crate::drag_classify::RawJournalLine::Record(value),
            Err(_) => crate::drag_classify::RawJournalLine::Corrupt,
        })
        .collect();
    (lines, end_line, start_offset, end_offset)
}

/// The round-4 interactive outside-drag capture measurement. Protocol:
///
/// 1. Post the start marker with a fresh attempt id; the editor
///    thread's own start record is the same-thread confirmation that
///    the section is open. No confirmation, no measurement.
/// 2. Wire the button-down at the editor center, then wait for the
///    fixture's set marker *confirming editor ownership* — only then
///    are the outside move and up sent, so a capture that never took
///    cannot fake a delivery absence.
/// 3. After the up, wait briefly for any delivery (the pass path),
///    then post the end marker onto the same queue. The end record —
///    with the processing thread's `GetCapture` and sequence number —
///    closes the interval before any cleanup happens.
/// 4. The raw window goes through `validate_capture_interval` (gaps,
///    corruption, foreign records, write faults all inconclusive) and
///    the pure `classify_drag` state machine — every verdict branch is
///    the one the table-driven tests pin.
#[expect(clippy::too_many_arguments)]
fn b2_outside_drag_capture(
    lane: &mut B2Lane,
    handle: PluginHandle,
    editor: u64,
    input_log: &Path,
    center: (f64, f64),
    outside: (f64, f64),
    outside_editor_space: (f64, f64),
    premise_valid: bool,
    premise: &Value,
) -> Value {
    if !premise_valid {
        let (verdict, reason, capture_blind_proven) = crate::drag_classify::final_outcome(
            false,
            false,
            crate::drag_classify::DragVerdict::Inconclusive,
            "premise-invalid",
        );
        return json!({
            "pass": false,
            "verdict": verdict,
            "reason": reason,
            "property": "a held drag must continue to the capturing editor outside its client bounds",
            "premise": premise,
            "capture_blind_proven": capture_blind_proven,
        });
    }
    let none = GuiModifiers::NONE;
    // Non-repeating within this run; never fetch-and-wrap back into a used
    // journal interval. The pre-operation byte mark isolates earlier runs.
    let Ok(previous) = ATTEMPT_COUNTER.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        n.checked_add(1).filter(|next| u32::try_from(*next).is_ok())
    }) else {
        return json!({"pass":false,"verdict":"NotRun","reason":"capture attempt space exhausted"});
    };
    let attempt = u32::try_from(previous + 1).expect("capture attempt is bounded");
    let pid = win32::window_pid(editor);
    let tid = win32::window_thread_id(editor);
    let mount = lane.dispatcher.generation();
    let mark = input_log_mark(input_log);
    let attempt_match =
        move |record: &Value| record["attempt"].as_u64() == Some(u64::from(attempt));

    let mut protocol = json!({
        "attempt": attempt,
        "start_posted": false,
        "start_confirmed": false,
        "down_sent": false,
        "set_confirmed_editor": false,
        "move_up_sent": false,
        "end_posted": false,
        "end_confirmed": false,
    });
    let mut wire_send_error = false;

    let posted_start = win32::post_message(editor, CAPTURE_TEST_START_MSG, attempt as usize, 0);
    protocol["start_posted"] = json!(posted_start);
    let start_record = if posted_start {
        wait_journal_record(input_log, mark, 3_000, |record| {
            record["capture_test"].as_str() == Some("start")
                && attempt_match(record)
                && record["hwnd"].as_u64() == Some(editor)
                && record["capture"].as_u64() == Some(0)
        })
    } else {
        None
    };
    let identity = start_record.as_ref().and_then(|record| {
        crate::drag_classify::CaptureIdentity::from_marker(record, editor, pid, tid)
    });
    protocol["start_confirmed"] = json!(identity.is_some());
    protocol["editor_identity"] = json!({
        "hwnd": editor, "pid": pid, "thread_id": tid,
        "attachment_generation": identity.map(|id| id.generation),
        "host_slot": handle.slot(), "host_generation": handle.generation(),
        "dispatcher_generation": mount,
    });
    if let Some(identity) = identity {
        if b2_send_wire_pointer(
            lane,
            handle,
            GuiPointerKind::ButtonDown(GuiPointerButton::Left),
            center.0,
            center.1,
            none,
        )
        .is_err()
        {
            wire_send_error = true;
        }
        protocol["down_sent"] = json!(!wire_send_error);
        // Confirm the editor-owned set before any outside traffic:
        // the measurement is only meaningful with capture provably
        // in place first.
        let set_record = wait_journal_record(input_log, mark, 3_000, |record| {
            let event = record["event"]
                .as_str()
                .or_else(|| record["capture_event"].as_str());
            event == Some("set") && attempt_match(record) && identity.matches(record)
        });
        let set_owner_editor = set_record
            .as_ref()
            .is_some_and(|record| record["capture"].as_u64() == Some(editor));
        protocol["set_confirmed_editor"] = json!(set_owner_editor);
        let queue_capture = (tid != 0)
            .then(|| win32::gui_thread_info(tid))
            .flatten()
            .map(|info| info.hwnd_capture);
        protocol["editor_queue_capture_before_outside"] = json!(queue_capture);
        let same_target = win32::window_pid(editor) == pid
            && win32::window_thread_id(editor) == tid
            && lane.dispatcher.generation() == mount;
        if !wire_send_error && set_owner_editor && same_target && queue_capture == Some(editor) {
            let move_sent = b2_send_wire_pointer(
                lane,
                handle,
                GuiPointerKind::Move,
                outside.0,
                outside.1,
                none,
            )
            .is_ok();
            let up_sent = b2_send_wire_pointer(
                lane,
                handle,
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                outside.0,
                outside.1,
                none,
            )
            .is_ok();
            wire_send_error |= !(move_sent && up_sent);
            protocol["move_up_sent"] = json!(move_sent && up_sent);
            // Positive-ordering wait for the pass path: when a delivery
            // does arrive it lands before the end marker in journal
            // order because the end is only posted after this wait.
            // The blind path simply pays the bound — non-delivery can
            // never be confirmed in zero time, and the end marker plus
            // the post-end late-delivery scan below keep the negative
            // honest.
            // A move is not an up, and an up is not the fixture's release.
            // Wait through the existing deadline for the terminal transition
            // before posting End. The full interval classifier independently
            // requires both outside coordinates, both button states and order.
            let release = wait_journal_record(input_log, mark, 1_500, |record| {
                let event = record["event"]
                    .as_str()
                    .or_else(|| record["capture_event"].as_str());
                event == Some("release") && attempt_match(record) && identity.matches(record)
            });
            protocol["release_before_end_post"] = json!(release.is_some());
        }
    }

    let posted_end = win32::post_message(editor, CAPTURE_TEST_END_MSG, attempt as usize, 0);
    protocol["end_posted"] = json!(posted_end);
    let end_confirmed = posted_end
        && identity.is_some_and(|id| {
            wait_journal_record(input_log, mark, 3_000, |record| {
                record["capture_test"].as_str() == Some("end")
                    && attempt_match(record)
                    && id.matches(record)
            })
            .is_some()
        });
    protocol["end_confirmed"] = json!(end_confirmed);

    // Late-delivery scan window: anything the wire trickles in after
    // the end record still lands in the raw window and invalidates the
    // interval timing rather than faking a proof. The snapshot is the
    // boundary — it is read before the next operation starts, so the
    // probes that follow never mix into it, and every post-end move/up
    // inside it belongs to this measurement whatever its coordinates.
    settle(250);
    let (window, end_line, start_offset, end_offset) = journal_snapshot(input_log, mark);
    let journal_evidence = json!({
        "attempt": attempt,
        "start_line": mark,
        "end_line": end_line,
        "window_lines": end_line.saturating_sub(mark),
        "start_offset_bytes": start_offset,
        "end_offset_bytes": end_offset,
        "boundary": "single snapshot read before any subsequent operation starts; later probe traffic is outside this window by construction",
    });
    let validation = identity
        .filter(|_| {
            end_confirmed
                && lane.dispatcher.generation() == mount
                && win32::window_pid(editor) == pid
                && win32::window_thread_id(editor) == tid
                && protocol["move_up_sent"].as_bool() == Some(true)
        })
        .ok_or(crate::drag_classify::IntervalFault::ForeignRecord)
        .and_then(|id| crate::drag_classify::validate_bound_interval(&window, attempt, id));
    let signed_outside = (
        outside_editor_space.0.round() as i32,
        outside_editor_space.1.round() as i32,
    );
    // A delivery that arrived only after the end record means the
    // interval timing — not the wire — failed; never a proof in either
    // direction.
    let late_delivery = crate::drag_classify::late_delivery_after_end(&window, attempt);
    match validation {
        Err(fault) => {
            let (verdict, reason, capture_blind_proven) = crate::drag_classify::final_outcome(
                wire_send_error,
                late_delivery,
                crate::drag_classify::DragVerdict::Inconclusive,
                fault.reason(),
            );
            json!({
                "pass": verdict == "Pass",
                "verdict": verdict,
                "reason": reason,
                "property": "a held drag must continue to the capturing editor outside its client bounds",
                "premise": premise,
                "protocol": protocol,
                "journal_window": journal_evidence,
                "capture_blind_proven": capture_blind_proven,
            })
        }
        Ok((trace, meta)) => {
            let classification =
                crate::drag_classify::classify_drag(&trace, editor, signed_outside, 5);
            let (verdict, reason, capture_blind_proven) = crate::drag_classify::final_outcome(
                wire_send_error,
                late_delivery,
                classification.verdict,
                classification.reason,
            );
            json!({
                "pass": verdict == "Pass",
                "verdict": verdict,
                "reason": reason,
                "property": "a held drag must continue to the capturing editor outside its client bounds",
                "premise": premise,
                "protocol": protocol,
                "journal_window": journal_evidence,
                "interval": {
                    "start_seq": meta.start_seq,
                    "end_seq": meta.end_seq,
                    "records": meta.records,
                    "complete": true,
                },
                "classification": {
                    "raw_moves": classification.raw_moves,
                    "raw_ups": classification.raw_ups,
                    "end_owner": classification.end_owner,
                    "end_owner_is_editor": classification.end_owner == editor,
                    "late_delivery_after_end": late_delivery,
                    "delivery_match": "WM_MOUSEMOVE/WM_LBUTTONUP at the outside point in signed editor client coordinates (tolerance 5px), editor-owned, MK_LBUTTON held for the move and released for the up",
                },
                "capture_blind_proven": capture_blind_proven,
                "mechanism_note": "fixture journal covers only this bounded host-wire attempt; neither OS-native input delivery nor the cause of a missed message is established",
            })
        }
    }
}

fn b2_wire_pointer_sequence_raw(
    lane: &mut B2Lane,
    handle: PluginHandle,
    abi: Abi,
    editor: u64,
    input_log: &Path,
    steps: &[(GuiPointerKind, f64, f64, GuiModifiers)],
) -> Result<(Vec<RawInputMsg>, Vec<Value>), String> {
    let mark = input_log_mark(input_log);
    for &(kind, x, y, modifiers) in steps {
        b2_send_wire_pointer(lane, handle, kind, x, y, modifiers)?;
    }
    settle(300);
    Ok((
        raw_input_msgs(input_log, abi, editor, mark),
        raw_journal_lines(input_log, editor, mark),
    ))
}

fn b2_wire_pointer_sequence(
    lane: &mut B2Lane,
    handle: PluginHandle,
    abi: Abi,
    editor: u64,
    input_log: &Path,
    steps: &[(GuiPointerKind, f64, f64, GuiModifiers)],
) -> Result<Vec<RawInputMsg>, String> {
    b2_wire_pointer_sequence_raw(lane, handle, abi, editor, input_log, steps).map(|(msgs, _)| msgs)
}

const WIRE_MK_LBUTTON: u32 = 0x0001;
const WIRE_MK_SHIFT: u32 = 0x0004;
const WIRE_MK_CONTROL: u32 = 0x0008;

/// Measures the B-arm wire-v17 pointer path against the fixture's own
/// raw Win32-message journal. This is deliberately not OS focus/input
/// evidence: every event is a host-wire `SendGuiPointer` delivered by
/// the child runner through `PostMessageW` after its test-only
/// capture-aware container-local hit test. Coordinate units are the
/// runner's documented logical-unit≈device
/// pixel surface units at the measured DPI, so the result is a 96-DPI
/// baseline unless the window facts say otherwise.
#[expect(clippy::too_many_lines)]
fn b2_wire_pointer_probe(
    lane: &mut B2Lane,
    handle: PluginHandle,
    abi: Abi,
    container: u64,
    editor: u64,
    vst3_input_log: &Path,
) -> Value {
    let input_log = match abi {
        Abi::Vst3 => vst3_input_log.to_path_buf(),
        Abi::Clap => vst3_input_log
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("clap-input-os-messages.jsonl"),
    };
    if editor == 0 {
        return json!({"pass": false, "verdict": "NotRun", "reason": "editor HWND unavailable"});
    }
    if abi == Abi::Clap && !input_log.exists() {
        return json!({
            "pass": false,
            "verdict": "Unsupported",
            "reason": "CLAP input journal absent; build ruviform-plugin-test-clap with --features c5-fixture",
            "journal": input_log.display().to_string(),
        });
    }
    let (editor_client, editor_rect) = match (
        win32::client_rect(editor),
        win32::client_screen_rect(editor),
    ) {
        (Ok(client), Ok(screen)) => (client, screen),
        (Err(error), _) | (_, Err(error)) => {
            return json!({"pass": false, "verdict": "NotRun", "reason": error});
        }
    };
    let Some(origin) = win32::screen_to_client(container, editor_rect.left, editor_rect.top) else {
        return json!({"pass": false, "verdict": "NotRun", "reason": "editor origin did not map into container client coordinates"});
    };
    let child_center = (
        f64::from(editor_client.width()) / 2.0,
        f64::from(editor_client.height()) / 2.0,
    );
    let point = (
        f64::from(origin.0) + child_center.0,
        f64::from(origin.1) + child_center.1,
    );
    let none = GuiModifiers::NONE;
    let mut observations = json!({});
    let mut wire_errors: Vec<String> = Vec::new();

    macro_rules! run_probe {
        ($name:literal, $steps:expr, $expected:expr, $extra:expr) => {{
            let result =
                b2_wire_pointer_sequence(lane, handle, abi, editor, &input_log, $steps);
            match result {
                Ok(msgs) => observations[$name] = raw_input_summary(&msgs, $expected, $extra),
                Err(error) => {
                    wire_errors.push(format!("{}: {}", $name, error));
                    observations[$name] = json!({"pass": false, "wire_error": error});
                }
            }
        }};
    }

    run_probe!(
        "move",
        &[(GuiPointerKind::Move, point.0, point.1, none)],
        &["WM_MOUSEMOVE"],
        |msgs: &[RawInputMsg]| {
            msgs.iter()
                .find(|msg| msg.msg == "WM_MOUSEMOVE")
                .is_some_and(|msg| mouse_lp_near(msg.lp, child_center, 4))
        }
    );
    run_probe!(
        "left_click",
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                point.0,
                point.1,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                point.0,
                point.1,
                none,
            ),
        ],
        &["WM_LBUTTONDOWN", "WM_LBUTTONUP"],
        |msgs: &[RawInputMsg]| {
            msgs.iter()
                .find(|msg| msg.msg == "WM_LBUTTONDOWN")
                .is_some_and(|msg| {
                    msg.wp & WIRE_MK_LBUTTON != 0 && mouse_lp_near(msg.lp, child_center, 4)
                })
                && msgs
                    .iter()
                    .find(|msg| msg.msg == "WM_LBUTTONUP")
                    .is_some_and(|msg| msg.wp & WIRE_MK_LBUTTON == 0)
        }
    );

    let drag_point = (point.0 + 20.0, point.1 + 12.0);
    let drag_child = (child_center.0 + 20.0, child_center.1 + 12.0);
    run_probe!(
        "drag_inside",
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                point.0,
                point.1,
                none,
            ),
            (GuiPointerKind::Move, drag_point.0, drag_point.1, none),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                drag_point.0,
                drag_point.1,
                none,
            ),
        ],
        &["WM_LBUTTONDOWN", "WM_MOUSEMOVE", "WM_LBUTTONUP"],
        |msgs: &[RawInputMsg]| {
            msgs.iter()
                .find(|msg| msg.msg == "WM_MOUSEMOVE")
                .is_some_and(|msg| {
                    msg.wp & WIRE_MK_LBUTTON != 0 && mouse_lp_near(msg.lp, drag_child, 5)
                })
        }
    );

    // Capture honesty probe — the round-4 interactive protocol. After
    // the button goes down inside the editor, the outside move/up are
    // sent only once the fixture's editor-owned `SetCapture` is
    // journal-confirmed; a start/end marker pair posted onto the same
    // queue brackets the measurement interval, and the pure
    // `classify_drag` state machine decides the verdict from the
    // validated trace. 24 px past the editor's right edge but
    // ordinarily still inside the host-owned slot container (the
    // editor no longer fills it after the resize storm) — inside
    // container / outside editor is the exact condition a captured
    // drag must still deliver.
    let outside = (
        point.0 + f64::from(editor_client.width()) / 2.0 + 24.0,
        point.1,
    );
    // Premise proof, geometric in container client coordinates: the
    // outside point must be inside the container's client area yet
    // outside the editor's client area, otherwise the sequence does not
    // measure the capture condition at all and the row is NotRun.
    let container_client = win32::client_rect(container).ok();
    let outside_in_container = container_client.as_ref().is_some_and(|rect| {
        outside.0 >= 0.0
            && outside.1 >= 0.0
            && outside.0 < f64::from(rect.right)
            && outside.1 < f64::from(rect.bottom)
    });
    let outside_editor_space = (
        outside.0 - f64::from(origin.0),
        outside.1 - f64::from(origin.1),
    );
    let outside_in_editor = outside_editor_space.0 >= 0.0
        && outside_editor_space.1 >= 0.0
        && outside_editor_space.0 < f64::from(editor_client.width())
        && outside_editor_space.1 < f64::from(editor_client.height());
    let premise_valid = outside_in_container && !outside_in_editor;
    let premise = json!({
        "valid": premise_valid,
        "outside_point_container_client": [outside.0, outside.1],
        "outside_point_inside_container_client": outside_in_container,
        "outside_point_editor_space": [outside_editor_space.0, outside_editor_space.1],
        "outside_point_inside_editor_client": outside_in_editor,
        "container_client_rect": container_client.map(|rect| json!({"width": rect.right, "height": rect.bottom})),
    });
    observations["outside_drag_capture"] = b2_outside_drag_capture(
        lane,
        handle,
        editor,
        &input_log,
        point,
        outside,
        outside_editor_space,
        premise_valid,
        &premise,
    );
    observations["outside_drag_capture"]["route"] = json!("test-host-wire");
    observations["outside_drag_capture"]["os_native_delivery"] = json!("NotRun");
    observations["outside_drag_capture"]["physical_input"] = json!("NotRun");

    run_probe!(
        "wheel",
        &[(GuiPointerKind::Wheel { delta: 120 }, point.0, point.1, none,)],
        &["WM_MOUSEWHEEL"],
        |msgs: &[RawInputMsg]| {
            msgs.iter()
                .find(|msg| msg.msg == "WM_MOUSEWHEEL")
                .is_some_and(|msg| ((msg.wp >> 16) as u16).cast_signed() == 120)
        }
    );
    run_probe!(
        "modifiers",
        &[(
            GuiPointerKind::Move,
            point.0,
            point.1,
            GuiModifiers::SHIFT
                .union(GuiModifiers::COMMAND)
                .union(GuiModifiers::ALTERNATE),
        )],
        &["WM_MOUSEMOVE"],
        |msgs: &[RawInputMsg]| {
            msgs.iter()
                .find(|msg| msg.msg == "WM_MOUSEMOVE")
                .is_some_and(|msg| msg.wp & WIRE_MK_SHIFT != 0 && msg.wp & WIRE_MK_CONTROL != 0)
        }
    );

    let oob_result = b2_wire_pointer_sequence(
        lane,
        handle,
        abi,
        editor,
        &input_log,
        &[(
            GuiPointerKind::ButtonDown(GuiPointerButton::Left),
            -8.0,
            point.1,
            none,
        )],
    );
    match oob_result {
        Ok(msgs) => {
            observations["negative_coordinate_drop"] = json!({
                "pass": msgs.is_empty(),
                "property": "out-of-container negative coordinates are a defined drop, never clamped into the editor",
                "records": raw_input_msgs_json(&msgs),
            });
        }
        Err(error) => {
            wire_errors.push(format!("negative_coordinate_drop: {error}"));
            observations["negative_coordinate_drop"] = json!({"pass": false, "wire_error": error});
        }
    }

    let pass_names = [
        "move",
        "left_click",
        "drag_inside",
        "outside_drag_capture",
        "wheel",
        "modifiers",
        "negative_coordinate_drop",
    ];
    // Three-state composition: a sub-case that could not measure its
    // property (invalid premise, capture never established or lost
    // mid-sequence) is NotRun and makes the row inconclusive — Pass
    // requires every Required sub-case measured and passing, and Fail
    // is reserved for measured violations.
    let sub_verdict = |name: &str| -> &str {
        let obs = &observations[name];
        if let Some(verdict) = obs["verdict"].as_str() {
            return match verdict {
                "Pass" | "Fail" | "NotRun" | "Unsupported" => verdict,
                _ => "Fail",
            };
        }
        if obs["pass"].as_bool() == Some(true) {
            "Pass"
        } else {
            "Fail"
        }
    };
    let pass = wire_errors.is_empty()
        && pass_names
            .iter()
            .all(|name| observations[name]["pass"].as_bool() == Some(true));
    let any_fail =
        !wire_errors.is_empty() || pass_names.iter().any(|name| sub_verdict(name) == "Fail");
    let any_not_run = pass_names
        .iter()
        .any(|name| sub_verdict(name) == "NotRun" || sub_verdict(name) == "Unsupported");
    let verdict = if any_fail {
        "Fail"
    } else if any_not_run {
        "NotRun"
    } else if pass {
        "Pass"
    } else {
        "Fail"
    };
    json!({
        "pass": pass,
        "verdict": verdict,
        "provenance": "host-wire SendGuiPointer through the B2/B3 dispatcher; test-only child-runner capture-aware hit-test plus PostMessageW synthesis; independent fixture raw-window-message journal; no SendInput or physical input",
        "journal": input_log.display().to_string(),
        "coordinate_space": {
            "wire_xy": "container-client logical units, currently mapped 1:1 to device pixels by the runner",
            "editor_client_center": child_center,
            "editor_origin_in_container": origin,
            "wire_point": point,
            "window_dpi": hwnd_facts(editor)["window_dpi"],
        },
        "routes": {
            "wire": {
                "pass": pass,
                "verdict": verdict,
                "scope": "the only pointer route measured by this row: host-wire SendGuiPointer through the B2/B3 dispatcher into the test-only child runner",
            },
            "os_native": {
                "verdict": "NotRun",
                "reason": "no ordinary Win32 OS-native pointer route was driven; this row's wire delivery is not OS-native delivery evidence",
            },
            "physical_input": {
                "verdict": "NotRun",
                "reason": "no physical input was used; physical delivery is outside this wire-route measurement",
            },
        },
        "observations": observations,
        "wire_errors": wire_errors,
    })
}

/// GPUI Dock layout behavior against the live cross-process editor:
/// split-geometry projection, tab-away suppression, and tab-back
/// restore. The oracle is the port-side slot spec plus independent
/// Win32 visibility reads of the real container and the foreign-process
/// editor child — never a screenshot-only claim. Clip/overhang of the
/// layout itself is measured by the poc-native-dock windowing lane; this
/// probe records the B-arm wiring underneath the same mechanism.
fn b0_gpui_dock_probe(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    slot: SurfaceSlotId,
    editor: u64,
    container: u64,
) -> Value {
    let initial_spec = gui.native_slot_spec(slot).ok().flatten();
    let host_geometry = gui.window_geometry(window).ok();
    let scale = initial_spec
        .as_ref()
        .map_or(1.0, |s| s.geometry.scale_factor);
    let initial_rect = initial_spec.as_ref().map(|s| {
        json!({
            "x": s.geometry.rect.x,
            "y": s.geometry.rect.y,
            "width": s.geometry.rect.width,
            "height": s.geometry.rect.height,
            "scale_factor": s.geometry.scale_factor,
            "visibility": format!("{:?}", s.visibility),
        })
    });
    // Split proof: inside the horizontal split the slot width is a
    // fraction of the host client width, not the full panel the simple
    // plugin_dock_view_spec would project. The exact ratio depends on
    // chrome/padding, so the oracle is a bounded range plus the recorded
    // exact values.
    let width_ratio = match (&initial_spec, &host_geometry) {
        (Some(spec), Some(geom)) if geom.width > 0 => {
            Some(spec.geometry.rect.width / (f64::from(geom.width) / scale))
        }
        _ => None,
    };
    // Tightened oracle: the measured slot-width/host-width ratio must
    // land near the configured split ratio. ±0.03 covers title-bar and
    // padding chrome (the exact relationship is layout internals) while
    // still failing every broken projection — a full-width slot would
    // measure ≈1.0 and an unsplit half-pane ≈0.5.
    let split_geometry_observed =
        width_ratio.is_some_and(|r| (r - B0_DOCK_SPLIT_RATIO).abs() <= 0.03);

    let visibility_of = |g: &RealOsGuiTest, slot: SurfaceSlotId| {
        g.native_slot_spec(slot)
            .ok()
            .flatten()
            .map(|s| s.visibility)
    };

    let away_update = gui.update_view(window, b0_dock_view_spec(1));
    let hidden_projected = away_update.is_ok()
        && matches!(
            try_settle_until(
                gui,
                |g| Ok(visibility_of(g, slot) == Some(SlotVisibility::Hidden)),
                120,
            ),
            Ok(true)
        );
    settle(GUI_SETTLE.as_millis() as u64);
    let editor_hidden_after_away = !win32::is_visible(editor);
    let container_hidden_after_away = !win32::is_visible(container);

    let back_update = gui.update_view(window, b0_dock_view_spec(0));
    let shown_projected = back_update.is_ok()
        && matches!(
            try_settle_until(
                gui,
                |g| Ok(visibility_of(g, slot) == Some(SlotVisibility::Visible)),
                120,
            ),
            Ok(true)
        );
    settle(GUI_SETTLE.as_millis() as u64);
    let editor_shown_after_back = win32::is_visible(editor);
    let container_shown_after_back = win32::is_visible(container);
    let final_spec = gui.native_slot_spec(slot).ok().flatten();
    let final_rect = final_spec.as_ref().map(|s| {
        json!({
            "x": s.geometry.rect.x,
            "y": s.geometry.rect.y,
            "width": s.geometry.rect.width,
            "height": s.geometry.rect.height,
            "scale_factor": s.geometry.scale_factor,
            "visibility": format!("{:?}", s.visibility),
        })
    });

    let tab_away_pass = hidden_projected && editor_hidden_after_away && container_hidden_after_away;
    let tab_back_pass = shown_projected && editor_shown_after_back && container_shown_after_back;
    let pass = split_geometry_observed && tab_away_pass && tab_back_pass;
    json!({
        "pass": pass,
        "provenance": "port-side slot spec visibility/geometry plus independent Win32 IsWindowVisible reads of the host-owned container and the foreign-process editor child; tab switching through ViewSpec replacement (the renderer's update path), never pixels",
        "split": {
            "pass": split_geometry_observed,
            "slot_width_over_host_logical_width": width_ratio,
            "initial_slot_rect": initial_rect,
            "host_client_geometry": host_geometry.map(|g| json!({
                "width": g.width,
                "height": g.height,
                "scale_factor": g.scale_factor,
                "origin_x": g.origin_x,
                "origin_y": g.origin_y,
            })),
            "oracle": "the horizontal split places the tab strip in a fraction of the window; a full-width slot would mean the split was not projected",
        },
        "tab_away": {
            "pass": tab_away_pass,
            "update_view_ok": away_update.is_ok(),
            "slot_hidden_projected": hidden_projected,
            "editor_invisible": editor_hidden_after_away,
            "container_invisible": container_hidden_after_away,
        },
        "tab_back": {
            "pass": tab_back_pass,
            "update_view_ok": back_update.is_ok(),
            "slot_visible_projected": shown_projected,
            "editor_visible": editor_shown_after_back,
            "container_visible": container_shown_after_back,
        },
        "final_slot_rect": final_rect,
        "clip": {
            "verdict": "NotRun",
            "reason": "RealOsGuiTest exposes no port-side clip observation; clip/overhang of the same surface mechanism is measured by the poc-native-dock windowing lane instead",
        },
    })
}

fn error_is_unsupported<T>(result: &Result<T, EditorSessionError>) -> bool {
    matches!(
        result,
        Err(EditorSessionError::Ops(EditorOpError::Unsupported))
    )
}

fn wait_iconic_state(hwnd: u64, iconic: bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if win32::is_iconic(hwnd) == iconic {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    false
}

/// `EnumWindows` order is the desktop top-level z-order inventory used
/// elsewhere in this harness. The positions are evidence, not a stable
/// exact oracle: unrelated windows can enter or leave the desktop while
/// the lane runs.
fn z_order_inventory(host_root: u64, floating_container: u64) -> Value {
    let windows = win32::enum_windows();
    let host_index = windows.iter().position(|hwnd| *hwnd == host_root);
    let container_index = windows.iter().position(|hwnd| *hwnd == floating_container);
    json!({
        "top_level_count": windows.len(),
        "host_index": host_index,
        "floating_container_index": container_index,
        "floating_container_above_host": match (container_index, host_index) {
            (Some(container), Some(host)) => container < host,
            _ => false,
        },
    })
}

/// Captures the insertion anchor for restoring `host_root` to its current
/// position: the window immediately above it, or `HWND_TOP` when the host
/// already leads the inventory. `SetWindowPos` places the target after
/// (below) this anchor.
fn z_order_restore_anchor(host_root: u64) -> u64 {
    let windows = win32::enum_windows();
    let Some(index) = windows.iter().position(|hwnd| *hwnd == host_root) else {
        return win32::HWND_TOP;
    };
    if index == 0 {
        win32::HWND_TOP
    } else {
        windows.get(index - 1).copied().unwrap_or(win32::HWND_TOP)
    }
}

/// Measures the ownerless-floating UX boundary against the real harness
/// host window. Minimize/restore use posted window-management messages;
/// z-order uses an explicit bounded `SetWindowPos` mutation plus a
/// best-effort restore. Neither path injects input. The strict oracle is
/// the ownerless topology plus continued floating-window visibility/life;
/// exact global z positions are recorded but not treated as stable because
/// the desktop is shared.
fn floating_host_ux_probe(host_root: u64, floating_container: u64, editor: u64) -> Value {
    let before_container = hwnd_facts(floating_container);
    let z_before = z_order_inventory(host_root, floating_container);
    let restore_anchor = z_order_restore_anchor(host_root);
    let minimize_posted =
        win32::post_message(host_root, win32::WM_SYSCOMMAND, win32::SC_MINIMIZE, 0);
    let host_minimized = minimize_posted && wait_iconic_state(host_root, true);
    settle(100);
    let during_container = hwnd_facts(floating_container);
    let during_editor = hwnd_facts(editor);
    let z_during_minimized = z_order_inventory(host_root, floating_container);
    let restore_posted = win32::post_message(host_root, win32::WM_SYSCOMMAND, win32::SC_RESTORE, 0);
    let host_restored = restore_posted && wait_iconic_state(host_root, false);
    settle(100);
    let after_restore_container = hwnd_facts(floating_container);
    let z_after_restore = z_order_inventory(host_root, floating_container);

    let z_bottom = win32::set_window_pos(
        host_root,
        0,
        0,
        0,
        0,
        win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        win32::HWND_BOTTOM,
    );
    settle(100);
    let z_after_bottom = z_order_inventory(host_root, floating_container);
    let z_restore = win32::set_window_pos(
        host_root,
        0,
        0,
        0,
        0,
        win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        restore_anchor,
    );
    settle(100);
    let z_final = z_order_inventory(host_root, floating_container);
    let final_container = hwnd_facts(floating_container);

    let ownerless_throughout = owner_handle(floating_container) == 0
        && before_container["owner"].as_u64() == Some(0)
        && during_container["owner"].as_u64() == Some(0)
        && after_restore_container["owner"].as_u64() == Some(0)
        && final_container["owner"].as_u64() == Some(0);
    let minimize_restore_pass = minimize_posted
        && host_minimized
        && restore_posted
        && host_restored
        && ownerless_throughout
        && during_container["alive"].as_bool() == Some(true)
        && during_container["visible"].as_bool() == Some(true)
        && during_editor["alive"].as_bool() == Some(true)
        && after_restore_container["visible"].as_bool() == Some(true);
    let z_bottom_ok = z_bottom.is_ok();
    let z_restore_ok = z_restore.is_ok();
    let z_bottom_error = z_bottom.err();
    let z_restore_error = z_restore.err();
    let z_order_pass = z_bottom_ok
        && z_restore_ok
        && ownerless_throughout
        && final_container["alive"].as_bool() == Some(true);
    json!({
        "pass": minimize_restore_pass && z_order_pass,
        "provenance": "host minimize/restore are PostMessageW(WM_SYSCOMMAND) window-management messages; z-order mutation is SetWindowPos on the harness-owned host root; no input injection, SendInput, or physical input",
        "minimize_restore": {
            "pass": minimize_restore_pass,
            "minimize_posted": minimize_posted,
            "host_minimized": host_minimized,
            "restore_posted": restore_posted,
            "host_restored": host_restored,
            "floating_container_visible_while_host_minimized": during_container["visible"],
            "editor_alive_while_host_minimized": during_editor["alive"],
            "oracle": "an ownerless floating container must not disappear merely because the unowned host root minimizes",
        },
        "z_order": {
            "pass": z_order_pass,
            "bottom_result": if z_bottom_ok { "ok" } else { "error" },
            "bottom_error": z_bottom_error,
            "restore_result": if z_restore_ok { "ok" } else { "error" },
            "restore_error": z_restore_error,
            "restore_anchor": restore_anchor,
            "before": z_before,
            "during_host_minimized": z_during_minimized,
            "after_restore": z_after_restore,
            "after_bottom_mutation": z_after_bottom,
            "final": z_final,
            "oracle": "mutation/restore must execute without creating an owner edge; exact global positions are evidence only because unrelated desktop windows share the z-order",
        },
        "ownerless_throughout": ownerless_throughout,
        "container_before": before_container,
        "container_during_host_minimized": during_container,
        "container_after_host_restore": after_restore_container,
        "container_final": final_container,
    })
}

#[expect(clippy::too_many_arguments)]
fn exercise_editor<O: EditorSessionOps>(
    gui: &RealOsGuiTest,
    sessions: &mut PluginEditorSessions,
    ops: &mut O,
    handle: PluginHandle,
    lease: ParentSlotLease,
    mode: AttachMode,
    abi: Abi,
    arm: Arm,
    container_hwnd: u64,
    host_root: u64,
    expected_child_pid: Option<u32>,
    input_log: &Path,
    physical_input: bool,
) -> Value {
    let Some(session_id) = sessions.begin_session(handle).ok() else {
        return json!({"open": {"ok": false, "error": "begin_session failed"}});
    };
    let mut current_session_id = session_id;
    let mut out = json!({});
    let mut open_unsupported = false;
    let mut open_ok = false;
    let mut open_capabilities = None::<EditorCapabilities>;
    let editor: u64;
    out["host_slot_container_before_open"] = hwnd_facts(container_hwnd);
    if let Some(session) = sessions.session_mut(session_id) {
        let open = session.open(ops, &lease, editor_size(320.0, 240.0), mode);
        open_unsupported = error_is_unsupported(&open);
        open_ok = open.is_ok();
        out["open"] = match &open {
            Ok(capabilities) => {
                open_capabilities = Some(*capabilities);
                json!({
                    "ok": true,
                    "capabilities": format!("{capabilities:?}"),
                    "dock_supported": capabilities.dock == ruviform_plugin_host::Support::Supported,
                    "float_supported": capabilities.float == ruviform_plugin_host::Support::Supported,
                    "reparent_supported": capabilities.reparent == ruviform_plugin_host::Support::Supported,
                    "close_supported": capabilities.close == ruviform_plugin_host::Support::Supported,
                    "popup_supported": capabilities.popup == ruviform_plugin_host::Support::Supported,
                    "ime_supported": capabilities.ime == ruviform_plugin_host::Support::Supported,
                })
            }
            Err(error) => json!({"ok": false, "error": format!("{error:?}")}),
        };
    }
    if open_ok {
        if let Some(session) = sessions.session_mut(session_id) {
            let show = session.set_visibility(ops, true);
            out["visibility_initial_show"] = json!({
                "api": status(show.as_ref()),
                "error": show.err().map(|e| format!("{e:?}")),
                "provenance": "explicit host-wire SetGuiVisibility(true) after open; production floating containers are born hidden",
            });
        }
        settle(GUI_SETTLE.as_millis() as u64);
        let class = abi.editor_class();
        let (parent, require_same_pid) = match arm {
            Arm::A0 => (container_hwnd, true),
            Arm::B0 | Arm::B1 | Arm::B2 | Arm::B3 | Arm::Production => (container_hwnd, false),
            Arm::Floating => {
                let container = expected_child_pid.and_then(win32::container).unwrap_or(0);
                (container, true)
            }
        };
        editor =
            wait_editor_child(parent, class, expected_child_pid, require_same_pid).unwrap_or(0);
        out["window_discovery"] = json!({
            "parent": parent,
            "parent_facts": if parent == 0 { Value::Null } else { hwnd_facts(parent) },
            "editor_hwnd": editor,
            "editor_facts": if editor == 0 { Value::Null } else { hwnd_facts(editor) },
            "expected_child_pid": expected_child_pid,
            "host_process_id": std::process::id(),
            "host_root": host_root,
        });
        let mut tsf_measurement = None;
        if editor != 0 {
            let facts_pid = win32::window_pid(editor);
            let parent_expectation = direct_parent(editor) == parent;
            let cross_process = expected_child_pid.is_some_and(|pid| pid != std::process::id());
            out["topology_checks"] = json!({
                "direct_parent_matches_attach_parent": parent_expectation,
                "editor_pid_matches_child_runner": expected_child_pid.is_none_or(|pid| facts_pid == pid),
                "editor_pid_matches_host_process": facts_pid == std::process::id(),
                "editor_root_matches_host_root": win32::root_ancestor(editor) == host_root,
                "cross_process_editor": cross_process,
                "editor_pid": facts_pid,
                "parent_pid": win32::window_pid(parent),
            });
            if arm.is_direct_cross_process() {
                out["input_queue"] = if arm == Arm::B1 {
                    input_queue_detach_probe("post-attach-discovery", parent, editor)
                } else {
                    json!({
                        "schema": "rf1731-b1-input-queue/v1",
                        "stage": "post-attach-discovery",
                        "detach_attempted": false,
                        "reason": "B0 baseline keeps the implicit parent/child input-queue attachment untouched",
                        "state": input_queue_state(parent, editor),
                    })
                };
            }
            out["display"] = capture_editor_color_observed(editor, abi);
            if matches!(arm, Arm::A0 | Arm::Floating | Arm::Production) {
                let measured =
                    measure_tsf_contexts(gui, editor, host_root, parent, abi, input_log, arm);
                out["tsf_context"] = measured.clone();
                tsf_measurement = Some(measured);
            }
        }

        if let Some(session) = sessions.session_mut(session_id) {
            let normalize = session.set_size(ops, editor_size(320.0, 240.0));
            out["resize_normalize"] = json!({
                "api": status(normalize.as_ref()),
                "error": normalize.err().map(|e| format!("{e:?}")),
                "purpose": "first establish the smaller reference size so the following independent rect observation measures growth rather than the host dock's initial layout size",
            });
        }
        settle(GUI_SETTLE.as_millis() as u64);
        let before = (editor != 0)
            .then(|| win32::window_rect(editor).ok())
            .flatten();
        if let Some(session) = sessions.session_mut(session_id) {
            let resize = session.set_size(ops, editor_size(384.0, 288.0));
            out["resize"] = json!({
                "api": status(resize.as_ref()),
                "error": resize.err().map(|e| format!("{e:?}")),
            });
        }
        settle(GUI_SETTLE.as_millis() as u64);
        if editor != 0 {
            let after = win32::window_rect(editor).ok();
            let before_size = before.map(|r| (r.width(), r.height()));
            let after_size = after.map(|r| (r.width(), r.height()));
            let observed_resize = match (before_size, after_size) {
                (Some((bw, bh)), Some((aw, ah))) => aw > bw && ah > bh,
                _ => false,
            };
            out["resize"]["observation"] = json!({
                "before": before_size.map(|(width, height)| json!({"width": width, "height": height})),
                "after": after_size.map(|(width, height)| json!({"width": width, "height": height})),
                "observed_editor_rect_grew": observed_resize,
                "oracle": "independent Win32 window rect before/after the editor-ops resize; exact logical-to-device scaling is recorded rather than assumed",
            });
        }
        if let Some(session) = sessions.session_mut(session_id) {
            let down = session.send_key(ops, key_a(GuiKeyDirection::Down));
            let up = session.send_key(ops, key_a(GuiKeyDirection::Up));
            out["wire_input"] = json!({
                "provenance": "host-wire SendGuiKey synthetic editor-ops verb; not an OS input queue claim",
                "down": status(down.as_ref()),
                "up": status(up.as_ref()),
                "down_error": down.err().map(|e| format!("{e:?}")),
                "up_error": up.err().map(|e| format!("{e:?}")),
            });
        }
        settle(GUI_SETTLE.as_millis() as u64);
        if editor != 0 {
            let title = win32::window_text(editor);
            out["wire_input"]["observed_title"] = json!(title);
            out["wire_input"]["fixture_tokens_observed"] =
                json!(title.contains("kd:") && title.contains("ku:"));
            if physical_input {
                out["physical_input"] = physical_input_probe(editor, abi, input_log);
            } else {
                out["physical_input"] = json!({"attempted": false, "verdict": "NotRun", "reason": "disabled by --no-physical-input", "provenance": "not injected"});
            }
        }
        if arm == Arm::Floating || arm == Arm::Production {
            if let Some(session) = sessions.session_mut(session_id) {
                let focus_on = session.set_focus(ops, true);
                let (focus_target_editor, focus_target_host) = if arm == Arm::Floating {
                    (
                        Some(session.set_focus_target(ops, GuiFocusTarget::Editor)),
                        Some(session.set_focus_target(ops, GuiFocusTarget::HostWindow)),
                    )
                } else {
                    (None, None)
                };
                let focus_off = session.set_focus(ops, false);
                out["focus_wire"] = json!({
                    "provenance": if arm == Arm::Floating {
                        "explicit host-wire SetGuiFocus/SetGuiFocusTarget delivery; HostWindow names the runner-local floating container in this topology, not a foreign host HWND; no physical input"
                    } else {
                        "explicit host-wire SetGuiFocus delivery to the cross-process editor; HostWindow OS activation is outside this production proof and no physical input is used"
                    },
                    "focus_on": status(focus_on.as_ref()),
                    "focus_on_error": focus_on.err().map(|e| format!("{e:?}")),
                    "focus_target_editor": focus_target_editor.as_ref().map(|result| status(result.as_ref())),
                    "focus_target_editor_error": focus_target_editor.and_then(Result::err).map(|e| format!("{e:?}")),
                    "focus_target_host_window": focus_target_host.as_ref().map(|result| status(result.as_ref())),
                    "focus_target_host_window_error": focus_target_host.and_then(Result::err).map(|e| format!("{e:?}")),
                    "focus_off": status(focus_off.as_ref()),
                    "focus_off_error": focus_off.err().map(|e| format!("{e:?}")),
                });
            }
            settle(GUI_SETTLE.as_millis() as u64);
            if editor != 0 {
                let title = win32::window_text(editor);
                let verbs_ok = if arm == Arm::Floating {
                    out["focus_wire"]["focus_on"].as_str() == Some("ok")
                        && out["focus_wire"]["focus_target_editor"].as_str() == Some("ok")
                        && out["focus_wire"]["focus_target_host_window"].as_str() == Some("ok")
                        && out["focus_wire"]["focus_off"].as_str() == Some("ok")
                } else {
                    out["focus_wire"]["focus_on"].as_str() == Some("ok")
                        && out["focus_wire"]["focus_off"].as_str() == Some("ok")
                };
                let tokens = title.contains("f:1") && title.contains("f:0");
                out["focus_wire"]["observed_title"] = json!(title);
                out["focus_wire"]["fixture_tokens_observed"] = json!(tokens);
                out["focus_wire"]["pass"] = json!(verbs_ok && tokens);
            }
            if arm == Arm::Floating {
                if parent != 0 && editor != 0 {
                    out["host_window_ux"] = floating_host_ux_probe(host_root, parent, editor);
                } else {
                    out["host_window_ux"] = json!({
                        "pass": false,
                        "verdict": "NotRun",
                        "reason": "floating container or editor window was not discovered",
                    });
                }
            }
        }
        if arm == Arm::Production {
            let popup = if editor != 0 {
                sessions.session_mut(session_id).map_or_else(
                    || json!({"verdict": "NotRun", "reason": "editor session missing"}),
                    |session| {
                        production_popup_probe(
                            session,
                            ops,
                            abi,
                            editor,
                            host_root,
                            expected_child_pid,
                            open_capabilities,
                        )
                    },
                )
            } else {
                json!({"verdict": "NotRun", "reason": "editor window was not discovered"})
            };
            out["production_adoption"] = json!({
                "schema": "rf1735-production-adoption/v1",
                "popup": popup,
                "ime": if editor == 0 {
                    json!({"verdict": "NotRun", "reason": "editor window was not discovered"})
                } else {
                    production_ime_probe(editor, open_capabilities, abi, input_log)
                },
                "accessibility": if editor == 0 {
                    json!({"verdict": "NotRun", "reason": "editor window was not discovered"})
                } else {
                    production_accessibility_probe(editor, container_hwnd, host_root)
                },
                "tsf": tsf_measurement.clone().unwrap_or_else(|| {
                    json!({"verdict": "NotRun", "reason": "editor window was not discovered"})
                }),
            });
            let reattach = ops.reattach(session_id, &lease);
            let packed = SlotLease::new(lease.raw());
            let stale_probe = if packed.seq() > 0 {
                Some(SlotLease::encode_parts(packed.index(), packed.seq() - 1))
            } else {
                None
            };
            let forged_probe =
                SlotLease::encode_parts(packed.index(), packed.seq().saturating_add(1000));
            let stale_reply = stale_probe.map(|probe| {
                ops.open(
                    session_id,
                    &ParentSlotLease::new(probe.raw()),
                    editor_size(320.0, 240.0),
                    AttachMode::Docked,
                )
            });
            let forged_reply = ops.open(
                session_id,
                &ParentSlotLease::new(forged_probe.raw()),
                editor_size(320.0, 240.0),
                AttachMode::Docked,
            );
            out["production_negative_gates"] = json!({
                "reattach": format!("{reattach:?}"),
                "reattach_defined_unsupported": matches!(reattach, Err(EditorOpError::Unsupported)),
                "stale_lease": stale_probe.map(SlotLease::raw),
                "stale_lease_reply": stale_reply.as_ref().map(|reply| format!("{reply:?}")),
                "stale_lease_rejected": stale_reply.is_some_and(|reply| matches!(reply, Err(EditorOpError::LeaseRejected))),
                "forged_lease": forged_probe.raw(),
                "forged_lease_reply": format!("{forged_reply:?}"),
                "forged_lease_rejected": matches!(forged_reply, Err(EditorOpError::LeaseRejected)),
                "requirement": "wire reattach is not implicitly widened, and stale or never-minted lease payloads must be rejected by the issuer-side redeemer before reaching the plugin",
            });
        }
        if let Some(session) = sessions.session_mut(session_id) {
            let close = session.close(ops);
            out["close"] = json!({
                "api": status(close.as_ref()),
                "error": close.err().map(|e| format!("{e:?}")),
            });
        }
        if editor != 0 {
            out["close"]["editor_destroyed"] = json!(wait_window_gone(editor));
            out["close"]["post_close_facts"] = hwnd_facts(editor);
        }
        if arm == Arm::Production && out["close"]["api"].as_str() == Some("ok") {
            let mut reopen = json!({"attempted": true});
            let reopen_session = sessions.begin_session(handle);
            reopen["begin_new_session"] = json!(match &reopen_session {
                Ok(id) => json!({"ok": true, "session": format!("{id:?}")}),
                Err(error) => json!({"ok": false, "error": format!("{error:?}")}),
            });
            if let Ok(reopen_session_id) = reopen_session {
                current_session_id = reopen_session_id;
                if let Some(session) = sessions.session_mut(reopen_session_id) {
                    let open_again =
                        session.open(ops, &lease, editor_size(320.0, 240.0), AttachMode::Docked);
                    reopen["open"] = json!({
                        "api": status(open_again.as_ref()),
                        "error": open_again.err().map(|e| format!("{e:?}")),
                    });
                    if open_again.is_ok() {
                        let show_again = session.set_visibility(ops, true);
                        reopen["visibility"] = json!({
                            "api": status(show_again.as_ref()),
                            "error": show_again.err().map(|e| format!("{e:?}")),
                        });
                        settle(GUI_SETTLE.as_millis() as u64);
                        let reopened_editor = if parent != 0 {
                            wait_editor_child(parent, abi.editor_class(), expected_child_pid, false)
                                .unwrap_or(0)
                        } else {
                            0
                        };
                        reopen["editor_hwnd"] = json!(reopened_editor);
                        reopen["editor_facts"] = hwnd_facts(reopened_editor);
                        reopen["topology"] = json!({
                            "direct_parent_matches_attach_parent": reopened_editor != 0 && direct_parent(reopened_editor) == parent,
                            "editor_pid_matches_child_runner": reopened_editor != 0 && expected_child_pid.is_none_or(|pid| win32::window_pid(reopened_editor) == pid),
                            "distinct_editor_hwnd_after_close": reopened_editor != 0 && reopened_editor != editor,
                        });
                        if reopened_editor != 0 {
                            reopen["display"] = capture_editor_color_observed(reopened_editor, abi);
                            reopen["ime"] = production_ime_probe(
                                reopened_editor,
                                open_capabilities,
                                abi,
                                input_log,
                            );
                            let close_again = session.close(ops);
                            reopen["close"] = json!({
                                "api": status(close_again.as_ref()),
                                "error": close_again.err().map(|e| format!("{e:?}")),
                                "editor_destroyed": wait_window_gone(reopened_editor),
                            });
                        }
                    }
                }
            }
            reopen["pass"] = json!(
                reopen["begin_new_session"]["ok"].as_bool() == Some(true)
                    && reopen["open"]["api"].as_str() == Some("ok")
                    && reopen["visibility"]["api"].as_str() == Some("ok")
                    && reopen["topology"]["direct_parent_matches_attach_parent"].as_bool()
                        == Some(true)
                    && reopen["topology"]["editor_pid_matches_child_runner"].as_bool()
                        == Some(true)
                    && reopen["topology"]["distinct_editor_hwnd_after_close"].as_bool()
                        == Some(true)
                    && reopen["display"]["pass"].as_bool() == Some(true)
                    && reopen["ime"]["verdict"].as_str() == Some("Pass")
                    && reopen["close"]["api"].as_str() == Some("ok")
                    && reopen["close"]["editor_destroyed"].as_bool() == Some(true)
            );
            out["reopen_same_instance"] = reopen;
        }
    }
    let end = sessions.end_session(current_session_id);
    out["session_end"] = json!({"ok": end.is_ok(), "error": end.err().map(|e| format!("{e:?}"))});
    out["open_unsupported"] = json!(open_unsupported);
    out
}

fn normal_pass(metrics: &Value, arm: Arm, abi: Abi) -> (bool, Option<&'static str>) {
    if metrics["open_unsupported"].as_bool() == Some(true) {
        return (false, Some("unsupported"));
    }
    if metrics["open"]["ok"].as_bool() != Some(true) {
        return (false, None);
    }
    if metrics["window_discovery"]["editor_facts"]["alive"].as_bool() != Some(true)
        || metrics["window_discovery"]["editor_facts"]["visible"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if metrics["topology_checks"]["direct_parent_matches_attach_parent"].as_bool() != Some(true)
        || metrics["topology_checks"]["editor_pid_matches_child_runner"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if arm.is_direct_cross_process()
        && metrics["topology_checks"]["cross_process_editor"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if arm == Arm::A0
        && metrics["topology_checks"]["editor_pid_matches_host_process"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if arm != Arm::Floating
        && metrics["topology_checks"]["editor_root_matches_host_root"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if metrics["display"]["pass"].as_bool() != Some(true)
        || metrics["resize"]["api"].as_str() != Some("ok")
        || metrics["resize"]["observation"]["observed_editor_rect_grew"].as_bool() != Some(true)
        || metrics["wire_input"]["fixture_tokens_observed"].as_bool() != Some(true)
        || metrics["close"]["editor_destroyed"].as_bool() != Some(true)
    {
        return (false, None);
    }
    if arm == Arm::Floating
        && (metrics["focus_wire"]["pass"].as_bool() != Some(true)
            || metrics["host_window_ux"]["pass"].as_bool() != Some(true))
    {
        return (false, None);
    }
    if arm == Arm::Production
        && (metrics["open"]["dock_supported"].as_bool() != Some(true)
            || metrics["open"]["reparent_supported"].as_bool() != Some(false)
            || metrics["open"]["close_supported"].as_bool() != Some(true)
            || metrics["focus_wire"]["pass"].as_bool() != Some(true)
            || metrics["production_negative_gates"]["reattach_defined_unsupported"].as_bool()
                != Some(true)
            || metrics["production_negative_gates"]["stale_lease_rejected"].as_bool() != Some(true)
            || metrics["production_negative_gates"]["forged_lease_rejected"].as_bool()
                != Some(true)
            || metrics["reopen_same_instance"]["pass"].as_bool() != Some(true)
            || metrics["session_end"]["ok"].as_bool() != Some(true))
    {
        return (false, None);
    }
    if abi == Abi::Vst3
        && metrics["physical_input"]["attempted"].as_bool() == Some(true)
        && metrics["physical_input"]["verdict"].as_str() == Some("Fail")
    {
        return (false, None);
    }
    (true, None)
}

#[expect(clippy::too_many_arguments)]
fn run_editor_arm(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    arm: Arm,
    fixture: &Fixture,
    input_log: &Path,
    physical_input: bool,
    spawn_env: &[(&str, String)],
) -> (Value, InstanceCleanup) {
    let native_lease = match lease_native_slot(gui, window, view) {
        Ok(native_lease) => native_lease,
        Err(error) => {
            return (
                json!({"lease": {"ok": false, "error": error}}),
                InstanceCleanup::default(),
            );
        }
    };
    let parent_slot_lease = native_lease.session;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let mut l1_runner_name = None;
    let mut backend = match arm {
        Arm::A0 => {
            let mut host = InProcessHost::new();
            fixture.library.register_l0(&mut host);
            Backend::L0(host)
        }
        Arm::B2 | Arm::B3 => unreachable!("B2/B3 run through the async dispatcher lane"),
        Arm::Floating | Arm::B0 | Arm::B1 | Arm::Production => {
            match make_l1_host(arm, abi, fixture) {
                Ok((host, runner_file)) => {
                    l1_runner_name = Some(runner_file);
                    Backend::L1(Box::new(host))
                }
                Err(error) => {
                    let release = release_native_slot(gui, window, &native_lease);
                    return (
                        json!({"runner": {"ok": false, "error": error}, "lease_release": release}),
                        InstanceCleanup::default(),
                    );
                }
            }
        }
    };
    let runner_name = match arm {
        Arm::A0 => None,
        Arm::Floating | Arm::B0 | Arm::B1 | Arm::B2 | Arm::B3 | Arm::Production => l1_runner_name,
    };
    let mut env_vars = spawn_env.to_vec();
    if arm.uses_b0_runner() {
        env_vars.push(("RVF_B0_PLUGIN_ABI", abi.name().to_string()));
    }
    let instance = match instantiate(&mut backend, fixture, runner_name.as_deref(), &env_vars) {
        Ok(instance) => instance,
        Err(error) => {
            let release = release_native_slot(gui, window, &native_lease);
            return (
                json!({"instantiate": {"ok": false, "error": error}, "lease_release": release}),
                InstanceCleanup::default(),
            );
        }
    };
    let mut prep = json!({});
    if let Err(error) = drive_to_processing(backend.as_audio(), instance.handle) {
        prep["drive_to_processing"] = json!({"ok": false, "error": error});
    } else {
        prep["drive_to_processing"] = json!({"ok": true});
        // Drain the L1 lookahead substitution before measuring real output.
        for _ in 0..4 {
            let _ = audio_block(backend.as_audio(), instance.handle, empty_events());
        }
        prep["audio_normal"] = match &mut backend {
            Backend::L0(host) => audio_series(host, instance.handle, 8),
            Backend::L1(host) => endpoint_audio_series(host, instance.handle, 8),
        };
        prep["state"] = state_proof(backend.as_audio(), instance.handle, abi);
    }
    let negotiated_gui_capabilities =
        backend
            .negotiated_gui_capabilities(instance.handle)
            .map(|result| match result {
                Ok(bits) => json!({
                    "bits": bits,
                    "hex": format!("0x{bits:x}"),
                    "gui_floating": bits & wire::WIRE_CAPABILITY_GUI_FLOATING != 0,
                    "gui_docked": bits & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
                }),
                Err(error) => json!({"error": format!("{error}")}),
            });
    prep["instance"] = json!({
        "handle": format!("{:?}", instance.handle),
        "child_pid": instance.child_pid,
        "lifecycle": backend.lifecycle(instance.handle).map(|s| format!("{s:?}")),
        "negotiated_gui_capabilities": negotiated_gui_capabilities,
    });

    let mut editor = {
        match &mut backend {
            Backend::L0(host) => {
                let gui_ref: &RealOsGuiTest = gui;
                let mut ops = InProcessEditorOps::with_redeemer(
                    host,
                    instance.handle,
                    Box::new(move |session_lease| {
                        gui_ref
                            .redeem_native_lease(session_lease.raw())
                            .map(|token| {
                                ParentLease::new(SlotLease::new(session_lease.raw()).seq(), token)
                            })
                            .map_err(|_| EditorOpError::LeaseRejected)
                    }),
                );
                let mut sessions = PluginEditorSessions::new();
                exercise_editor(
                    gui,
                    &mut sessions,
                    &mut ops,
                    instance.handle,
                    parent_slot_lease,
                    arm.mode(),
                    abi,
                    arm,
                    container_hwnd,
                    host_root,
                    instance.child_pid,
                    input_log,
                    physical_input,
                )
            }
            Backend::L1(host) => {
                let mut sessions = PluginEditorSessions::new();
                if arm == Arm::Floating {
                    let mut ops = L1EditorOps::new(host, instance.handle);
                    exercise_editor(
                        gui,
                        &mut sessions,
                        &mut ops,
                        instance.handle,
                        parent_slot_lease,
                        arm.mode(),
                        abi,
                        arm,
                        container_hwnd,
                        host_root,
                        instance.child_pid,
                        input_log,
                        physical_input,
                    )
                } else {
                    let gui_ref: &RealOsGuiTest = gui;
                    let mut ops = L1EditorOps::with_redeemer(
                        host,
                        instance.handle,
                        Box::new(move |session_lease| {
                            gui_ref
                                .redeem_native_lease(session_lease.raw())
                                .map(|token| {
                                    ParentLease::new(
                                        SlotLease::new(session_lease.raw()).seq(),
                                        token,
                                    )
                                })
                                .map_err(|_| EditorOpError::LeaseRejected)
                        }),
                    );
                    exercise_editor(
                        gui,
                        &mut sessions,
                        &mut ops,
                        instance.handle,
                        parent_slot_lease,
                        arm.mode(),
                        abi,
                        arm,
                        container_hwnd,
                        host_root,
                        instance.child_pid,
                        input_log,
                        physical_input,
                    )
                }
            }
        }
    };

    if arm == Arm::Production {
        let multi_instance = production_multi_instance_ime_probe(
            gui,
            parent_slot_lease,
            container_hwnd,
            host_root,
            abi,
            fixture,
            input_log,
        );
        if let Some(adoption) = editor
            .get_mut("production_adoption")
            .and_then(Value::as_object_mut)
        {
            adoption.insert("multi-instance-ime".into(), multi_instance);
        } else {
            editor["production_multi_instance_ime"] = multi_instance;
        }
    }

    let cleanup = teardown_backend(&mut backend, instance.handle);
    let release = release_native_slot(gui, window, &native_lease);
    let mut combined = json!({
        "lease": {
            "ok": true,
            "raw": parent_slot_lease.raw(),
            "slot_index": (parent_slot_lease.raw() >> 32) as u32,
            "sequence": (parent_slot_lease.raw() & 0xffff_ffff) as u32,
            "container_hwnd": container_hwnd,
            "container_facts": hwnd_facts(container_hwnd),
            "host_root": host_root,
            "host_root_facts": hwnd_facts(host_root),
        },
        "preparation": prep,
        "editor": editor,
        "cleanup": cleanup,
        "lease_release": release,
    });
    combined["artifact"] = json!(fixture.evidence);
    (
        combined,
        InstanceCleanup {
            _backend: Some(backend),
            _handle: Some(instance.handle),
        },
    )
}

#[derive(Default)]
struct InstanceCleanup {
    _backend: Option<Backend>,
    _handle: Option<PluginHandle>,
}

fn teardown_backend(backend: &mut Backend, handle: PluginHandle) -> Value {
    let close = backend.execute(HostCommand::CloseGui { handle });
    let stop = backend.execute(HostCommand::StopProcessing { handle });
    let deactivate = backend.execute(HostCommand::Deactivate { handle });
    let mut destroy = backend.execute(HostCommand::Destroy { handle });
    let mut kill_used = false;
    if destroy.is_err() {
        kill_used = backend.kill_child(handle).is_ok();
        settle(200);
        destroy = backend.execute(HostCommand::Destroy { handle });
    }
    settle(100);
    json!({
        "close_gui": status(close.as_ref()),
        "stop_processing": status(stop.as_ref()),
        "deactivate": status(deactivate.as_ref()),
        "destroy": status(destroy.as_ref()),
        "destroy_error": destroy.err().map(|e| format!("{e}")),
        "external_safe_kill_used": kill_used,
        "slot_freed": backend.lifecycle(handle).is_none(),
    })
}

/// The B-arm dock layout: a real split whose left side is a tab strip.
/// The editor `NativeSlot` keeps the canonical plugin-dock key, so the
/// existing lease/binding path is unchanged while tab suppression and
/// split geometry become observable properties of the same container.
/// Split ratio the B-arm dock view mounts with — shared between the
/// spec and the geometry oracle so the oracle measures the configured
/// value rather than a hard-coded copy.
const B0_DOCK_SPLIT_RATIO: f64 = 0.68;

fn b0_dock_view_spec(active: usize) -> ViewSpec {
    let editor = ComponentSpec::NativeSlot(NativeSlotSpec {
        key: ComponentKey(PLUGIN_DOCK_SLOT_KEY.to_string()),
        min_size: Some([400.0, 300.0]),
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    });
    let other = ComponentSpec::Panel(PanelSpec {
        key: ComponentKey("b0.other".to_string()),
        title: None,
        children: vec![],
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    });
    let tabs = ComponentSpec::Tabs(TabsSpec {
        key: ComponentKey("b0.tabs".to_string()),
        active,
        tabs: vec![
            TabSpec {
                key: ComponentKey("b0.tab.editor".to_string()),
                title: "Editor".to_string(),
                child: Box::new(editor),
            },
            TabSpec {
                key: ComponentKey("b0.tab.other".to_string()),
                title: "Other".to_string(),
                child: Box::new(other),
            },
        ],
        selection: None,
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    });
    let sibling = ComponentSpec::Panel(PanelSpec {
        key: ComponentKey("b0.split.sibling".to_string()),
        title: Some("Split sibling".to_string()),
        children: vec![],
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    });
    ViewSpec {
        root: ComponentSpec::Split(SplitSpec {
            key: ComponentKey("b0.split".to_string()),
            axis: Axis::Horizontal,
            ratio: B0_DOCK_SPLIT_RATIO,
            children: vec![tabs, sibling],
            visual: ComponentVisualState::default(),
            a11y: A11ySpec::default(),
        }),
    }
}

const B3_HOST_MARKER: &str = "b3.host-selection";

fn b3_marker_spec() -> ViewSpec {
    let mut spec = b0_dock_view_spec(0);
    let ComponentSpec::Split(split) = &mut spec.root else {
        unreachable!()
    };
    let ComponentSpec::Panel(side) = &mut split.children[1] else {
        unreachable!()
    };
    let tabs = ["Before", "After"]
        .into_iter()
        .map(|label| TabSpec {
            key: ComponentKey(format!("b3.tab.{label}")),
            title: label.into(),
            child: Box::new(ComponentSpec::Panel(PanelSpec {
                key: ComponentKey(format!("b3.panel.{label}")),
                title: Some(label.into()),
                children: Vec::new(),
                visual: ComponentVisualState::default(),
                a11y: A11ySpec::default(),
            })),
        })
        .collect();
    side.children.push(ComponentSpec::Tabs(TabsSpec {
        key: ComponentKey(B3_HOST_MARKER.into()),
        active: 0,
        tabs,
        selection: Some(ruviform_ui::view::TabsSelectionSpec {
            target: "b3.test-view".into(),
        }),
        visual: ComponentVisualState::default(),
        a11y: A11ySpec::default(),
    }));
    spec
}

// The marker is a host-owned GPUI component in the separate sibling pane.
// Selecting it changes no plug-in focus, native slot, editor attachment or lease.
fn b3_observe_host_action(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
) -> Result<(), String> {
    let key = ComponentKey::from(B3_HOST_MARKER);
    let target = gui
        .resolve_target(&ruviform_ui_test::TargetQuery::new(window, view))
        .map_err(|e| e.to_string())?;
    if gui
        .observe(&target, &key)
        .map_err(|e| e.to_string())?
        .selected
        != Some(0)
    {
        return Err("expected original host tab before action".into());
    }
    gui.select_tab(&target, &key, 1)
        .and_then(|()| gui.settle())
        .map_err(|e| e.to_string())?;
    if gui
        .observe(&target, &key)
        .map_err(|e| e.to_string())?
        .selected
        != Some(1)
    {
        return Err("host tab selection was not observed".into());
    }
    Ok(())
}

fn real_window_mounts(title: &str) -> Result<Vec<RealWindowMount>, String> {
    let view = ViewInstanceId::new(1726).expect("non-zero view id");
    let mut epochs = AttachEpochAllocator::new();
    let mut host_view = ViewHost::new(view, epochs.mint());
    host_view
        .mount(b0_dock_view_spec(0))
        .map_err(|e| format!("mount B0 dock view spec: {e}"))?;
    host_view.drain_events();
    Ok(vec![RealWindowMount {
        window: WindowSpec {
            title: title.into(),
            position: Some(LogicalPosition::new(320, 80)),
            ..WindowSpec::default()
        },
        view: ViewMount {
            host: host_view,
            theme: None,
        },
    }])
}

/// Runs the orchestrated lane inside one real GPUI main window.
///
/// # Panics
/// Panics only if the fixed non-zero test view id or fixed fixture event
/// constructors are violated by upstream type changes.
pub fn run(options: &Options) -> Result<(u32, u32, u32, u32), String> {
    if !cfg!(windows) {
        return Err("rf1726 B0 PoC is Windows-only".into());
    }
    let mut recorder = Recorder::create(&options.out)?;
    let orchestrator = env::current_exe()
        .ok()
        .map(|path| executable_evidence(&path));
    recorder.row(
        "run-start",
        "Info",
        json!({
            "git_sha": env::var("RUVIFORM_GIT_SHA").unwrap_or_else(|_| "unknown".into()),
            "external_supervision": env::var("RF1726_EXTERNAL_SUPERVISION")
                .unwrap_or_else(|_| "not declared".into()),
            "os": env::consts::OS,
            "arch": env::consts::ARCH,
            "physical_input_enabled": options.physical_input,
            "production_arm_issue": "rf1735",
            "production_arm_contract": "production generic artifact runner + production GPUI NativeSurfaceSlot lease redemption; Pass requires same-instance DSP/state, direct cross-process topology, real screen-composited pixels, wire input/focus, resize, close, same-instance reopen, typed negative gates, and no physical input",
            "input_injection_provenance": "wire SendGuiKey rows are host-wire synthetic; physical rows are win32 SendInput injected by this orchestrator; observer probes are SendMessageTimeoutW(WM_NULL) query probes",
            "b1_input_queue_policy": "B0 receives the same healthy focus/popup mutation control but leaves the implicit input-queue coupling untouched; B1 detaches once after direct-attach discovery and again after each mutation probe, so TRUE repeated-detach results are reattachment evidence while the wedge measurement runs under maintained detachment",
            "b2_design_inputs": {
                "b1_dialog_popup_reattachment": "B1 evidence (PR #1747) showed the dialog-popup mutation re-attaches input queues through the host root owner even under maintained detachment — queue separation is not a reliable isolation mechanism, so B2 removes the host thread from the dangerous call instead of depending on detachment",
                "no_middle_thread": "an interposed middle thread as a child HWND cannot cut transitive input-queue attachment — the OS couples queues through the real parent/owner chain, so B2 gives the worker ownership of the host object graph rather than inserting a windowing-fiction layer",
                "thread_affinity": "the plugin GUI hook keeps controller creation and the specification's thread affinity inside the child runner (unchanged #1316 behavior); B2 changes only which host-side thread issues wire/Win32 operations",
                "audio_non_stop": "RT audio proof uses detached endpoints on independent pump threads exactly as in B0/B1 — the audio serve loop is never driven through the dispatcher",
                "residual_sync_surface": "the in-flight operation is never preempted: one bounded wire timeout (500 ms) is the worst serialization the dispatcher absorbs; bounded checkpoint waits on the orchestrator are harness sequencing, measured and labeled, never host-thread requirements",
            },
            "orchestrator_executable": orchestrator,
            "runner_executables": {
                "production_fixture_vst3": runner_evidence(PRODUCTION_VST3_RUNNER_STEM),
                "production_fixture_clap": runner_evidence(PRODUCTION_CLAP_RUNNER_STEM),
                "production_generic_vst3": runner_evidence(PRODUCTION_VST3_ARTIFACT_RUNNER_STEM),
                "production_generic_clap": runner_evidence(PRODUCTION_CLAP_ARTIFACT_RUNNER_STEM),
                "b0_test_only": runner_evidence(B0_RUNNER_STEM),
            },
        }),
    );

    let input_log = options
        .out
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("vst3-input-os-messages.jsonl");
    if input_log.exists() {
        return Err(format!(
            "input log {} already exists; choose a fresh evidence output directory",
            input_log.display()
        ));
    }
    // The VST3 fixture resolves this path once per process. One lane-wide
    // file is intentional: records carry their HWND, so per-instance rows
    // filter the same independent OS-message journal without synchronizing
    // with the plugin.
    // SAFETY: set once before any fixture instance is created; the lane
    // never mutates it afterwards.
    unsafe { env::set_var("RVF_TEST_EDITOR_INPUT_LOG", &input_log) };

    let clap_input_log = options
        .out
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("clap-input-os-messages.jsonl");
    if clap_input_log.exists() {
        return Err(format!(
            "CLAP input log {} already exists; choose a fresh evidence output directory",
            clap_input_log.display()
        ));
    }
    // The c5 CLAP fixture installs the same kind of window-message journal
    // under its own opt-in variable. Records carry pid+HWND and input-source
    // provenance; the lane still injects no physical input.
    // SAFETY: same lane-wide immutable environment contract as the VST3 log.
    unsafe { env::set_var("RVF_CLAP_FUNCTIONAL_INPUT_LOG", &clap_input_log) };

    let fixtures = options
        .abis
        .iter()
        .map(|abi| (*abi, load_fixture(*abi)))
        .collect::<Vec<_>>();
    for (abi, fixture) in &fixtures {
        match fixture {
            Ok(fixture) => recorder.row(
                "artifact",
                "Info",
                json!({"abi": abi.name(), "artifact": fixture.evidence, "descriptor": format!("{:?}", fixture.descriptor)}),
            ),
            Err(error) => recorder.row(
                "artifact",
                "NotRun",
                json!({"abi": abi.name(), "runtime_outcome": error}),
            ),
        }
    }

    if options.controls {
        run_controls(&mut recorder, &fixtures);
    }
    if options.controls_only {
        return Ok(recorder.finish());
    }
    if options.faults {
        recorder.row(
            "fault-context-coverage",
            "Info",
            json!({
                "covered": [
                    "steady-state editor key handling stop (VST3 fixture hook)",
                    "focus/resize/visibility/popup command delivery after that VST3 UI stop on L1 arms",
                    "steady-state audio-process hang and abort on every arm",
                    "affected/sibling audio, host UI responsiveness, failure detection, external termination, cleanup, and replacement-instance recovery",
                ],
                "not_directly_time_injected": [
                    "a stop beginning inside the synchronous attach call",
                    "a stop beginning inside focus/activation/resize/popup/close delivery itself",
                    "a synchronous host notification callback stop",
                ],
                "measurement_limitations": [
                    "A0/L0 fixture instances are non-Send Plain slots and have no endpoint; affected audio is direct synchronous in-process Host::process evidence, so cessation of file-flushed samples is measured but continuation on an independent audio callback thread is not claimed",
                ],
                "boundary": "the fixture has no deterministic hook that parks those exact callback entry points without changing production code; those ranges remain unconfirmed rather than being claimed",
            }),
        );
    }

    let mounts = real_window_mounts("rf1726 B0 isolated PoC")?;

    let mut run_error = None;
    let outcome = RealOsGuiTest::run(mounts, RealWindowOptions::default(), |gui| {
        let Some(window) = gui.windows().into_iter().next() else {
            run_error = Some("real-window session mounted no window".to_string());
            return;
        };
        let focus_start = Instant::now();
        let focus_request = gui.request_focus(window, true);
        let focus_request_elapsed_ms = focus_start.elapsed().as_secs_f64() * 1000.0;
        settle(240);
        let foreground = gui.os_foreground_state(window);
        recorder.row(
            "host-window-activation",
            "Info",
            json!({
                "requirement": "the host window must be raised before screen-composited pixel evidence; activation uses the GPUI app-thread focus path and no physical input",
                "api": {
                    "request_status": status(focus_request.as_ref()),
                    "request_error": focus_request.err().map(|e| format!("{e:?}")),
                    "request_elapsed_ms": focus_request_elapsed_ms,
                    "os_foreground_after_settle": foreground_state_json(foreground),
                },
            }),
        );
        let view = ViewInstanceId::new(1726).expect("non-zero view id");
        if options.normal && options.arms.contains(&Arm::Production) {
            // Mint and revoke one otherwise-unused lease before the production
            // matrix. The production negative gate can then name a genuinely
            // stale issuer sequence rather than treating a never-minted value
            // as a stale-lease substitute.
            let seed = lease_native_slot(gui, window, view).map(|lease| {
                let lease_raw = lease.lease.raw();
                let release = release_native_slot(gui, window, &lease);
                json!({"lease": lease_raw, "release": release})
            });
            let seed_pass = seed
                .as_ref()
                .is_ok_and(|value| native_slot_release_ok(&value["release"]));
            recorder.row(
                "production-stale-lease-seed",
                if seed_pass { "Pass" } else { "Fail" },
                json!({
                    "requirement": "the production stale-lease negative gate must use a genuinely minted-then-revoked lease sequence",
                    "seed": match &seed {
                        Ok(value) => value.clone(),
                        Err(error) => json!({"error": error}),
                    },
                }),
            );
        }
        if options.normal {
            for (abi, fixture) in &fixtures {
                let Ok(fixture) = fixture else {
                    continue;
                };
                for arm in &options.arms {
                    let case = format!("normal-{}-{}", abi.name(), arm.name());
                    let spawn_env = vec![];
                    let (metrics, cleanup) = if matches!(*arm, Arm::B2 | Arm::B3) {
                        (
                            run_editor_arm_b2(
                                gui,
                                window,
                                view,
                                *abi,
                                fixture,
                                &input_log,
                                options.physical_input,
                            ),
                            InstanceCleanup::default(),
                        )
                    } else {
                        run_editor_arm(
                            gui,
                            window,
                            view,
                            *abi,
                            *arm,
                            fixture,
                            &input_log,
                            options.physical_input,
                            &spawn_env,
                        )
                    };
                    drop(cleanup);
                    let editor = &metrics["editor"];
                    let prep = &metrics["preparation"];
                    let (editor_pass, unsupported) = normal_pass(editor, *arm, *abi);
                    let audio_pass = if *arm == Arm::A0 {
                        prep["audio_normal"]["exact_pass_through_blocks"].as_u64() == Some(8)
                    } else {
                        prep["audio_normal"]["observed_exact_pass_through_blocks"]
                            .as_u64()
                            .is_some_and(|count| count > 0)
                            && prep["audio_normal"]["errors"]
                                .as_array()
                                .is_some_and(Vec::is_empty)
                    };
                    let state_pass = prep["state"]["post_restore_save_equals_restored_bytes"]
                        .as_bool()
                        == Some(true);
                    let verdict = if unsupported.is_some() {
                        "Unsupported"
                    } else if editor_pass
                        && audio_pass
                        && state_pass
                        && metrics["cleanup"]["slot_freed"].as_bool() == Some(true)
                        && native_slot_release_ok(&metrics["lease_release"])
                    {
                        "Pass"
                    } else {
                        "Fail"
                    };
                    recorder.row(
                        &case,
                        verdict,
                        json!({
                            "abi": abi.name(),
                            "arm": arm.name(),
                            "requirement": "same logical test_editor instance; standard ABI attach; independent pixel/window/state/audio evidence",
                            "metrics": metrics,
                            "audio_pass": audio_pass,
                            "state_pass": state_pass,
                        }),
                    );
                    // The wire-pointer and dock-layout probes are
                    // independent matrix rows: their verdicts count in
                    // the matrix totals instead of hiding inside the
                    // normal row's nested metrics (rejection H2 — a
                    // nested Required failure must never read as Pass).
                    if let Some(wire) = editor.get("wire_pointer").filter(|w| w.is_object()) {
                        // Preserve the nested verdict: inconclusive
                        // measurements (invalid premise, capture not
                        // held through) stay NotRun/Unsupported instead
                        // of flattening into Fail; only missing or
                        // unknown verdicts fail closed.
                        let wire_verdict = match wire["verdict"].as_str() {
                            Some("Pass") => "Pass",
                            Some("NotRun") => "NotRun",
                            Some("Unsupported") => "Unsupported",
                            // Fail and every missing/unknown verdict
                            // fail closed.
                            _ => "Fail",
                        };
                        let capture = &wire["observations"]["outside_drag_capture"];
                        // The blocker derives only from the capture
                        // measurement's final outcome: the proof flag is
                        // set in exactly one place (`final_outcome`) and
                        // already implies the measurement failed.
                        let capture_blind = capture["capture_blind_proven"].as_bool() == Some(true);
                        recorder.row(
                            &format!("wire-pointer-{}-{}", abi.name(), arm.name()),
                            wire_verdict,
                            json!({
                                "abi": abi.name(),
                                "arm": arm.name(),
                                "requirement": "wire SendGuiPointer must deliver move/click/drag/wheel/modifier semantics to the docked editor and honor plugin-owned mouse capture continuing outside the editor client bounds",
                                "production_impact": "with capture-blind delivery a capture-owning editor cannot receive drag continuation outside its client bounds: knob drags, rubber-band selection, and any press-drag-release gesture crossing the editor edge break for real plugins under the B wire path",
                                "adoption_blocker": capture_blind,
                                "adoption_blocker_reason": if capture_blind {
                                    "capture-aware wire delivery still failed the editor-owned ordered drag chain; inspect this row's protocol, identity, and bounded journal evidence for the failing boundary"
                                } else {
                                    ""
                                },
                                "metrics": wire,
                            }),
                        );
                    }
                    if let Some(adoption) = editor
                        .get("production_adoption")
                        .filter(|value| value.is_object())
                    {
                        for (key, requirement) in [
                            (
                                "popup",
                                "plugin-owned popup windows must stay in the plugin process while any cross-process owner edges are explicit and bounded",
                            ),
                            (
                                "ime",
                                "IME composition must have a defined cross-process ownership/delivery path and an observable fixture oracle before adoption",
                            ),
                            (
                                "accessibility",
                                "accessibility must have a defined projection/ownership contract and an OS oracle before adoption",
                            ),
                            (
                                "tsf",
                                "TSF text input must have a real application-side document/context on the focused editor before any end-to-end composition path can be adopted",
                            ),
                            (
                                "multi-instance-ime",
                                "simultaneous docked instances sharing one runner UI thread must keep IME composition delivery alive on each editor while sharing exactly one hidden input owner",
                            ),
                        ] {
                            let concern = &adoption[key];
                            let verdict = match concern["verdict"].as_str() {
                                Some("Pass") => "Pass",
                                Some("NotRun") => "NotRun",
                                Some("Unsupported") => "Unsupported",
                                _ => "Fail",
                            };
                            recorder.row(
                                &format!("production-{key}-{}-{}", abi.name(), arm.name()),
                                verdict,
                                json!({
                                    "abi": abi.name(),
                                    "arm": arm.name(),
                                    "requirement": requirement,
                                    "metrics": concern,
                                }),
                            );
                        }
                    }
                    if let Some(layout) = editor.get("gpui_dock_layout").filter(|v| v.is_object()) {
                        let layout_verdict = match layout["verdict"].as_str() {
                            Some("Pass") => "Pass",
                            Some("NotRun") => "NotRun",
                            Some("Unsupported") => "Unsupported",
                            _ if layout["pass"].as_bool() == Some(true) => "Pass",
                            _ => "Fail",
                        };
                        recorder.row(
                            &format!("gpui-dock-layout-{}-{}", abi.name(), arm.name()),
                            layout_verdict,
                            json!({
                                "abi": abi.name(),
                                "arm": arm.name(),
                                "requirement": "the docked slot must track the GPUI split ratio and hide/restore the cross-process editor with tab switches, observed through independent Win32 visibility reads",
                                "metrics": layout,
                            }),
                        );
                    }
                }
            }
        }
        if options.faults {
            for (abi, fixture) in &fixtures {
                let Ok(fixture) = fixture else {
                    continue;
                };
                for arm in options.arms.iter().copied() {
                    if arm == Arm::A0 {
                        run_a0_fault_matrix(&mut recorder, *abi, fixture, &input_log);
                    } else {
                        run_fault_matrix(
                            &mut recorder,
                            gui,
                            window,
                            view,
                            *abi,
                            arm,
                            fixture,
                            &input_log,
                        );
                    }
                }
            }
        }
        // Session-end hygiene: destroy the host windows while the app
        // thread is alive and pumping. Leaving a foreground host window
        // open into thread teardown lets win32k deliver activation
        // messages to its procedure during COM/thread shutdown, where
        // the accessibility adapter's thread-local state no longer
        // exists — an upstream teardown crash that would otherwise
        // destroy the process after every measurement row is written
        // but before the run summary lands.
        for mounted in gui.windows() {
            let _ = gui.request_close(mounted);
        }
        settle(600);
    });
    if let Err(error) = outcome {
        recorder.row(
            "real-window-session",
            "NotRun",
            json!({"runtime_outcome": error.to_string()}),
        );
    }
    if let Some(error) = run_error {
        recorder.row(
            "real-window-session",
            "NotRun",
            json!({"runtime_outcome": error}),
        );
    }
    Ok(recorder.finish())
}

fn write_json_file(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create evidence dir {}: {e}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid evidence file name {}", path.display()))?;
    let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    let write_result = (|| {
        let mut file = File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
        writeln!(file, "{value}").map_err(|e| format!("write {}: {e}", tmp.display()))?;
        file.flush()
            .map_err(|e| format!("flush {}: {e}", tmp.display()))?;
        drop(file);
        std::fs::rename(&tmp, path)
            .map_err(|e| format!("rename {} to {}: {e}", tmp.display(), path.display()))
    })();
    if write_result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_result
}

/// Best-effort owner for an experimental helper process. Dropping the
/// guard never leaves an unbounded wedged desktop process behind.
struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn wait_child_exit(
    child: &mut Child,
    timeout: Duration,
) -> Result<Option<std::process::ExitStatus>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) => {}
            Err(error) => return Err(format!("try_wait: {error}")),
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        settle(30);
    }
}

fn wait_a0_ready(child: &mut Child, path: &Path, timeout: Duration) -> Result<Value, String> {
    let deadline = Instant::now() + timeout;
    loop {
        if path.is_file() {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("read ready file {}: {e}", path.display()))?;
            let line = text
                .lines()
                .next()
                .ok_or_else(|| format!("ready file {} is empty", path.display()))?;
            return serde_json::from_str(line)
                .map_err(|e| format!("parse ready file {}: {e}", path.display()));
        }
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("helper try_wait before ready: {e}"))?
        {
            return Err(format!(
                "helper exited before ready: success={} code={:?}",
                status.success(),
                status.code()
            ));
        }
        if Instant::now() >= deadline {
            return Err("helper did not write its ready file before the bounded deadline".into());
        }
        settle(40);
    }
}

fn a0_paths(input_log: &Path, case: &str, suffix: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let base = input_log
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(
            "{case}-{}-{}{suffix}",
            std::process::id(),
            unix_ms()
        ));
    (
        base.with_extension("ready.json"),
        base.with_extension("trigger"),
        base.with_extension("affected-audio.jsonl"),
        base.with_extension("sibling-audio.jsonl"),
    )
}

fn spawn_a0_helper(
    abi: Abi,
    kind: Option<FaultKind>,
    ready: &Path,
    trigger: &Path,
    affected_audio: &Path,
    sibling_audio: &Path,
) -> Result<Child, String> {
    let exe = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let kind = kind.map_or("none", FaultKind::name);
    Command::new(exe)
        .arg("--a0-fault-helper")
        .arg("--abi")
        .arg(abi.name())
        .arg("--kind")
        .arg(kind)
        .arg("--ready")
        .arg(ready)
        .arg("--trigger")
        .arg(trigger)
        .arg("--affected-audio")
        .arg(affected_audio)
        .arg("--sibling-audio")
        .arg(sibling_audio)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn A0 helper: {e}"))
}

fn summarize_a0_pump_file(path: &Path) -> Value {
    let Ok(text) = std::fs::read_to_string(path) else {
        return json!({"ok": false, "error": "pump evidence missing or unreadable", "path": path.display().to_string()});
    };
    let mut samples = 0_u32;
    let mut pre_trigger_samples = 0_u32;
    let mut post_trigger_samples = 0_u32;
    let mut post_trigger_observed_exact = 0_u32;
    let mut post_trigger_observed = 0_u32;
    let mut errors = 0_u32;
    let mut fault_submits = 0_u32;
    let mut first_fault_submit_seq = None::<u64>;
    let mut samples_after_first_fault_submit = 0_u32;
    let mut last_seq = 0_u64;
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match row["event"].as_str() {
            Some("fault-submit") => {
                fault_submits += 1;
                let seq = row["seq"].as_u64().unwrap_or(0);
                first_fault_submit_seq.get_or_insert(seq);
            }
            Some("sample") => {
                samples += 1;
                let seq = row["seq"].as_u64().unwrap_or(0);
                last_seq = last_seq.max(seq);
                if row["trigger_active"].as_bool() == Some(true) {
                    post_trigger_samples += 1;
                    post_trigger_observed += u32::from(row["observed"].as_bool() == Some(true));
                    post_trigger_observed_exact += u32::from(
                        row["observed"].as_bool() == Some(true)
                            && row["exact"].as_bool() == Some(true),
                    );
                } else {
                    pre_trigger_samples += 1;
                }
                errors += u32::from(row["error"].is_string());
                if first_fault_submit_seq.is_some_and(|submit| seq >= submit) {
                    samples_after_first_fault_submit += 1;
                }
            }
            _ => {}
        }
    }
    json!({
        "ok": samples > 0 || fault_submits > 0,
        "path": path.display().to_string(),
        "samples": samples,
        "pre_trigger_samples": pre_trigger_samples,
        "post_trigger_samples": post_trigger_samples,
        "post_trigger_observed_samples": post_trigger_observed,
        "post_trigger_observed_exact_samples": post_trigger_observed_exact,
        "host_error_samples": errors,
        "fault_submits": fault_submits,
        "first_fault_submit_seq": first_fault_submit_seq,
        "samples_after_first_fault_submit": samples_after_first_fault_submit,
        "last_seq": last_seq,
    })
}

fn native_slot_release_ok(release: &Value) -> bool {
    release["unbind_native_slot"].as_str() == Some("ok")
        && release["release_native_lease"].as_str() == Some("ok")
        && release["release_native_slot"].as_str() == Some("ok")
}

fn a0_recovery_done_ok(done: &Value) -> bool {
    done["event"].as_str() == Some("done")
        && done["sibling_pump_joined"].as_bool() == Some(true)
        && done["affected_file_flush_ok"].as_bool() == Some(true)
        && done["close_ok"].as_bool() == Some(true)
        && done["stop_processing_ok"].as_bool() == Some(true)
        && done["deactivate_ok"].as_bool() == Some(true)
        && done["destroy_affected_ok"].as_bool() == Some(true)
        && native_slot_release_ok(&done["lease_release"])
}

fn run_a0_recovery_probe(abi: Abi, input_log: &Path, case: &str) -> Value {
    let probe_case = format!("{case}-recovery");
    let (ready, trigger, affected, sibling) = a0_paths(input_log, &probe_case, "");
    let outcome = (|| -> Result<Value, String> {
        let child = spawn_a0_helper(abi, None, &ready, &trigger, &affected, &sibling)?;
        let mut guard = ChildGuard::new(child);
        let ready_json = wait_a0_ready(&mut guard.child, &ready, Duration::from_secs(15))?;
        if ready_json["ok"].as_bool() != Some(true) {
            return Err(format!("recovery helper not ready: {ready_json}"));
        }
        write_json_file(&trigger, &json!({"event":"trigger","t_unix_ms":unix_ms()}))?;
        let status =
            wait_child_exit(&mut guard.child, Duration::from_secs(12))?.ok_or_else(|| {
                "recovery helper did not exit within the bounded deadline".to_string()
            })?;
        let done_path = ready.with_extension("done.json");
        let done = done_path
            .is_file()
            .then(|| std::fs::read_to_string(&done_path).ok())
            .flatten();
        let done_json = done
            .as_deref()
            .and_then(|text| serde_json::from_str::<Value>(text).ok());
        let done_cleanup_ok = done_json.as_ref().is_some_and(a0_recovery_done_ok);
        Ok(json!({
            "ready": ready_json,
            "exit_success": status.success(),
            "exit_code": status.code(),
            "done_path": done_path.display().to_string(),
            "done_written": done.is_some(),
            "done": done_json,
            "done_cleanup_ok": done_cleanup_ok,
            "affected_audio": summarize_a0_pump_file(&affected),
            "sibling_audio": summarize_a0_pump_file(&sibling),
        }))
    })();
    match outcome {
        Ok(mut value) => {
            value["success"] = json!(
                value["exit_success"].as_bool() == Some(true)
                    && value["done_cleanup_ok"].as_bool() == Some(true)
            );
            value
        }
        Err(error) => json!({"success": false, "error": error}),
    }
}

fn run_a0_fault_case(
    recorder: &mut Recorder,
    abi: Abi,
    fixture: &Fixture,
    input_log: &Path,
    kind: FaultKind,
) {
    let case = format!("fault-{}-{}-{}", kind.name(), abi.name(), Arm::A0.name());
    let (ready, trigger, affected_audio, sibling_audio) = a0_paths(input_log, &case, "");
    let mut verdict = "Fail";
    let metrics = (|| -> Result<Value, String> {
        let child = spawn_a0_helper(
            abi,
            Some(kind),
            &ready,
            &trigger,
            &affected_audio,
            &sibling_audio,
        )?;
        let child_id = child.id();
        let mut guard = ChildGuard::new(child);
        let ready_json = wait_a0_ready(&mut guard.child, &ready, Duration::from_secs(20))?;
        if ready_json["ok"].as_bool() != Some(true) {
            return Err(format!("A0 helper did not become ready: {ready_json}"));
        }
        if ready_json["pid"].as_u64() != Some(u64::from(child_id)) {
            return Err(format!(
                "A0 helper pid mismatch: ready={:?} spawn={child_id}",
                ready_json["pid"]
            ));
        }
        let root = ready_json["host_root"]
            .as_u64()
            .filter(|hwnd| *hwnd != 0)
            .ok_or_else(|| "ready file carries no host_root HWND".to_string())?;
        let editor = ready_json["editor_hwnd"].as_u64().unwrap_or(0);
        let observer_path = ready.with_extension("observer.jsonl");
        let mut observer = spawn_observer(
            &observer_path,
            root,
            editor,
            Some(child_id),
            Duration::from_millis(2800),
        )?;
        write_json_file(&trigger, &json!({"event":"trigger","t_unix_ms":unix_ms()}))?;
        let observer_status = observer.wait().is_ok_and(|status| status.success());
        let observer_summary = summarize_observer_file(&observer_path);
        let pre_external = guard
            .child
            .try_wait()
            .map_err(|e| format!("try_wait after measurement: {e}"))?;
        let external_kill = if pre_external.is_some() {
            json!({"needed": false})
        } else {
            let kill = guard.child.kill();
            let wait = guard.child.wait();
            json!({
                "needed": true,
                "kill": status(kill.as_ref()),
                "kill_error": kill.err().map(|e| e.to_string()),
                "wait": status(wait.as_ref()),
                "wait_error": wait.err().map(|e| e.to_string()),
                "provenance": "orchestrator-owned Child::kill of the explicit disposable A0 helper process; bounded external safe termination",
            })
        };
        let affected = summarize_a0_pump_file(&affected_audio);
        let sibling = summarize_a0_pump_file(&sibling_audio);
        let callback_path = ready.with_extension("callback-returned.json");
        let callback_returned = callback_path.is_file();
        let callback_text = if callback_returned {
            std::fs::read_to_string(&callback_path).ok()
        } else {
            None
        };
        let fault_observed = match kind {
            FaultKind::UiStop => pre_external.is_none() && !callback_returned,
            FaultKind::ProcessHang => {
                pre_external.is_none()
                    && affected["fault_submits"].as_u64() == Some(1)
                    && affected["samples_after_first_fault_submit"].as_u64() == Some(0)
            }
            FaultKind::ProcessAbort => {
                pre_external.is_some()
                    && affected["fault_submits"].as_u64() == Some(1)
                    && affected["samples_after_first_fault_submit"].as_u64() == Some(0)
            }
        };
        let recovery = run_a0_recovery_probe(abi, input_log, &case);
        let evidence_complete = observer_summary["ok"].as_bool() == Some(true)
            && affected["pre_trigger_samples"]
                .as_u64()
                .is_some_and(|n| n > 0)
            && sibling["pre_trigger_samples"]
                .as_u64()
                .is_some_and(|n| n > 0)
            && recovery["success"].as_bool() == Some(true);
        if fault_observed && evidence_complete {
            verdict = "Pass";
        }
        Ok(json!({
            "artifact": fixture.evidence,
            "helper": {
                "pid": child_id,
                "ready": ready_json,
                "process_status_before_external_termination": pre_external.map(|status| json!({
                    "success": status.success(),
                    "code": status.code(),
                })),
                "external_safe_termination": external_kill,
                "callback_returned_path": callback_path.display().to_string(),
                "callback_returned": callback_returned,
                "callback_returned_payload": callback_text,
                "fault_reached_measured_site": fault_observed,
            },
            "trigger": {
                "kind": kind.name(),
                "path": trigger.display().to_string(),
                "provenance": match kind {
                    FaultKind::UiStop => "wire SendGuiKey VK_X inside the disposable same-process A0 host; no physical input",
                    FaultKind::ProcessHang | FaultKind::ProcessAbort => "shared fixture fault parameter through the affected direct in-process Host::process call; pre-submit file marker",
                },
            },
            "host_ui": {
                "observer": observer_summary,
                "observer_process_success": observer_status,
                "probe_provenance": "independent observer process using SendMessageTimeoutW(WM_NULL); query-only window/process reads",
            },
            "operations_during_ui_stop": if kind == FaultKind::UiStop {
                json!({
                    "attempted": false,
                    "reason": "the wedged in-process SendGuiKey call is itself the same-process control-plane call; no further editor operation can be issued through that wedged host object, which is recorded as propagation evidence rather than hidden",
                })
            } else {
                Value::Null
            },
            "audio": {
                "measurement_model": "file-flushed direct in-process Host::process samples written before any wedge/abort can destroy the helper; L0 has no endpoint provenance, so only returned renders are claimed",
                "affected": affected,
                "sibling": sibling,
            },
            "recovery": recovery,
        }))
    })();
    match metrics {
        Ok(metrics) => recorder.row(
            &case,
            verdict,
            json!({
                "abi": abi.name(),
                "arm": Arm::A0.name(),
                "requirement": "same-process L0 fault injection measured without endangering the supervising orchestrator; host UI, affected/sibling audio, termination and replacement-host recovery are independent rows",
                "metrics": metrics,
            }),
        ),
        Err(error) => recorder.row(
            &case,
            "Fail",
            json!({
                "abi": abi.name(),
                "arm": Arm::A0.name(),
                "requirement": "same-process L0 fault injection measured in a disposable helper host",
                "runtime_outcome": error,
            }),
        ),
    }
}

fn run_a0_fault_matrix(recorder: &mut Recorder, abi: Abi, fixture: &Fixture, input_log: &Path) {
    if abi == Abi::Vst3 {
        run_a0_fault_case(recorder, abi, fixture, input_log, FaultKind::UiStop);
    } else {
        recorder.row(
            &format!("fault-ui-stop-{}-{}", abi.name(), Arm::A0.name()),
            "Unsupported",
            json!({
                "abi": abi.name(),
                "arm": Arm::A0.name(),
                "requirement": "editor/UI-thread stop injection",
                "runtime_outcome": "this legacy arm does not enable the CLAP editor pause; the bounded CLAP UI-only measurement belongs to B3",
            }),
        );
    }
    run_a0_fault_case(recorder, abi, fixture, input_log, FaultKind::ProcessHang);
    run_a0_fault_case(recorder, abi, fixture, input_log, FaultKind::ProcessAbort);
}

fn run_controls(recorder: &mut Recorder, fixtures: &[(Abi, Result<Fixture, String>)]) {
    let queue_control = input_queue_api_control();
    let queue_verdict = if queue_control["pass"].as_bool() == Some(true) {
        "Pass"
    } else {
        "Unsupported"
    };
    recorder.row(
        "input-queue-api-control",
        queue_verdict,
        json!({
            "requirement": "the repeated-detach reattachment oracle must first prove its basic API semantics on two controlled message queues before any cross-process inference",
            "metrics": queue_control,
            "probe_provenance": "same-process disposable threads with USER message queues; no window, physical input, or plugin process",
        }),
    );
    let adapter_control = b2_win32_adapter_control(fixtures);
    recorder.row(
        "b2-win32-adapter-control",
        if adapter_control["pass"].as_bool() == Some(true) { "Pass" } else { "Fail" },
        json!({
            "requirement": "the Win32 dangerous-operation family (SetFocus/SetParent/ShowWindow/SetWindowPos Z-order/SetForegroundWindow/DestroyWindow) must execute on the dedicated dispatcher thread with correct thread affinity, never on the orchestrator — the positive control for the B2 adapter prototype",
            "metrics": adapter_control,
            "probe_provenance": "disposable visible windows created on the dispatcher thread itself; no physical input; orchestrator thread id compared against the executing thread id recorded inside the worker",
        }),
    );
    let selftest = observer_self_test();
    recorder.row(
        "observer-negative-control",
        if selftest["pass"].as_bool() == Some(true) { "Pass" } else { "Fail" },
        json!({
            "requirement": "the observation system must detect both responsive and wedged message pumps",
            "metrics": selftest,
            "probe_provenance": "SendMessageTimeoutW(WM_NULL), test-created offscreen windows",
        }),
    );
    let sibling_control = sibling_exact_continuity_control();
    recorder.row(
        "sibling-audio-exact-continuity-control",
        if sibling_control["pass"].as_bool() == Some(true) { "Pass" } else { "Fail" },
        json!({
            "requirement": "the B3 sibling exact-continuity classifier must accept uninterrupted observed exact passthrough and reject weakened inputs with any non-exact, non-observed, or missing sample as Fail",
            "metrics": sibling_control,
            "probe_provenance": "in-process classifier inputs with explicit seq/lookahead shape; no window, physical input, or plugin process",
        }),
    );
    for (abi, fixture) in fixtures {
        let Ok(fixture) = fixture else { continue };
        let control = production_docked_dispatch_probe(*abi, fixture);
        recorder.row(
            &format!("production-runner-docked-dispatch-{}", abi.name()),
            if control["dispatch_proven"].as_bool() == Some(true) { "Pass" } else { "Fail" },
            json!({
                "abi": abi.name(),
                "requirement": "the production generic artifact runner must advertise GUI_DOCKED and receive the docked open verb; a zero parent is the pre-plugin InvalidValue probe so host-gate Unsupported and production dispatch are distinguishable",
                "metrics": control,
            }),
        );
        let b0_control = b0_docked_dispatch_probe(*abi, fixture);
        recorder.row(
            &format!("b0-runner-docked-dispatch-{}", abi.name()),
            if b0_control["dispatch_proven"].as_bool() == Some(true) { "Pass" } else { "Fail" },
            json!({
                "abi": abi.name(),
                "requirement": "the explicit B0 test-only runner must advertise GUI_DOCKED and receive the docked open verb; a zeroHWND parent is the pre-plugin InvalidValue probe so host-gate Unsupported and copied-runner dispatch are distinguishable",
                "metrics": b0_control,
            }),
        );
        let evidence_control = production_fixture_audio_state_probe(*abi, fixture);
        recorder.row(
            &format!("production-fixture-audio-state-{}", abi.name()),
            if evidence_control["pass"].as_bool() == Some(true) { "Pass" } else { "Fail" },
            json!({
                "abi": abi.name(),
                "requirement": "the fixture runner used by the measurement must provide inert editor state plus at least one provenance-observed exact pass-through RT endpoint block before any window evidence is trusted",
                "metrics": evidence_control,
            }),
        );
        let fault_submit_control = controlled_fault_submission_probe(*abi, fixture);
        recorder.row(
            &format!("controlled-fault-submission-{}", abi.name()),
            if fault_submit_control["pass"].as_bool() == Some(true) {
                "Pass"
            } else {
                "Fail"
            },
            json!({
                "abi": abi.name(),
                "requirement": "fault-submit delivery must be attributed to the exact submission seq, with output-horizon corroboration at seq+lookahead rather than the fault-carrying call's older output block",
                "metrics": fault_submit_control,
            }),
        );
    }
}

fn production_docked_dispatch_probe(abi: Abi, fixture: &Fixture) -> Value {
    runner_docked_dispatch_probe(Arm::Production, abi, fixture)
}

fn production_fixture_audio_state_probe(abi: Abi, fixture: &Fixture) -> Value {
    let (mut host, runner_file) = match make_l1_host(Arm::Floating, abi, fixture) {
        Ok(host) => host,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    let instance = match instantiate_l1(&mut host, fixture, &runner_file, &[]) {
        Ok(instance) => instance,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    let drive = drive_to_processing(&mut host, instance.handle);
    if let Err(error) = drive {
        let cleanup = destroy_l1_instance(&mut host, instance.handle);
        return json!({"pass": false, "drive_error": error, "cleanup": cleanup});
    }
    for _ in 0..4 {
        let _ = audio_block(&mut host, instance.handle, empty_events());
    }
    let audio = endpoint_audio_series(&mut host, instance.handle, 8);
    let state = state_proof(&mut host, instance.handle, abi);
    let cleanup = destroy_l1_instance(&mut host, instance.handle);
    let audio_pass = audio["observed_exact_pass_through_blocks"]
        .as_u64()
        .is_some_and(|count| count > 0)
        && audio["errors"].as_array().is_some_and(Vec::is_empty);
    let state_pass = state["post_restore_save_equals_restored_bytes"].as_bool() == Some(true);
    json!({
        "pass": audio_pass && state_pass && cleanup["slot_freed"].as_bool() == Some(true),
        "audio_pass": audio_pass,
        "state_pass": state_pass,
        "audio": audio,
        "state": state,
        "child_pid": instance.child_pid,
        "cleanup": cleanup,
    })
}

fn controlled_fault_submission_probe(abi: Abi, fixture: &Fixture) -> Value {
    let (mut host, runner_file) = match make_l1_host(Arm::Floating, abi, fixture) {
        Ok(host) => host,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    let instance = match instantiate_l1(&mut host, fixture, &runner_file, &[]) {
        Ok(instance) => instance,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    if let Err(error) = drive_to_processing(&mut host, instance.handle) {
        let cleanup = destroy_l1_instance(&mut host, instance.handle);
        return json!({"pass": false, "drive_error": error, "cleanup": cleanup});
    }
    let bounds = EndpointBounds {
        max_frames: BLOCK_FRAMES_U32,
        channels: 2,
    };
    let endpoint = match host.prepare_endpoint(instance.handle, bounds) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            let cleanup = destroy_l1_instance(&mut host, instance.handle);
            return json!({"pass": false, "endpoint_error": format!("{error}"), "cleanup": cleanup});
        }
    };

    let pump = start_pump(endpoint);
    settle(120);
    let initial_samples = pump.all_samples();
    let lookahead = infer_lookahead_blocks(&initial_samples);
    let mut submission_result = match lookahead {
        Some(lookahead_blocks) => {
            controlled_fault_submissions(&host, instance.handle, &pump, 0.0, lookahead_blocks)
        }
        None => Err("initial latency-warmup prefix was incomplete".to_string()),
    };
    settle(40);
    if let (Some(lookahead_blocks), Ok(submissions)) = (lookahead, submission_result.as_mut()) {
        let samples = pump.all_samples();
        for submission in submissions {
            submission.horizon_dropped =
                evaluate_fault_submission_horizon(&samples, submission.seq, lookahead_blocks);
        }
    }
    let pump_joined = pump.stop();
    let cleanup = destroy_l1_instance(&mut host, instance.handle);
    let pass = lookahead == Some(2)
        && submission_result.as_ref().is_ok_and(|submissions| {
            submissions
                .iter()
                .filter(|submission| submission.delivered)
                .count()
                == 1
                && submissions.iter().all(|submission| {
                    submission.submission_path_reached
                        && submission.counter_dropped != submission.delivered
                        && submission.horizon_dropped == Some(submission.counter_dropped)
                        && fault_horizon_consistent(submission)
                        && submission.evaluation_seq == submission.seq + 2
                })
        })
        && pump_joined
        && cleanup["slot_freed"].as_bool() == Some(true);
    json!({
        "pass": pass,
        "lookahead": lookahead,
        "submissions": submission_result.as_ref().ok().map(|submissions| {
            submissions.iter().map(fault_submission_json).collect::<Vec<_>>()
        }),
        "submission_error": submission_result.as_ref().err().cloned(),
        "pump_joined": pump_joined,
        "cleanup": cleanup,
        "meaning": "neutral parameter event; proves exact-seq counter attribution, retry bookkeeping shape, and seq+lookahead corroboration without triggering a process fault",
    })
}

fn b0_docked_dispatch_probe(abi: Abi, fixture: &Fixture) -> Value {
    runner_docked_dispatch_probe(Arm::B0, abi, fixture)
}

fn runner_docked_dispatch_probe(arm: Arm, abi: Abi, fixture: &Fixture) -> Value {
    let (mut host, runner_file) = match make_l1_host(arm, abi, fixture) {
        Ok(host) => host,
        Err(error) => return json!({"dispatch_proven": false, "error": error}),
    };
    let env = if arm.uses_b0_runner() {
        vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())]
    } else {
        Vec::new()
    };
    let instance = match instantiate_l1(&mut host, fixture, &runner_file, &env) {
        Ok(instance) => instance,
        Err(error) => return json!({"dispatch_proven": false, "error": error}),
    };
    let capabilities = host
        .negotiated_gui_capabilities(instance.handle)
        .unwrap_or(0);
    // A zero parent is rejected before any plugin GUI API negotiation.
    // `InvalidValue` therefore proves the host capability gate passed and
    // the docked open verb reached the child runner; `Unsupported` here
    // cannot be a plugin attachment result.
    let docked_reply = host.execute(HostCommand::OpenGuiWithMode {
        handle: instance.handle,
        mode: wire::OpenGuiMode::Docked,
        parent: ParentLease::new(0, 0),
        size: ruviform_plugin_core::GuiSize {
            width: 320.0,
            height: 240.0,
        },
    });
    let dispatch_proven = capabilities & wire::WIRE_CAPABILITY_GUI_DOCKED != 0
        && matches!(docked_reply, Err(HostError::InvalidValue));
    let cleanup = destroy_l1_instance(&mut host, instance.handle);
    json!({
        "dispatch_proven": dispatch_proven,
        "negotiated_capabilities": format!("0x{capabilities:08x}"),
        "negotiated_capability_bits": capabilities,
        "gui_docked_advertised": capabilities & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
        "zero_parent_docked_reply": format!("{docked_reply:?}"),
        "child_pid": instance.child_pid,
        "cleanup": cleanup,
    })
}

fn observer_self_test() -> Value {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let responsive_stop = Arc::clone(&stop);
    let responsive = thread::spawn(move || {
        let window = unsafe {
            win32::DockWindow::create(
                "RvfB0ObserverResponsive",
                "rf1726 observer responsive control",
                -32000,
                -32000,
                32,
                32,
                win32::def_window_proc,
            )
        };
        match window {
            Ok(window) => {
                let _ = tx.send(window.hwnd);
                while !responsive_stop.load(Ordering::Relaxed) {
                    win32::pump_messages();
                    thread::sleep(Duration::from_millis(2));
                }
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(
                        window.hwnd as windows_sys::Win32::Foundation::HWND,
                    );
                }
            }
            Err(_) => {
                let _ = tx.send(0);
            }
        }
    });
    let responsive_hwnd = rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
    let (wedged_tx, wedged_rx) = mpsc::channel();
    let wedged_stop = Arc::clone(&stop);
    let wedged = thread::spawn(move || {
        let window = unsafe {
            win32::DockWindow::create(
                "RvfB0ObserverWedged",
                "rf1726 observer wedged control",
                -32000,
                -32000,
                32,
                32,
                win32::def_window_proc,
            )
        };
        match window {
            Ok(window) => {
                let _ = wedged_tx.send(window.hwnd);
                // Deliberately starve this owning thread's message pump for
                // the measurement window. The probe must time out even
                // though the thread remains alive; once the control ends the
                // same owner thread destroys the window and exits cleanly.
                while !wedged_stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(5));
                }
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(
                        window.hwnd as windows_sys::Win32::Foundation::HWND,
                    );
                }
            }
            Err(_) => {
                let _ = wedged_tx.send(0);
            }
        }
    });
    let wedged_hwnd = wedged_rx.recv_timeout(Duration::from_secs(2)).unwrap_or(0);
    let responsive_probe = win32::dispatch_probe(responsive_hwnd, OBSERVER_PROBE_TIMEOUT_MS);
    let wedged_probe = win32::dispatch_probe(wedged_hwnd, OBSERVER_PROBE_TIMEOUT_MS);
    stop.store(true, Ordering::Relaxed);
    let _ = responsive.join();
    let _ = wedged.join();
    let pass = responsive_probe.is_ok() && wedged_probe.is_err();
    json!({
        "pass": pass,
        "responsive_hwnd": responsive_hwnd,
        "wedged_hwnd": wedged_hwnd,
        "responsive_probe": responsive_probe.as_ref().map(|d| d.as_secs_f64() * 1000.0).map_err(Clone::clone),
        "wedged_probe": wedged_probe.as_ref().map(|d| d.as_secs_f64() * 1000.0).map_err(Clone::clone),
    })
}

#[expect(clippy::too_many_arguments)]
fn run_fault_matrix(
    recorder: &mut Recorder,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    arm: Arm,
    fixture: &Fixture,
    input_log: &Path,
) {
    // B3 and the production fault measurement use the bounded opt-in
    // implemented by both test_editor fixtures. Do not silently expand
    // legacy fault arms to another ABI.
    if abi == Abi::Vst3 || matches!(arm, Arm::B3 | Arm::Production) {
        if matches!(arm, Arm::B3 | Arm::Production) {
            run_fault_case_b3(
                recorder,
                gui,
                window,
                view,
                abi,
                arm,
                fixture,
                input_log,
                FaultKind::UiStop,
            );
        } else if arm == Arm::B2 {
            run_fault_case_b2(
                recorder,
                gui,
                window,
                view,
                abi,
                fixture,
                input_log,
                FaultKind::UiStop,
            );
        } else {
            run_fault_case(
                recorder,
                gui,
                window,
                view,
                abi,
                arm,
                fixture,
                input_log,
                FaultKind::UiStop,
            );
        }
    } else {
        recorder.row(
            &format!("fault-ui-stop-{}-{}", abi.name(), arm.name()),
            "Unsupported",
            json!({
                "abi": abi.name(),
                "arm": arm.name(),
                "requirement": "editor/UI-thread stop injection",
                "runtime_outcome": "this legacy arm does not enable the CLAP editor pause; the bounded CLAP UI-only measurement belongs to the supervised lanes",
            }),
        );
    }
    for kind in [FaultKind::ProcessHang, FaultKind::ProcessAbort] {
        if matches!(arm, Arm::B3 | Arm::Production) {
            run_fault_case_b3(
                recorder, gui, window, view, abi, arm, fixture, input_log, kind,
            );
        } else if arm == Arm::B2 {
            run_fault_case_b2(recorder, gui, window, view, abi, fixture, input_log, kind);
        } else {
            run_fault_case(
                recorder, gui, window, view, abi, arm, fixture, input_log, kind,
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FaultKind {
    UiStop,
    ProcessHang,
    ProcessAbort,
}

impl FaultKind {
    fn name(self) -> &'static str {
        match self {
            Self::UiStop => "ui-stop",
            Self::ProcessHang => "process-hang",
            Self::ProcessAbort => "process-abort",
        }
    }
}

fn l1_out_of_process_spec(
    arm: Arm,
    abi: Abi,
    fixture: &Fixture,
) -> Result<(OutOfProcessSpec, String, Value), String> {
    let stem = if arm.uses_b0_runner() {
        B0_RUNNER_STEM
    } else if arm == Arm::Production {
        match abi {
            Abi::Vst3 => PRODUCTION_VST3_ARTIFACT_RUNNER_STEM,
            Abi::Clap => PRODUCTION_CLAP_ARTIFACT_RUNNER_STEM,
        }
    } else {
        match abi {
            Abi::Vst3 => PRODUCTION_VST3_RUNNER_STEM,
            Abi::Clap => PRODUCTION_CLAP_RUNNER_STEM,
        }
    };
    let program = runner_path(stem)?;
    let mut spec = if arm == Arm::Production {
        let adapter = match abi {
            Abi::Vst3 => ruviform_plugin_vst3::host::ADAPTER_ABI,
            Abi::Clap => ruviform_plugin_clap::host::ADAPTER_ABI,
        };
        let identity = AdapterIdentity::new(adapter)
            .map_err(|error| format!("adapter identity {adapter}: {error}"))?;
        let launcher = L1ArtifactLauncher::measure(
            fixture.descriptor,
            program.into_os_string(),
            Path::new(&fixture.evidence.path),
            identity,
        )
        .map_err(|error| format!("measure artifact {}: {error}", fixture.evidence.path))?;
        launcher.out_of_process_spec()
    } else {
        OutOfProcessSpec::new(fixture.descriptor, program.into_os_string())
    };
    spec.isolation = OutOfProcessIsolation::Dedicated;
    spec.command_timeout = Duration::from_millis(500);
    Ok((
        spec,
        format!("{stem}{}", env::consts::EXE_SUFFIX),
        runner_evidence(stem),
    ))
}

fn make_l1_host(arm: Arm, abi: Abi, fixture: &Fixture) -> Result<(PluginHost, String), String> {
    let (spec, runner_file, _) = l1_out_of_process_spec(arm, abi, fixture)?;
    let mut host = PluginHost::new();
    host.register_out_of_process(spec)
        .map_err(|e| format!("register_out_of_process: {e}"))?;
    Ok((host, runner_file))
}

fn instantiate_l1(
    host: &mut PluginHost,
    fixture: &Fixture,
    runner_file: &str,
    spawn_env: &[(&str, String)],
) -> Result<Instance, String> {
    with_spawn_env(spawn_env, || {
        let before = win32::fixture_runners_named(runner_file)?;
        let reply = host
            .execute(HostCommand::Instantiate {
                plugin_id: fixture.descriptor.id.to_string(),
            })
            .map_err(|e| format!("Instantiate: {e}"))?;
        let HostReply::Instantiated { handle } = reply else {
            return Err(format!("Instantiate replied {reply:?}"));
        };
        let after = win32::fixture_runners_named(runner_file)?;
        let mut new: Vec<u32> = after
            .into_iter()
            .filter(|pid| !before.contains(pid))
            .collect();
        let child_pid = if new.len() == 1 { new.pop() } else { None };
        Ok(Instance { handle, child_pid })
    })
}

struct OpenL1Session {
    sessions: PluginEditorSessions,
    session_id: PluginEditorSessionId,
    handle: PluginHandle,
    editor: u64,
    metrics: Value,
}

#[expect(clippy::too_many_arguments)]
fn open_l1_session(
    host: &mut PluginHost,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    lease: ParentSlotLease,
    arm: Arm,
    abi: Abi,
    child_pid: Option<u32>,
    container_hwnd: u64,
    host_root: u64,
) -> Result<OpenL1Session, String> {
    open_l1_session_excluding(
        host,
        gui,
        handle,
        lease,
        arm,
        abi,
        child_pid,
        container_hwnd,
        host_root,
        &[],
    )
}

#[expect(clippy::too_many_arguments)]
fn open_l1_session_excluding(
    host: &mut PluginHost,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    lease: ParentSlotLease,
    arm: Arm,
    abi: Abi,
    child_pid: Option<u32>,
    container_hwnd: u64,
    host_root: u64,
    exclude_editors: &[u64],
) -> Result<OpenL1Session, String> {
    let mut sessions = PluginEditorSessions::new();
    let session_id = sessions
        .begin_session(handle)
        .map_err(|e| format!("begin_session: {e}"))?;
    let open = {
        let mut ops = if arm.is_direct_cross_process() {
            L1EditorOps::with_redeemer(
                host,
                handle,
                Box::new(move |session_lease| {
                    gui.redeem_native_lease(session_lease.raw())
                        .map(|token| {
                            ParentLease::new(SlotLease::new(session_lease.raw()).seq(), token)
                        })
                        .map_err(|_| EditorOpError::LeaseRejected)
                }),
            )
        } else {
            L1EditorOps::new(host, handle)
        };
        sessions
            .session_mut(session_id)
            .ok_or_else(|| "editor session vanished before open".to_string())?
            .open(&mut ops, &lease, editor_size(320.0, 240.0), arm.mode())
    };
    if let Err(error) = open {
        return Err(format!("session.open: {error:?}"));
    }
    let visibility_initial_show = sessions.session_mut(session_id).map(|session| {
        let mut ops = L1EditorOps::new(host, handle);
        session.set_visibility(&mut ops, true)
    });
    settle(GUI_SETTLE.as_millis() as u64);
    let class = abi.editor_class();
    let (parent, require_same_pid) = match arm {
        Arm::B0 | Arm::B1 | Arm::B2 | Arm::B3 | Arm::Production => (container_hwnd, false),
        Arm::Floating => (child_pid.and_then(win32::container).unwrap_or(0), true),
        Arm::A0 => (container_hwnd, true),
    };
    let editor =
        wait_editor_child_excluding(parent, class, child_pid, require_same_pid, exclude_editors)
            .unwrap_or(0);
    if editor == 0 {
        return Err(format!(
            "editor child {class} not found below parent {parent:#x}"
        ));
    }
    let input_queue = if arm.is_direct_cross_process() {
        if arm == Arm::B1 {
            input_queue_detach_probe("post-attach-discovery", parent, editor)
        } else {
            json!({
                "schema": "rf1731-b1-input-queue/v1",
                "stage": "post-attach-discovery",
                "detach_attempted": false,
                "reason": "B0 baseline keeps the implicit parent/child input-queue attachment untouched",
                "state": input_queue_state(parent, editor),
            })
        }
    } else {
        Value::Null
    };
    let metrics = json!({
        "open": {"ok": true},
        "visibility_initial_show": visibility_initial_show.map(|result| status(result.as_ref())),
        "parent": parent,
        "parent_facts": hwnd_facts(parent),
        "editor_hwnd": editor,
        "editor_facts": hwnd_facts(editor),
        "topology_checks": {
            "direct_parent_matches_attach_parent": direct_parent(editor) == parent,
            "editor_pid_matches_child_runner": child_pid.is_none_or(|pid| win32::window_pid(editor) == pid),
            "cross_process_editor": child_pid.is_some_and(|pid| pid != std::process::id()),
        },
        "input_queue": input_queue,
        "display": capture_editor_color_observed(editor, abi),
        "host_root": host_root,
    });
    Ok(OpenL1Session {
        sessions,
        session_id,
        handle,
        editor,
        metrics,
    })
}

fn close_l1_session(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    session_id: PluginEditorSessionId,
    handle: PluginHandle,
) -> Value {
    let close = sessions.session_mut(session_id).map(|session| {
        let mut ops = L1EditorOps::new(host, session.instance());
        session.close(&mut ops)
    });
    let end = sessions.end_session(session_id);
    let _ = handle;
    json!({
        "close": close.map(|result| status(result.as_ref())),
        "end_session": status(end.as_ref()),
        "end_error": end.err().map(|e| format!("{e:?}")),
    })
}

/// Best-effort owner for the bundled two-instance measurement. The lane
/// must never leave a pooled runner or editor behind when a middle step
/// fails; normal teardown removes entries explicitly so this `Drop` is
/// only the error-path net.
struct BundledMultiInstanceCleanup {
    host: PluginHost,
    handles: Vec<PluginHandle>,
    opens: Vec<OpenL1Session>,
}

impl BundledMultiInstanceCleanup {
    fn close_last_open(&mut self, handle: PluginHandle) -> Option<Value> {
        let mut open = self.opens.pop()?;
        Some(close_l1_session(
            &mut self.host,
            &mut open.sessions,
            open.session_id,
            handle,
        ))
    }

    fn teardown_handle_at(&mut self, index: usize) -> Option<Value> {
        let handle = *self.handles.get(index)?;
        let close = self.host.execute(HostCommand::CloseGui { handle });
        let stop = self.host.execute(HostCommand::StopProcessing { handle });
        let deactivate = self.host.execute(HostCommand::Deactivate { handle });
        let mut destroy = self.host.execute(HostCommand::Destroy { handle });
        let mut kill_used = false;
        if destroy.is_err() {
            kill_used = self.host.kill_child(handle).is_ok();
            settle(200);
            destroy = self.host.execute(HostCommand::Destroy { handle });
        }
        settle(100);
        let slot_freed = self.host.lifecycle_state(handle).is_none();
        if slot_freed {
            self.handles.remove(index);
        }
        Some(json!({
            "close_gui": status(close.as_ref()),
            "stop_processing": status(stop.as_ref()),
            "deactivate": status(deactivate.as_ref()),
            "destroy": status(destroy.as_ref()),
            "destroy_error": destroy.err().map(|e| format!("{e}")),
            "external_safe_kill_used": kill_used,
            "slot_freed": slot_freed,
        }))
    }
}

impl Drop for BundledMultiInstanceCleanup {
    fn drop(&mut self) {
        while let Some(mut open) = self.opens.pop() {
            let _ = close_l1_session(
                &mut self.host,
                &mut open.sessions,
                open.session_id,
                open.handle,
            );
        }
        for index in (0..self.handles.len()).rev() {
            let _ = self.teardown_handle_at(index);
        }
    }
}

fn fixture_aux_window_facts(editor: u64) -> Value {
    let editor_pid = win32::window_pid(editor);
    let mut handles: Vec<u64> = win32::enum_children(editor)
        .into_iter()
        .filter(|&hwnd| {
            let title = win32::window_text(hwnd);
            title.starts_with("rvf-test-editor-child-")
                || title.starts_with("rvf-test-editor-popup-")
        })
        .collect();
    handles.extend(win32::enum_windows().into_iter().filter(|&hwnd| {
        win32::window_pid(hwnd) == editor_pid && {
            let title = win32::window_text(hwnd);
            title.starts_with("rvf-test-editor-child-")
                || title.starts_with("rvf-test-editor-popup-")
        }
    }));
    handles.sort_unstable();
    handles.dedup();
    json!({
        "editor_pid": editor_pid,
        "title_prefixes": ["rvf-test-editor-child-", "rvf-test-editor-popup-"],
        "matches": handles.into_iter().map(hwnd_facts).collect::<Vec<_>>(),
    })
}

fn foreground_state_json(
    state: Result<OsForegroundState, ruviform_ui_test::ScenarioError>,
) -> Value {
    match state {
        Ok(state) => json!({
            "ok": true,
            "target_os_handle": state.target_os_handle,
            "foreground_os_handle": state.foreground_os_handle,
            "foreground_process_id": state.foreground_process_id,
            "is_target": state.is_target,
        }),
        Err(error) => json!({"ok": false, "error": format!("{error:?}")}),
    }
}

fn editor_op_probe_evidence(result: Result<(), EditorSessionError>, start: Instant) -> Value {
    json!({
        "api": status(result.as_ref()),
        "error": result.err().map(|e| format!("{e:?}")),
        "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
    })
}

fn aux_title_matches(aux: &Value, prefix: &str) -> Vec<Value> {
    aux["matches"].as_array().map_or_default(|rows| {
        rows.iter()
            .filter(|row| {
                row["title"]
                    .as_str()
                    .is_some_and(|title| title.starts_with(prefix))
            })
            .cloned()
            .collect()
    })
}

fn production_popup_probe<O: EditorSessionOps>(
    session: &mut ruviform_plugin_host::PluginEditorSession,
    ops: &mut O,
    abi: Abi,
    editor: u64,
    host_root: u64,
    expected_child_pid: Option<u32>,
    capabilities: Option<EditorCapabilities>,
) -> Value {
    let editor_pid = win32::window_pid(editor);
    let plugin_pid = expected_child_pid.unwrap_or(editor_pid);
    let child_prefix = match abi {
        Abi::Vst3 => "rvf-test-editor-child-",
        Abi::Clap => "rvf-test-editor-popup-",
    };
    let mut probes = Vec::new();
    let mut unsupported = false;
    for (kind, label, prefix) in [
        (GuiPopupKind::ChildWindow, "child-window", child_prefix),
        (GuiPopupKind::Dialog, "dialog", "rvf-test-editor-popup-"),
    ] {
        let open_start = Instant::now();
        let open = session.set_popup(ops, kind, true);
        unsupported |= error_is_unsupported(&open);
        settle(180);
        let open_aux = fixture_aux_window_facts(editor);
        let open_matches = aux_title_matches(&open_aux, prefix);
        let close_start = Instant::now();
        let close = session.set_popup(ops, kind, false);
        unsupported |= error_is_unsupported(&close);
        settle(120);
        let close_aux = fixture_aux_window_facts(editor);
        let close_matches = aux_title_matches(&close_aux, prefix);
        let process_confined = !open_matches.is_empty()
            && open_matches
                .iter()
                .all(|row| row["pid"].as_u64() == Some(u64::from(plugin_pid)));
        let open_observed = open_matches
            .iter()
            .any(|row| row["alive"].as_bool() == Some(true));
        let close_converged = close_matches.is_empty();
        let owner_host_edges: Vec<Value> = open_matches
            .iter()
            .filter(|row| row["owner"].as_u64().unwrap_or(0) == host_root)
            .map(|row| json!({"hwnd": row["hwnd"], "owner": row["owner"], "owner_pid": win32::window_pid(row["owner"].as_u64().unwrap_or(0))}))
            .collect();
        let child_parent_edges = open_matches
            .iter()
            .filter(|row| row["parent"].as_u64().unwrap_or(0) == editor)
            .count();
        let pass = open.is_ok()
            && close.is_ok()
            && open_observed
            && process_confined
            && close_converged
            && editor_pid == plugin_pid;
        let mut observed_popup_pids = open_matches
            .iter()
            .filter_map(|row| row["pid"].as_u64())
            .collect::<Vec<_>>();
        observed_popup_pids.sort_unstable();
        observed_popup_pids.dedup();
        probes.push(json!({
            "kind": label,
            "open": editor_op_probe_evidence(open, open_start),
            "close": editor_op_probe_evidence(close, close_start),
            "open_matches": open_matches,
            "close_matches": close_matches,
            "open_observed": open_observed,
            "editor_window_pid": editor_pid,
            "observed_popup_pids": observed_popup_pids,
            "expected_plugin_pid": plugin_pid,
            "plugin_process_confined": process_confined,
            "child_parent_edge_count": child_parent_edges,
            "host_root_owner_edges": owner_host_edges,
            "close_converged": close_converged,
            "pass": pass,
        }));
    }
    let measured_pass = probes
        .iter()
        .all(|probe| probe["pass"].as_bool() == Some(true));
    json!({
        "verdict": if unsupported {
            "Unsupported"
        } else if measured_pass {
            "Pass"
        } else {
            "Fail"
        },
        "capability_after_open": capabilities.map(|caps| format!("{:?}", caps.popup)),
        "capability_note": "the production Opened bitfield conservatively leaves popup unclaimed; these rows measure the explicit SetGuiPopup verbs themselves rather than upgrading the bitfield",
        "probes": probes,
    })
}

fn production_input_log(vst3_input_log: &Path, abi: Abi) -> PathBuf {
    match abi {
        Abi::Vst3 => vst3_input_log.to_path_buf(),
        Abi::Clap => vst3_input_log
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("clap-input-os-messages.jsonl"),
    }
}

/// Whether the bounded journal window shows the composition result
/// reaching the plugin wndproc: either the `WM_IME_COMPOSITION`
/// notification carrying `GCS_RESULTSTR`, or committed text arriving
/// as `WM_CHAR`/`WM_IME_CHAR`. Anything else — composition-string-only
/// traffic, start/end lifecycle without a result — is not delivery of
/// composed text.
fn ime_result_delivery(msgs: &[RawInputMsg]) -> (bool, Vec<String>) {
    const WM_CHAR_ID: u32 = 0x0102;
    const WM_IME_COMPOSITION_ID: u32 = 0x010F;
    const WM_IME_CHAR_ID: u32 = 0x0286;
    const GCS_RESULTSTR_BIT: u32 = 0x0800;
    let mut signals = Vec::new();
    for msg in msgs {
        if msg.msg_id == WM_IME_COMPOSITION_ID && msg.lp & GCS_RESULTSTR_BIT != 0 {
            signals.push("WM_IME_COMPOSITION(GCS_RESULTSTR)".to_string());
        } else if msg.msg_id == WM_CHAR_ID {
            signals.push(format!("WM_CHAR U+{:04X}", msg.wp));
        } else if msg.msg_id == WM_IME_CHAR_ID {
            signals.push(format!("WM_IME_CHAR U+{:04X}", msg.wp));
        }
    }
    (!signals.is_empty(), signals)
}

/// Reports candidate-window lifecycle/position notifications that the
/// bounded journal actually observed. Their absence is evidence only about
/// this driven composition, not about physical typing in another IME state.
fn ime_candidate_notifications(msgs: &[RawInputMsg]) -> Vec<String> {
    const WM_IME_NOTIFY_ID: u32 = 0x0282;
    const IMN_CHANGECANDIDATE: u32 = 3;
    const IMN_CLOSECANDIDATE: u32 = 4;
    const IMN_OPENCANDIDATE: u32 = 5;
    const IMN_SETCANDIDATEPOS: u32 = 9;
    let mut signals = Vec::new();
    for msg in msgs {
        if msg.msg_id != WM_IME_NOTIFY_ID {
            continue;
        }
        let name = match msg.wp {
            IMN_CHANGECANDIDATE => Some("IMN_CHANGECANDIDATE"),
            IMN_CLOSECANDIDATE => Some("IMN_CLOSECANDIDATE"),
            IMN_OPENCANDIDATE => Some("IMN_OPENCANDIDATE"),
            IMN_SETCANDIDATEPOS => Some("IMN_SETCANDIDATEPOS"),
            _ => None,
        };
        if let Some(name) = name {
            signals.push(name.to_string());
        }
    }
    signals
}

/// Triggers the fixture-side IMM32 composition drive on the plugin
/// editor's own thread through one posted window message, then judges
/// only through the fixture's journal: the `ime_drive` marker carries
/// the per-API outcomes and the surrounding records carry whatever
/// `WM_IME_*`/`WM_CHAR` traffic the real OS composition pipeline
/// generated. No `SendInput`, no physical input, and no IMM32 mutation
/// from this orchestrator thread — the composition is driven where it
/// is legal, inside the plugin process itself.
fn production_imm32_probe(editor: u64, abi: Abi, vst3_input_log: &Path) -> Value {
    const IME_DRIVE_MSG: u32 = 0x8042;
    let input_log = production_input_log(vst3_input_log, abi);
    let pid = win32::window_pid(editor);
    let tid = win32::window_thread_id(editor);
    let mark = input_log_mark(&input_log);
    let Ok(previous) = ATTEMPT_COUNTER.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        n.checked_add(1).filter(|next| u32::try_from(*next).is_ok())
    }) else {
        return json!({"verdict":"NotRun","reason":"IME attempt space exhausted"});
    };
    let attempt = u32::try_from(previous + 1).expect("IME attempt is bounded");
    let attempt_match = |record: &Value| {
        record["attempt"].as_u64() == Some(u64::from(attempt))
            && record["hwnd"].as_u64() == Some(editor)
    };
    let start_posted = win32::post_message(editor, CAPTURE_TEST_START_MSG, attempt as usize, 0);
    let start_confirmed = start_posted
        && wait_journal_record(&input_log, mark, 3_000, |record| {
            record["capture_test"].as_str() == Some("start") && attempt_match(record)
        })
        .is_some();
    if !start_posted || !start_confirmed {
        return json!({
            "verdict": "NotRun",
            "reason": if start_posted {
                "fixture journal did not confirm the start marker on the editor thread"
            } else {
                "PostMessageW could not queue the start marker to the editor window"
            },
            "attempt": attempt,
            "input_log": input_log.display().to_string(),
            "start_posted": start_posted,
            "start_confirmed": start_confirmed,
            "editor_owner_pid": pid,
            "editor_owner_tid": tid,
        });
    }

    let drive_posted = win32::post_message(editor, IME_DRIVE_MSG, attempt as usize, 0);
    settle(500);
    let end_posted = win32::post_message(editor, CAPTURE_TEST_END_MSG, attempt as usize, 0);
    let end_confirmed = end_posted
        && wait_journal_record(&input_log, mark, 3_000, |record| {
            record["capture_test"].as_str() == Some("end") && attempt_match(record)
        })
        .is_some();
    settle(100);
    let msgs = raw_input_msgs(&input_log, abi, editor, mark);
    let journal = raw_journal_lines(&input_log, editor, mark);
    let journal_fault = journal
        .iter()
        .any(|record| record["journal_fault"].as_bool() == Some(true));
    let drive_record = journal
        .iter()
        .find(|record| record["ime_drive"].as_str() == Some("complete") && attempt_match(record));
    let drive = drive_record.map(|record| {
        json!({
            "focus_before": record["focus_before"].as_bool(),
            "focus_after": record["focus_after"].as_bool(),
            "foreground_hwnd": record["foreground_hwnd"].as_u64(),
            "foreground_pid": record["foreground_pid"].as_u64(),
            "imm_context": record["imm_context"].as_bool(),
            "open_set": record["open_set"].as_bool(),
            "composition_set": record["composition_set"].as_bool(),
            "complete_notified": record["complete_notified"].as_bool(),
            "ime_observability": record.get("ime_observability").cloned().unwrap_or(Value::Null),
        })
    });
    let (delivered, signals) = ime_result_delivery(&msgs);
    let candidate_notifications = ime_candidate_notifications(&msgs);
    let composition_accepted = drive
        .as_ref()
        .is_some_and(|d| d["composition_set"].as_bool() == Some(true));
    let focus_established = drive
        .as_ref()
        .is_some_and(|d| d["focus_after"].as_bool() == Some(true));
    let focus_fact_missing = drive.as_ref().is_some_and(|d| d["focus_after"].is_null());
    let (verdict, reason) = if journal_fault || !drive_posted || !end_posted || !end_confirmed {
        (
            "NotRun",
            "the journal window is not bounded end-to-end, so the measurement is inconclusive",
        )
    } else if drive.is_none() || focus_fact_missing {
        (
            "NotRun",
            "the fixture journaled no complete ime_drive marker (or a pre-focus marker without focus facts) although the end marker was pumped — fixture/harness version mismatch, not a product defect",
        )
    } else if !composition_accepted {
        (
            "NotRun",
            "the active IME/IMM32 layer refused a programmatic composition string on this machine (no composable IME on the editor thread's input context) — the TSF end-to-end range this represents needs real user input, which this lane forbids",
        )
    } else if delivered {
        (
            "Pass",
            "the OS composition pipeline delivered a result string or committed text to the plugin-owned docked editor window procedure",
        )
    } else if !focus_established {
        (
            "NotRun",
            "the composition was accepted but the fixture could not establish input-plane focus on the editor window (SetFocus did not stick), so non-delivery cannot be attributed: an unfocused window is expected to receive nothing, and the focused prestate is the physical-input range this lane forbids",
        )
    } else {
        (
            "Fail",
            "the editor held input-plane focus and the IME accepted the composition, but no result-string notification or committed text reached the plugin editor window procedure — the same drive passes in-process (real-window-ime baseline), so the delivery boundary breaks at the docked cross-process edge",
        )
    };
    json!({
        "verdict": verdict,
        "reason": reason,
        "attempt": attempt,
        "input_log": input_log.display().to_string(),
        "start_posted": start_posted,
        "start_confirmed": start_confirmed,
        "drive_posted": drive_posted,
        "end_posted": end_posted,
        "end_confirmed": end_confirmed,
        "journal_fault": journal_fault,
        "drive_api_outcomes": drive,
        "composition_accepted": composition_accepted,
        "result_delivery_observed": delivered,
        "result_delivery_signals": signals,
        "candidate_notification_observed": !candidate_notifications.is_empty(),
        "candidate_notifications": candidate_notifications,
        "records": raw_input_msgs_json(&msgs),
        "provenance": "orchestrator posted only the capture-test markers and the test-only IME_DRIVE trigger; the fixture itself drove ImmGetContext/ImmSetOpenStatus/ImmSetCompositionStringW/ImmNotifyIME(CPS_COMPLETE) on the editor thread inside the plugin process, so every WM_IME/WM_CHAR record is the real OS composition pipeline observed by the fixture's own subclass journal; no SendInput, no physical input, no foreign-thread IMM32 mutation, no production wire-vocabulary change",
        "editor_owner_pid": pid,
        "editor_owner_tid": tid,
        "caller_tid": win32::current_thread_id(),
    })
}

fn tsf_hr(record: &Value, key: &str) -> Option<i32> {
    let hex = record[key].as_str()?.strip_prefix("0x")?;
    u32::from_str_radix(hex, 16).ok().map(u32::cast_signed)
}

fn tsf_nonnegative(record: &Value, key: &str) -> bool {
    tsf_hr(record, key).is_some_and(|value| value >= 0)
}

/// Applies the common TSF window verdict lattice to one measured fact
/// object. TSF may hand out empty document/context objects even for a
/// plain HWND, so object presence alone is not evidence of a usable text
/// input path. Only a successful composition start inside the measured
/// focus context is a Pass; a missing object or a rejected composition is
/// a real absence (Fail), while inability to initialize COM/TSF, establish
/// focus, or execute the edit-session measurement is inconclusive
/// (`NotRun`).
fn tsf_window_verdict(facts: &Value) -> (&'static str, &'static str) {
    if !tsf_nonnegative(facts, "com_init_hr")
        || !tsf_nonnegative(facts, "create_thread_mgr_hr")
        || !tsf_nonnegative(facts, "activate_hr")
        || !tsf_nonnegative(facts, "get_focus_hr")
    {
        return (
            "NotRun",
            "COM or TSF thread-manager initialization/query failed on the owning thread, so the absence or presence of a text-input context cannot be attributed",
        );
    }
    if facts["focus_after"].as_bool() != Some(true) {
        return (
            "NotRun",
            "the probe could not establish same-thread input focus on the target window; an unfocused window is expected to have no focus document",
        );
    }
    if facts["focus_restored"].as_bool() != Some(true) {
        return (
            "NotRun",
            "the probe measured the target but failed to restore the prior input focus, so the harness mutation boundary was not preserved",
        );
    }
    if !tsf_nonnegative(facts, "is_thread_focus_hr") {
        return (
            "NotRun",
            "TSF could not report whether the target-owning thread holds TSF input focus, so the focus document cannot be attributed",
        );
    }
    if facts["is_thread_focus"].as_bool() != Some(true) {
        return (
            "Fail",
            "the target held Win32 input focus, but its owning thread did not hold TSF input focus; the target therefore has no TSF text-input path",
        );
    }
    if facts["focus_document_mgr"].as_bool() != Some(true)
        || facts["focus_context"].as_bool() != Some(true)
    {
        return (
            "Fail",
            "the target held input focus and TSF was active on its owning thread, but no focus document manager/context object exists; a plain Win32 window does not automatically provide a TSF text-input context",
        );
    }
    let edit = &facts["focus_context_edit"];
    if !edit.is_object() {
        return (
            "NotRun",
            "a focus context object exists, but the harness could not execute the synchronous composition probe inside it",
        );
    }
    if edit["composition_started"].as_bool() == Some(true) {
        (
            "Pass",
            "the focused target has a TSF focus document/context whose text store accepted a probe composition start",
        )
    } else {
        (
            "Fail",
            "the focused target exposes only a TSF document/context object without a usable composition target: a synchronous edit session was measurable, but composition creation was rejected",
        )
    }
}

fn annotate_tsf_window_facts(mut facts: Value, provenance: &str) -> Value {
    let (verdict, reason) = tsf_window_verdict(&facts);
    facts["verdict"] = json!(verdict);
    facts["reason"] = json!(reason);
    facts["provenance"] = json!(provenance);
    facts
}

/// Runs the fixture-side TSF probe through the same bounded journal
/// protocol as the IMM32 drive. `target` may differ from `editor` only
/// when the target belongs to the editor thread (the floating container
/// case); otherwise the focus fact fails honestly instead of becoming a
/// foreign-thread mutation.
fn production_tsf_journal_probe(
    editor: u64,
    target: u64,
    abi: Abi,
    vst3_input_log: &Path,
) -> Value {
    const TSF_PROBE_MSG: u32 = 0x8043;
    let input_log = production_input_log(vst3_input_log, abi);
    let pid = win32::window_pid(editor);
    let tid = win32::window_thread_id(editor);
    if target != editor && win32::window_thread_id(target) != tid {
        return json!({
            "verdict": "NotRun",
            "reason": "the requested TSF target is not owned by the editor thread used by the bounded journal seam, so probing it would measure foreign-thread state",
            "target_hwnd": target,
            "target_owner_tid": win32::window_thread_id(target),
            "editor_owner_pid": pid,
            "editor_owner_tid": tid,
            "caller_tid": win32::current_thread_id(),
        });
    }
    let mark = input_log_mark(&input_log);
    let Ok(previous) = ATTEMPT_COUNTER.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        n.checked_add(1).filter(|next| u32::try_from(*next).is_ok())
    }) else {
        return json!({"verdict":"NotRun","reason":"TSF attempt space exhausted"});
    };
    let attempt = u32::try_from(previous + 1).expect("TSF attempt is bounded");
    let attempt_match = |record: &Value| {
        record["attempt"].as_u64() == Some(u64::from(attempt))
            && record["hwnd"].as_u64() == Some(editor)
    };
    let start_posted = win32::post_message(editor, CAPTURE_TEST_START_MSG, attempt as usize, 0);
    let start_confirmed = start_posted
        && wait_journal_record(&input_log, mark, 3_000, |record| {
            record["capture_test"].as_str() == Some("start") && attempt_match(record)
        })
        .is_some();
    if !start_posted || !start_confirmed {
        return json!({
            "verdict": "NotRun",
            "reason": if start_posted {
                "fixture journal did not confirm the start marker on the editor thread"
            } else {
                "PostMessageW could not queue the start marker to the editor window"
            },
            "attempt": attempt,
            "input_log": input_log.display().to_string(),
            "start_posted": start_posted,
            "start_confirmed": start_confirmed,
            "editor_owner_pid": pid,
            "editor_owner_tid": tid,
        });
    }

    let probe_posted = win32::post_message(
        editor,
        TSF_PROBE_MSG,
        attempt as usize,
        (target as usize).cast_signed(),
    );
    settle(400);
    let end_posted = win32::post_message(editor, CAPTURE_TEST_END_MSG, attempt as usize, 0);
    let end_confirmed = end_posted
        && wait_journal_record(&input_log, mark, 3_000, |record| {
            record["capture_test"].as_str() == Some("end") && attempt_match(record)
        })
        .is_some();
    settle(100);
    let journal = raw_journal_lines(&input_log, editor, mark);
    let journal_fault = journal
        .iter()
        .any(|record| record["journal_fault"].as_bool() == Some(true));
    let probe_record = journal.iter().find(|record| {
        record["tsf_probe"].as_str() == Some("complete")
            && attempt_match(record)
            && record["target_hwnd"].as_u64() == Some(target)
    });
    let mut out = json!({
        "attempt": attempt,
        "input_log": input_log.display().to_string(),
        "start_posted": start_posted,
        "start_confirmed": start_confirmed,
        "probe_posted": probe_posted,
        "end_posted": end_posted,
        "end_confirmed": end_confirmed,
        "journal_fault": journal_fault,
        "editor_owner_pid": pid,
        "editor_owner_tid": tid,
        "caller_tid": win32::current_thread_id(),
        "provenance": "orchestrator posted only the capture-test markers and the test-only TSF probe trigger; the fixture activated TSF and queried GetFocus/GetTop on the editor thread inside the plugin process, without creating/pushing/associating any TSF document; no SendInput, no physical input, no foreign-thread TSF mutation",
    });
    if journal_fault || !probe_posted || !end_posted || !end_confirmed {
        out["verdict"] = json!("NotRun");
        out["reason"] = json!(
            "the journal window is not bounded end-to-end, so the TSF measurement is inconclusive"
        );
        return out;
    }
    let Some(record) = probe_record else {
        out["verdict"] = json!("NotRun");
        out["reason"] = json!(
            "the fixture journaled no complete tsf_probe marker although the end marker was pumped — fixture/harness version mismatch, not a product defect"
        );
        return out;
    };
    if !record["tsf"].is_object() {
        out["verdict"] = json!("NotRun");
        out["reason"] = json!(
            "the fixture tsf_probe marker lacks the nested TSF fact object — fixture/harness version mismatch, not a product defect"
        );
        return out;
    }
    let facts = annotate_tsf_window_facts(
        record["tsf"].clone(),
        "fixture-reported TSF facts from the target-owning plugin thread",
    );
    out["verdict"] = facts["verdict"].clone();
    out["reason"] = facts["reason"].clone();
    out["facts"] = facts;
    out
}

/// Probes the GPUI host root on the UI thread that owns it. TSF state
/// is thread-local, so querying it from the orchestrator thread would
/// measure the wrong thread even though both live in one process.
fn production_tsf_host_probe(gui: &RealOsGuiTest, host_root: u64) -> Value {
    let owner_tid = win32::window_thread_id(host_root);
    match gui
        .run_os_thread_probe(move || ruviform_plugin_test_input::probe_window_context(host_root))
    {
        Ok(facts) => {
            let mut facts = annotate_tsf_window_facts(
                facts,
                "orchestrator TSF query executed inside a GPUI UI-thread job; no GPUI state was captured or mutated by the probe",
            );
            facts["owner_tid"] = json!(owner_tid);
            facts["job_caller_tid"] = json!(win32::current_thread_id());
            facts
        }
        Err(error) => json!({
            "verdict": "NotRun",
            "reason": "the GPUI UI thread did not execute the bounded TSF probe",
            "error": format!("{error:?}"),
            "owner_tid": owner_tid,
            "job_caller_tid": win32::current_thread_id(),
        }),
    }
}

/// Chooses the legal owning-thread seam for an editor target. In-process
/// editors can be queried directly or through the GPUI UI-thread job;
/// cross-process plugin editors require the fixture journal trigger.
fn production_tsf_editor_probe(
    gui: &RealOsGuiTest,
    editor: u64,
    host_root: u64,
    abi: Abi,
    input_log: &Path,
) -> Value {
    let pid = win32::window_pid(editor);
    let tid = win32::window_thread_id(editor);
    if pid == std::process::id() && tid == win32::current_thread_id() {
        let mut facts = annotate_tsf_window_facts(
            ruviform_plugin_test_input::probe_window_context(editor),
            "direct TSF query on the orchestrator thread that owns the in-process editor HWND",
        );
        facts["owner_pid"] = json!(pid);
        facts["owner_tid"] = json!(tid);
        return facts;
    }
    if pid == std::process::id() && tid == win32::window_thread_id(host_root) {
        return match gui
            .run_os_thread_probe(move || ruviform_plugin_test_input::probe_window_context(editor))
        {
            Ok(facts) => {
                let mut facts = annotate_tsf_window_facts(
                    facts,
                    "TSF query for the in-process editor executed inside the GPUI UI-thread job that owns the HWND",
                );
                facts["owner_pid"] = json!(pid);
                facts["owner_tid"] = json!(tid);
                facts
            }
            Err(error) => json!({
                "verdict": "NotRun",
                "reason": "the GPUI UI thread did not execute the in-process editor TSF probe",
                "error": format!("{error:?}"),
                "owner_pid": pid,
                "owner_tid": tid,
            }),
        };
    }
    production_tsf_journal_probe(editor, editor, abi, input_log)
}

fn measure_tsf_contexts(
    gui: &RealOsGuiTest,
    editor: u64,
    host_root: u64,
    floating_container: u64,
    abi: Abi,
    input_log: &Path,
    arm: Arm,
) -> Value {
    let editor_probe = production_tsf_editor_probe(gui, editor, host_root, abi, input_log);
    let host_root_probe = production_tsf_host_probe(gui, host_root);
    let floating_container_probe = if arm == Arm::Floating && floating_container != 0 {
        let container_tid = win32::window_thread_id(floating_container);
        if win32::window_pid(floating_container) == std::process::id()
            && container_tid == win32::current_thread_id()
        {
            Some(annotate_tsf_window_facts(
                ruviform_plugin_test_input::probe_window_context(floating_container),
                "direct TSF query on the orchestrator thread that owns the floating container HWND",
            ))
        } else if container_tid == win32::window_thread_id(editor) {
            Some(production_tsf_journal_probe(
                editor,
                floating_container,
                abi,
                input_log,
            ))
        } else {
            Some(json!({
                "verdict": "NotRun",
                "reason": "the floating container is not owned by the orchestrator thread or the editor thread used by the bounded journal seam, so no legal thread-affined TSF probe exists",
                "container_owner_pid": win32::window_pid(floating_container),
                "container_owner_tid": container_tid,
                "editor_owner_tid": win32::window_thread_id(editor),
                "caller_tid": win32::current_thread_id(),
            }))
        }
    } else {
        None
    };
    let editor_verdict = editor_probe["verdict"].as_str().unwrap_or("NotRun");
    let (verdict, reason) = match editor_verdict {
        "Pass" => (
            "Pass",
            "the plugin-owned editor window exposes a usable TSF text-input context when focused",
        ),
        "Fail" => (
            "Fail",
            "the plugin-owned editor window does not expose a usable TSF text-input context when focused, so no TSF composition can target it without an application-side text store",
        ),
        _ => (
            "NotRun",
            "the editor-side TSF context measurement was inconclusive",
        ),
    };
    json!({
        "schema": "rf1803-tsf-context/v1",
        "verdict": verdict,
        "reason": reason,
        "editor": editor_probe,
        "host_root": host_root_probe,
        "floating_container": floating_container_probe,
        "harness_empty_context_control": ruviform_plugin_test_input::measure_empty_context_boundary(),
        "automation_boundary": "TSF composition cannot be injected into a foreign window whose focus context has no application text store; empty document/context shells can exist without accepting composition. Creating or associating a document from the harness would measure harness-fabricated state rather than the application, so this lane never does it; a real target must implement a TSF text store/document path before edit sessions or compositions can be driven programmatically.",
        "physical_input_remainder": "candidate-window interaction, conversion choice, caret following, and real typing through a TSF IME remain physical-input validation even if the context prerequisite exists",
    })
}

fn production_ime_probe(
    editor: u64,
    capabilities: Option<EditorCapabilities>,
    abi: Abi,
    input_log: &Path,
) -> Value {
    let imm32 = production_imm32_probe(editor, abi, input_log);
    let preflight = ruviform_ui_gpui::os_ime::preflight(editor);
    let outcome = ruviform_ui_gpui::os_ime::drive_composition(editor, "かな");
    let (outcome_kind, outcome_detail) = match outcome {
        ruviform_ui_gpui::os_ime::OsImeOutcome::Injected { detail, .. } => ("injected", detail),
        ruviform_ui_gpui::os_ime::OsImeOutcome::Unsupported { reason } => ("unsupported", reason),
        ruviform_ui_gpui::os_ime::OsImeOutcome::EnvironmentBlocked { detail } => {
            ("environment_blocked", detail)
        }
        ruviform_ui_gpui::os_ime::OsImeOutcome::NotRun { reason } => ("not_run", reason),
        other => ("not_run", format!("unlisted outcome: {other:?}")),
    };
    let capability = capabilities.map(|caps| caps.ime);
    let capability_supported = capability == Some(ruviform_plugin_host::Support::Supported);
    let imm32_verdict = imm32["verdict"].as_str().unwrap_or("Fail");
    json!({
        "verdict": imm32_verdict,
        "scope": "OS-generated IMM32 composition delivery to the plugin-owned docked editor window, driven legally on the editor thread inside the plugin process and observed by the fixture journal",
        "capability_after_open": capability.map(|support| format!("{support:?}")),
        "capability_supported": capability_supported,
        "ownership_contract": "the plugin process owns the editor HWND and its input context; the host owns the slot/focus container. IME composition is an OS-input-plane concern that terminates at the plugin-owned HWND; this lane measures whether composition text crosses that final boundary.",
        "imm32_drive": imm32,
        "host_wire": {
            "verdict": "Unsupported",
            "reason": "the production wire vocabulary has no IME composition mutation or text-input verb; SendGuiKey remains a synthetic key event and cannot represent composition state",
        },
        "tsf_end_to_end": {
            "verdict": "NotRun",
            "reason": "real user typing through a TSF IME end-to-end (focus acquisition, candidate window, conversion) is physical-input-equivalent and this issue forbids physical input/SendInput; the IMM32-programmatic stage above is the measurable core of the same delivery boundary",
        },
        "foreign_thread_drive_evidence": {
            "preflight": {
                "effective": preflight.effective,
                "checks": preflight.checks.iter().map(|check| json!({
                    "family": check.family,
                    "effective": check.effective,
                    "detail": check.detail,
                })).collect::<Vec<_>>(),
            },
            "drive": {
                "outcome": outcome_kind,
                "detail": outcome_detail,
                "editor_owner_tid": window_thread(editor),
                "caller_tid": win32::current_thread_id(),
            },
            "boundary": "the orchestrator-side IMM32 lane refuses the foreign-thread target before any mutation — recorded here as evidence for why the fixture-side drive is the only legal composition injection in this topology",
        },
        "measurement_boundary": "Pass means the OS composition pipeline itself delivered a result string or committed text to the plugin-owned docked editor window procedure after a real ImmSetCompositionStringW drive. It does not claim TSF end-to-end routing from physical typing, which stays NotRun above, and it does not promote host-wire keys to IME.",
        "fixture_oracle": "test_editor subclasses its own editor HWND only when the lane opt-in journal variable is set and records the IME/keyboard window messages it actually receives",
    })
}

/// Measures IME continuation when two instances of the production fixture
/// are bundled onto one runner process and therefore share the runner UI
/// thread. The production lane's normal isolation remains per-instance;
/// this probe intentionally registers a separate bundled route because the
/// input owner is thread-scoped. Pass requires both simultaneous docked
/// editors to receive the real fixture-driven composition commit and the
/// shared UI thread to own exactly one dedicated input-owner window.
#[expect(clippy::too_many_lines)]
fn production_multi_instance_ime_probe(
    gui: &RealOsGuiTest,
    lease: ParentSlotLease,
    container_hwnd: u64,
    host_root: u64,
    abi: Abi,
    fixture: &Fixture,
    input_log: &Path,
) -> Value {
    let measurement = (|| -> Result<Value, String> {
        let (mut spec, runner_file, runner_evidence) =
            l1_out_of_process_spec(Arm::Production, abi, fixture)?;
        spec.isolation = OutOfProcessIsolation::Bundled;
        let mut host = PluginHost::new();
        host.register_out_of_process(spec)
            .map_err(|error| format!("register bundled production route: {error}"))?;
        let first = instantiate_l1(&mut host, fixture, &runner_file, &[])?;
        let mut cleanup = BundledMultiInstanceCleanup {
            host,
            handles: vec![first.handle],
            opens: Vec::new(),
        };
        let second = instantiate_l1(&mut cleanup.host, fixture, &runner_file, &[])?;
        cleanup.handles.push(second.handle);
        drive_to_processing(&mut cleanup.host, first.handle)
            .map_err(|error| format!("drive first instance to processing: {error}"))?;
        drive_to_processing(&mut cleanup.host, second.handle)
            .map_err(|error| format!("drive second instance to processing: {error}"))?;

        let first_open = open_l1_session_excluding(
            &mut cleanup.host,
            gui,
            first.handle,
            lease,
            Arm::Production,
            abi,
            first.child_pid,
            container_hwnd,
            host_root,
            &[],
        )
        .map_err(|error| format!("open first bundled editor: {error}"))?;
        let first_editor = first_open.editor;
        cleanup.opens.push(first_open);
        let first_pid = win32::window_pid(first_editor);
        let first_thread = window_thread(first_editor);
        let second_open = open_l1_session_excluding(
            &mut cleanup.host,
            gui,
            second.handle,
            lease,
            Arm::Production,
            abi,
            Some(first_pid),
            container_hwnd,
            host_root,
            &[first_editor],
        )
        .map_err(|error| format!("open second bundled editor: {error}"))?;
        let second_editor = second_open.editor;
        cleanup.opens.push(second_open);
        let second_pid = win32::window_pid(second_editor);
        let second_thread = window_thread(second_editor);

        let input_owner_hwnds: Vec<u64> = win32::enum_windows()
            .into_iter()
            .filter(|&hwnd| {
                class_is(hwnd, "RuviformL1GuiInputOwner")
                    && win32::window_pid(hwnd) == first_pid
                    && window_thread(hwnd) == first_thread
            })
            .collect();
        let input_owner_facts: Vec<Value> = input_owner_hwnds
            .iter()
            .map(|&hwnd| hwnd_facts(hwnd))
            .collect();
        let input_owner_hidden_unowned = input_owner_hwnds.iter().all(|&hwnd| {
            !win32::is_visible(hwnd) && direct_parent(hwnd) == 0 && owner_handle(hwnd) == 0
        });
        let first_editor_facts = hwnd_facts(first_editor);
        let second_editor_facts = hwnd_facts(second_editor);
        let first_ime = production_ime_probe(first_editor, None, abi, input_log);
        let second_ime = production_ime_probe(second_editor, None, abi, input_log);

        let same_runner_process = first_pid != 0 && first_pid == second_pid;
        let same_ui_thread = first_thread != 0 && first_thread == second_thread;
        let distinct_editors = first_editor != 0 && first_editor != second_editor;
        let one_input_owner = input_owner_hwnds.len() == 1;
        let first_ime_pass = first_ime["verdict"].as_str() == Some("Pass");
        let second_ime_pass = second_ime["verdict"].as_str() == Some("Pass");

        let second_close = cleanup.close_last_open(second.handle);
        let first_close = cleanup.close_last_open(first.handle);
        let second_teardown = cleanup.teardown_handle_at(1);
        let first_teardown = cleanup.teardown_handle_at(0);
        let closes_ok = [first_close.as_ref(), second_close.as_ref()]
            .into_iter()
            .all(|close| {
                close.is_some_and(|close| {
                    close["close"].as_str() == Some("ok")
                        && close["end_session"].as_str() == Some("ok")
                })
            });
        let teardowns_ok = [first_teardown.as_ref(), second_teardown.as_ref()]
            .into_iter()
            .all(|teardown| {
                teardown.is_some_and(|teardown| teardown["slot_freed"].as_bool() == Some(true))
            });
        let pass = same_runner_process
            && same_ui_thread
            && distinct_editors
            && one_input_owner
            && input_owner_hidden_unowned
            && first_ime_pass
            && second_ime_pass
            && closes_ok
            && teardowns_ok;
        Ok(json!({
            "verdict": if pass { "Pass" } else { "Fail" },
            "scope": "two simultaneous production docked instances bundled onto one runner process/UI thread; fixture-driven IMM32 composition delivery is measured independently on each editor",
            "runner_file": runner_file,
            "runner": runner_evidence,
            "instances": {
                "first": {
                    "handle": format!("{:?}", first.handle),
                    "instantiate_child_pid": first.child_pid,
                    "editor": first_editor,
                    "editor_facts": first_editor_facts,
                    "ime": first_ime,
                },
                "second": {
                    "handle": format!("{:?}", second.handle),
                    "instantiate_child_pid": second.child_pid,
                    "editor": second_editor,
                    "editor_facts": second_editor_facts,
                    "ime": second_ime,
                },
            },
            "topology": {
                "same_runner_process": same_runner_process,
                "same_ui_thread": same_ui_thread,
                "distinct_editors": distinct_editors,
                "first_pid": first_pid,
                "second_pid": second_pid,
                "first_tid": first_thread,
                "second_tid": second_thread,
            },
            "input_owner": {
                "class": "RuviformL1GuiInputOwner",
                "matches": input_owner_facts,
                "exactly_one_on_shared_ui_thread": one_input_owner,
                "hidden_unparented_and_unowned": input_owner_hidden_unowned,
            },
            "cleanup": {
                "first_close": first_close,
                "second_close": second_close,
                "first_teardown": first_teardown,
                "second_teardown": second_teardown,
            },
        }))
    })();
    match measurement {
        Ok(metrics) => metrics,
        Err(error) => json!({
            "verdict": "Fail",
            "scope": "two simultaneous production docked instances bundled onto one runner process/UI thread",
            "runtime_outcome": error,
        }),
    }
}

/// Measures the observable accessibility boundary of the production
/// docked editor with client-side UIA queries only. The measurable
/// contract under test is narrow and honest: an assistive-technology
/// client must be able to see the plugin-owned editor HWND as a UIA
/// element, and the control-view parent chain must connect that
/// element back to the host-owned window tree. Content-level
/// accessibility (roles and names *inside* the plugin UI) is a
/// separate row and stays Unsupported because the fixture window has
/// no semantic content and no production contract defines who owns it.
fn production_accessibility_probe(editor: u64, container: u64, host_root: u64) -> Value {
    let observation = uia::inspect(editor, container, host_root);
    if let Some(error) = observation["environment_error"].as_str() {
        return json!({
            "verdict": "NotRun",
            "reason": error,
            "editor_facts": hwnd_facts(editor),
            "observation": observation,
        });
    }
    let element_present = observation["editor_element_present"].as_bool() == Some(true);
    let element_hwnd_matches =
        observation["editor_element"]["native_hwnd"].as_u64() == Some(editor);
    let chain = &observation["parent_chain"];
    let reaches_host = chain["reaches_host"].as_bool() == Some(true);
    let verdict = if !element_present || !element_hwnd_matches || !reaches_host {
        "Fail"
    } else {
        "Pass"
    };
    json!({
        "verdict": verdict,
        "scope": "HWND-level UIA exposure of the plugin-owned docked editor window and its control-view connectivity to the host window tree",
        "editor_facts": hwnd_facts(editor),
        "observation": observation,
        "pass_conditions": {
            "editor_element_present": element_present,
            "element_native_hwnd_matches_editor": element_hwnd_matches,
            "control_view_chain_reaches_host": reaches_host,
        },
        "ownership_boundary": "the host owns the a11y projection of its shell chrome and the dock slot container; the plugin process owns whatever accessibility its editor window exposes. This lane measures whether the OS bridges the two across the reparented-HWND boundary. Content inside the plugin window is a plugin responsibility.",
        "plugin_content": {
            "verdict": "Unsupported",
            "reason": "the fixture editor window carries no semantic content (no controls, roles, or names inside its client area) and no production contract yet defines whether the host projects a surrogate node or the plugin owns platform accessibility for its UI contents; WM_GETOBJECT evidence above records whether the fixture itself registers a custom accessible object",
        },
        "measurement_boundary": "client-side UIA queries from the orchestrator process only; no provider registration, no focus or input mutation, and no claim about content-level semantics inside the plugin window",
        "followup_issue_candidate": "define whether the host projects a surrogate a11y node or the plugin owns platform accessibility for editor contents, then extend this oracle to content-level properties",
    })
}

/// Issues the editor-operation family while the editor UI thread is
/// already wedged. These rows do not claim the fault began inside the
/// operation; they measure whether focus/resize/visibility/popup verbs
/// remain independently answerable once the editor message plane is
/// stopped, which is the propagation question #1726 asks.
fn probe_editor_ops_during_ui_stop(
    host: &mut PluginHost,
    opened: &mut OpenL1Session,
    handle: PluginHandle,
) -> Value {
    let mut out = json!({
        "provenance": "host-wire editor-ops commands after the UI-stop trigger; each elapsed time includes the bounded command timeout when the child cannot answer",
        "fault_phase": "post-ui-stop operation delivery",
    });
    {
        let mut ops = L1EditorOps::new(host, handle);
        if let Some(session) = opened.sessions.session_mut(opened.session_id) {
            let start = Instant::now();
            let resize = session.set_size(&mut ops, editor_size(384.0, 288.0));
            out["resize"] = editor_op_probe_evidence(resize, start);

            let start = Instant::now();
            let hide = session.set_visibility(&mut ops, false);
            out["visibility_hide"] = editor_op_probe_evidence(hide, start);

            let start = Instant::now();
            let show = session.set_visibility(&mut ops, true);
            out["visibility_show"] = editor_op_probe_evidence(show, start);

            let start = Instant::now();
            let focus = session.set_focus(&mut ops, true);
            out["focus"] = editor_op_probe_evidence(focus, start);

            let start = Instant::now();
            let focus_target = session.set_focus_target(&mut ops, GuiFocusTarget::Editor);
            out["focus_target_editor"] = editor_op_probe_evidence(focus_target, start);

            let start = Instant::now();
            let popup_open = session.set_popup(&mut ops, GuiPopupKind::ChildWindow, true);
            out["popup_child_open"] = editor_op_probe_evidence(popup_open, start);

            let start = Instant::now();
            let popup_close = session.set_popup(&mut ops, GuiPopupKind::ChildWindow, false);
            out["popup_child_close"] = editor_op_probe_evidence(popup_close, start);
        } else {
            out["error"] = json!("editor session missing before post-stop operation probes");
        }
    }
    out
}

/// Exercises the healthy pre-fault mutation family that can re-add an
/// input-queue attachment after B1's initial detach. B0 receives the same
/// mutations as a control without attempting detach; B1 follows each one
/// with the same FALSE-detach probe. Whether a TRUE repeat means
/// re-attachment is decided only through `input-queue-api-control`'s
/// repeated-detach semantics; this function records raw evidence and does
/// not promote the probe to a proof by itself.
#[expect(clippy::too_many_arguments)]
fn probe_input_queue_reattachment(
    host: &mut PluginHost,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    opened: &mut OpenL1Session,
    handle: PluginHandle,
    parent: u64,
    editor: u64,
    maintain_detach: bool,
) -> Value {
    let mut probes = Vec::new();

    if let Some(session) = opened.sessions.session_mut(opened.session_id) {
        let mut ops = L1EditorOps::new(host, handle);
        let start = Instant::now();
        let focus = session.set_focus(&mut ops, true);
        let focus_evidence = editor_op_probe_evidence(focus, start);
        settle(160);
        probes.push(json!({
            "mutation": "wire-editor-set-focus",
            "provenance": "host-wire SetGuiFocus(true) while the child is healthy; no physical input",
            "api": focus_evidence,
            "detach_probe": input_queue_mutation_probe("after-wire-editor-set-focus", parent, editor, maintain_detach),
        }));
    } else {
        probes
            .push(json!({"mutation": "wire-editor-set-focus", "error": "editor session missing"}));
    }

    let start = Instant::now();
    let focus_request = gui.request_focus(window, true);
    settle(240);
    let foreground = gui.os_foreground_state(window);
    probes.push(json!({
        "mutation": "host-window-focus-request",
        "provenance": "RealOsGuiTest::request_focus(true), queued onto the GPUI app thread that owns the host window; OS foreground is measured independently and no physical input is used",
        "api": {
            "request_status": status(focus_request.as_ref()),
            "request_error": focus_request.err().map(|e| format!("{e:?}")),
            "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
            "os_foreground_after_settle": foreground_state_json(foreground),
        },
        "detach_probe": input_queue_mutation_probe("after-host-window-focus-request", parent, editor, maintain_detach),
    }));

    if let Some(session) = opened.sessions.session_mut(opened.session_id) {
        let mut ops = L1EditorOps::new(host, handle);
        for (kind, label) in [
            (GuiPopupKind::ChildWindow, "child-window"),
            (GuiPopupKind::Dialog, "dialog"),
        ] {
            let start = Instant::now();
            let open = session.set_popup(&mut ops, kind, true);
            let open_evidence = editor_op_probe_evidence(open, start);
            settle(180);
            probes.push(json!({
                "mutation": format!("wire-popup-{label}-open"),
                "provenance": "host-wire SetGuiPopup open while the child is healthy; popup/owner topology is measured before the UI-stop fault",
                "api": open_evidence,
                "aux_windows": fixture_aux_window_facts(editor),
                "detach_probe": input_queue_mutation_probe(&format!("after-popup-{label}-open"), parent, editor, maintain_detach),
            }));
            let start = Instant::now();
            let close = session.set_popup(&mut ops, kind, false);
            let close_evidence = editor_op_probe_evidence(close, start);
            settle(120);
            probes.push(json!({
                "mutation": format!("wire-popup-{label}-close"),
                "provenance": "host-wire SetGuiPopup close; repeated detach evidence distinguishes transient owner/focus coupling from a surviving edge",
                "api": close_evidence,
                "aux_windows": fixture_aux_window_facts(editor),
                "detach_probe": input_queue_mutation_probe(&format!("after-popup-{label}-close"), parent, editor, maintain_detach),
            }));
        }
    } else {
        probes.push(json!({"mutation": "wire-focus-popup", "error": "editor session missing"}));
    }

    let final_detach_probe = probes
        .last()
        .map_or(Value::Null, |probe| probe["detach_probe"].clone());
    let false_detach_succeeded_stages: Vec<Value> = probes
        .iter()
        .filter(|probe| {
            probe["detach_probe"]["either_false_call_succeeded"].as_bool() == Some(true)
        })
        .map(|probe| json!(probe["detach_probe"]["stage"]))
        .collect();
    json!({
        "schema": "rf1731-b1-input-queue/v1",
        "initial_detach": opened.metrics["input_queue"],
        "mutation_probes": probes,
        "final_detach_probe": final_detach_probe,
        "false_detach_succeeded_stages": false_detach_succeeded_stages,
        "popup_topology_rule": "popup parent/owner/tid facts are recorded per mutation; cross-process owner-popup inference is valid only where those facts actually show a cross-process owner edge",
        "ime": {
            "verdict": "NotRun",
            "reason": "the test_editor fixture and wire surface expose no IME mutation hook; IME reattachment remains an unmeasured risk rather than a Pass",
        },
        "sync_wait_inventory": [
            "AttachThreadInput calls are synchronous Win32 API calls and their elapsed time is recorded per call",
            "wire focus/popup mutations use the existing bounded editor command path; elapsed time and timeout failure are recorded per verb",
            "host focus uses the GPUI app-thread request path (15 s driver command bound) plus bounded OS foreground observation; no direct foreign-thread SetFocus mutation is attempted",
        ],
    })
}

fn wait_failed_l1(host: &mut PluginHost, handle: PluginHandle, timeout: Duration) -> Value {
    let deadline = Instant::now() + timeout;
    let mut notifications = Vec::new();
    loop {
        while let Some(notification) = host.try_recv_notification() {
            if let HostNotification::InstanceFailed {
                handle: failed,
                exit,
                cause,
                ..
            } = notification
            {
                notifications.push(json!({
                    "handle": format!("{failed:?}"),
                    "target": failed == handle,
                    "exit": format!("{exit:?}"),
                    "cause": format!("{cause:?}"),
                }));
                if failed == handle {
                    return json!({"failed": true, "notifications": notifications});
                }
            }
        }
        if matches!(host.lifecycle_state(handle), Some(LifecycleState::Failed)) {
            return json!({"failed": true, "notifications": notifications, "lifecycle": "Failed"});
        }
        if Instant::now() >= deadline {
            return json!({
                "failed": false,
                "notifications": notifications,
                "lifecycle": host.lifecycle_state(handle).map(|s| format!("{s:?}")),
            });
        }
        settle(30);
    }
}

fn destroy_l1_instance(host: &mut PluginHost, handle: PluginHandle) -> Value {
    let stop = host.execute(HostCommand::StopProcessing { handle });
    let deactivate = host.execute(HostCommand::Deactivate { handle });
    let destroy = host.execute(HostCommand::Destroy { handle });
    json!({
        "stop_processing": status(stop.as_ref()),
        "deactivate": status(deactivate.as_ref()),
        "destroy": status(destroy.as_ref()),
        "destroy_error": destroy.err().map(|e| format!("{e}")),
        "slot_freed": host.lifecycle_state(handle).is_none(),
    })
}

fn summarize_observer_file(path: &Path) -> Value {
    let Ok(text) = std::fs::read_to_string(path) else {
        return json!({"ok": false, "error": "observer evidence file missing or unreadable", "path": path.display().to_string()});
    };
    let mut samples = 0_u32;
    let mut root_failures = 0_u32;
    let mut editor_failures = 0_u32;
    let mut child_dead = 0_u32;
    let mut max_root_ms = 0.0_f64;
    for line in text.lines() {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["event"].as_str() != Some("sample") {
            continue;
        }
        samples += 1;
        if row["root"]["probe_error"].is_string() || row["root"]["alive"].as_bool() != Some(true) {
            root_failures += 1;
        }
        if row["editor"]["probe_error"].is_string()
            || row["editor"]["alive"].as_bool() != Some(true)
        {
            editor_failures += 1;
        }
        if row["child_pid_alive"].as_bool() == Some(false) {
            child_dead += 1;
        }
        max_root_ms = max_root_ms.max(row["root"]["probe_ms"].as_f64().unwrap_or(0.0));
    }
    json!({
        "ok": samples > 0,
        "path": path.display().to_string(),
        "samples": samples,
        "root_probe_failure_samples": root_failures,
        "editor_probe_failure_or_gone_samples": editor_failures,
        "child_dead_samples": child_dead,
        "max_root_probe_ms": max_root_ms,
        "host_ui_responsive_throughout": samples > 0 && root_failures == 0,
    })
}

#[expect(clippy::too_many_arguments)]
fn run_fault_case(
    recorder: &mut Recorder,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    arm: Arm,
    fixture: &Fixture,
    input_log: &Path,
    kind: FaultKind,
) {
    let case = format!("fault-{}-{}-{}", kind.name(), abi.name(), arm.name());
    let mut verdict = "Fail";
    let native_lease = match lease_native_slot(gui, window, view) {
        Ok(native_lease) => native_lease,
        Err(error) => {
            recorder.row(
                &case,
                "Fail",
                json!({
                    "abi": abi.name(),
                    "arm": arm.name(),
                    "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently",
                    "runtime_outcome": error,
                }),
            );
            return;
        }
    };
    let parent_slot_lease = native_lease.session;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let mut metrics = (|| -> Result<Value, String> {
        let (mut host, runner_file) = make_l1_host(arm, abi, fixture)?;
        let affected_env: Vec<(&str, String)> = match kind {
            FaultKind::UiStop => {
                vec![("RVF_TEST_EDITOR_HANG_ON_KEYDOWN", format!("0x{KEY_X:02x}"))]
            }
            _ => vec![],
        };
        let mut affected_env = affected_env;
        if arm.uses_b0_runner() {
            affected_env.push(("RVF_B0_PLUGIN_ABI", abi.name().to_string()));
        }
        let affected = instantiate_l1(&mut host, fixture, &runner_file, &affected_env)?;
        let sibling_env: Vec<(&str, String)> = if arm.uses_b0_runner() {
            vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())]
        } else {
            vec![]
        };
        let sibling = instantiate_l1(&mut host, fixture, &runner_file, &sibling_env)?;
        drive_to_processing(&mut host, affected.handle)?;
        drive_to_processing(&mut host, sibling.handle)?;
        // Do not pre-drain the L1 ring through the in-place host surface here:
        // the detached endpoint leg keeps that block counter, and the pump's
        // observed initial warmup prefix is how the harness establishes the
        // actual lookahead horizon before injecting a fault. The pump's own
        // 400 ms settle below is the audio warmup for this measurement.
        let mut opened = open_l1_session(
            &mut host,
            gui,
            affected.handle,
            parent_slot_lease,
            arm,
            abi,
            affected.child_pid,
            container_hwnd,
            host_root,
        )?;
        let opened_editor = opened.editor;
        let input_queue_reattachment =
            if matches!(arm, Arm::B0 | Arm::B1) && kind == FaultKind::UiStop {
                probe_input_queue_reattachment(
                    &mut host,
                    gui,
                    window,
                    &mut opened,
                    affected.handle,
                    container_hwnd,
                    opened_editor,
                    arm == Arm::B1,
                )
            } else {
                Value::Null
            };
        let bounds = EndpointBounds {
            max_frames: BLOCK_FRAMES_U32,
            channels: 2,
        };
        let affected_endpoint = host
            .prepare_endpoint(affected.handle, bounds)
            .map_err(|e| format!("prepare affected endpoint: {e}"))?;
        let sibling_endpoint = host
            .prepare_endpoint(sibling.handle, bounds)
            .map_err(|e| format!("prepare sibling endpoint: {e}"))?;
        let affected_pump = start_pump(affected_endpoint);
        let sibling_pump = start_pump(sibling_endpoint);
        settle(400);
        let observer_path = input_log
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("observer-{case}.jsonl"));
        let mut observer = spawn_observer(
            &observer_path,
            host_root,
            opened.editor,
            affected.child_pid,
            if kind == FaultKind::UiStop {
                Duration::from_millis(6500)
            } else {
                Duration::from_millis(2800)
            },
        )?;
        let affected_lookahead_blocks = infer_lookahead_blocks(&affected_pump.all_samples())
            .ok_or("affected pump did not expose a complete initial latency-warmup prefix")?;
        let affected_mark = affected_pump.mark();
        let sibling_mark = sibling_pump.mark();
        let trigger_start = Instant::now();
        let (trigger, mut affected_fault_submissions) = match kind {
            FaultKind::UiStop => {
                let result = opened
                    .sessions
                    .session_mut(opened.session_id)
                    .map(|session| {
                        let mut ops = L1EditorOps::new(&mut host, affected.handle);
                        session.send_key(&mut ops, key_x(GuiKeyDirection::Down))
                    });
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "wire SendGuiKey VK_X to the VST3 editor; the fixture's editor thread enters its explicit wedge hook",
                        "provenance": "host-wire synthetic key; no physical input",
                        "api": result.map(|r| status(r.as_ref())),
                    }),
                    Vec::new(),
                )
            }
            FaultKind::ProcessHang => {
                let submissions = controlled_fault_submissions(
                    &host,
                    affected.handle,
                    &affected_pump,
                    FAULT_HANG,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 3.375 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
            FaultKind::ProcessAbort => {
                let submissions = controlled_fault_submissions(
                    &host,
                    affected.handle,
                    &affected_pump,
                    FAULT_ABORT,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 1.125 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
        };
        let operations_during_ui_stop = if kind == FaultKind::UiStop {
            probe_editor_ops_during_ui_stop(&mut host, &mut opened, affected.handle)
        } else {
            Value::Null
        };
        settle(1350);
        let trigger_elapsed_ms = trigger_start.elapsed().as_secs_f64() * 1000.0;
        let affected_samples = affected_pump.all_samples();
        for submission in &mut affected_fault_submissions {
            submission.horizon_dropped = evaluate_fault_submission_horizon(
                &affected_samples,
                submission.seq,
                affected_lookahead_blocks,
            );
        }
        let (affected_before, affected_after) = affected_pump.snapshot_since(affected_mark, 4);
        let (sibling_before, sibling_after) = sibling_pump.snapshot_since(sibling_mark, 4);
        let affected_pump_joined = affected_pump.stop();
        let sibling_pump_joined = sibling_pump.stop();
        let observer_status = observer.wait().is_ok_and(|status| status.success());
        let observer_summary = summarize_observer_file(&observer_path);

        let pre_kill_lifecycle = host
            .lifecycle_state(affected.handle)
            .map(|s| format!("{s:?}"));
        let failed_before_external =
            wait_failed_l1(&mut host, affected.handle, Duration::from_millis(250));
        let external_kill = if failed_before_external["failed"].as_bool() == Some(true) {
            json!({"needed": false})
        } else {
            let result = host.kill_child(affected.handle);
            json!({
                "needed": true,
                "api": status(result.as_ref()),
                "error": result.err().map(|e| format!("{e}")),
                "provenance": "host-owned safe child termination; no OS force-kill helper",
            })
        };
        let failure = wait_failed_l1(&mut host, affected.handle, Duration::from_secs(3));
        let editor_gone = wait_window_gone(opened.editor);
        let close = close_l1_session(
            &mut host,
            &mut opened.sessions,
            opened.session_id,
            affected.handle,
        );
        let affected_destroy = destroy_l1_instance(&mut host, affected.handle);
        let sibling_destroy = destroy_l1_instance(&mut host, sibling.handle);

        let recovery_instance = instantiate_l1(&mut host, fixture, &runner_file, &sibling_env);
        let recovery = match recovery_instance {
            Ok(recovered) => {
                let drive = drive_to_processing(&mut host, recovered.handle);
                if drive.is_ok() {
                    for _ in 0..4 {
                        let _ = audio_block(&mut host, recovered.handle, empty_events());
                    }
                    let audio = endpoint_audio_series(&mut host, recovered.handle, 8);
                    let audio_observed_exact_blocks =
                        audio["observed_exact_pass_through_blocks"].clone();
                    let destroy = destroy_l1_instance(&mut host, recovered.handle);
                    json!({
                        "instantiated": true,
                        "child_pid": recovered.child_pid,
                        "drive": "ok",
                        "audio": audio,
                        "audio_exact_blocks": audio_observed_exact_blocks,
                        "audio_exact_blocks_meaning": "observed_exact_pass_through_blocks under the RT endpoint provenance model",
                        "destroy": destroy,
                    })
                } else {
                    json!({"instantiated": true, "child_pid": recovered.child_pid, "drive_error": drive.err()})
                }
            }
            Err(error) => json!({"instantiated": false, "error": error}),
        };
        let distinct_dedicated_children = match (affected.child_pid, sibling.child_pid) {
            (Some(affected_pid), Some(sibling_pid)) => affected_pid != sibling_pid,
            _ => false,
        };
        let dropped_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.counter_dropped)
            .count();
        let delivered_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.delivered)
            .count();
        let fault_horizon_consistent = affected_fault_submissions
            .iter()
            .all(fault_horizon_consistent);
        let fault_submit_complete = match kind {
            FaultKind::UiStop => true,
            FaultKind::ProcessHang => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_HANG.to_bits()
                    })
                    && fault_horizon_consistent
            }
            FaultKind::ProcessAbort => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_ABORT.to_bits()
                    })
                    && fault_horizon_consistent
            }
        };
        let abort_exited_without_external_kill =
            kind != FaultKind::ProcessAbort || external_kill["needed"].as_bool() == Some(false);
        let first_delivered_fault_seq = affected_fault_submissions
            .iter()
            .find_map(|submission| submission.delivered.then_some(submission.seq));
        let observed_after_delivered_fault_grace =
            first_delivered_fault_seq.map_or(usize::MAX, |fault_seq| {
                affected_after
                    .iter()
                    .filter(|sample| sample.seq > fault_seq.saturating_add(8) && sample.observed)
                    .count()
            });
        let process_hang_audio_ceased = kind != FaultKind::ProcessHang
            || (first_delivered_fault_seq.is_some() && observed_after_delivered_fault_grace == 0);
        let evidence_complete = observer_summary["ok"].as_bool() == Some(true)
            && distinct_dedicated_children
            && fault_submit_complete
            && abort_exited_without_external_kill
            && process_hang_audio_ceased
            && !affected_after.is_empty()
            && !sibling_after.is_empty()
            && failure["failed"].as_bool() == Some(true)
            && recovery["audio_exact_blocks"]
                .as_u64()
                .is_some_and(|count| count > 0)
            && recovery["audio"]["errors"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && sibling_destroy["slot_freed"].as_bool() == Some(true);
        if evidence_complete {
            verdict = "Pass";
        }
        Ok(json!({
            "lease": {
                "raw": parent_slot_lease.raw(),
                "slot_index": (parent_slot_lease.raw() >> 32) as u32,
                "sequence": (parent_slot_lease.raw() & 0xffff_ffff) as u32,
                "container_hwnd": container_hwnd,
                "container_facts": hwnd_facts(container_hwnd),
                "host_root": host_root,
                "host_root_facts": hwnd_facts(host_root),
            },
            "artifact": fixture.evidence,
            "instances": {
                "affected": {"handle": format!("{:?}", affected.handle), "child_pid": affected.child_pid},
                "sibling": {"handle": format!("{:?}", sibling.handle), "child_pid": sibling.child_pid},
                "distinct_dedicated_children": distinct_dedicated_children,
            },
            "attach": opened.metrics,
            "input_queue_reattachment": input_queue_reattachment,
            "trigger": trigger,
            "operations_during_ui_stop": operations_during_ui_stop,
            "trigger_elapsed_ms": trigger_elapsed_ms,
            "audio": {
                "measurement_model": "independent RT endpoint pump threads; exact input bit identity plus ProcessOutcomeProvenance separate real child renders from bounded fallback output; fault delivery is measured by a paused one-block dropped-submit counter handshake and corroborated at seq+lookahead",
                "affected_before": summarize_samples(&affected_before),
                "affected_after": summarize_samples(&affected_after),
                "affected_fault_submissions": affected_fault_submissions
                    .iter()
                    .map(fault_submission_json)
                    .collect::<Vec<_>>(),
                "affected_fault_submit_dropped_attempts": dropped_fault_submissions,
                "affected_fault_delivered_submissions": delivered_fault_submissions,
                "affected_fault_horizon_consistent": fault_horizon_consistent,
                "affected_fault_submit_complete": fault_submit_complete,
                "process_abort_exited_without_external_kill": abort_exited_without_external_kill,
                "first_delivered_fault_seq": first_delivered_fault_seq,
                "observed_after_delivered_fault_grace": observed_after_delivered_fault_grace,
                "process_hang_audio_ceased": process_hang_audio_ceased,
                "sibling_before": summarize_samples(&sibling_before),
                "sibling_after": summarize_samples(&sibling_after),
                "affected_pump_joined": affected_pump_joined,
                "sibling_pump_joined": sibling_pump_joined,
                "affected_lookahead_blocks": affected_lookahead_blocks,
                "lookahead_carryover_blocks_excluded": 4,
            },
            "host_ui": {
                "observer": observer_summary,
                "observer_process_success": observer_status,
                "probe_provenance": "independent observer process using SendMessageTimeoutW(WM_NULL); query-only window/process reads",
            },
            "failure": {
                "pre_kill_lifecycle": pre_kill_lifecycle,
                "before_external_kill": failed_before_external,
                "external_safe_kill": external_kill,
                "failed_wait": failure,
                "editor_window_destroyed_after_failure": editor_gone,
            },
            "cleanup": {
                "close": close,
                "affected_destroy": affected_destroy,
                "sibling_destroy": sibling_destroy,
                "lease_release": Value::Null,
            },
            "recovery": recovery,
        }))
    })();
    let lease_release = release_native_slot(gui, window, &native_lease);
    if !native_slot_release_ok(&lease_release) {
        verdict = "Fail";
    }
    if let Ok(metrics) = metrics.as_mut() {
        metrics["cleanup"]["lease_release"] = lease_release.clone();
    }

    match metrics {
        Ok(metrics) => recorder.row(
            &case,
            verdict,
            json!({
                "abi": abi.name(),
                "arm": arm.name(),
                "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently; hang propagation is valid data",
                "metrics": metrics,
                "lease_cleanup": lease_release,
            }),
        ),
        Err(error) => recorder.row(
            &case,
            "Fail",
            json!({
                "abi": abi.name(),
                "arm": arm.name(),
                "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently",
                "runtime_outcome": error,
                "lease_cleanup": lease_release,
            }),
        ),
    }
}

struct A0HelperOptions {
    abi: Abi,
    kind: Option<FaultKind>,
    ready: PathBuf,
    trigger: PathBuf,
    affected_audio: PathBuf,
    sibling_audio: PathBuf,
}

fn parse_a0_helper_options(args: &[String]) -> Result<A0HelperOptions, String> {
    let mut abi = None;
    let mut kind = None;
    let mut ready = None;
    let mut trigger = None;
    let mut affected_audio = None;
    let mut sibling_audio = None;
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).cloned();
        match args[i].as_str() {
            "--abi" => {
                let value = value(i).ok_or("--abi requires vst3|clap")?;
                abi = Some(match value.as_str() {
                    "vst3" => Abi::Vst3,
                    "clap" => Abi::Clap,
                    other => return Err(format!("unknown --abi {other}")),
                });
                i += 1;
            }
            "--kind" => {
                let value =
                    value(i).ok_or("--kind requires ui-stop|process-hang|process-abort|none")?;
                kind = Some(match value.as_str() {
                    "ui-stop" => Some(FaultKind::UiStop),
                    "process-hang" => Some(FaultKind::ProcessHang),
                    "process-abort" => Some(FaultKind::ProcessAbort),
                    "none" => None,
                    other => return Err(format!("unknown --kind {other}")),
                });
                i += 1;
            }
            "--ready" => {
                ready = value(i).map(PathBuf::from);
                i += 1;
            }
            "--trigger" => {
                trigger = value(i).map(PathBuf::from);
                i += 1;
            }
            "--affected-audio" => {
                affected_audio = value(i).map(PathBuf::from);
                i += 1;
            }
            "--sibling-audio" => {
                sibling_audio = value(i).map(PathBuf::from);
                i += 1;
            }
            other => return Err(format!("unknown A0 helper argument {other}")),
        }
        i += 1;
    }
    Ok(A0HelperOptions {
        abi: abi.ok_or("A0 helper requires --abi")?,
        kind: kind.ok_or("A0 helper requires --kind")?,
        ready: ready.ok_or("A0 helper requires --ready")?,
        trigger: trigger.ok_or("A0 helper requires --trigger")?,
        affected_audio: affected_audio.ok_or("A0 helper requires --affected-audio")?,
        sibling_audio: sibling_audio.ok_or("A0 helper requires --sibling-audio")?,
    })
}

fn instantiate_composite_l0(
    host: &mut PluginHost,
    fixture: &Fixture,
) -> Result<PluginHandle, String> {
    match host.execute(HostCommand::Instantiate {
        plugin_id: fixture.descriptor.id.to_string(),
    }) {
        Ok(HostReply::Instantiated { handle }) => Ok(handle),
        other => Err(format!("Instantiate: {other:?}")),
    }
}

fn open_a0_docked_gui(
    host: &mut PluginHost,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    lease: SlotLease,
) -> Result<(), String> {
    let token = gui
        .redeem_native_lease(lease.raw())
        .map_err(|e| format!("redeem_native_lease: {e}"))?;
    let parent = ParentLease::new(SlotLease::new(lease.raw()).seq(), token);
    match host.execute(HostCommand::OpenGuiWithMode {
        handle,
        mode: wire::OpenGuiMode::Docked,
        parent,
        size: ruviform_plugin_core::GuiSize {
            width: 320.0,
            height: 240.0,
        },
    }) {
        Ok(HostReply::Opened { .. }) => Ok(()),
        other => Err(format!("OpenGuiWithMode(Docked): {other:?}")),
    }
}

fn wait_a0_trigger_pumping_audio(
    path: &Path,
    timeout: Duration,
    host: &mut PluginHost,
    affected: PluginHandle,
    file: &mut BufWriter<File>,
    path_label: &str,
    mut seq: u64,
) -> Result<u64, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let active_before = path.exists();
        let sample = audio_block(host, affected, empty_events());
        let active_after = path.exists();
        seq += 1;
        append_a0_sample(
            file,
            path_label,
            seq,
            &sample,
            active_before || active_after,
        )?;
        if active_before || active_after {
            return Ok(seq);
        }
        if Instant::now() >= deadline {
            return Err("trigger file did not appear before the bounded deadline".into());
        }
        let _ = win32::pump_messages();
        thread::sleep(Duration::from_millis(5));
    }
}

fn a0_helper_body(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    fixture: &Fixture,
    options: &A0HelperOptions,
) -> Result<(), String> {
    let native_lease = lease_native_slot(gui, window, view)?;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let mut host = PluginHost::new();
    fixture.library.register_composite_l0(&mut host);
    let affected = instantiate_composite_l0(&mut host, fixture)?;
    drive_to_processing(&mut host, affected)?;

    if let Some(parent) = options.affected_audio.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create pump evidence dir {}: {e}", parent.display()))?;
    }
    let affected_file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&options.affected_audio)
        .map_err(|e| {
            format!(
                "create pump evidence {}: {e}",
                options.affected_audio.display()
            )
        })?;
    let mut affected_file = BufWriter::new(affected_file);
    let affected_label = options.affected_audio.display().to_string();
    let mut affected_seq = 0_u64;
    for _ in 0..8 {
        affected_seq += 1;
        let sample = audio_block(&mut host, affected, empty_events());
        append_a0_sample(
            &mut affected_file,
            &affected_label,
            affected_seq,
            &sample,
            false,
        )?;
        thread::sleep(Duration::from_millis(5));
    }

    open_a0_docked_gui(&mut host, gui, affected, native_lease.lease)?;
    settle(GUI_SETTLE.as_millis() as u64);
    let pid = std::process::id();
    let editor =
        wait_editor_child(container_hwnd, options.abi.editor_class(), Some(pid), true).unwrap_or(0);
    if editor == 0 {
        return Err("A0 helper editor child was not observed below the leased container".into());
    }

    let sibling_pump =
        start_a0_sibling_pump(options.abi, &options.sibling_audio, &options.trigger)?;
    sibling_pump.wait_ready(Duration::from_secs(10))?;
    settle(400);
    write_json_file(
        &options.ready,
        &json!({
            "schema": "rf1726-b0-a0-helper/v1",
            "ok": true,
            "pid": pid,
            "kind": options.kind.map_or("none", FaultKind::name),
            "abi": options.abi.name(),
            "host_root": host_root,
            "host_root_facts": hwnd_facts(host_root),
            "container_hwnd": container_hwnd,
            "container_facts": hwnd_facts(container_hwnd),
            "editor_hwnd": editor,
            "editor_facts": hwnd_facts(editor),
            "lease_raw": native_lease.lease.raw(),
            "lease_slot_index": (native_lease.lease.raw() >> 32) as u32,
            "lease_sequence": (native_lease.lease.raw() & 0xffff_ffff) as u32,
            "affected_handle": format!("{affected:?}"),
            "sibling_instance": "independent host/instance owned by the dedicated sibling audio thread",
            "artifact_sha256": fixture.evidence.sha256,
        }),
    )?;
    affected_seq = wait_a0_trigger_pumping_audio(
        &options.trigger,
        Duration::from_secs(8),
        &mut host,
        affected,
        &mut affected_file,
        &affected_label,
        affected_seq,
    )?;
    match options.kind {
        Some(FaultKind::UiStop) => {
            let result = host.execute(HostCommand::SendGuiKey {
                handle: affected,
                event: key_x(GuiKeyDirection::Down),
            });
            let _ = write_json_file(
                &options.ready.with_extension("callback-returned.json"),
                &json!({
                    "schema": "rf1726-b0-a0-helper/v1",
                    "event": "ui-stop-callback-returned",
                    "result": format!("{result:?}"),
                    "meaning": "the wedge hook did not wedge this callback; the injection measurement is invalid",
                }),
            );
            loop {
                thread::sleep(Duration::from_millis(250));
            }
        }
        Some(FaultKind::ProcessHang | FaultKind::ProcessAbort) => {
            let normalized = if options.kind == Some(FaultKind::ProcessHang) {
                FAULT_HANG
            } else {
                FAULT_ABORT
            };
            affected_seq += 1;
            append_a0_fault_submit(
                &mut affected_file,
                &affected_label,
                affected_seq,
                normalized,
            )?;
            let events = [fault_event(normalized)];
            let list = EventList::new(&events, BLOCK_FRAMES_U32).expect("fixed fault event list");
            let sample = audio_block(&mut host, affected, list);
            append_a0_sample(
                &mut affected_file,
                &affected_label,
                affected_seq,
                &sample,
                true,
            )?;
            let _ = write_json_file(
                &options.ready.with_extension("process-call-returned.json"),
                &json!({
                    "schema": "rf1726-b0-a0-helper/v1",
                    "event": "process-fault-call-returned",
                    "meaning": "the fixture process fault did not hang or abort; the injection measurement is invalid",
                }),
            );
            loop {
                thread::sleep(Duration::from_millis(250));
            }
        }
        None => {
            settle(500);
            let sibling_joined = sibling_pump.stop();
            let close = host.execute(HostCommand::CloseGui { handle: affected });
            let stop_processing = host.execute(HostCommand::StopProcessing { handle: affected });
            let deactivate = host.execute(HostCommand::Deactivate { handle: affected });
            let destroy_affected = host.execute(HostCommand::Destroy { handle: affected });
            let release = release_native_slot(gui, window, &native_lease);
            let affected_flush = affected_file.flush().map_err(|e| e.to_string());
            write_json_file(
                &options.ready.with_extension("done.json"),
                &json!({
                    "schema": "rf1726-b0-a0-helper/v1",
                    "event": "done",
                    "sibling_pump_joined": sibling_joined,
                    "affected_rows_written": affected_seq,
                    "affected_file_flush_ok": affected_flush.is_ok(),
                    "affected_file_flush_error": affected_flush.err(),
                    "close": format!("{close:?}"),
                    "close_ok": matches!(&close, Ok(HostReply::Ok)),
                    "stop_processing": format!("{stop_processing:?}"),
                    "stop_processing_ok": matches!(&stop_processing, Ok(HostReply::Ok)),
                    "deactivate": format!("{deactivate:?}"),
                    "deactivate_ok": matches!(&deactivate, Ok(HostReply::Ok)),
                    "destroy_affected": format!("{destroy_affected:?}"),
                    "destroy_affected_ok": matches!(&destroy_affected, Ok(HostReply::Ok)),
                    "lease_release": release,
                }),
            )?;
            Ok(())
        }
    }
}

/// Disposable same-process A0 fault helper entry point. The parent
/// orchestrator owns and externally terminates this process for wedge/hang
/// cases; it is not a user interface.
///
/// # Panics
/// Panics only if the fixed non-zero test view id is violated by upstream
/// type changes.
pub fn a0_fault_helper_main(args: &[String]) -> Result<(), String> {
    let options = parse_a0_helper_options(args)?;
    if options.kind == Some(FaultKind::UiStop) {
        // SAFETY: set before the fixture is loaded or any instance is
        // created in this disposable helper process.
        unsafe { env::set_var("RVF_TEST_EDITOR_HANG_ON_KEYDOWN", format!("0x{KEY_X:02x}")) };
    }
    let fixture = load_fixture(options.abi)?;
    let mounts = real_window_mounts("rf1726 A0 disposable fault host")?;
    let mut body_error = None::<String>;
    let outcome = RealOsGuiTest::run(mounts, RealWindowOptions::default(), |gui| {
        let Some(window) = gui.windows().into_iter().next() else {
            body_error = Some("A0 helper mounted no real window".into());
            return;
        };
        let view = ViewInstanceId::new(1726).expect("non-zero view id");
        if let Err(error) = a0_helper_body(gui, window, view, &fixture, &options) {
            let body_message = error.clone();
            if options.ready.exists() {
                let _ = write_json_file(
                    &options.ready.with_extension("setup-error.json"),
                    &json!({
                        "schema": "rf1726-b0-a0-helper/v1",
                        "event": "post-ready-error",
                        "error": &error,
                    }),
                );
            } else {
                let _ = write_json_file(
                    &options.ready,
                    &json!({
                        "schema": "rf1726-b0-a0-helper/v1",
                        "ok": false,
                        "pid": std::process::id(),
                        "error": &error,
                    }),
                );
            }
            body_error = Some(body_message);
        }
    });
    if let Err(error) = outcome {
        return Err(format!("A0 helper real-window session: {error}"));
    }
    if let Some(error) = body_error {
        return Err(error);
    }
    Ok(())
}

/// Observer mode entry point. Arguments are machine-generated by the
/// orchestrator; no user-facing contract.
pub fn observer_main(args: &[String]) -> Result<(), String> {
    let mut root = 0_u64;
    let mut editor = 0_u64;
    let mut child_pid = 0_u32;
    let mut duration = Duration::from_secs(4);
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).cloned();
        match args[i].as_str() {
            "--root" => {
                root = value(i)
                    .and_then(|v| v.parse().ok())
                    .ok_or("--root requires u64")?;
                i += 1;
            }
            "--editor" => {
                editor = value(i)
                    .and_then(|v| v.parse().ok())
                    .ok_or("--editor requires u64")?;
                i += 1;
            }
            "--child-pid" => {
                child_pid = value(i)
                    .and_then(|v| v.parse().ok())
                    .ok_or("--child-pid requires u32")?;
                i += 1;
            }
            "--duration-ms" => {
                duration = Duration::from_millis(
                    value(i)
                        .and_then(|v| v.parse().ok())
                        .ok_or("--duration-ms requires u64")?,
                );
                i += 1;
            }
            "--out" => {
                out = value(i).map(PathBuf::from);
                i += 1;
            }
            other => return Err(format!("unknown observer argument {other}")),
        }
        i += 1;
    }
    let out = out.ok_or("observer requires --out")?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("observer mkdir: {e}"))?;
    }
    let mut file = BufWriter::new(
        File::create(&out).map_err(|e| format!("observer create {}: {e}", out.display()))?,
    );
    writeln!(file, "{}", json!({
        "schema": "rf1726-b0-observer/v1",
        "event": "start",
        "root": root,
        "editor": editor,
        "child_pid": child_pid,
        "probe_provenance": "independent observer process; SendMessageTimeoutW(WM_NULL) plus query-only process/window reads",
        "recorded_unix_ms": unix_ms(),
    })).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        let sample_start = unix_ms();
        let root_probe = win32::dispatch_probe(root, OBSERVER_PROBE_TIMEOUT_MS);
        let editor_probe = if editor == 0 {
            Err("no editor hwnd".to_string())
        } else {
            win32::dispatch_probe(editor, OBSERVER_PROBE_TIMEOUT_MS)
        };
        writeln!(file, "{}", json!({
            "schema": "rf1726-b0-observer/v1",
            "event": "sample",
            "sample_started_unix_ms": sample_start,
            "t_unix_ms": unix_ms(),
            "editor_owner_pid": win32::window_pid(editor),
            "root": {"alive": win32::is_window(root), "probe_ms": root_probe.as_ref().ok().map(|d| d.as_secs_f64()*1000.0), "probe_error": root_probe.err()},
            "editor": {"alive": editor != 0 && win32::is_window(editor), "probe_ms": editor_probe.as_ref().ok().map(|d| d.as_secs_f64()*1000.0), "probe_error": editor_probe.err()},
            "root_gui_thread_info": gui_thread_info_json(window_thread(root)),
            "editor_gui_thread_info": if editor == 0 { Value::Null } else { gui_thread_info_json(window_thread(editor)) },
            "child_pid_alive": process_alive(child_pid),
        })).map_err(|e| e.to_string())?;
        let _ = file.flush();
        thread::sleep(OBSERVER_CADENCE);
    }
    writeln!(
        file,
        "{}",
        json!({"schema":"rf1726-b0-observer/v1", "event":"end", "t_unix_ms": unix_ms()})
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn spawn_observer(
    out: &Path,
    root: u64,
    editor: u64,
    child_pid: Option<u32>,
    duration: Duration,
) -> Result<Child, String> {
    let exe = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut command = Command::new(exe);
    command
        .arg("--observer")
        .arg("--root")
        .arg(root.to_string())
        .arg("--editor")
        .arg(editor.to_string())
        .arg("--child-pid")
        .arg(child_pid.unwrap_or(0).to_string())
        .arg("--duration-ms")
        .arg(duration.as_millis().to_string())
        .arg("--out")
        .arg(out)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command.spawn().map_err(|e| format!("spawn observer: {e}"))
}

// ---------------------------------------------------------------------
// RF#1731 B2 async GUI-dispatch lane
// ---------------------------------------------------------------------
//
// B2 moves every dangerous GUI-plane operation (open/resize/focus/
// visibility/popup/key/close plus the raw Win32 SetFocus/SetParent/
// ShowWindow/DestroyWindow/Z-order/activation family) off the host
// main/UI-thread stand-in. The `!Send` `PluginHost` is constructed
// inside one dedicated non-RT dispatcher thread and never leaves it;
// the orchestrator only *submits* requests carrying an id, generation,
// and deadline into a bounded queue, synchronizes against independent
// OS observables (window existence/rect/title — what a real host UI
// thread would reconcile against), and harvests completions as
// evidence. Bounded `await` checkpoints exist only where the verdict
// itself needs an outcome; every one is measured and labeled.
//
// Design inputs recorded from B1 (PR #1747 evidence): the implicit
// parent/child input-queue attachment forms on direct attach, a bounded
// `AttachThreadInput(FALSE)` detach holds across focus and child-popup
// mutations, but the dialog-popup path re-attaches the queues through
// the host root owner — so B2 does not rely on input-queue detachment
// at all. It removes the host thread from the dangerous call instead
// of trying to keep the queues apart, and it does not interpose a
// middle thread as a child HWND: a middle thread cannot cut transitive
// attachment because the OS couples queues through the real parent
// chain, not through the intermediate ownership fiction.

/// Bounded queue depth for one lane dispatcher.
const B2_QUEUE_CAPACITY: usize = 64;
/// Default deadline for GUI-plane operations. Longer than the 500 ms
/// wire command timeout so one healthy execution can finish; short
/// enough that a wedged child's queued operations expire instead of
/// replaying a stale GUI storm after recovery.
const B2_GUI_DEADLINE_MS: u64 = 1_200;
/// Bounded checkpoint wait for control-plane completions the verdict
/// sequencing genuinely needs.
const B2_CONTROL_WAIT: Duration = Duration::from_millis(4_000);

struct B2RequestEvidence {
    id: u64,
    canonical_id: u64,
    generation: u32,
    label: String,
    plane: &'static str,
    submit_elapsed_ms: f64,
    submission: Value,
    completion: Option<Value>,
}

/// Orchestrator-side handle to one dispatcher thread. Owns the evidence
/// ledger correlating submissions, coalescing, and completions.
struct B2Lane {
    dispatcher: Dispatcher<B2Op, B2Output>,
    orchestrator_tid: u32,
    runner_file: String,
    runner_evidence: Value,
    requests: Vec<B2RequestEvidence>,
    harvest_count: u64,
}

fn b3_supervision_event_json(event: &SupervisionEvent) -> Value {
    match event {
        SupervisionEvent::Restarted {
            id,
            old,
            new,
            bounds,
            restored,
            ..
        } => json!({
            "kind": "Restarted",
            "id": format!("{id:?}"),
            "old": format!("{old:?}"),
            "new": format!("{new:?}"),
            "new_handle": format!("{new:?}"),
            "bounds": format!("{bounds:?}"),
            "restored": format!("{restored:?}"),
        }),
        SupervisionEvent::AttemptFailed {
            id, attempt, error, ..
        } => json!({
            "kind": "AttemptFailed",
            "id": format!("{id:?}"),
            "attempt": attempt,
            "error": format!("{error}"),
        }),
        SupervisionEvent::HealthChanged { id, status, .. } => json!({
            "kind": "HealthChanged",
            "id": format!("{id:?}"),
            "status": format!("{status:?}"),
        }),
        SupervisionEvent::TerminationRequested {
            id,
            fault,
            impact,
            state_preservation,
            ..
        } => json!({
            "kind": "TerminationRequested",
            "id": format!("{id:?}"),
            "fault": format!("{fault:?}"),
            "impact": format!("{impact:?}"),
            "state_preservation": format!("{state_preservation:?}"),
        }),
        SupervisionEvent::ForcedTerminationRequested { id, impact, .. } => json!({
            "kind": "ForcedTerminationRequested",
            "id": format!("{id:?}"),
            "impact": format!("{impact:?}"),
        }),
        SupervisionEvent::TerminationConfirmed {
            id,
            fault,
            impact,
            method,
            state_preservation,
            process_death_confirmed,
            ..
        } => json!({
            "kind": "TerminationConfirmed",
            "id": format!("{id:?}"),
            "fault": format!("{fault:?}"),
            "impact": format!("{impact:?}"),
            "method": format!("{method:?}"),
            "state_preservation": format!("{state_preservation:?}"),
            "process_death_confirmed": process_death_confirmed,
        }),
        SupervisionEvent::RecoveryFailed {
            id,
            fault,
            failure,
            impact,
            ..
        } => json!({
            "kind": "RecoveryFailed",
            "id": format!("{id:?}"),
            "fault": format!("{fault:?}"),
            "failure": format!("{failure:?}"),
            "impact": format!("{impact:?}"),
        }),
        SupervisionEvent::GaveUp {
            id,
            attempts,
            last_error,
            ..
        } => json!({
            "kind": "GaveUp",
            "id": format!("{id:?}"),
            "attempts": attempts,
            "last_error": last_error.map(|error| format!("{error}")),
        }),
        SupervisionEvent::Orphaned { id, handle, .. } => json!({
            "kind": "Orphaned",
            "id": format!("{id:?}"),
            "handle": format!("{handle:?}"),
        }),
        SupervisionEvent::Unsupervised { notification, .. } => json!({
            "kind": "Unsupervised",
            "notification": format!("{notification:?}"),
        }),
        SupervisionEvent::WrongHost => json!({"kind": "WrongHost"}),
        other => json!({"kind": "Unknown", "debug": format!("{other:?}")}),
    }
}

fn b3_drive_summary(report: &crate::b2_host::B3DriveReport) -> Value {
    let events: Vec<Value> = report
        .events
        .iter()
        .map(b3_supervision_event_json)
        .collect();
    json!({
        "events": events,
        "polls": report.polls,
        "elapsed_ms": report.elapsed_ms,
        "gate": report.gate.map(|gate| format!("{gate:?}")),
        "health": report.health.map(|health| format!("{health:?}")),
        "current_handle": report.current_handle.map(|handle| format!("{handle:?}")),
        "stopped_on_restricted": report.stopped_on_restricted,
        "stopped_on_terminal": report.stopped_on_terminal,
    })
}

fn b2_output_summary(output: &B2Output) -> Value {
    match output {
        B2Output::Host(result) => json!({
            "kind": "host",
            "status": status(result.as_ref()),
            "error": result.as_ref().err().map(|e| format!("{e}")),
        }),
        B2Output::Instantiate(result) => match result {
            Ok(instantiation) => json!({
                "kind": "instantiate",
                "status": "ok",
                "handle": format!("{:?}", instantiation.handle),
                "child_pid": instantiation.child_pid,
            }),
            Err(error) => json!({"kind": "instantiate", "status": "error", "error": error}),
        },
        B2Output::Endpoint(result) => json!({
            "kind": "endpoint",
            "status": status(result.as_ref()),
            "error": result.as_ref().err().map(|e| format!("{e}")),
        }),
        B2Output::Editor(result) => match result {
            Ok(detail) => json!({"kind": "editor", "status": "ok", "detail": detail}),
            Err(error) => json!({
                "kind": "editor",
                "status": "error",
                "error": error.detail,
                "unsupported": error.unsupported,
            }),
        },
        B2Output::Lifecycle(state) => json!({"kind": "lifecycle", "state": state}),
        B2Output::Capabilities(result) => json!({
            "kind": "capabilities",
            "status": status(result.as_ref()),
            "bits": result.as_ref().ok().copied(),
            "error": result.as_ref().err().map(|e| format!("{e}")),
        }),
        B2Output::Win32(evidence) => json!({"kind": "win32", "evidence": evidence}),
        B2Output::Unit(result) => json!({
            "kind": "unit",
            "status": status(result.as_ref()),
            "error": result.as_ref().err().map(|e| format!("{e}")),
        }),
        B2Output::AudioCounters(snapshot) => json!({
            "kind": "audio-counters",
            "available": snapshot.is_some(),
        }),
        B2Output::WaitFailed(evidence) => json!({
            "kind": "wait-failed",
            "failed": evidence["failed"],
        }),
        B2Output::B3Watch(result) => match result {
            Ok(id) => json!({"kind": "b3-watch", "status": "ok", "id": format!("{id:?}")}),
            Err(error) => json!({"kind": "b3-watch", "status": "error", "error": error}),
        },
        B2Output::B3Unwatch(handle) => json!({
            "kind": "b3-unwatch",
            "handle": handle.map(|handle| format!("{handle:?}")),
            "watch_removed": handle.is_some(),
        }),
        B2Output::B3MonitoredHost(result) => json!({
            "kind": "b3-monitored-host",
            "status": status(result.as_ref()),
            "restricted": matches!(result, Err(MonitoredCommandError::Restricted)),
            "error": result.as_ref().err().map(|error| format!("{error}")),
        }),
        B2Output::B3Drive(report) => json!({
            "kind": "b3-drive",
            "report": b3_drive_summary(report),
        }),
    }
}

fn b2_completion_evidence(completion: &Completion<B2Output>) -> Value {
    let (kind, skip_reason, late, stale_generation, output) = match &completion.kind {
        CompletionKind::Finished {
            output,
            late,
            stale_generation,
        } => (
            "finished",
            Value::Null,
            *late,
            *stale_generation,
            b2_output_summary(output),
        ),
        CompletionKind::Skipped { reason } => (
            "skipped",
            json!(format!("{reason:?}")),
            false,
            false,
            Value::Null,
        ),
        CompletionKind::Panicked { payload } => (
            "panicked",
            Value::Null,
            false,
            false,
            json!({"panic": payload}),
        ),
    };
    json!({
        "id": completion.meta.id,
        "generation": completion.meta.generation,
        "coalesced_ids": completion.coalesced_ids,
        "queue_lag_ms": completion.queue_lag.as_secs_f64() * 1000.0,
        "execution_ms": completion.execution.map(|d| d.as_secs_f64() * 1000.0),
        "kind": kind,
        "skip_reason": skip_reason,
        "late": late,
        "stale_generation": stale_generation,
        "output": output,
    })
}

impl B2Lane {
    fn spawn(abi: Abi, fixture: &Fixture) -> Result<Self, String> {
        Self::spawn_for_arm(Arm::B3, abi, fixture)
    }

    fn spawn_for_arm(arm: Arm, abi: Abi, fixture: &Fixture) -> Result<Self, String> {
        let (spec, runner_file, runner_evidence) = l1_out_of_process_spec(arm, abi, fixture)?;
        let config = B2BackendConfig {
            spec,
            command_timeout: Duration::from_millis(500),
            abi: abi.name(),
            b0_abi_selector: arm.uses_b0_runner(),
        };
        Ok(Self {
            dispatcher: Dispatcher::spawn(B2_QUEUE_CAPACITY, move || B2HostBackend::new(config)),
            orchestrator_tid: win32::current_thread_id(),
            runner_file,
            runner_evidence,
            requests: Vec::new(),
            harvest_count: 0,
        })
    }

    /// Non-blocking submission — the only call the orchestrator makes
    /// into the GUI plane. Returns the canonical request id to harvest
    /// (the coalesce survivor when this submission merged away).
    fn submit(
        &mut self,
        label: &str,
        plane: &'static str,
        op: B2Op,
        deadline_ms: u64,
    ) -> Option<u64> {
        let deadline = Instant::now() + Duration::from_millis(deadline_ms);
        let start = Instant::now();
        let outcome = self.dispatcher.submit(op, deadline);
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let (id, canonical_id, generation, submission) = match outcome {
            Ok(SubmitOutcome::Accepted { meta }) => (
                meta.id,
                meta.id,
                meta.generation,
                json!({"kind": "accepted"}),
            ),
            Ok(SubmitOutcome::Coalesced { meta, into }) => (
                meta.id,
                into,
                meta.generation,
                json!({"kind": "coalesced", "into": into}),
            ),
            Err(error) => {
                self.requests.push(B2RequestEvidence {
                    id: 0,
                    canonical_id: 0,
                    generation: self.dispatcher.generation(),
                    label: label.to_string(),
                    plane,
                    submit_elapsed_ms: elapsed,
                    submission: json!({"kind": "rejected", "error": format!("{error:?}")}),
                    completion: None,
                });
                return None;
            }
        };
        self.requests.push(B2RequestEvidence {
            id,
            canonical_id,
            generation,
            label: label.to_string(),
            plane,
            submit_elapsed_ms: elapsed,
            submission,
            completion: None,
        });
        Some(canonical_id)
    }

    fn submit_gui(&mut self, label: &str, op: B2Op) -> Option<u64> {
        self.submit(label, "gui", op, B2_GUI_DEADLINE_MS)
    }

    /// Records one completion against its request ledger entry.
    fn note_completion(&mut self, completion: &Completion<B2Output>) {
        self.harvest_count += 1;
        let evidence = b2_completion_evidence(completion);
        let canonical = completion.meta.id;
        let coalesced = completion.coalesced_ids.clone();
        for request in &mut self.requests {
            if (request.canonical_id == canonical || coalesced.contains(&request.id))
                && request.completion.is_none()
            {
                request.completion = Some(evidence.clone());
            }
        }
    }

    /// Non-blocking harvest of every completion that already arrived.
    fn harvest(&mut self) {
        while let Some(completion) = self.dispatcher.try_recv_completion() {
            self.note_completion(&completion);
        }
    }

    /// Bounded checkpoint wait for one canonical request. Completions
    /// for other requests arriving meanwhile are recorded, never lost.
    fn await_completion(
        &mut self,
        canonical_id: u64,
        timeout: Duration,
    ) -> Result<Completion<B2Output>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "completion {canonical_id} did not arrive within the bounded checkpoint"
                ));
            }
            let Some(completion) = self
                .dispatcher
                .recv_completion(remaining.min(Duration::from_millis(250)))
            else {
                continue;
            };
            if completion.meta.id == canonical_id {
                return Ok(completion);
            }
            self.note_completion(&completion);
        }
    }

    /// Bounded checkpoint wait plus evidence recording — the completion
    /// is consumed by the caller for payload extraction afterwards.
    fn await_and_note(
        &mut self,
        canonical_id: u64,
        timeout: Duration,
    ) -> Result<Completion<B2Output>, String> {
        let completion = self.await_completion(canonical_id, timeout)?;
        self.note_completion(&completion);
        Ok(completion)
    }

    /// Bounded wait for the *recorded evidence* of one request. Unlike
    /// `await_completion` this tolerates an intervening `harvest` having
    /// already drained the completion — the correct primitive for
    /// GUI-plane verdicts, where harvesting is deliberately interleaved
    /// with submission and the typed payload is not needed.
    fn await_recorded(&mut self, canonical_id: u64, timeout: Duration) -> Result<Value, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(request) = self
                .requests
                .iter()
                .find(|request| request.canonical_id == canonical_id)
                && let Some(completion) = &request.completion
            {
                return Ok(completion.clone());
            }
            if deadline.saturating_duration_since(Instant::now()).is_zero() {
                return Err(format!(
                    "completion {canonical_id} was never recorded within the bounded checkpoint"
                ));
            }
            if let Some(completion) = self.dispatcher.recv_completion(Duration::from_millis(50)) {
                self.note_completion(&completion);
            }
        }
    }

    /// One control-plane operation the verdict sequencing genuinely
    /// needs: submit, bounded-await, classify, extract. The wait is a
    /// measured harness checkpoint — never a host-thread requirement.
    fn control(&mut self, label: &str, op: B2Op) -> Result<B2Output, String> {
        self.control_while(label, op, || ())
            .map(|(output, ())| output)
    }

    fn control_while<T>(
        &mut self,
        label: &str,
        op: B2Op,
        while_pending: impl FnOnce() -> T,
    ) -> Result<(B2Output, T), String> {
        let Some(id) = self.submit(label, "control", op, B2_CONTROL_WAIT.as_millis() as u64) else {
            return Err(format!("{label}: submission rejected"));
        };
        let start = Instant::now();
        let observation = while_pending();
        let remaining = B2_CONTROL_WAIT
            .checked_sub(start.elapsed())
            .ok_or_else(|| format!("{label}: observation exceeded checkpoint budget"))?;
        let completion = self.await_and_note(id, remaining)?;
        let wait_ms = start.elapsed().as_secs_f64() * 1000.0;
        // Classify against the dispatcher's *current* generation: a bump
        // between submission and completion makes this reply stale even
        // when it technically finished.
        let verdict = classify_reply(&completion, id, self.dispatcher.generation());
        if verdict != ReplyVerdict::Accepted {
            return Err(format!(
                "{label}: reply rejected as {verdict:?} after {wait_ms:.1} ms checkpoint wait"
            ));
        }
        let CompletionKind::Finished { output, .. } = completion.kind else {
            return Err(format!("{label}: completion was not finished"));
        };
        Ok((output, observation))
    }

    fn control_host(&mut self, label: &str, command: HostCommand) -> Result<HostReply, String> {
        match self.control(label, B2Op::Host(command))? {
            B2Output::Host(result) => result.map_err(|e| format!("{label}: {e}")),
            _ => Err(format!("{label}: unexpected output variant")),
        }
    }

    fn evidence_json(&self) -> Value {
        self.harvest_all_requests_json()
    }

    fn harvest_all_requests_json(&self) -> Value {
        let mut coalesced = 0_u32;
        let mut rejected = 0_u32;
        let mut skipped = 0_u32;
        let mut finished = 0_u32;
        let mut late = 0_u32;
        let mut stale = 0_u32;
        let mut max_submit_ms = 0.0_f64;
        let mut max_gui_submit_ms = 0.0_f64;
        let requests: Vec<Value> = self
            .requests
            .iter()
            .map(|request| {
                match request.submission["kind"].as_str() {
                    Some("coalesced") => coalesced += 1,
                    Some("rejected") => rejected += 1,
                    _ => {}
                }
                max_submit_ms = max_submit_ms.max(request.submit_elapsed_ms);
                if request.plane == "gui" {
                    max_gui_submit_ms = max_gui_submit_ms.max(request.submit_elapsed_ms);
                }
                if let Some(completion) = &request.completion {
                    match completion["kind"].as_str() {
                        Some("finished") => {
                            finished += 1;
                            late += u32::from(completion["late"].as_bool() == Some(true));
                            stale +=
                                u32::from(completion["stale_generation"].as_bool() == Some(true));
                        }
                        Some("skipped") => skipped += 1,
                        _ => {}
                    }
                }
                json!({
                    "id": request.id,
                    "canonical_id": request.canonical_id,
                    "generation": request.generation,
                    "label": request.label,
                    "plane": request.plane,
                    "submit_elapsed_ms": request.submit_elapsed_ms,
                    "submission": request.submission,
                    "completion": request.completion,
                })
            })
            .collect();
        json!({
            "schema": "rf1731-b2-dispatch/v1",
            "orchestrator_tid": self.orchestrator_tid,
            "mechanics": {
                "request_ids": "monotone per submission; coalesced submissions name their surviving canonical request",
                "generation": "bumped at instance-failure/session-end boundaries; older-generation queued requests skip, crossed in-flight completions flag stale",
                "deadline_ms": B2_GUI_DEADLINE_MS,
                "coalesce_families": ["editor-resize", "editor-visibility", "editor-focus"],
                "queue_capacity": B2_QUEUE_CAPACITY,
                "priority": "control-plane operations jump queued GUI-plane work; the in-flight execution is never preempted — its bounded wire timeout is the residual serialization bound",
            },
            "totals": {
                "submissions": self.requests.len(),
                "coalesced_submissions": coalesced,
                "rejected_submissions": rejected,
                "finished_completions": finished,
                "skipped_completions": skipped,
                "late_completions": late,
                "stale_completions": stale,
                "max_submit_elapsed_ms": max_submit_ms,
                "max_gui_submit_elapsed_ms": max_gui_submit_ms,
                "worker_exited": self.dispatcher.worker_exited(),
            },
            "requests": requests,
        })
    }
}

fn b2_drive_to_processing(lane: &mut B2Lane, handle: PluginHandle) -> Result<(), String> {
    let rate = SampleRate::new(48_000).map_err(|e| format!("sample rate: {e}"))?;
    let config =
        ProcessConfig::new(rate, 1, BLOCK_FRAMES_U32).map_err(|e| format!("ProcessConfig: {e}"))?;
    lane.control_host("initialize", HostCommand::Initialize { handle })?;
    lane.control_host("activate", HostCommand::Activate { handle, config })?;
    lane.control_host("start-processing", HostCommand::StartProcessing { handle })?;
    Ok(())
}

fn b2_instantiate(
    lane: &mut B2Lane,
    fixture: &Fixture,
    spawn_env: &[(&str, String)],
) -> Result<crate::b2_host::B2Instantiation, String> {
    let env_owned: Vec<(String, String)> = spawn_env
        .iter()
        .map(|(key, value)| ((*key).to_string(), value.clone()))
        .collect();
    let output = lane.control(
        "instantiate",
        B2Op::Instantiate {
            plugin_id: fixture.descriptor.id.to_string(),
            runner_file: lane.runner_file.clone(),
            spawn_env: env_owned,
        },
    )?;
    match output {
        B2Output::Instantiate(result) => result,
        _ => Err("instantiate: unexpected output variant".to_string()),
    }
}

fn b2_prepare_endpoint(lane: &mut B2Lane, handle: PluginHandle) -> Result<PluginEndpoint, String> {
    let output = lane.control(
        "prepare-endpoint",
        B2Op::PrepareEndpoint {
            handle,
            bounds: EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        },
    )?;
    match output {
        B2Output::Endpoint(result) => result.map_err(|e| format!("prepare_endpoint: {e}")),
        _ => Err("prepare-endpoint: unexpected output variant".to_string()),
    }
}

/// `endpoint_audio_series` with the endpoint driven on the orchestrator
/// (it is `Send` by construction) and the final drain probe routed
/// through the dispatcher like every other host call.
fn b2_endpoint_audio_series(lane: &mut B2Lane, handle: PluginHandle, blocks: u32) -> Value {
    let mut endpoint = match b2_prepare_endpoint(lane, handle) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            return json!({
                "blocks": blocks,
                "measurement_model": "L1 RT endpoint proof requested but endpoint preparation failed",
                "prepare_error": error,
                "observed_exact_pass_through_blocks": 0,
                "errors": [error],
            });
        }
    };
    for seq in 1..=4 {
        let _ = endpoint_block(&mut endpoint, empty_events(), seq);
        thread::sleep(Duration::from_millis(5));
    }
    let mut exact = 0_u32;
    let mut observed = 0_u32;
    let mut observed_exact = 0_u32;
    let mut errors = Vec::<String>::new();
    let mut max_ms = 0.0_f64;
    let mut provenance_counts = serde_json::Map::new();
    for seq in 5..u64::from(blocks) + 5 {
        let sample = endpoint_block(&mut endpoint, empty_events(), seq);
        exact += u32::from(sample.exact);
        observed += u32::from(sample.observed);
        observed_exact += u32::from(sample.exact && sample.observed);
        max_ms = max_ms.max(sample.elapsed_ms);
        let provenance_count = provenance_counts
            .get(&sample.provenance)
            .and_then(Value::as_u64)
            .unwrap_or(0)
            + 1;
        provenance_counts.insert(sample.provenance, Value::from(provenance_count));
        if let Some(error) = sample.error {
            errors.push(error);
        }
        thread::sleep(Duration::from_millis(5));
    }
    drop(endpoint);
    let drain_probe = lane.control_host(
        "endpoint-drop-drain-probe",
        HostCommand::SaveState { handle },
    );
    json!({
        "blocks": blocks,
        "measurement_model": "L1 RT endpoint proof: exact input bit identity is counted only when ProcessOutcomeProvenance::Observed proves the block was rendered by the child; fallback/substituted output is never counted as pass-through evidence",
        "exact_pass_through_blocks": exact,
        "observed_blocks": observed,
        "observed_exact_pass_through_blocks": observed_exact,
        "provenance_counts": provenance_counts,
        "max_call_ms": max_ms,
        "errors": errors,
        "endpoint_drop_leg_return_drained_by": drain_probe.map_or_else(|error| error, |reply| format!("{reply:?}")),
    })
}

fn b2_state_proof(lane: &mut B2Lane, handle: PluginHandle, abi: Abi) -> Value {
    let first = lane.control_host("state-save-initial", HostCommand::SaveState { handle });
    let restore_bytes = match abi {
        Abi::Vst3 => encode_vst3_inert_state(0.5),
        Abi::Clap => encode_clap_bookmark(0x00B0_1731),
    };
    let restore = lane.control_host(
        "state-restore",
        HostCommand::RestoreState {
            handle,
            bytes: restore_bytes.clone(),
        },
    );
    let second = lane.control_host("state-save-post-restore", HostCommand::SaveState { handle });
    let identical = matches!(&second, Ok(HostReply::State { bytes }) if *bytes == restore_bytes);
    let render = |result: &Result<HostReply, String>| match result {
        Ok(HostReply::State { bytes }) => {
            json!({"ok": true, "len": bytes.len(), "hex_prefix": hex_prefix(bytes)})
        }
        Ok(other) => json!({"ok": true, "unexpected_reply": format!("{other:?}")}),
        Err(error) => json!({"ok": false, "error": error}),
    };
    json!({
        "initial_save": render(&first),
        "restore_len": restore_bytes.len(),
        "restore_result": match &restore {
            Ok(_) => json!({"ok": true}),
            Err(error) => json!({"ok": false, "error": error}),
        },
        "post_restore_save": render(&second),
        "post_restore_save_equals_restored_bytes": identical,
    })
}

fn b2_destroy_instance(lane: &mut B2Lane, handle: PluginHandle) -> Value {
    let stop = lane.control_host(
        "destroy-stop-processing",
        HostCommand::StopProcessing { handle },
    );
    let deactivate = lane.control_host("destroy-deactivate", HostCommand::Deactivate { handle });
    let destroy = lane.control_host("destroy", HostCommand::Destroy { handle });
    let lifecycle = lane.control("destroy-lifecycle-check", B2Op::Lifecycle { handle });
    let slot_freed = matches!(lifecycle, Ok(B2Output::Lifecycle(None)));
    json!({
        "stop_processing": status(stop.as_ref()),
        "deactivate": status(deactivate.as_ref()),
        "destroy": status(destroy.as_ref()),
        "destroy_error": destroy.err(),
        "slot_freed": slot_freed,
    })
}

fn b3_process_config() -> Result<ProcessConfig, String> {
    let rate = SampleRate::new(48_000).map_err(|e| format!("sample rate: {e}"))?;
    ProcessConfig::new(rate, 1, BLOCK_FRAMES_U32).map_err(|e| format!("ProcessConfig: {e}"))
}

fn b3_endpoint_bounds() -> EndpointBounds {
    EndpointBounds {
        max_frames: BLOCK_FRAMES_U32,
        channels: 2,
    }
}

/// Creates the pre-fault checkpoint and registers the affected instance
/// with the worker-owned independent supervisor. The checkpoint itself is
/// push-only by design: the supervisor never asks a failed child for state.
fn b3_checkpoint_and_watch(
    lane: &mut B2Lane,
    fixture: &Fixture,
    handle: PluginHandle,
    abi: Abi,
) -> Result<(SupervisedId, Vec<u8>, Value), String> {
    let restore_bytes = match abi {
        Abi::Vst3 => encode_vst3_inert_state(0.5),
        Abi::Clap => encode_clap_bookmark(0x00B0_1731),
    };
    let restore = lane.control_host(
        "b3-checkpoint-restore",
        HostCommand::RestoreState {
            handle,
            bytes: restore_bytes.clone(),
        },
    );
    let save = lane.control_host("b3-checkpoint-save", HostCommand::SaveState { handle });
    let checkpoint = match &save {
        Ok(HostReply::State { bytes }) => bytes.clone(),
        Ok(other) => return Err(format!("b3-checkpoint-save replied {other:?}")),
        Err(error) => return Err(format!("b3-checkpoint-save: {error}")),
    };
    let checkpoint_matches = checkpoint == restore_bytes;
    let evidence = json!({
        "restore": if restore.is_ok() { "ok" } else { "error" },
        "restore_error": restore.as_ref().err().cloned(),
        "save_len": checkpoint.len(),
        "save_hex_prefix": hex_prefix(&checkpoint),
        "checkpoint_matches_restored_bytes": checkpoint_matches,
    });
    if !checkpoint_matches {
        return Err(format!(
            "b3 checkpoint did not round-trip the restored fixture bytes: {evidence}"
        ));
    }
    let config = b3_process_config()?;
    let mut recipe = RestartRecipe::new(fixture.descriptor.id.to_string());
    recipe.config = Some(config);
    recipe.start_processing = true;
    recipe.endpoint_bounds = Some(b3_endpoint_bounds());
    let restart_policy = RestartPolicy {
        max_attempts: 2,
        base_delay: Duration::from_millis(50),
        max_delay: Duration::from_millis(250),
        stable_window: Duration::from_secs(5),
        max_attempts_per_poll: 1,
    };
    let monitor_policy = ResponsivenessPolicy {
        probe_interval: Duration::from_millis(100),
        slow_after: Duration::from_millis(150),
        probe_timeout: Duration::from_millis(500),
        busy_grace: Duration::from_secs(1),
        audio_timeout: Some(Duration::from_millis(450)),
        host_ui_timeout: None,
        plugin_ui_visible: Some(true),
        graceful_timeout: Duration::from_millis(700),
        termination_timeout: Duration::from_millis(1_500),
    };
    let output = lane.control(
        "b3-watch",
        B2Op::B3Watch {
            handle,
            restart_policy,
            recipe,
            policy: Box::new(monitor_policy),
            detach_window: Duration::from_millis(600),
            checkpoint: checkpoint.clone(),
        },
    )?;
    let id = match output {
        B2Output::B3Watch(Ok(id)) => id,
        B2Output::B3Watch(Err(error)) => return Err(format!("b3-watch: {error}")),
        _ => return Err("b3-watch: unexpected output variant".to_string()),
    };
    Ok((id, checkpoint, evidence))
}

fn b3_drive_lane(
    lane: &mut B2Lane,
    label: &str,
    id: SupervisedId,
    budget_ms: u64,
    stop_on_restricted: bool,
) -> Result<crate::b2_host::B3DriveReport, String> {
    match lane.control(
        label,
        B2Op::B3Drive {
            id,
            budget_ms,
            stop_on_restricted,
        },
    )? {
        B2Output::B3Drive(report) => Ok(report),
        _ => Err(format!("{label}: unexpected output variant")),
    }
}

fn b3_unwatch_lane(lane: &mut B2Lane, id: SupervisedId) -> Result<Option<PluginHandle>, String> {
    match lane.control("b3-unwatch", B2Op::B3Unwatch { id })? {
        B2Output::B3Unwatch(handle) => Ok(handle),
        _ => Err("b3-unwatch: unexpected output variant".to_string()),
    }
}

fn b3_monitored_host_command(
    lane: &mut B2Lane,
    label: &str,
    id: SupervisedId,
    command: HostCommand,
) -> Result<Result<HostReply, MonitoredCommandError>, String> {
    match lane.control(label, B2Op::B3MonitoredHost { id, command })? {
        B2Output::B3MonitoredHost(result) => Ok(result),
        _ => Err(format!("{label}: unexpected output variant")),
    }
}

/// The B3 host-side retirement sequence. When detection has restricted
/// new work the lease is revoked behind that gate; when death-path recovery
/// wins first the same sequence is only a best-effort teardown probe. The
/// plugin `CloseGui` detach attempt runs through the operation gate on the
/// non-UI dispatcher worker. Detach success is evidence, never a
/// precondition for the later bounded termination path.
fn b3_attempt_retirement(
    gui: &RealOsGuiTest,
    lane: &mut B2Lane,
    id: SupervisedId,
    handle: PluginHandle,
    lease_raw: u64,
    editor_hwnd: u64,
    restricted_detected: bool,
) -> Value {
    let ordering = if restricted_detected {
        "supervisor detection restricted the operation gate first; begin_native_retirement revoked the lease; CloseGui ran through execute_monitored on the non-UI dispatcher worker; completion did not wait for detach success"
    } else {
        "no monitor-attributed restricted gate appeared; begin_native_retirement revoked the lease and CloseGui ran as a best-effort teardown probe on the non-UI dispatcher worker; completion did not wait for detach success"
    };
    let retirement = match gui.begin_native_retirement(SlotLease::new(lease_raw)) {
        Ok(retirement) => retirement,
        Err(error) => {
            return json!({
                "begin": {"ok": false, "error": error.to_string()},
                "ordering": ordering,
                "gate_was_restricted": restricted_detected,
            });
        }
    };
    let close = b3_monitored_host_command(
        lane,
        "b3-detach-close-gui",
        id,
        HostCommand::CloseGui { handle },
    );
    let close_inner = close.as_ref().ok().and_then(|inner| inner.as_ref().err());
    let close_restricted = matches!(close_inner, Some(MonitoredCommandError::Restricted));
    let close_admitted = matches!(close, Ok(Ok(_)))
        || matches!(
            close_inner,
            Some(MonitoredCommandError::Host(_) | MonitoredCommandError::InvalidCommand)
        );
    let close_ok = matches!(close, Ok(Ok(_)));
    let editor_destroyed =
        editor_hwnd != 0 && wait_window_gone_within(editor_hwnd, Duration::from_millis(150));
    let detached = close_ok && !close_restricted && editor_destroyed;
    let outcome = if detached {
        LeaseRetirementOutcome::Detached
    } else {
        LeaseRetirementOutcome::Timeout
    };
    let complete = gui.complete_native_retirement(retirement, outcome);
    let duplicate_rejected = gui.complete_native_retirement(retirement, outcome).is_err();
    json!({
        "ordering": ordering,
        "gate_was_restricted": restricted_detected,
        "begin": {"ok": true, "request": retirement.request()},
        "close_gui": {
            "submission": close.as_ref().map(|_| "completed").map_err(String::as_str),
            "result": close.as_ref().map(|inner| match inner {
                Ok(reply) => json!({"ok": true, "reply": format!("{reply:?}")}),
                Err(error) => json!({"ok": false, "error": error.to_string()}),
            }),
            "gate_admitted_teardown": close_admitted && !close_restricted,
            "unexpectedly_restricted": close_restricted,
        },
        "editor_hwnd": editor_hwnd,
        "editor_destroyed_within_150ms": editor_destroyed,
        "detach_confirmed": detached,
        "outcome": format!("{outcome:?}"),
        "complete": match &complete {
            Ok(report) => json!({
                "ok": true,
                "outcome": format!("{:?}", report.outcome),
                "resource": format!("{:?}", report.resource),
            }),
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        },
        "duplicate_ack_rejected": duplicate_rejected,
        "retirement_consumed_lease": complete.is_ok(),
    })
}

fn release_native_slot_after_retirement(
    gui: &RealOsGuiTest,
    window: WindowId,
    lease: &NativeLease,
) -> Value {
    let key = ComponentKey(PLUGIN_DOCK_SLOT_KEY.to_string());
    let unbind = gui.unbind_native_slot(window, key);
    let release_slot = gui.release_native_slot(lease.slot);
    json!({
        "unbind_native_slot": status(unbind.as_ref()),
        "unbind_error": unbind.err().map(|e| e.to_string()),
        "release_native_lease": "consumed-by-retirement",
        "release_native_slot": status(release_slot.as_ref()),
        "release_slot_error": release_slot.err().map(|e| e.to_string()),
    })
}

fn retired_native_slot_release_ok(release: &Value) -> bool {
    release["unbind_native_slot"].as_str() == Some("ok")
        && release["release_native_lease"].as_str() == Some("consumed-by-retirement")
        && release["release_native_slot"].as_str() == Some("ok")
}

/// Acceptance gate every verdict-critical checkpoint must pass before a
/// completion's payload may be consumed: the reply is classified against
/// the request id, the dispatcher's current generation, and its own
/// deadline/late/stale flags, and anything but `Accepted` is a rejection
/// — never a success. Returning the completion on acceptance keeps the
/// call sites total: there is no path that consumes an unclassified
/// reply.
fn require_accepted_completion(
    completion: Completion<B2Output>,
    expected_id: u64,
    current_generation: u32,
    label: &str,
) -> Result<Completion<B2Output>, String> {
    let verdict = classify_reply(&completion, expected_id, current_generation);
    if verdict != ReplyVerdict::Accepted {
        return Err(format!("{label}: reply rejected as {verdict:?}"));
    }
    Ok(completion)
}

/// The editor open checkpoint: the one GUI-plane operation whose outcome
/// the verdict genuinely needs before sequencing can continue. Every
/// later GUI operation synchronizes against independent OS observables
/// instead of completions.
fn b2_open_editor(
    lane: &mut B2Lane,
    handle: PluginHandle,
    lease_raw: u64,
    parent_token: u64,
) -> Result<String, (String, bool)> {
    let Some(id) = lane.submit_gui(
        "editor-open",
        B2Op::EditorOpen {
            handle,
            lease_raw,
            parent_token,
            width: 320.0,
            height: 240.0,
        },
    ) else {
        return Err(("editor-open submission rejected".to_string(), false));
    };
    let completion = lane
        .await_and_note(id, B2_CONTROL_WAIT)
        .map_err(|error| (error, false))?;
    let completion =
        require_accepted_completion(completion, id, lane.dispatcher.generation(), "editor-open")
            .map_err(|error| (error, false))?;
    let CompletionKind::Finished { output, .. } = completion.kind else {
        return Err(("editor-open did not finish".to_string(), false));
    };
    match output {
        B2Output::Editor(result) => result.map_err(|error| (error.detail, error.unsupported)),
        _ => Err(("editor-open unexpected output variant".to_string(), false)),
    }
}

fn b2_close_editor(lane: &mut B2Lane, handle: PluginHandle) -> Option<u64> {
    lane.submit_gui("editor-close", B2Op::EditorClose { handle })
}

/// The B2 healthy-path editor exercise — the same logical sequence as
/// `exercise_editor`, but every editor verb is a non-blocking submission
/// and sequencing uses independent OS observables. Completions are
/// harvested as evidence; the verdict-relevant ones are awaited at
/// labeled checkpoints.
#[expect(clippy::too_many_arguments)]
fn b2_exercise_editor(
    lane: &mut B2Lane,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    slot: SurfaceSlotId,
    handle: PluginHandle,
    lease: ParentSlotLease,
    abi: Abi,
    container_hwnd: u64,
    host_root: u64,
    expected_child_pid: Option<u32>,
    input_log: &Path,
    physical_input: bool,
) -> Value {
    let mut out = json!({});
    out["host_slot_container_before_open"] = hwnd_facts(container_hwnd);
    let lease_raw = lease.raw();
    let open = b2_open_editor(lane, handle, lease_raw, container_hwnd);
    let open_unsupported = open
        .as_ref()
        .err()
        .is_some_and(|(_, unsupported)| *unsupported);
    let open_ok = open.is_ok();
    out["open"] = match &open {
        Ok(capabilities) => json!({"ok": true, "capabilities": capabilities}),
        Err((error, _)) => json!({"ok": false, "error": error}),
    };
    out["open_unsupported"] = json!(open_unsupported);
    if open_ok {
        lane.submit_gui(
            "visibility-initial-show",
            B2Op::EditorVisibility {
                handle,
                visible: true,
            },
        );
        settle(GUI_SETTLE.as_millis() as u64);
        lane.harvest();
        let class = abi.editor_class();
        let parent = container_hwnd;
        let editor = wait_editor_child(parent, class, expected_child_pid, false).unwrap_or(0);
        out["window_discovery"] = json!({
            "parent": parent,
            "parent_facts": if parent == 0 { Value::Null } else { hwnd_facts(parent) },
            "editor_hwnd": editor,
            "editor_facts": if editor == 0 { Value::Null } else { hwnd_facts(editor) },
            "expected_child_pid": expected_child_pid,
            "host_process_id": std::process::id(),
            "host_root": host_root,
            "synchronization": "independent OS window observation, never a completion wait — the host-UI-thread reconciliation pattern",
        });
        if editor != 0 {
            let facts_pid = win32::window_pid(editor);
            let parent_expectation = direct_parent(editor) == parent;
            let cross_process = expected_child_pid.is_some_and(|pid| pid != std::process::id());
            out["topology_checks"] = json!({
                "direct_parent_matches_attach_parent": parent_expectation,
                "editor_pid_matches_child_runner": expected_child_pid.is_none_or(|pid| facts_pid == pid),
                "editor_pid_matches_host_process": facts_pid == std::process::id(),
                "editor_root_matches_host_root": win32::root_ancestor(editor) == host_root,
                "cross_process_editor": cross_process,
                "editor_pid": facts_pid,
                "parent_pid": win32::window_pid(parent),
            });
            out["input_queue"] = json!({
                "schema": "rf1731-b1-input-queue/v1",
                "stage": "post-attach-discovery",
                "detach_attempted": false,
                "reason": "B2 removes the host thread from the dangerous call instead of keeping input queues apart — B1 showed the dialog-popup path re-attaches through the host root owner, so detachment is not load-bearing in this arm",
                "state": input_queue_state(parent, editor),
            });
            out["display"] = capture_editor_color_observed(editor, abi);
        }

        lane.submit_gui(
            "resize-normalize",
            B2Op::EditorResize {
                handle,
                width: 320.0,
                height: 240.0,
            },
        );
        settle(GUI_SETTLE.as_millis() as u64);
        lane.harvest();
        let before = (editor != 0)
            .then(|| win32::window_rect(editor).ok())
            .flatten();
        let resize_id = lane.submit_gui(
            "resize",
            B2Op::EditorResize {
                handle,
                width: 384.0,
                height: 288.0,
            },
        );
        settle(GUI_SETTLE.as_millis() as u64);
        lane.harvest();
        let mut resize_api = "pending";
        if let Some(id) = resize_id
            && let Ok(record) = lane.await_recorded(id, Duration::from_millis(900))
            && record["kind"].as_str() == Some("finished")
            && record["late"].as_bool() == Some(false)
            && record["stale_generation"].as_bool() == Some(false)
            && record["output"]["kind"].as_str() == Some("editor")
            && record["output"]["status"].as_str() == Some("ok")
        {
            resize_api = "ok";
        }
        out["resize"] = json!({"api": resize_api});
        if editor != 0 {
            let after = win32::window_rect(editor).ok();
            let before_size = before.map(|r| (r.width(), r.height()));
            let after_size = after.map(|r| (r.width(), r.height()));
            let observed_resize = match (before_size, after_size) {
                (Some((bw, bh)), Some((aw, ah))) => aw > bw && ah > bh,
                _ => false,
            };
            out["resize"]["observation"] = json!({
                "before": before_size.map(|(width, height)| json!({"width": width, "height": height})),
                "after": after_size.map(|(width, height)| json!({"width": width, "height": height})),
                "observed_editor_rect_grew": observed_resize,
                "oracle": "independent Win32 window rect before/after the editor-ops resize; exact logical-to-device scaling is recorded rather than assumed",
            });
        }

        // B2-specific coalescing probe: a same-generation resize storm
        // with no intervening harvest — the lane records how many
        // submissions merged instead of executing.
        let storm_before = lane.requests.len();
        for index in 0..6_u32 {
            lane.submit_gui(
                "resize-storm",
                B2Op::EditorResize {
                    handle,
                    width: 384.0 + f64::from(index),
                    height: 288.0 + f64::from(index),
                },
            );
        }
        let storm_submissions = lane.requests.len() - storm_before;
        settle(GUI_SETTLE.as_millis() as u64);
        lane.harvest();
        let storm_coalesced = lane.requests[storm_before..]
            .iter()
            .filter(|request| request.submission["kind"].as_str() == Some("coalesced"))
            .count();
        out["resize_storm"] = json!({
            "submissions": storm_submissions,
            "coalesced_submissions": storm_coalesced,
            "note": "merge count depends on worker timing; the deterministic mechanics proof is the b2.rs unit test, this row records what the healthy lane observed",
        });

        lane.submit_gui(
            "wire-key-a-down",
            B2Op::EditorKey {
                handle,
                key: key_a(GuiKeyDirection::Down),
            },
        );
        lane.submit_gui(
            "wire-key-a-up",
            B2Op::EditorKey {
                handle,
                key: key_a(GuiKeyDirection::Up),
            },
        );
        settle(GUI_SETTLE.as_millis() as u64);
        lane.harvest();
        out["wire_input"] = json!({
            "provenance": "host-wire SendGuiKey synthetic editor-ops verb submitted through the B2 dispatcher; not an OS input queue claim",
            "submission": "non-blocking",
        });
        if editor != 0 {
            let title = win32::window_text(editor);
            out["wire_input"]["observed_title"] = json!(title);
            out["wire_input"]["fixture_tokens_observed"] =
                json!(title.contains("kd:") && title.contains("ku:"));
            if physical_input {
                out["physical_input"] = physical_input_probe(editor, abi, input_log);
            } else {
                out["physical_input"] = json!({"attempted": false, "verdict": "NotRun", "reason": "disabled by --no-physical-input", "provenance": "not injected"});
            }
        }

        if editor != 0 {
            out["wire_pointer"] =
                b2_wire_pointer_probe(lane, handle, abi, parent, editor, input_log);
            out["gpui_dock_layout"] = b0_gpui_dock_probe(gui, window, slot, editor, parent);
        }

        let close_id = b2_close_editor(lane, handle);
        if editor != 0 {
            let destroyed = wait_window_gone(editor);
            out["close"] = json!({
                "submitted": close_id.is_some(),
                "editor_destroyed": destroyed,
                "post_close_facts": hwnd_facts(editor),
                "synchronization": "independent OS window-destruction observation",
            });
        } else {
            out["close"] = json!({"submitted": close_id.is_some()});
        }
        if let Some(id) = close_id {
            let _ = lane.await_recorded(id, Duration::from_millis(900));
        }
    }
    lane.harvest();
    out["session_end"] = json!({"ok": true, "mechanism": "EditorClose ends the session inside the dispatcher thread"});
    out
}

fn run_editor_arm_b2(
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    fixture: &Fixture,
    input_log: &Path,
    physical_input: bool,
) -> Value {
    let native_lease = match lease_native_slot(gui, window, view) {
        Ok(native_lease) => native_lease,
        Err(error) => return json!({"lease": {"ok": false, "error": error}}),
    };
    let parent_slot_lease = native_lease.session;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let mut lane = match B2Lane::spawn(abi, fixture) {
        Ok(lane) => lane,
        Err(error) => {
            let release = release_native_slot(gui, window, &native_lease);
            return json!({"runner": {"ok": false, "error": error}, "lease_release": release});
        }
    };
    let spawn_env: Vec<(&str, String)> = vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())];
    let instance = match b2_instantiate(&mut lane, fixture, &spawn_env) {
        Ok(instance) => instance,
        Err(error) => {
            lane.harvest();
            let dispatch = lane.evidence_json();
            lane.dispatcher.shutdown();
            let release = release_native_slot(gui, window, &native_lease);
            return json!({
                "instantiate": {"ok": false, "error": error},
                "b2_dispatch": dispatch,
                "lease_release": release,
            });
        }
    };
    let handle = instance.handle;
    let mut prep = json!({});
    if let Err(error) = b2_drive_to_processing(&mut lane, handle) {
        prep["drive_to_processing"] = json!({"ok": false, "error": error});
    } else {
        prep["drive_to_processing"] = json!({"ok": true});
        prep["audio_normal"] = b2_endpoint_audio_series(&mut lane, handle, 8);
        prep["state"] = b2_state_proof(&mut lane, handle, abi);
    }
    let caps_output = lane.control(
        "negotiated-gui-capabilities",
        B2Op::NegotiatedGuiCapabilities { handle },
    );
    let negotiated_gui_capabilities = match caps_output {
        Ok(B2Output::Capabilities(Ok(bits))) => json!({
            "bits": bits,
            "hex": format!("0x{bits:x}"),
            "gui_floating": bits & wire::WIRE_CAPABILITY_GUI_FLOATING != 0,
            "gui_docked": bits & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
        }),
        Ok(B2Output::Capabilities(Err(error))) => json!({"error": format!("{error}")}),
        Ok(_) => json!({"error": "unexpected output variant"}),
        Err(error) => json!({"error": error}),
    };
    let lifecycle_output = lane.control("lifecycle-query", B2Op::Lifecycle { handle });
    let lifecycle = match lifecycle_output {
        Ok(B2Output::Lifecycle(state)) => state,
        _ => None,
    };
    prep["instance"] = json!({
        "handle": format!("{handle:?}"),
        "child_pid": instance.child_pid,
        "lifecycle": lifecycle,
        "negotiated_gui_capabilities": negotiated_gui_capabilities,
    });

    // Win32 Adapter prototype in the live lane: host-window activation
    // and visibility — two members of the dangerous family — routed
    // through the dispatcher instead of executed on the orchestrator.
    // OS-level foreground-lock denials are data, not failures.
    lane.submit_gui(
        "win32-adapter-show-host-root",
        B2Op::Win32(crate::b2_host::Win32DangerousOp::Show {
            hwnd: host_root,
            cmd: win32::SHOW_SHOW,
        }),
    );
    lane.submit_gui(
        "win32-adapter-set-foreground-host-root",
        B2Op::Win32(crate::b2_host::Win32DangerousOp::SetForeground { hwnd: host_root }),
    );

    let editor = b2_exercise_editor(
        &mut lane,
        gui,
        window,
        native_lease.slot,
        handle,
        parent_slot_lease,
        abi,
        container_hwnd,
        host_root,
        instance.child_pid,
        input_log,
        physical_input,
    );

    // Generation bump at session end: the production pattern that
    // invalidates any late GUI-plane reply for the closed session.
    lane.dispatcher.bump_generation();

    let close = lane.control_host("teardown-close-gui", HostCommand::CloseGui { handle });
    let stop = lane.control_host("teardown-stop", HostCommand::StopProcessing { handle });
    let deactivate = lane.control_host("teardown-deactivate", HostCommand::Deactivate { handle });
    let mut destroy = lane.control_host("teardown-destroy", HostCommand::Destroy { handle });
    let mut kill_used = false;
    if destroy.is_err() {
        let kill = lane.control("teardown-kill-child", B2Op::KillChild { handle });
        kill_used = matches!(kill, Ok(B2Output::Unit(Ok(()))));
        settle(200);
        destroy = lane.control_host("teardown-destroy-retry", HostCommand::Destroy { handle });
    }
    settle(100);
    lane.harvest();
    let lifecycle_output = lane.control("teardown-lifecycle-check", B2Op::Lifecycle { handle });
    let slot_freed = matches!(lifecycle_output, Ok(B2Output::Lifecycle(None)));
    let cleanup = json!({
        "close_gui": status(close.as_ref()),
        "stop_processing": status(stop.as_ref()),
        "deactivate": status(deactivate.as_ref()),
        "destroy": status(destroy.as_ref()),
        "destroy_error": destroy.err(),
        "external_safe_kill_used": kill_used,
        "slot_freed": slot_freed,
    });
    lane.harvest();
    let dispatch = lane.evidence_json();
    lane.dispatcher.shutdown();
    let release = release_native_slot(gui, window, &native_lease);
    json!({
        "lease": {
            "ok": true,
            "raw": parent_slot_lease.raw(),
            "slot_index": (parent_slot_lease.raw() >> 32) as u32,
            "sequence": (parent_slot_lease.raw() & 0xffff_ffff) as u32,
            "container_hwnd": container_hwnd,
            "container_facts": hwnd_facts(container_hwnd),
            "host_root": host_root,
            "host_root_facts": hwnd_facts(host_root),
        },
        "preparation": prep,
        "editor": editor,
        "cleanup": cleanup,
        "lease_release": release,
        "artifact": fixture.evidence,
        "b2_dispatch": dispatch,
    })
}

// ---------------------------------------------------------------------
// B2 fault-matrix port
// ---------------------------------------------------------------------

/// `controlled_fault_submissions` with the host counter snapshot routed
/// through the dispatcher — the pump handshake itself is unchanged
/// because endpoints are `Send` and live on the orchestrator.
fn controlled_fault_submissions_b2(
    lane: &mut B2Lane,
    handle: PluginHandle,
    pump: &PumpHandle,
    normalized: f64,
    lookahead_blocks: u64,
) -> Result<Vec<FaultSubmissionEvidence>, String> {
    const RETRY_LIMIT: usize = 8;
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(750);

    let counter_snapshot = |lane: &mut B2Lane| -> Result<AudioCounterSnapshot, String> {
        match lane.control("fault-counter-snapshot", B2Op::AudioCounters { handle })? {
            B2Output::AudioCounters(Some(snapshot)) => Ok(snapshot),
            B2Output::AudioCounters(None) => {
                Err("affected L1 audio counters unavailable".to_string())
            }
            _ => Err("fault-counter-snapshot: unexpected output variant".to_string()),
        }
    };

    let mut submissions = Vec::new();
    for _ in 0..RETRY_LIMIT {
        pump.arm_fault(normalized);
        let ready = pump.recv_event(HANDSHAKE_TIMEOUT)?;
        let (seq, value) = match ready {
            PumpEvent::FaultAttemptReady { seq, value } => (seq, value),
            other @ PumpEvent::FaultAttemptCompleted { .. } => {
                return Err(format!(
                    "fault pump expected attempt readiness, got {other:?}"
                ));
            }
        };
        if value.to_bits() != normalized.to_bits() {
            return Err(format!(
                "fault pump announced value {value}, expected {normalized}"
            ));
        }
        let before = counter_snapshot(lane)?;
        pump.permit_fault_attempt();
        let completed = pump.recv_event(HANDSHAKE_TIMEOUT)?;
        let (completed_seq, completed_value, submission_path_reached) = match completed {
            PumpEvent::FaultAttemptCompleted {
                seq: completed_seq,
                value: completed_value,
                submission_path_reached,
            } => (completed_seq, completed_value, submission_path_reached),
            other @ PumpEvent::FaultAttemptReady { .. } => {
                return Err(format!(
                    "fault pump completion did not match attempt {seq}: {other:?}"
                ));
            }
        };
        if completed_seq != seq || completed_value.to_bits() != normalized.to_bits() {
            return Err(format!(
                "fault pump completion seq/value {completed_seq}/{completed_value} did not match attempt {seq}/{normalized}"
            ));
        }
        let after = counter_snapshot(lane)?;
        let counter_dropped = counter_drop(before, after)?;
        let delivered = submission_path_reached && !counter_dropped;
        submissions.push(FaultSubmissionEvidence {
            seq,
            value,
            submission_path_reached,
            counter_dropped,
            delivered,
            counter_before: before.dropped_submits,
            counter_after: after.dropped_submits,
            evaluation_seq: seq + lookahead_blocks,
            horizon_dropped: None,
        });
        if delivered || !submission_path_reached {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    Ok(submissions)
}

/// B2 port of the healthy-mutation reattachment family. The editor-verb
/// mutations are non-blocking dispatcher submissions; the detach probes
/// and host-window focus request stay on the orchestrator exactly as in
/// B1 so the input-queue evidence is comparable. B2 deliberately does
/// not maintain detachment: B1 showed the dialog-popup mutation
/// re-attaches through the host root owner even under maintained
/// detachment, so this arm's isolation claim rests on thread removal,
/// not queue separation.
fn probe_input_queue_reattachment_b2(
    lane: &mut B2Lane,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    handle: PluginHandle,
    parent: u64,
    editor: u64,
) -> Value {
    let mut probes = Vec::new();

    lane.submit_gui(
        "mutation-wire-editor-set-focus",
        B2Op::EditorFocus {
            handle,
            focused: true,
        },
    );
    settle(160);
    lane.harvest();
    probes.push(json!({
        "mutation": "wire-editor-set-focus",
        "provenance": "host-wire SetGuiFocus(true) submitted to the B2 dispatcher while the child is healthy; no physical input",
        "submission": "non-blocking",
        "detach_probe": input_queue_mutation_probe("after-wire-editor-set-focus", parent, editor, false),
    }));

    let start = Instant::now();
    let focus_request = gui.request_focus(window, true);
    settle(240);
    let foreground = gui.os_foreground_state(window);
    probes.push(json!({
        "mutation": "host-window-focus-request",
        "provenance": "RealOsGuiTest::request_focus(true), queued onto the GPUI app thread that owns the host window; OS foreground is measured independently and no physical input is used",
        "api": {
            "request_status": status(focus_request.as_ref()),
            "request_error": focus_request.err().map(|e| format!("{e:?}")),
            "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
            "os_foreground_after_settle": foreground_state_json(foreground),
        },
        "detach_probe": input_queue_mutation_probe("after-host-window-focus-request", parent, editor, false),
    }));

    for (kind, label) in [
        (GuiPopupKind::ChildWindow, "child-window"),
        (GuiPopupKind::Dialog, "dialog"),
    ] {
        lane.submit_gui(
            "mutation-popup-open",
            B2Op::EditorPopup {
                handle,
                kind,
                open: true,
            },
        );
        settle(180);
        lane.harvest();
        probes.push(json!({
            "mutation": format!("wire-popup-{label}-open"),
            "provenance": "host-wire SetGuiPopup open submitted to the B2 dispatcher while the child is healthy; popup/owner topology is measured before the UI-stop fault",
            "submission": "non-blocking",
            "aux_windows": fixture_aux_window_facts(editor),
            "detach_probe": input_queue_mutation_probe(&format!("after-popup-{label}-open"), parent, editor, false),
        }));
        lane.submit_gui(
            "mutation-popup-close",
            B2Op::EditorPopup {
                handle,
                kind,
                open: false,
            },
        );
        settle(120);
        lane.harvest();
        probes.push(json!({
            "mutation": format!("wire-popup-{label}-close"),
            "provenance": "host-wire SetGuiPopup close submitted to the B2 dispatcher",
            "submission": "non-blocking",
            "aux_windows": fixture_aux_window_facts(editor),
            "detach_probe": input_queue_mutation_probe(&format!("after-popup-{label}-close"), parent, editor, false),
        }));
    }

    json!({
        "schema": "rf1731-b1-input-queue/v1",
        "arm_difference": "B2 submits every wire mutation through the dispatcher without waiting; B1's observed dialog-popup reattachment through the host root owner is why this arm does not depend on input-queue detachment holding",
        "mutation_probes": probes,
        "ime": {
            "verdict": "NotRun",
            "reason": "the test_editor fixture and wire surface expose no IME mutation hook; IME reattachment remains an unmeasured risk rather than a Pass",
        },
        "sync_wait_inventory": [
            "AttachThreadInput observation calls are synchronous Win32 API calls on the orchestrator and their elapsed time is recorded per call — unchanged from B1 because they are measurement probes, not host GUI operations",
            "wire focus/popup mutations are non-blocking dispatcher submissions; their completions are harvested evidence rather than sequencing dependencies",
            "host focus uses the GPUI app-thread request path (15 s driver command bound) plus bounded OS foreground observation; no direct foreign-thread SetFocus mutation is attempted",
        ],
    })
}

/// B2 port of the wedged-editor operation family: the verbs are submitted
/// with no waiting at all, then the orchestrator performs independent
/// work while the dispatcher absorbs the wedge. The harvested completions
/// — late, timed-out, or expired-skipped — are the comparison against
/// B1's serialized 500 ms timeout waits on the host thread.
fn probe_editor_ops_during_ui_stop_b2(lane: &mut B2Lane, handle: PluginHandle) -> Value {
    let mut submissions = Vec::new();
    let family: Vec<(&str, B2Op)> = vec![
        (
            "resize",
            B2Op::EditorResize {
                handle,
                width: 384.0,
                height: 288.0,
            },
        ),
        (
            "visibility_hide",
            B2Op::EditorVisibility {
                handle,
                visible: false,
            },
        ),
        (
            "visibility_show",
            B2Op::EditorVisibility {
                handle,
                visible: true,
            },
        ),
        (
            "focus",
            B2Op::EditorFocus {
                handle,
                focused: true,
            },
        ),
        (
            "focus_target_editor",
            B2Op::EditorFocusTarget {
                handle,
                target: GuiFocusTarget::Editor,
            },
        ),
        (
            "popup_child_open",
            B2Op::EditorPopup {
                handle,
                kind: GuiPopupKind::ChildWindow,
                open: true,
            },
        ),
        (
            "popup_child_close",
            B2Op::EditorPopup {
                handle,
                kind: GuiPopupKind::ChildWindow,
                open: false,
            },
        ),
    ];
    let family_start = Instant::now();
    for (label, op) in family {
        let before = lane.requests.len();
        let id = lane.submit_gui(&format!("ui-stop-{label}"), op);
        let evidence = lane.requests.get(before).map(|request| {
            json!({
                "verb": label,
                "id": id,
                "submit_elapsed_ms": request.submit_elapsed_ms,
                "submission": request.submission,
            })
        });
        submissions
            .push(evidence.unwrap_or_else(|| json!({"verb": label, "submission": "not-recorded"})));
    }
    let family_submit_elapsed_ms = family_start.elapsed().as_secs_f64() * 1000.0;
    json!({
        "provenance": "host-wire editor-ops verbs submitted to the B2 dispatcher after the UI-stop trigger; the orchestrator never waits inside any of them",
        "fault_phase": "post-ui-stop operation delivery",
        "b1_comparison": "B1 executed the same family synchronously on the orchestrator and paid up to one 500 ms wire timeout per verb serialized on the host thread; B2 pays only submission cost here",
        "family_submit_elapsed_ms": family_submit_elapsed_ms,
        "submissions": submissions,
    })
}

fn b2_wait_failed(lane: &mut B2Lane, handle: PluginHandle, timeout: Duration) -> Value {
    let output = lane.control(
        "wait-failed",
        B2Op::WaitFailed {
            handle,
            timeout_ms: timeout.as_millis() as u64,
        },
    );
    match output {
        Ok(B2Output::WaitFailed(evidence)) => evidence,
        other => json!({
            "failed": false,
            "error": format!("wait-failed control did not produce evidence: {}", match other {
                Ok(_) => "unexpected output variant".to_string(),
                Err(error) => error,
            }),
        }),
    }
}

/// Opens the affected editor through the dispatcher for a fault case and
/// discovers it through independent OS observation — the fault-matrix
/// equivalent of `open_l1_session`.
fn b2_open_fault_editor(
    lane: &mut B2Lane,
    handle: PluginHandle,
    lease_raw: u64,
    abi: Abi,
    child_pid: Option<u32>,
    container_hwnd: u64,
    host_root: u64,
) -> Result<(u64, Value), String> {
    b2_open_editor(lane, handle, lease_raw, container_hwnd)
        .map_err(|(error, _)| format!("session.open: {error}"))?;
    lane.submit_gui(
        "visibility-initial-show",
        B2Op::EditorVisibility {
            handle,
            visible: true,
        },
    );
    settle(GUI_SETTLE.as_millis() as u64);
    lane.harvest();
    let class = abi.editor_class();
    let parent = container_hwnd;
    let editor = wait_editor_child(parent, class, child_pid, false).unwrap_or(0);
    if editor == 0 {
        return Err(format!(
            "editor child {class} not found below parent {parent:#x}"
        ));
    }
    let metrics = json!({
        "open": {"ok": true, "submission": "dispatcher-mediated; completion awaited once at this labeled checkpoint"},
        "parent": parent,
        "parent_facts": hwnd_facts(parent),
        "editor_hwnd": editor,
        "editor_facts": hwnd_facts(editor),
        "topology_checks": {
            "direct_parent_matches_attach_parent": direct_parent(editor) == parent,
            "editor_pid_matches_child_runner": child_pid.is_none_or(|pid| win32::window_pid(editor) == pid),
            "cross_process_editor": child_pid.is_some_and(|pid| pid != std::process::id()),
        },
        "input_queue": {
            "schema": "rf1731-b1-input-queue/v1",
            "stage": "post-attach-discovery",
            "detach_attempted": false,
            "reason": "B2 does not maintain detachment — the arm's isolation claim is host-thread removal, and B1 showed dialog-popup reattachment defeats queue separation anyway",
            "state": input_queue_state(parent, editor),
        },
        "host_root": host_root,
    });
    Ok((editor, metrics))
}

#[expect(clippy::too_many_arguments)]
fn run_fault_case_b2(
    recorder: &mut Recorder,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    fixture: &Fixture,
    input_log: &Path,
    kind: FaultKind,
) {
    let arm = Arm::B2;
    let case = format!("fault-{}-{}-{}", kind.name(), abi.name(), arm.name());
    let mut verdict = "Fail";
    let native_lease = match lease_native_slot(gui, window, view) {
        Ok(native_lease) => native_lease,
        Err(error) => {
            recorder.row(
                &case,
                "Fail",
                json!({
                    "abi": abi.name(),
                    "arm": arm.name(),
                    "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently",
                    "runtime_outcome": error,
                }),
            );
            return;
        }
    };
    let parent_slot_lease = native_lease.session;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let lease_raw = parent_slot_lease.raw();
    let mut lane_opt = None::<B2Lane>;
    let mut metrics = (|| -> Result<Value, String> {
        let mut lane = B2Lane::spawn(abi, fixture)?;
        let affected_env: Vec<(&str, String)> = match kind {
            FaultKind::UiStop => {
                vec![
                    ("RVF_TEST_EDITOR_HANG_ON_KEYDOWN", format!("0x{KEY_X:02x}")),
                    ("RVF_B0_PLUGIN_ABI", abi.name().to_string()),
                ]
            }
            _ => vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())],
        };
        let sibling_env: Vec<(&str, String)> = vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())];
        let affected = b2_instantiate(&mut lane, fixture, &affected_env)?;
        let sibling = b2_instantiate(&mut lane, fixture, &sibling_env)?;
        b2_drive_to_processing(&mut lane, affected.handle)?;
        b2_drive_to_processing(&mut lane, sibling.handle)?;
        let (opened_editor, attach_metrics) = b2_open_fault_editor(
            &mut lane,
            affected.handle,
            lease_raw,
            abi,
            affected.child_pid,
            container_hwnd,
            host_root,
        )?;
        let input_queue_reattachment = if kind == FaultKind::UiStop {
            probe_input_queue_reattachment_b2(
                &mut lane,
                gui,
                window,
                affected.handle,
                container_hwnd,
                opened_editor,
            )
        } else {
            Value::Null
        };
        let affected_endpoint = b2_prepare_endpoint(&mut lane, affected.handle)?;
        let sibling_endpoint = b2_prepare_endpoint(&mut lane, sibling.handle)?;
        let affected_pump = start_pump(affected_endpoint);
        let sibling_pump = start_pump(sibling_endpoint);
        settle(400);
        let observer_path = input_log
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("observer-{case}.jsonl"));
        let mut observer = spawn_observer(
            &observer_path,
            host_root,
            opened_editor,
            affected.child_pid,
            if kind == FaultKind::UiStop {
                Duration::from_millis(6500)
            } else {
                Duration::from_millis(2800)
            },
        )?;
        let affected_lookahead_blocks = infer_lookahead_blocks(&affected_pump.all_samples())
            .ok_or("affected pump did not expose a complete initial latency-warmup prefix")?;
        let affected_mark = affected_pump.mark();
        let sibling_mark = sibling_pump.mark();
        let trigger_start = Instant::now();
        let (trigger, mut affected_fault_submissions) = match kind {
            FaultKind::UiStop => {
                let before = lane.requests.len();
                let trigger_id = lane.submit_gui(
                    "trigger-wire-key-x-down",
                    B2Op::EditorKey {
                        handle: affected.handle,
                        key: key_x(GuiKeyDirection::Down),
                    },
                );
                let submission = lane.requests.get(before).map(|request| {
                    json!({
                        "id": trigger_id,
                        "submit_elapsed_ms": request.submit_elapsed_ms,
                        "submission": request.submission,
                    })
                });
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "wire SendGuiKey VK_X to the VST3 editor submitted through the B2 dispatcher; the fixture's editor thread enters its explicit wedge hook",
                        "provenance": "host-wire synthetic key; no physical input",
                        "submission": submission,
                    }),
                    Vec::new(),
                )
            }
            FaultKind::ProcessHang => {
                let submissions = controlled_fault_submissions_b2(
                    &mut lane,
                    affected.handle,
                    &affected_pump,
                    FAULT_HANG,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 3.375 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
            FaultKind::ProcessAbort => {
                let submissions = controlled_fault_submissions_b2(
                    &mut lane,
                    affected.handle,
                    &affected_pump,
                    FAULT_ABORT,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 1.125 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
        };
        let operations_during_ui_stop = if kind == FaultKind::UiStop {
            // The experiment's core measurement: the orchestrator submits
            // the whole verb family without blocking, then immediately
            // performs independent work while the dispatcher absorbs the
            // wedge.
            let probe = probe_editor_ops_during_ui_stop_b2(&mut lane, affected.handle);
            let independent_start = Instant::now();
            let pump_probe = affected_pump.all_samples().len();
            lane.harvest();
            let independent_work = json!({
                "orchestrator_independent_work_during_gui_wedge": {
                    "pump_samples_observed_without_blocking": pump_probe,
                    "elapsed_ms": independent_start.elapsed().as_secs_f64() * 1000.0,
                    "note": "the orchestrator kept harvesting evidence while the dispatcher thread absorbed the wedged wire commands — in B1 these same verbs serialized onto the host thread at up to 500 ms each",
                },
            });
            let mut probe = probe;
            probe["independent_work"] = independent_work;
            probe
        } else {
            Value::Null
        };
        settle(1350);
        lane.harvest();
        let trigger_elapsed_ms = trigger_start.elapsed().as_secs_f64() * 1000.0;
        let affected_samples = affected_pump.all_samples();
        for submission in &mut affected_fault_submissions {
            submission.horizon_dropped = evaluate_fault_submission_horizon(
                &affected_samples,
                submission.seq,
                affected_lookahead_blocks,
            );
        }
        let (affected_before, affected_after) = affected_pump.snapshot_since(affected_mark, 4);
        let (sibling_before, sibling_after) = sibling_pump.snapshot_since(sibling_mark, 4);
        let affected_pump_joined = affected_pump.stop();
        let sibling_pump_joined = sibling_pump.stop();
        let observer_status = observer.wait().is_ok_and(|status| status.success());
        let observer_summary = summarize_observer_file(&observer_path);

        let pre_kill_lifecycle = match lane.control(
            "pre-kill-lifecycle",
            B2Op::Lifecycle {
                handle: affected.handle,
            },
        ) {
            Ok(B2Output::Lifecycle(state)) => state,
            _ => None,
        };
        let failed_before_external =
            b2_wait_failed(&mut lane, affected.handle, Duration::from_millis(250));
        let external_kill = if failed_before_external["failed"].as_bool() == Some(true) {
            json!({"needed": false})
        } else {
            let result = lane.control(
                "external-kill-child",
                B2Op::KillChild {
                    handle: affected.handle,
                },
            );
            json!({
                "needed": true,
                "api": match &result {
                    Ok(B2Output::Unit(Ok(()))) => "ok",
                    Ok(B2Output::Unit(Err(_))) | Err(_) => "error",
                    Ok(_) => "unexpected-variant",
                },
                "error": result.err(),
                "provenance": "host-owned safe child termination routed through the dispatcher; no OS force-kill helper",
            })
        };
        let failure = b2_wait_failed(&mut lane, affected.handle, Duration::from_secs(3));
        // Instance failure invalidates its GUI generation: late or queued
        // GUI-plane replies from before the failure must be rejected as
        // stale instead of applied to a dead world. One global generation
        // per dispatcher is a prototype simplification — production would
        // key generations per instance.
        lane.dispatcher.bump_generation();
        lane.harvest();
        let editor_gone = wait_window_gone(opened_editor);
        let close_id = lane.submit_gui(
            "fault-editor-close",
            B2Op::EditorClose {
                handle: affected.handle,
            },
        );
        if let Some(id) = close_id {
            let _ = lane.await_recorded(id, Duration::from_millis(1_500));
        }
        lane.harvest();
        let close = json!({"submitted": close_id.is_some()});
        let affected_destroy = b2_destroy_instance(&mut lane, affected.handle);
        let sibling_destroy = b2_destroy_instance(&mut lane, sibling.handle);

        let recovery = match b2_instantiate(&mut lane, fixture, &sibling_env) {
            Ok(recovered) => {
                let drive = b2_drive_to_processing(&mut lane, recovered.handle);
                if drive.is_ok() {
                    let audio = b2_endpoint_audio_series(&mut lane, recovered.handle, 8);
                    let audio_observed_exact_blocks =
                        audio["observed_exact_pass_through_blocks"].clone();
                    let destroy = b2_destroy_instance(&mut lane, recovered.handle);
                    json!({
                        "instantiated": true,
                        "child_pid": recovered.child_pid,
                        "drive": "ok",
                        "audio": audio,
                        "audio_exact_blocks": audio_observed_exact_blocks,
                        "audio_exact_blocks_meaning": "observed_exact_pass_through_blocks under the RT endpoint provenance model",
                        "destroy": destroy,
                    })
                } else {
                    json!({"instantiated": true, "child_pid": recovered.child_pid, "drive_error": drive.err()})
                }
            }
            Err(error) => json!({"instantiated": false, "error": error}),
        };
        let distinct_dedicated_children = match (affected.child_pid, sibling.child_pid) {
            (Some(affected_pid), Some(sibling_pid)) => affected_pid != sibling_pid,
            _ => false,
        };
        let dropped_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.counter_dropped)
            .count();
        let delivered_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.delivered)
            .count();
        let fault_horizon_consistent = affected_fault_submissions
            .iter()
            .all(fault_horizon_consistent);
        let fault_submit_complete = match kind {
            FaultKind::UiStop => true,
            FaultKind::ProcessHang => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_HANG.to_bits()
                    })
                    && fault_horizon_consistent
            }
            FaultKind::ProcessAbort => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_ABORT.to_bits()
                    })
                    && fault_horizon_consistent
            }
        };
        let abort_exited_without_external_kill =
            kind != FaultKind::ProcessAbort || external_kill["needed"].as_bool() == Some(false);
        let first_delivered_fault_seq = affected_fault_submissions
            .iter()
            .find_map(|submission| submission.delivered.then_some(submission.seq));
        let observed_after_delivered_fault_grace =
            first_delivered_fault_seq.map_or(usize::MAX, |fault_seq| {
                affected_after
                    .iter()
                    .filter(|sample| sample.seq > fault_seq.saturating_add(8) && sample.observed)
                    .count()
            });
        let process_hang_audio_ceased = kind != FaultKind::ProcessHang
            || (first_delivered_fault_seq.is_some() && observed_after_delivered_fault_grace == 0);
        let evidence_complete = observer_summary["ok"].as_bool() == Some(true)
            && distinct_dedicated_children
            && fault_submit_complete
            && abort_exited_without_external_kill
            && process_hang_audio_ceased
            && !affected_after.is_empty()
            && !sibling_after.is_empty()
            && failure["failed"].as_bool() == Some(true)
            && recovery["audio_exact_blocks"]
                .as_u64()
                .is_some_and(|count| count > 0)
            && recovery["audio"]["errors"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && sibling_destroy["slot_freed"].as_bool() == Some(true);
        if evidence_complete {
            verdict = "Pass";
        }
        lane.harvest();
        let dispatch = lane.evidence_json();
        lane_opt = Some(lane);
        Ok(json!({
            "lease": {
                "raw": parent_slot_lease.raw(),
                "slot_index": (parent_slot_lease.raw() >> 32) as u32,
                "sequence": (parent_slot_lease.raw() & 0xffff_ffff) as u32,
                "container_hwnd": container_hwnd,
                "container_facts": hwnd_facts(container_hwnd),
                "host_root": host_root,
                "host_root_facts": hwnd_facts(host_root),
            },
            "artifact": fixture.evidence,
            "instances": {
                "affected": {"handle": format!("{:?}", affected.handle), "child_pid": affected.child_pid},
                "sibling": {"handle": format!("{:?}", sibling.handle), "child_pid": sibling.child_pid},
                "distinct_dedicated_children": distinct_dedicated_children,
            },
            "attach": attach_metrics,
            "input_queue_reattachment": input_queue_reattachment,
            "trigger": trigger,
            "operations_during_ui_stop": operations_during_ui_stop,
            "trigger_elapsed_ms": trigger_elapsed_ms,
            "audio": {
                "measurement_model": "independent RT endpoint pump threads; exact input bit identity plus ProcessOutcomeProvenance separate real child renders from bounded fallback output; fault delivery is measured by a paused one-block dropped-submit counter handshake and corroborated at seq+lookahead",
                "affected_before": summarize_samples(&affected_before),
                "affected_after": summarize_samples(&affected_after),
                "affected_fault_submissions": affected_fault_submissions
                    .iter()
                    .map(fault_submission_json)
                    .collect::<Vec<_>>(),
                "affected_fault_submit_dropped_attempts": dropped_fault_submissions,
                "affected_fault_delivered_submissions": delivered_fault_submissions,
                "affected_fault_horizon_consistent": fault_horizon_consistent,
                "affected_fault_submit_complete": fault_submit_complete,
                "process_abort_exited_without_external_kill": abort_exited_without_external_kill,
                "first_delivered_fault_seq": first_delivered_fault_seq,
                "observed_after_delivered_fault_grace": observed_after_delivered_fault_grace,
                "process_hang_audio_ceased": process_hang_audio_ceased,
                "sibling_before": summarize_samples(&sibling_before),
                "sibling_after": summarize_samples(&sibling_after),
                "affected_pump_joined": affected_pump_joined,
                "sibling_pump_joined": sibling_pump_joined,
                "affected_lookahead_blocks": affected_lookahead_blocks,
                "lookahead_carryover_blocks_excluded": 4,
            },
            "host_ui": {
                "observer": observer_summary,
                "observer_process_success": observer_status,
                "probe_provenance": "independent observer process using SendMessageTimeoutW(WM_NULL); query-only window/process reads",
            },
            "failure": {
                "pre_kill_lifecycle": pre_kill_lifecycle,
                "before_external_kill": failed_before_external,
                "external_safe_kill": external_kill,
                "failed_wait": failure,
                "editor_window_destroyed_after_failure": editor_gone,
            },
            "cleanup": {
                "close": close,
                "affected_destroy": affected_destroy,
                "sibling_destroy": sibling_destroy,
                "lease_release": Value::Null,
            },
            "recovery": recovery,
            "b2_dispatch": dispatch,
        }))
    })();
    if let Some(mut lane) = lane_opt.take() {
        lane.dispatcher.shutdown();
    }
    let lease_release = release_native_slot(gui, window, &native_lease);
    if !native_slot_release_ok(&lease_release) {
        verdict = "Fail";
    }
    if let Ok(metrics) = metrics.as_mut() {
        metrics["cleanup"]["lease_release"] = lease_release.clone();
    }

    match metrics {
        Ok(metrics) => recorder.row(
            &case,
            verdict,
            json!({
                "abi": abi.name(),
                "arm": arm.name(),
                "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently; hang propagation is valid data",
                "metrics": metrics,
                "lease_cleanup": lease_release,
            }),
        ),
        Err(error) => recorder.row(
            &case,
            "Fail",
            json!({
                "abi": abi.name(),
                "arm": arm.name(),
                "requirement": "host UI responsiveness, affected audio, sibling audio, crash/hang/recovery measured independently; hang propagation is valid data",
                "runtime_outcome": error,
                "lease_cleanup": lease_release,
            }),
        ),
    }
}

#[expect(clippy::too_many_arguments)]
fn run_fault_case_b3(
    recorder: &mut Recorder,
    gui: &mut RealOsGuiTest,
    window: WindowId,
    view: ViewInstanceId,
    abi: Abi,
    arm: Arm,
    fixture: &Fixture,
    input_log: &Path,
    kind: FaultKind,
) {
    let case = format!("fault-{}-{}-{}", kind.name(), abi.name(), arm.name());
    let setup = if kind == FaultKind::UiStop {
        gui.update_view(window, b3_marker_spec())
            .and_then(|()| gui.settle())
            .map_err(|e| e.to_string())
    } else {
        Ok(())
    };
    let native_lease = match setup.and_then(|()| lease_native_slot(gui, window, view)) {
        Ok(native_lease) => native_lease,
        Err(error) => {
            for verdict_kind in ["isolation", "recovery"] {
                recorder.row(
                    &format!("{case}-{verdict_kind}"),
                    "Fail",
                    json!({
                        "abi": abi.name(),
                        "arm": arm.name(),
                        "verdict_kind": verdict_kind,
                        "runtime_outcome": error,
                    }),
                );
            }
            return;
        }
    };
    let parent_slot_lease = native_lease.session;
    let container_hwnd = native_lease.container;
    let host_root = win32::root_ancestor(container_hwnd);
    let lease_raw = parent_slot_lease.raw();
    let mut lane_opt = None::<B2Lane>;
    let mut retirement_consumed = false;
    let mut isolation_pass = false;
    let mut recovery_pass = false;
    let mut metrics = (|| -> Result<Value, String> {
        let mut lane = B2Lane::spawn_for_arm(arm, abi, fixture)?;
        let mut affected_env: Vec<(&str, String)> = match kind {
            FaultKind::UiStop => vec![("RVF_B3_BOUNDED_FIXTURE_PAUSE", "1".to_owned())],
            _ => vec![],
        };
        let mut sibling_env: Vec<(&str, String)> = vec![];
        if arm.uses_b0_runner() {
            affected_env.push(("RVF_B0_PLUGIN_ABI", abi.name().to_string()));
            sibling_env.push(("RVF_B0_PLUGIN_ABI", abi.name().to_string()));
        }
        let affected = b2_instantiate(&mut lane, fixture, &affected_env)?;
        let sibling = b2_instantiate(&mut lane, fixture, &sibling_env)?;
        b2_drive_to_processing(&mut lane, affected.handle)?;
        b2_drive_to_processing(&mut lane, sibling.handle)?;
        let (opened_editor, attach_metrics) = b2_open_fault_editor(
            &mut lane,
            affected.handle,
            lease_raw,
            abi,
            affected.child_pid,
            container_hwnd,
            host_root,
        )?;
        let affected_endpoint = b2_prepare_endpoint(&mut lane, affected.handle)?;
        let sibling_endpoint = b2_prepare_endpoint(&mut lane, sibling.handle)?;
        let affected_pump = start_pump(affected_endpoint);
        let sibling_pump = start_pump(sibling_endpoint);
        settle(400);
        let observer_path = input_log
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(format!("observer-{case}.jsonl"));
        let observer_fresh_after = u64::try_from(unix_ms()).unwrap_or(u64::MAX);
        let mut observer = spawn_observer(
            &observer_path,
            host_root,
            opened_editor,
            affected.child_pid,
            Duration::from_millis(7_000),
        )?;
        let affected_lookahead_blocks = infer_lookahead_blocks(&affected_pump.all_samples())
            .ok_or("affected pump did not expose a complete initial latency-warmup prefix")?;
        let affected_mark = affected_pump.mark();
        let sibling_mark = sibling_pump.mark();
        let (supervised, checkpoint, checkpoint_evidence) =
            b3_checkpoint_and_watch(&mut lane, fixture, affected.handle, abi)?;
        if kind == FaultKind::UiStop {
            // The observer is another process. Its creation alone is not
            // evidence that it sampled the live editor before the trigger.
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let raw = std::fs::read_to_string(&observer_path).unwrap_or_default();
                if crate::b3_ui_evidence::baseline_ready(
                    &raw,
                    host_root,
                    opened_editor,
                    affected.child_pid.unwrap_or(0),
                    observer_fresh_after,
                ) {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                } // final oracle will reject a missing baseline
                settle(20);
            }
        }
        let trigger_start = Instant::now();
        let submitted_at = u64::try_from(unix_ms()).unwrap_or(u64::MAX);
        let sibling_lookahead = infer_lookahead_blocks(&sibling_pump.all_samples());
        let sibling_at_trigger = sibling_pump.mark();
        let (trigger, mut affected_fault_submissions) = match kind {
            FaultKind::UiStop => {
                let output = lane.control(
                    "b3-start-bounded-fixture-pause",
                    B2Op::B3StartFixturePause { id: supervised },
                )?;
                match output {
                    B2Output::Unit(Ok(())) => {}
                    B2Output::Unit(Err(error)) => {
                        return Err(format!("B3 fixture command not submitted: {error}"));
                    }
                    _ => return Err("unexpected B3 submission response".into()),
                }
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "fixed 1800ms pause in the affected test editor only; independent dispatcher and audio threads continue",
                        "provenance": "existing synthetic fixture command, submitted but not acknowledged; observation is measured independently",
                    }),
                    Vec::new(),
                )
            }
            FaultKind::ProcessHang => {
                let submissions = controlled_fault_submissions_b2(
                    &mut lane,
                    affected.handle,
                    &affected_pump,
                    FAULT_HANG,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 0.375 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
            FaultKind::ProcessAbort => {
                let submissions = controlled_fault_submissions_b2(
                    &mut lane,
                    affected.handle,
                    &affected_pump,
                    FAULT_ABORT,
                    affected_lookahead_blocks,
                )?;
                (
                    json!({
                        "kind": kind.name(),
                        "mechanism": "shared fixture fault parameter plain 0.125 through one RT audio event",
                        "provenance": "endpoint-submitted synthetic ParamValue event",
                    }),
                    submissions,
                )
            }
        };

        let (detection, host_action, detection_sibling_mark) = if kind == FaultKind::UiStop {
            let (output, observation) = lane.control_while(
                "b3-drive-until-restricted",
                B2Op::B3Drive {
                    id: supervised,
                    budget_ms: 2_200,
                    stop_on_restricted: true,
                },
                || {
                    let deadline = Instant::now() + Duration::from_millis(850);
                    while Instant::now() < deadline {
                        let text = std::fs::read_to_string(&observer_path).unwrap_or_default();
                        if crate::b3_ui_evidence::saw_timeout(
                            &text,
                            affected.child_pid.unwrap_or(0),
                            submitted_at,
                        ) {
                            break;
                        }
                        settle(10);
                    }
                    let begin = b3_observation_ms();
                    let result = b3_observe_host_action(gui, window, view);
                    (begin, b3_observation_ms(), result, sibling_pump.mark())
                },
            )?;
            let B2Output::B3Drive(report) = output else {
                return Err("unexpected B3 monitor reply".into());
            };
            (report, Some(observation), sibling_pump.mark())
        } else {
            let report = b3_drive_lane(
                &mut lane,
                "b3-drive-until-restricted",
                supervised,
                2_200,
                true,
            )?;
            (report, None, sibling_pump.mark())
        };
        let detection_at = detection.observed_unix_ms;

        let (_, sibling_to_detection) = sibling_pump.snapshot_since(
            sibling_at_trigger,
            sibling_lookahead.unwrap_or(u64::MAX).saturating_add(1),
        );
        let restricted_detected = detection.stopped_on_restricted;
        let mut new_operation_restricted = false;
        let gate_probe = if restricted_detected {
            match b3_monitored_host_command(
                &mut lane,
                "b3-restricted-save-state-probe",
                supervised,
                HostCommand::SaveState {
                    handle: affected.handle,
                },
            ) {
                Ok(inner) => {
                    new_operation_restricted =
                        matches!(inner, Err(MonitoredCommandError::Restricted));
                    json!({
                        "attempted": true,
                        "result": match &inner {
                            Ok(reply) => json!({"ok": true, "reply": format!("{reply:?}")}),
                            Err(error) => json!({"ok": false, "error": error.to_string()}),
                        },
                        "restricted": new_operation_restricted,
                    })
                }
                Err(error) => json!({"attempted": true, "submission_error": error}),
            }
        } else {
            json!({
                "attempted": false,
                "reason": "no monitor-attributed restricted gate appeared before a terminal recovery outcome; crash death can recover through the notification path without a detach intervention",
            })
        };

        let retirement = b3_attempt_retirement(
            gui,
            &mut lane,
            supervised,
            affected.handle,
            lease_raw,
            opened_editor,
            restricted_detected,
        );
        retirement_consumed = retirement["retirement_consumed_lease"].as_bool() == Some(true);

        let recovery_budget = if detection.stopped_on_terminal {
            150
        } else {
            2_400
        };
        let recovery_drive = b3_drive_lane(
            &mut lane,
            "b3-drive-recovery",
            supervised,
            recovery_budget,
            false,
        )?;
        let restriction_end_sibling_mark = sibling_pump.mark();
        let sibling_restriction_horizon_seq = if kind == FaultKind::UiStop {
            sibling_lookahead
                .and_then(|lookahead| restriction_end_sibling_mark.checked_add(lookahead))
        } else {
            None
        };
        let sibling_restriction_horizon_observed =
            sibling_restriction_horizon_seq.is_some_and(|seq| {
                wait_for_pump_sample_seq(&sibling_pump, seq, Duration::from_millis(500))
            });
        lane.dispatcher.bump_generation();
        lane.harvest();
        let trigger_elapsed_ms = trigger_start.elapsed().as_secs_f64() * 1000.0;
        let affected_samples = affected_pump.all_samples();
        for submission in &mut affected_fault_submissions {
            submission.horizon_dropped = evaluate_fault_submission_horizon(
                &affected_samples,
                submission.seq,
                affected_lookahead_blocks,
            );
        }
        let (affected_before, affected_after) = affected_pump.snapshot_since(affected_mark, 4);
        let (sibling_before, sibling_after) = sibling_pump.snapshot_since(sibling_mark, 4);
        let sibling_samples = sibling_pump.all_samples();
        let pacing_baseline = sibling_pacing_baseline(&sibling_samples, sibling_at_trigger);
        let sibling_trigger_window = (kind == FaultKind::UiStop).then(|| {
            sibling_lookahead.map_or_else(
                || {
                    SiblingExactWindowVerdict::unevaluable(
                        "sibling lookahead unavailable; the trigger-to-detection output window cannot be translated",
                    )
                },
                |lookahead| {
                    evaluate_sibling_exact_window(
                        &sibling_samples,
                        sibling_at_trigger,
                        detection_sibling_mark,
                        lookahead,
                        &pacing_baseline,
                    )
                },
            )
        });
        let sibling_restriction_window = (kind == FaultKind::UiStop).then(|| {
            sibling_lookahead.map_or_else(
                || {
                    SiblingExactWindowVerdict::unevaluable(
                        "sibling lookahead unavailable; the restricted output window cannot be translated",
                    )
                },
                |lookahead| {
                    evaluate_sibling_exact_window(
                        &sibling_samples,
                        detection_sibling_mark,
                        restriction_end_sibling_mark,
                        lookahead,
                        &pacing_baseline,
                    )
                },
            )
        });
        let affected_pump_joined = affected_pump.stop();
        let sibling_pump_joined = sibling_pump.stop();
        let observer_status = observer.wait().is_ok_and(|status| status.success());
        let observer_summary = summarize_observer_file(&observer_path);
        let phase = (kind == FaultKind::UiStop).then(|| {
            let raw = std::fs::read_to_string(&observer_path).unwrap_or_default();
            crate::b3_ui_evidence::editor_phase(
                &raw,
                host_root,
                opened_editor,
                affected.child_pid.unwrap_or(0),
                submitted_at,
                detection_at,
            )
        });
        let host_action_observed = host_action.as_ref().is_some_and(|(begin, end, result, _)| {
            result.is_ok()
                && phase
                    .as_ref()
                    .and_then(|p| p.as_ref().ok())
                    .is_some_and(|proof| {
                        crate::b3_ui_evidence::brackets_action(proof, *begin, *end)
                    })
        });
        let ui_attribution = detection.events.iter().any(|event| matches!(event,
            SupervisionEvent::TerminationRequested { id, fault: ruviform_plugin_host::FaultAttribution::PluginUi, .. }
            if *id == supervised));
        let legacy_ui_sibling_audio = sibling_to_detection.iter().any(|s| s.observed && s.exact)
            && sibling_to_detection.iter().all(|s| s.error.is_none());
        let ui_sibling_audio = sibling_trigger_window
            .as_ref()
            .map_or(legacy_ui_sibling_audio, |window| window.pass);

        let restarted = detection
            .events
            .iter()
            .chain(recovery_drive.events.iter())
            .find_map(|event| match event {
                SupervisionEvent::Restarted { new, restored, .. } => {
                    Some((*new, format!("{restored:?}")))
                }
                _ => None,
            });
        let recovery = if let Some((recovered_handle, ref restored)) = restarted {
            let post_save = lane.control_host(
                "b3-recovered-save-state",
                HostCommand::SaveState {
                    handle: recovered_handle,
                },
            );
            let state_matches = matches!(
                &post_save,
                Ok(HostReply::State { bytes }) if *bytes == checkpoint
            );
            let audio = b2_endpoint_audio_series(&mut lane, recovered_handle, 8);
            json!({
                "restarted": true,
                "recovered_handle": format!("{recovered_handle:?}"),
                "restored": restored,
                "state": {
                    "save": match &post_save {
                        Ok(HostReply::State { bytes }) => json!({"ok": true, "len": bytes.len(), "hex_prefix": hex_prefix(bytes)}),
                        Ok(other) => json!({"ok": false, "unexpected_reply": format!("{other:?}")}),
                        Err(error) => json!({"ok": false, "error": error}),
                    },
                    "matches_checkpoint": state_matches,
                    "checkpoint_len": checkpoint.len(),
                },
                "audio": audio,
                "recovery_ui": {
                    "created": false,
                    "foreign_owner_relationship": false,
                    "note": "B3 recovers the DSP instance only; no separate recovery UI is created, so the recovery UI cannot acquire a foreign owner relationship",
                },
            })
        } else {
            json!({"restarted": false})
        };
        let unwatched_handle = b3_unwatch_lane(&mut lane, supervised)?;
        let teardown_handle = unwatched_handle.or_else(|| restarted.map(|(handle, _)| handle));
        let affected_destroy = teardown_handle.map_or_else(
            || json!({"attempted": false, "reason": "unwatch returned no live or lingering handle"}),
            |handle| b2_destroy_instance(&mut lane, handle),
        );
        let sibling_destroy = b2_destroy_instance(&mut lane, sibling.handle);
        let distinct_dedicated_children = match (affected.child_pid, sibling.child_pid) {
            (Some(affected_pid), Some(sibling_pid)) => affected_pid != sibling_pid,
            _ => false,
        };
        let dropped_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.counter_dropped)
            .count();
        let delivered_fault_submissions = affected_fault_submissions
            .iter()
            .filter(|submission| submission.delivered)
            .count();
        let fault_horizon_consistent = affected_fault_submissions
            .iter()
            .all(fault_horizon_consistent);
        let fault_submit_complete = match kind {
            FaultKind::UiStop => true,
            FaultKind::ProcessHang => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_HANG.to_bits()
                    })
                    && fault_horizon_consistent
            }
            FaultKind::ProcessAbort => {
                delivered_fault_submissions == 1
                    && affected_fault_submissions.iter().any(|submission| {
                        submission.delivered && submission.value.to_bits() == FAULT_ABORT.to_bits()
                    })
                    && fault_horizon_consistent
            }
        };
        let first_delivered_fault_seq = affected_fault_submissions
            .iter()
            .find_map(|submission| submission.delivered.then_some(submission.seq));
        let observed_after_delivered_fault_grace =
            first_delivered_fault_seq.map_or(usize::MAX, |fault_seq| {
                affected_after
                    .iter()
                    .filter(|sample| sample.seq > fault_seq.saturating_add(8) && sample.observed)
                    .count()
            });
        let process_hang_audio_ceased = kind != FaultKind::ProcessHang
            || (first_delivered_fault_seq.is_some() && observed_after_delivered_fault_grace == 0);
        let legacy_sibling_continued = sibling_after
            .iter()
            .any(|sample| sample.observed && sample.exact)
            && sibling_after.iter().all(|sample| sample.error.is_none());
        let sibling_continued = sibling_restriction_window
            .as_ref()
            .map_or(legacy_sibling_continued, |window| {
                window.pass && sibling_restriction_horizon_observed
            });
        let retirement_complete = retirement["complete"]["ok"].as_bool() == Some(true)
            && retirement["duplicate_ack_rejected"].as_bool() == Some(true);
        let termination_events: Vec<Value> = detection
            .events
            .iter()
            .chain(recovery_drive.events.iter())
            .filter(|event| {
                matches!(
                    event,
                    SupervisionEvent::TerminationRequested { .. }
                        | SupervisionEvent::ForcedTerminationRequested { .. }
                        | SupervisionEvent::TerminationConfirmed { .. }
                        | SupervisionEvent::RecoveryFailed { .. }
                        | SupervisionEvent::GaveUp { .. }
                )
            })
            .map(b3_supervision_event_json)
            .collect();
        let event_log: Vec<Value> = detection
            .events
            .iter()
            .chain(recovery_drive.events.iter())
            .map(b3_supervision_event_json)
            .collect();
        let detection_summary = b3_drive_summary(&detection);
        let recovery_drive_summary = b3_drive_summary(&recovery_drive);
        let restriction_order = (kind == FaultKind::UiStop)
            .then(|| crate::b3_ui_evidence::restriction_order(&detection_summary));
        let terminal_recovery = crate::b3_ui_evidence::terminal_recovery(&event_log);
        isolation_pass = phase.as_ref().is_none_or(|proof| {
            proof.is_ok() && ui_sibling_audio && ui_attribution && host_action_observed
        }) && observer_summary["ok"].as_bool() == Some(true)
            && observer_status
            && distinct_dedicated_children
            && sibling_continued
            && fault_submit_complete
            && process_hang_audio_ceased
            && retirement_complete
            && (kind == FaultKind::ProcessAbort || restricted_detected)
            && (kind == FaultKind::ProcessAbort || new_operation_restricted);
        recovery_pass = recovery["restarted"].as_bool() == Some(true)
            && recovery["restored"].as_str() == Some("Applied")
            && recovery["state"]["matches_checkpoint"].as_bool() == Some(true)
            && recovery["audio"]["observed_exact_pass_through_blocks"]
                .as_u64()
                .is_some_and(|count| count > 0)
            && recovery["audio"]["errors"]
                .as_array()
                .is_some_and(Vec::is_empty)
            && affected_destroy["slot_freed"].as_bool() == Some(true)
            && sibling_destroy["slot_freed"].as_bool() == Some(true);
        lane.harvest();
        let dispatch = lane.evidence_json();
        let runner_file = lane.runner_file.clone();
        let runner_evidence = lane.runner_evidence.clone();
        lane_opt = Some(lane);
        Ok(json!({
            "runner": {
                "file": runner_file,
                "evidence": runner_evidence,
            },
            "lease": {
                "raw": parent_slot_lease.raw(),
                "slot_index": (parent_slot_lease.raw() >> 32) as u32,
                "sequence": (parent_slot_lease.raw() & 0xffff_ffff) as u32,
                "container_hwnd": container_hwnd,
                "container_facts": hwnd_facts(container_hwnd),
                "host_root": host_root,
                "host_root_facts": hwnd_facts(host_root),
            },
            "artifact": fixture.evidence,
            "instances": {
                "affected": {"handle": format!("{:?}", affected.handle), "child_pid": affected.child_pid},
                "sibling": {"handle": format!("{:?}", sibling.handle), "child_pid": sibling.child_pid},
                "distinct_dedicated_children": distinct_dedicated_children,
            },
            "attach": attach_metrics,
            "checkpoint": checkpoint_evidence,
            "supervision": {
                "detection": detection_summary,
                "recovery_drive": recovery_drive_summary,
                "restriction_order": restriction_order,
                "terminal_recovery": terminal_recovery,
                "events": event_log,
                "termination_events": termination_events,
                "execution_boundary": "the Supervisor object and every poll execute inside the B2/B3 dispatcher worker, independent of the host UI and plugin RT/UI threads; poll is the sole host-notification drain in this lane",
            },
            "operation_gate": {
                "restricted_detected": restricted_detected,
                "ui_stop_target_observation": phase,
                "host_tab_operation": host_action,
                "host_tab_0_to_1_within_observed_pause": host_action_observed,
                "target_ui_fault_attributed_before_terminal": ui_attribution,
                "sibling_observed_exact_between_trigger_and_gate": ui_sibling_audio,
                "sibling_trigger_to_detection_exact_window": sibling_trigger_window.as_ref().map(SiblingExactWindowVerdict::json),
                "ui_stop_evidence_scope": "external host message loop / live editor timeout / host-owned GPUI tab operation and state readback / sibling audio; not physical input or captured pixels",
                "new_save_state_probe": gate_probe,
                "new_operation_restricted": new_operation_restricted,
            },
            "retirement": retirement,
            "trigger": trigger,
            "trigger_elapsed_ms": trigger_elapsed_ms,
            "audio": {
                "measurement_model": "independent RT endpoint pump threads; exact input bit identity plus ProcessOutcomeProvenance separate real child renders from bounded fallback output; sibling continuation and affected DSP termination are separate evidence",
                "affected_before": summarize_samples(&affected_before),
                "affected_after": summarize_samples(&affected_after),
                "affected_fault_submissions": affected_fault_submissions
                    .iter()
                    .map(fault_submission_json)
                    .collect::<Vec<_>>(),
                "affected_fault_submit_dropped_attempts": dropped_fault_submissions,
                "affected_fault_delivered_submissions": delivered_fault_submissions,
                "affected_fault_horizon_consistent": fault_horizon_consistent,
                "affected_fault_submit_complete": fault_submit_complete,
                "first_delivered_fault_seq": first_delivered_fault_seq,
                "observed_after_delivered_fault_grace": observed_after_delivered_fault_grace,
                "process_hang_audio_ceased": process_hang_audio_ceased,
                "sibling_before": summarize_samples(&sibling_before),
                "sibling_after": summarize_samples(&sibling_after),
                "sibling_continued": sibling_continued,
                "sibling_detection_through_recovery_exact_window": sibling_restriction_window.as_ref().map(SiblingExactWindowVerdict::json),
                "sibling_trigger_input_mark": sibling_at_trigger,
                "sibling_detection_input_mark": detection_sibling_mark,
                "sibling_restriction_end_input_mark": restriction_end_sibling_mark,
                "sibling_restriction_horizon_seq": sibling_restriction_horizon_seq,
                "sibling_restriction_horizon_observed": sibling_restriction_horizon_observed,
                "sibling_lookahead_blocks": sibling_lookahead,
                "sibling_pacing_baseline": pacing_baseline.json(),
                "ui_stop_exact_window_rule": "for UI-stop, trigger-to-detection and detection-through-recovery are adjacent input-seq intervals; after lookahead translation every expected output row must exist, be bit-exact, and have no host error, and the provenance-observed render stream must continue within baseline-relative continuity bounds (share, consecutive-run length, minimum observed density) measured against this run's own pre-trigger healthy pacing; only the two ring-pacing provenances (SubmitDropped, Unobservable Missing) are tolerable at all, because the L1 latency budget is shorter than a Windows cross-process render roundtrip and the bounded pass-through fallback is the designed behavior for that boundary",
                "affected_pump_joined": affected_pump_joined,
                "sibling_pump_joined": sibling_pump_joined,
                "affected_lookahead_blocks": affected_lookahead_blocks,
            },
            "host_ui": {
                "observer": observer_summary,
                "observer_process_success": observer_status,
                "probe_provenance": "independent observer process using SendMessageTimeoutW(WM_NULL); query-only window/process reads",
            },
            "cleanup": {
                "unwatched_handle": unwatched_handle.map(|handle| format!("{handle:?}")),
                "affected_destroy": affected_destroy,
                "sibling_destroy": sibling_destroy,
                "lease_release": Value::Null,
            },
            "recovery": recovery,
            "b2_dispatch": dispatch,
        }))
    })();
    if let Some(mut lane) = lane_opt.take() {
        lane.dispatcher.shutdown();
    }
    let lease_release = if retirement_consumed {
        release_native_slot_after_retirement(gui, window, &native_lease)
    } else {
        release_native_slot(gui, window, &native_lease)
    };
    let lease_ok = if retirement_consumed {
        retired_native_slot_release_ok(&lease_release)
    } else {
        native_slot_release_ok(&lease_release)
    };
    let isolation_pass_before_lease_cleanup = isolation_pass;
    let recovery_pass_before_lease_cleanup = recovery_pass;
    let marker_reset = kind != FaultKind::UiStop
        || gui
            .update_view(window, b0_dock_view_spec(0))
            .and_then(|()| gui.settle())
            .is_ok();
    isolation_pass = isolation_pass && lease_ok && marker_reset;
    recovery_pass = recovery_pass && lease_ok;
    if let Ok(metrics) = metrics.as_mut() {
        metrics["cleanup"]["lease_release"] = lease_release.clone();
        metrics["verdicts"] = json!({
            "isolation_pass_before_lease_cleanup": isolation_pass_before_lease_cleanup,
            "recovery_pass_before_lease_cleanup": recovery_pass_before_lease_cleanup,
            "lease_cleanup_ok": lease_ok,
            "host_marker_reset": marker_reset,
        });
    }

    match metrics {
        Ok(metrics) => {
            let metric_bool =
                |path: &str| metrics.pointer(path).and_then(Value::as_bool) == Some(true);
            let metric_u64 = |path: &str| metrics.pointer(path).and_then(Value::as_u64);
            let mut verdicts = vec![
                (
                    "isolation",
                    isolation_pass,
                    "host UI responsiveness and sibling Dedicated Plugin DSP continuation while the affected DSP is stopped; retirement/resource cleanup measured independently",
                ),
                (
                    "recovery",
                    recovery_pass,
                    "bounded termination/death confirmation, restart, checkpoint state restoration, and recovered DSP audio for the affected logical instance",
                ),
            ];
            if kind == FaultKind::UiStop {
                verdicts.extend([
                    (
                        "host-ui",
                        metric_bool("/operation_gate/host_tab_0_to_1_within_observed_pause")
                            && metric_bool("/host_ui/observer/ok")
                            && metric_bool("/host_ui/observer/host_ui_responsive_throughout")
                            && metric_bool("/host_ui/observer_process_success"),
                        "an external host-owned UI operation and state readback complete inside the same independently observed live editor pause while the host root remains responsive",
                    ),
                    (
                        "ui-only-stop",
                        metrics
                            .pointer("/operation_gate/ui_stop_target_observation/Ok")
                            .is_some()
                            && metric_bool("/host_ui/observer/ok")
                            && metric_bool("/host_ui/observer_process_success"),
                        "a healthy pre-trigger control followed by consecutive live editor dispatcher timeouts inside the trigger-to-detection interval, with the same editor owner process alive throughout",
                    ),
                    (
                        "sibling-audio",
                        metric_bool("/operation_gate/sibling_observed_exact_between_trigger_and_gate")
                            && metric_bool("/audio/sibling_continued")
                            && metric_bool("/instances/distinct_dedicated_children"),
                        "the sibling instance in a distinct dedicated child continues observed exact pass-through audio through the affected instance's UI restriction: every lookahead-translated sample in the trigger-to-detection and restricted windows is present, bit-exact, and error-free, and the provenance-observed render stream continues within the baseline-relative continuity bounds; only the designed ring-pacing fallback provenances are tolerated, bounded by this run's own pre-trigger healthy share and run length",
                    ),
                    (
                        "restriction-order",
                        metrics
                            .pointer("/supervision/restriction_order")
                            .and_then(Value::as_str)
                            == Some("restricted_before_terminal")
                            && metric_bool("/operation_gate/restricted_detected")
                            && metric_bool("/operation_gate/new_operation_restricted")
                            && metric_bool(
                                "/operation_gate/target_ui_fault_attributed_before_terminal",
                            ),
                        "the monitor records PluginUi restriction and rejects a new operation before any terminal stop; post-mortem notification alone cannot satisfy this judgment",
                    ),
                    (
                        "termination",
                        metric_bool("/supervision/terminal_recovery/restart_observed")
                            && ((metric_bool(
                                "/supervision/terminal_recovery/termination_confirmed_before_restart",
                            ) && metric_bool(
                                "/supervision/terminal_recovery/process_death_confirmed",
                            )) || (metric_bool(
                                "/supervision/terminal_recovery/death_notification_inferred",
                            ) && metric_u64("/host_ui/observer/child_dead_samples")
                                .is_some_and(|count| count > 0))),
                        "the affected generation terminates or is observed dead and is replaced; supervision evidence separately classifies monitor-confirmed termination versus recovery through the host death-notification path",
                    ),
                    (
                        "retirement",
                        metric_bool("/retirement/complete/ok")
                            && metric_bool("/retirement/retirement_consumed_lease")
                            && metric_bool("/retirement/duplicate_ack_rejected")
                            && metric_bool("/retirement/editor_destroyed_within_150ms")
                            && metric_bool("/verdicts/lease_cleanup_ok"),
                        "native retirement consumes the lease, rejects duplicate completion, destroys the editor handle within the bounded retirement outcome, and releases the native slot; the separate CloseGui transport result remains recorded rather than silently treated as success",
                    ),
                ]);
            }
            for (verdict_kind, pass, requirement) in verdicts {
                recorder.row(
                    &format!("{case}-{verdict_kind}"),
                    if pass { "Pass" } else { "Fail" },
                    json!({
                        "abi": abi.name(),
                        "arm": arm.name(),
                        "verdict_kind": verdict_kind,
                        "requirement": requirement,
                        "metrics": metrics,
                        "lease_cleanup": lease_release,
                    }),
                );
            }
        }
        Err(error) => {
            for verdict_kind in ["isolation", "recovery"] {
                recorder.row(
                    &format!("{case}-{verdict_kind}"),
                    "Fail",
                    json!({
                        "abi": abi.name(),
                        "arm": arm.name(),
                        "verdict_kind": verdict_kind,
                        "runtime_outcome": error,
                        "lease_cleanup": lease_release,
                    }),
                );
            }
        }
    }
}

/// Positive control for the Win32 Adapter prototype: runs the disposable
/// dangerous-family selftest on the dispatcher thread and verifies the
/// executing thread id is the worker's, never the orchestrator's.
fn b2_win32_adapter_control(fixtures: &[(Abi, Result<Fixture, String>)]) -> Value {
    let Some((abi, fixture)) = fixtures
        .iter()
        .find_map(|(abi, fixture)| fixture.as_ref().ok().map(|fixture| (*abi, fixture)))
    else {
        return json!({"pass": false, "error": "no fixture available for the adapter control dispatcher"});
    };
    let mut lane = match B2Lane::spawn(abi, fixture) {
        Ok(lane) => lane,
        Err(error) => return json!({"pass": false, "error": error}),
    };
    let orchestrator_tid = lane.orchestrator_tid;
    let Some(id) = lane.submit(
        "win32-adapter-selftest",
        "win32",
        B2Op::Win32AdapterSelfTest,
        5_000,
    ) else {
        lane.dispatcher.shutdown();
        return json!({"pass": false, "error": "selftest submission rejected"});
    };
    let completion = lane.await_and_note(id, Duration::from_secs(6));
    lane.harvest();
    let dispatch = lane.evidence_json();
    lane.dispatcher.shutdown();
    let Ok(completion) = completion else {
        return json!({"pass": false, "error": "selftest completion did not arrive", "dispatch": dispatch});
    };
    let completion = match require_accepted_completion(
        completion,
        id,
        lane.dispatcher.generation(),
        "win32-adapter-selftest",
    ) {
        Ok(completion) => completion,
        Err(error) => {
            return json!({"pass": false, "error": error, "dispatch": dispatch});
        }
    };
    let CompletionKind::Finished {
        output: B2Output::Win32(evidence),
        ..
    } = completion.kind
    else {
        return json!({"pass": false, "error": "selftest did not finish with win32 evidence", "dispatch": dispatch});
    };
    let executing_tid = evidence["executing_tid"].as_u64().unwrap_or(0);
    let steps_on_worker = evidence["steps"].as_array().is_some_and(|steps| {
        !steps.is_empty()
            && steps
                .iter()
                .all(|step| step["executing_tid"].as_u64() == Some(executing_tid))
    });
    let pass = evidence["ok"].as_bool() == Some(true)
        && executing_tid != 0
        && executing_tid != u64::from(orchestrator_tid)
        && steps_on_worker
        && evidence["child_destroyed"].as_bool() == Some(true)
        && evidence["owner_destroyed"].as_bool() == Some(true);
    json!({
        "pass": pass,
        "orchestrator_tid": orchestrator_tid,
        "executing_tid": executing_tid,
        "thread_separation_proven": executing_tid != 0 && executing_tid != u64::from(orchestrator_tid),
        "steps_all_on_worker_thread": steps_on_worker,
        "selftest": evidence,
        "dispatch": dispatch["totals"],
        "interpretation": "the operation family's per-step failures (foreground-lock SetFocus/SetForeground denials) are environmental data, not control failures; the control proves thread affinity, execution, and teardown",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::b2::RequestMeta;

    fn finished_completion(
        id: u64,
        generation: u32,
        late: bool,
        stale: bool,
    ) -> Completion<B2Output> {
        Completion {
            meta: RequestMeta {
                id,
                generation,
                enqueued_at: Instant::now(),
                deadline: Instant::now() + Duration::from_secs(5),
            },
            coalesced_ids: vec![],
            queue_lag: Duration::ZERO,
            execution: Some(Duration::ZERO),
            kind: CompletionKind::Finished {
                output: B2Output::Unit(Ok(())),
                late,
                stale_generation: stale,
            },
        }
    }

    #[test]
    fn verdict_checkpoints_reject_stale_late_and_foreign_replies() {
        // Regression: editor-open consumed any Finished output as success
        // without classification, so a late or stale-generation reply
        // could slip through the id/generation/deadline contract.
        let accepted =
            require_accepted_completion(finished_completion(7, 0, false, false), 7, 0, "t");
        assert!(
            accepted.is_ok(),
            "an in-generation on-time finish is accepted"
        );

        let err_of = |result: Result<Completion<B2Output>, String>| {
            result
                .err()
                .unwrap_or_else(|| "expected rejection".to_string())
        };

        let stale = require_accepted_completion(finished_completion(7, 0, false, true), 7, 0, "t");
        assert!(
            err_of(stale).contains("StaleGeneration"),
            "a stale-generation finish must be rejected, not consumed"
        );

        let late = require_accepted_completion(finished_completion(7, 0, true, false), 7, 0, "t");
        assert!(
            err_of(late).contains("Expired"),
            "a late finish must be rejected, not consumed"
        );

        let bumped =
            require_accepted_completion(finished_completion(7, 0, false, false), 7, 1, "t");
        assert!(
            err_of(bumped).contains("StaleGeneration"),
            "a pre-bump reply must be rejected once the generation moved on"
        );

        let foreign =
            require_accepted_completion(finished_completion(8, 0, false, false), 7, 0, "t");
        assert!(
            err_of(foreign).contains("MismatchedRequest"),
            "a reply for another request must be rejected"
        );

        let skipped = Completion {
            meta: RequestMeta {
                id: 7,
                generation: 0,
                enqueued_at: Instant::now(),
                deadline: Instant::now() + Duration::from_secs(5),
            },
            coalesced_ids: vec![],
            queue_lag: Duration::ZERO,
            execution: None,
            kind: CompletionKind::Skipped {
                reason: crate::b2::SkipReason::Expired,
            },
        };
        let not_finished = require_accepted_completion(skipped, 7, 0, "t");
        assert!(
            err_of(not_finished).contains("NotFinished"),
            "a skipped request must never read as success"
        );
    }

    fn horizon_sample(seq: u64, provenance: ProcessOutcomeProvenance) -> PumpSample {
        PumpSample {
            seq,
            fault: None,
            exact: false,
            observed: matches!(provenance, ProcessOutcomeProvenance::Observed),
            output_submit_dropped: matches!(
                provenance,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
            ),
            outcome_provenance: Some(provenance),
            provenance: format!("{provenance:?}"),
            error: None,
            elapsed_ms: 0.0,
        }
    }

    #[test]
    fn parses_b1_as_an_explicit_comparison_arm() {
        let options = Options::parse(&["--arm".into(), "b1".into()]).expect("parse b1");
        assert_eq!(options.arms, vec![Arm::B1]);

        let all = Options::parse(&["--arm".into(), "all".into()]).expect("parse all");
        assert_eq!(
            all.arms,
            vec![
                Arm::A0,
                Arm::Floating,
                Arm::B0,
                Arm::B1,
                Arm::B2,
                Arm::B3,
                Arm::Production
            ]
        );
        let b2 = Options::parse(&["--arm".into(), "b2".into()]).expect("parse b2");
        assert_eq!(b2.arms, vec![Arm::B2]);
    }

    #[test]
    fn sibling_exact_window_rejects_any_weakened_sample() {
        let (positive_samples, baseline) = sibling_control_samples();
        let evaluate =
            |samples: &[PumpSample]| evaluate_sibling_exact_window(samples, 10, 34, 2, &baseline);
        let positive = evaluate(&positive_samples);
        assert!(
            positive.pass,
            "the healthy periodic pacing pattern fills the window"
        );
        assert_eq!(positive.expected_samples, 24);
        assert_eq!(positive.matched_samples, 24);

        let mut non_exact_samples = positive_samples.clone();
        let index = non_exact_samples
            .iter()
            .position(|sample| sample.seq == 13)
            .expect("row 13 exists");
        non_exact_samples[index].exact = false;
        let non_exact = evaluate(&non_exact_samples);
        assert!(
            !non_exact.pass,
            "one non-exact interior sample must fail the verdict"
        );
        assert_eq!(non_exact.violation_samples, 1);

        let hard_samples: Vec<PumpSample> = positive_samples
            .iter()
            .map(|sample| {
                if sample.seq == 15 {
                    sibling_control_sample_with_provenance(
                        15,
                        true,
                        ProcessOutcomeProvenance::Unobservable(
                            ProcessOutcomeUnobservability::Mismatch,
                        ),
                    )
                } else {
                    sample.clone()
                }
            })
            .collect();
        let hard = evaluate(&hard_samples);
        assert!(
            !hard.pass,
            "a bit-matching corruption-provenance row is never a pacing artifact"
        );
        assert_eq!(hard.hard_provenance_violations, 1);

        let missing_samples = positive_samples
            .iter()
            .filter(|sample| sample.seq != 20)
            .cloned()
            .collect::<Vec<_>>();
        let missing = evaluate(&missing_samples);
        assert!(
            !missing.pass,
            "a gap in the output sequence is not continuity evidence"
        );
        assert_eq!(missing.missing_samples, 1);

        let stall_samples: Vec<PumpSample> = positive_samples
            .iter()
            .map(|sample| {
                if (13..=36).contains(&sample.seq) {
                    sibling_control_sample(sample.seq, true, false)
                } else {
                    sample.clone()
                }
            })
            .collect();
        let stall = evaluate(&stall_samples);
        assert!(
            !stall.pass,
            "a fallback-only stall cannot pass even though every bit still matches"
        );
        assert_eq!(stall.observed_exact_samples, 0);
    }

    #[test]
    fn sibling_exact_window_tolerates_only_baseline_shaped_pacing() {
        let (positive_samples, baseline) = sibling_control_samples();
        let evaluate =
            |samples: &[PumpSample]| evaluate_sibling_exact_window(samples, 10, 34, 2, &baseline);
        assert_eq!(baseline.rows, 8);
        assert_eq!(baseline.non_observed_rows, 2);
        assert!(evaluate(&positive_samples).pass);

        let degraded_samples: Vec<PumpSample> = positive_samples
            .iter()
            .map(|sample| {
                if (13..=36).contains(&sample.seq) && sample.seq % 2 == 0 {
                    sibling_control_sample(sample.seq, true, false)
                } else {
                    sample.clone()
                }
            })
            .collect();
        let degraded = evaluate(&degraded_samples);
        assert!(
            !degraded.pass,
            "a halved render rate exceeds the baseline noise margin even without long runs"
        );
        assert!(
            degraded.non_observed_share > degraded.non_observed_share_ceiling,
            "the share ceiling is what catches this shape"
        );
        assert!(
            degraded.max_consecutive_non_observed <= degraded.max_consecutive_non_observed_bound
        );

        let burst_samples: Vec<PumpSample> = positive_samples
            .iter()
            .map(|sample| {
                if (21..=24).contains(&sample.seq) {
                    sibling_control_sample(sample.seq, true, false)
                } else {
                    sample.clone()
                }
            })
            .collect();
        let burst = evaluate(&burst_samples);
        assert!(
            !burst.pass,
            "a four-row substitution burst exceeds the run bound even at a healthy share"
        );
        assert!(burst.max_consecutive_non_observed > burst.max_consecutive_non_observed_bound);
        assert!(
            burst.non_observed_share <= burst.non_observed_share_ceiling,
            "the run bound, not the share ceiling, is what catches this shape"
        );
    }

    #[test]
    fn sibling_exact_window_translates_but_does_not_exempt_boundaries() {
        let (mut samples, baseline) = sibling_control_samples();
        let evaluate =
            |samples: &[PumpSample]| evaluate_sibling_exact_window(samples, 10, 34, 2, &baseline);
        let window = evaluate(&samples);
        assert_eq!(window.first_output_seq, Some(13));
        assert_eq!(window.last_output_seq, Some(36));
        assert!(window.pass, "the healthy control window passes");

        // Rows just outside the translated interval can be arbitrarily
        // corrupt without affecting this window.
        let mut framed = samples.clone();
        framed.push(sibling_control_sample(12, false, false));
        framed.push(sibling_control_sample(37, false, false));
        assert!(
            evaluate(&framed).pass,
            "rows outside the lookahead-translated input interval do not belong to this window"
        );

        let first_index = samples
            .iter()
            .position(|sample| sample.seq == 13)
            .expect("row 13 exists");
        let mut first_interior = samples.clone();
        first_interior[first_index].exact = false;
        assert!(
            !evaluate(&first_interior).pass,
            "the first translated in-window row is not a boundary exemption"
        );

        let last_index = samples
            .iter()
            .position(|sample| sample.seq == 36)
            .expect("row 36 exists");
        samples[last_index].exact = false;
        assert!(
            !evaluate(&samples).pass,
            "the last translated in-window row is not a boundary exemption"
        );
    }

    #[test]
    fn sibling_exact_continuity_control_records_negative_verdicts_as_fail() {
        let control = sibling_exact_continuity_control();
        assert_eq!(control["pass"].as_bool(), Some(true));
        assert_eq!(
            control["positive_control"]["classifier_verdict"].as_str(),
            Some("Pass")
        );
        for name in [
            "one_non_exact_sample",
            "sibling_render_stall_exact_bits",
            "one_missing_sample",
            "one_hard_provenance_violation",
            "degraded_render_share_no_long_runs",
            "four_row_substitution_burst",
        ] {
            assert_eq!(
                control["negative_controls"][name]["classifier_verdict"].as_str(),
                Some("Fail"),
                "{name} must be detected"
            );
        }
    }

    #[test]
    fn fault_submission_horizon_uses_submission_seq_plus_lookahead() {
        let samples = vec![
            horizon_sample(10, ProcessOutcomeProvenance::Observed),
            horizon_sample(11, ProcessOutcomeProvenance::Observed),
            horizon_sample(
                12,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped),
            ),
        ];

        assert_eq!(
            evaluate_fault_submission_horizon(&samples, 10, 2),
            Some(true)
        );
    }

    #[test]
    fn fault_submission_horizon_does_not_use_intermediate_or_late_blocks() {
        let samples = vec![
            horizon_sample(
                11,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped),
            ),
            horizon_sample(12, ProcessOutcomeProvenance::Observed),
            horizon_sample(
                13,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped),
            ),
        ];

        assert_eq!(
            evaluate_fault_submission_horizon(&samples, 10, 2),
            Some(false)
        );
    }

    #[test]
    fn dropped_then_resent_fault_submissions_have_independent_horizons() {
        let samples = vec![
            // The fault-carrying call at seq 10 is itself observing output
            // for seq 8; that non-drop must not clear the first attempt.
            horizon_sample(10, ProcessOutcomeProvenance::Observed),
            horizon_sample(
                12,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped),
            ),
            // The resent fault at seq 13 can itself observe a drop for
            // seq 11; that still says nothing about the resubmission.
            horizon_sample(
                13,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped),
            ),
            horizon_sample(15, ProcessOutcomeProvenance::Observed),
        ];

        assert_eq!(
            evaluate_fault_submission_horizon(&samples, 10, 2),
            Some(true)
        );
        assert_eq!(
            evaluate_fault_submission_horizon(&samples, 13, 2),
            Some(false)
        );
    }

    #[test]
    fn fault_submission_horizon_distinguishes_delivery_from_unevaluable_output() {
        let missing = vec![horizon_sample(
            12,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing),
        )];
        assert_eq!(
            evaluate_fault_submission_horizon(&missing, 10, 2),
            Some(false)
        );

        let failed = vec![horizon_sample(
            12,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::FailedConvergence),
        )];
        assert_eq!(evaluate_fault_submission_horizon(&failed, 10, 2), None);
    }

    #[test]
    fn lookahead_is_inferred_from_initial_warmup_prefix() {
        let samples = vec![
            horizon_sample(
                1,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
            ),
            horizon_sample(
                2,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
            ),
            horizon_sample(3, ProcessOutcomeProvenance::Observed),
        ];
        assert_eq!(infer_lookahead_blocks(&samples), Some(2));

        let without_initial_seq = vec![horizon_sample(
            10,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
        )];
        assert_eq!(infer_lookahead_blocks(&without_initial_seq), None);
    }

    #[test]
    fn fault_submit_counter_delta_is_exactly_attributable() {
        let mut before = AudioCounterSnapshot::default();
        before.dropped_submits = 7;
        let mut unchanged = before;
        assert_eq!(counter_drop(before, unchanged), Ok(false));
        unchanged.dropped_submits += 1;
        assert_eq!(counter_drop(before, unchanged), Ok(true));
        unchanged.dropped_submits += 1;
        assert!(counter_drop(before, unchanged).is_err());
    }
}
