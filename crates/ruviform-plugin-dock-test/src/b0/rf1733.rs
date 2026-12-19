//! RF#1733 method-agnostic performance/RT non-interference acquisition.
//!
//! This lane deliberately contains no verdict logic. It fixes the workload,
//! records raw WASAPI/input/live-observer inputs, and leaves Pass/Fail/NotRun
//! to the independent Node.js auditor. It is test-only and never changes the
//! production runner, production capability advertisement, or RT processing.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ruviform_audio_core::SampleRate;
use ruviform_plugin_core::{AdapterIdentity, ProcessConfig};
use ruviform_plugin_host::{
    AttachMode, EditorOpError, EndpointBounds, EndpointDetachStatus, EndpointDetachToken,
    GuiKeyDirection, GuiKeyEvent, GuiModifiers, HostCommand, HostReply, L1ArtifactLauncher,
    L1EditorOps, OutOfProcessIsolation, OutOfProcessSpec, ParentLease, ParentSlotLease,
    PluginEditorSessionId, PluginEditorSessions, PluginHandle, PluginHost,
};
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::native_slot::SlotLease;
use ruviform_ui::{DriverEvent, LogicalSize, WindowDriver, WindowId, WindowSpec};
use ruviform_ui_gpui::{RealOsGuiTest, WindowLifecycleEvent};
use ruviform_ui_test::SemanticGuiTest;
use serde_json::{Value, json};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use crate::artifact;
use crate::c2_poc::win32;
use crate::c2_poc::{DeviceArm, render_inventory};
use crate::dock_device_plan::Run;

use super::{
    Abi, B0_RUNNER_STEM, Fixture, PRODUCTION_CLAP_ARTIFACT_RUNNER_STEM,
    PRODUCTION_VST3_ARTIFACT_RUNNER_STEM, editor_size, lease_native_slot, load_fixture,
    real_window_mounts, release_native_slot, runner_path, settle, wait_editor_child,
    wait_window_gone, with_spawn_env,
};

/// Raw canonical acquisition schema. The auditor compares the whole string.
pub const SCHEMA: &str = "rf1733-direct-callback-v1";
/// Raw separation-series acquisition schema. The extra controlled arms are
/// deliberately not representable as the canonical three-arm schema.
pub const SEPARATION_SCHEMA: &str = "rf1733-separation-callback-v1";
/// Raw production-comparison acquisition schema. Every arm — including the
/// closed/floating references — runs the production generic artifact runner,
/// so the candidate `prod-l1-direct` is never compared against a test-only
/// runner baseline.
pub const PRODUCTION_SCHEMA: &str = "rf1735-production-callback-v1";
/// Raw bounded production-soak acquisition schema. The editor remains open
/// across independently completed audio segments so partial segments are
/// already on disk if a later segment fails.
pub const PRODUCTION_SOAK_SCHEMA: &str = "rf1795-production-soak-v1";
/// Canonical workload digest fixed before measurement.
pub const WORKLOAD_SHA256: &str =
    "9295982f8dafbbff92c092ba526cd6fd196d5928bc43389b1205a8f3d190e455";
const SECONDS: u32 = 60;
const SOAK_SEGMENT_SECONDS: u32 = 1800;
const SOAK_SEGMENTS: u32 = 8;
const SOAK_SECONDS: u32 = SOAK_SEGMENT_SECONDS * SOAK_SEGMENTS;
const PRODUCTION_POST_CLOSE_SETTLE_MS: u64 = 12_000;
const AUDIO_MAX_FRAMES: u32 = 512;
const KEY_B: i16 = 0x42;
const TICK_NS: u64 = 16_666_667;
const KEY_EVERY_TICKS: u64 = 60;
const WARMUP_TICKS: u64 = 60;
const CONTROL_SURFACE_WIDTH: f64 = 320.0;
const CONTROL_SURFACE_HEIGHT: f64 = 240.0;

/// Acquisition suite selected before measurement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Suite {
    /// Canonical three-arm RF#1733 comparison.
    Canonical,
    /// Five-arm surface-size/topology separation series.
    Separation,
    /// Three-arm production generic artifact runner comparison.
    Production,
    /// Bounded long-running production candidate soak.
    ProductionSoak,
}

impl Suite {
    fn schema(self) -> &'static str {
        match self {
            Self::Canonical => SCHEMA,
            Self::Separation => SEPARATION_SCHEMA,
            Self::Production => PRODUCTION_SCHEMA,
            Self::ProductionSoak => PRODUCTION_SOAK_SCHEMA,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Canonical => "canonical",
            Self::Separation => "separation",
            Self::Production => "production",
            Self::ProductionSoak => "production-soak",
        }
    }

    /// Integration-method token recorded in every raw row. `PROD` keeps the
    /// production runner comparison unambiguously separate from the B0
    /// test-only runner lanes in the independent auditor.
    fn method(self) -> &'static str {
        match self {
            Self::Canonical | Self::Separation => "B0",
            Self::Production | Self::ProductionSoak => "PROD",
        }
    }

    /// Runner executable stem shared by every arm of the suite. The
    /// production suite deliberately uses the production generic artifact
    /// runner for the references as well as the candidate.
    fn runner_stem(self, abi: Abi) -> &'static str {
        match self {
            Self::Canonical | Self::Separation => B0_RUNNER_STEM,
            Self::Production | Self::ProductionSoak => match abi {
                Abi::Vst3 => PRODUCTION_VST3_ARTIFACT_RUNNER_STEM,
                Abi::Clap => PRODUCTION_CLAP_ARTIFACT_RUNNER_STEM,
            },
        }
    }

    fn thresholds_doc(self) -> &'static str {
        match self {
            Self::Canonical => "tools/dock/rf1733-thresholds-pre-measurement.md",
            Self::Separation => "tools/dock/rf1733-separation-pre-measurement.md",
            Self::Production => "tools/dock/rf1735-production-pre-measurement.md",
            Self::ProductionSoak => "tools/dock/rf1795-tail-soak-pre-measurement.md",
        }
    }

    fn production(self) -> bool {
        matches!(self, Self::Production | Self::ProductionSoak)
    }
}

/// Predeclared arm order for a separation series.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArmOrder {
    /// `closed → floating → candidate`.
    Forward,
    /// `candidate → floating → closed`.
    Reverse,
    /// `closed → candidate → floating`.
    ClosedProdFloating,
    /// `floating → closed → candidate`.
    FloatingClosedProd,
    /// `floating → candidate → closed`.
    FloatingProdClosed,
    /// `candidate → closed → floating`.
    ProdClosedFloating,
}

impl ArmOrder {
    fn name(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Reverse => "reverse",
            Self::ClosedProdFloating => "closed-prod-floating",
            Self::FloatingClosedProd => "floating-closed-prod",
            Self::FloatingProdClosed => "floating-prod-closed",
            Self::ProdClosedFloating => "prod-closed-floating",
        }
    }

    fn separation(self) -> bool {
        matches!(self, Self::Forward | Self::Reverse)
    }
}

/// Parsed command-line options for the acquisition binary.
pub struct Options {
    /// Fresh output directory, normally beneath `evidence/rf1733/`.
    pub out_dir: PathBuf,
    /// Real ABI fixture for this run.
    pub abi: Abi,
    /// Canonical workload JSON file.
    pub workload: PathBuf,
    /// Predeclared comparison suite.
    pub suite: Suite,
    /// Predeclared execution order.
    pub order: ArmOrder,
}

impl Options {
    /// Parses machine-facing arguments. No user-facing interactive UI.
    ///
    /// # Errors
    /// Returns usage text for missing or contradictory arguments.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut out_dir = None;
        let mut abi = None;
        let mut workload = None;
        let mut suite = Suite::Canonical;
        let mut order = ArmOrder::Forward;
        let mut i = 0;
        while i < args.len() {
            let value = |i: usize| args.get(i + 1).cloned();
            match args[i].as_str() {
                "--out" => {
                    out_dir = Some(PathBuf::from(value(i).ok_or("--out requires a path")?));
                    i += 1;
                }
                "--abi" => {
                    abi = match value(i).as_deref() {
                        Some("vst3") => Some(Abi::Vst3),
                        Some("clap") => Some(Abi::Clap),
                        _ => return Err("--abi requires vst3 or clap".into()),
                    };
                    i += 1;
                }
                "--workload" => {
                    workload = Some(PathBuf::from(value(i).ok_or("--workload requires a path")?));
                    i += 1;
                }
                "--suite" => {
                    suite = match value(i).as_deref() {
                        Some("canonical") => Suite::Canonical,
                        Some("separation") => Suite::Separation,
                        Some("production") => Suite::Production,
                        Some("production-soak") => Suite::ProductionSoak,
                        _ => {
                            return Err(
                                "--suite requires canonical, separation, production or production-soak".into()
                            );
                        }
                    };
                    i += 1;
                }
                "--order" => {
                    order = match value(i).as_deref() {
                        Some("forward") => ArmOrder::Forward,
                        Some("reverse") => ArmOrder::Reverse,
                        Some("closed-prod-floating") => ArmOrder::ClosedProdFloating,
                        Some("floating-closed-prod") => ArmOrder::FloatingClosedProd,
                        Some("floating-prod-closed") => ArmOrder::FloatingProdClosed,
                        Some("prod-closed-floating") => ArmOrder::ProdClosedFloating,
                        _ => return Err("unknown predeclared production arm order".into()),
                    };
                    i += 1;
                }
                other => return Err(format!("unknown argument {other}")),
            }
            i += 1;
        }
        if suite == Suite::Canonical && order != ArmOrder::Forward {
            return Err("canonical suite has only the predeclared forward order".into());
        }
        if suite == Suite::Separation && !order.separation() {
            return Err("separation suite has only the predeclared forward/reverse orders".into());
        }
        if suite == Suite::ProductionSoak && order != ArmOrder::Forward {
            return Err("production soak has one predeclared arm and no order permutation".into());
        }
        Ok(Self {
            out_dir: out_dir.ok_or("missing --out")?,
            abi: abi.ok_or("missing --abi")?,
            workload: workload.ok_or("missing --workload")?,
            suite,
            order,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PerfArm {
    Closed,
    Floating,
    FloatingSmall,
    B0Keys,
    B0Small,
    ProdDirect,
}

impl PerfArm {
    fn sequence(suite: Suite, order: ArmOrder) -> Vec<Self> {
        match (suite, order) {
            (Suite::Canonical, ArmOrder::Forward) => {
                vec![Self::Closed, Self::Floating, Self::B0Keys]
            }
            (Suite::Separation, ArmOrder::Forward) => vec![
                Self::Closed,
                Self::Floating,
                Self::FloatingSmall,
                Self::B0Keys,
                Self::B0Small,
            ],
            (Suite::Separation, ArmOrder::Reverse) => vec![
                Self::B0Small,
                Self::B0Keys,
                Self::FloatingSmall,
                Self::Floating,
                Self::Closed,
            ],
            (Suite::Production, ArmOrder::Forward) => {
                vec![Self::Closed, Self::Floating, Self::ProdDirect]
            }
            (Suite::Production, ArmOrder::Reverse) => {
                vec![Self::ProdDirect, Self::Floating, Self::Closed]
            }
            (Suite::Production, ArmOrder::ClosedProdFloating) => {
                vec![Self::Closed, Self::ProdDirect, Self::Floating]
            }
            (Suite::Production, ArmOrder::FloatingClosedProd) => {
                vec![Self::Floating, Self::Closed, Self::ProdDirect]
            }
            (Suite::Production, ArmOrder::FloatingProdClosed) => {
                vec![Self::Floating, Self::ProdDirect, Self::Closed]
            }
            (Suite::Production, ArmOrder::ProdClosedFloating) => {
                vec![Self::ProdDirect, Self::Closed, Self::Floating]
            }
            (Suite::ProductionSoak, ArmOrder::Forward) => vec![Self::ProdDirect],
            (Suite::Canonical | Suite::ProductionSoak, ArmOrder::Reverse)
            | (
                Suite::Canonical | Suite::Separation | Suite::ProductionSoak,
                ArmOrder::ClosedProdFloating
                | ArmOrder::FloatingClosedProd
                | ArmOrder::FloatingProdClosed
                | ArmOrder::ProdClosedFloating,
            ) => {
                unreachable!("invalid suite/order pair is rejected while parsing")
            }
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Floating => "floating",
            Self::FloatingSmall => "floating-320x240",
            Self::B0Keys => "b0-keys",
            Self::B0Small => "b0-320x240",
            Self::ProdDirect => "prod-l1-direct",
        }
    }

    fn editor(self) -> bool {
        !matches!(self, Self::Closed)
    }

    fn docked(self) -> bool {
        matches!(self, Self::B0Keys | Self::B0Small | Self::ProdDirect)
    }

    fn normalized_size(self) -> bool {
        matches!(self, Self::FloatingSmall | Self::B0Small)
    }

    fn mode(self) -> Option<AttachMode> {
        match self {
            Self::Closed => None,
            Self::Floating | Self::FloatingSmall => Some(AttachMode::Floating),
            Self::B0Keys | Self::B0Small | Self::ProdDirect => Some(AttachMode::Docked),
        }
    }
}

fn now() -> Result<i64, String> {
    let mut value = 0_i64;
    // SAFETY: writable stack output for the Win32 counter.
    unsafe { QueryPerformanceCounter(&raw mut value) }.map_err(|e| e.to_string())?;
    (value > 0)
        .then_some(value)
        .ok_or_else(|| "negative QPC".into())
}

fn qpc_hz() -> Result<i64, String> {
    let mut value = 0_i64;
    // SAFETY: writable stack output for the Win32 frequency.
    unsafe { QueryPerformanceFrequency(&raw mut value) }.map_err(|e| e.to_string())?;
    (value > 0)
        .then_some(value)
        .ok_or_else(|| "invalid QPC frequency".into())
}

fn validate_workload(path: &Path) -> Result<(Value, String), String> {
    let bytes = fs::read(path).map_err(|e| format!("workload read: {e}"))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| format!("workload JSON: {e}"))?;
    let digest = artifact::sha256_hex(path).map_err(|e| format!("workload hash: {e}"))?;
    if digest != WORKLOAD_SHA256 {
        return Err(format!(
            "canonical workload digest mismatch: got {digest}, require {WORKLOAD_SHA256}"
        ));
    }
    let expected = json!({
        "schema":"rf1733-workload-v1",
        "workload":"keys",
        "seconds":SECONDS,
        "audio":{"rate":48_000,"channels":2,"max_frames":AUDIO_MAX_FRAMES},
        "input":{
            "kind":"host-wire-key",
            "key":"b",
            "key_code":KEY_B,
            "every_ticks":KEY_EVERY_TICKS,
            "tick_ns":TICK_NS,
            "warmup_ticks":WARMUP_TICKS,
            "pair":"down+up"
        }
    });
    for (key, want) in expected.as_object().expect("object") {
        if &value[key] != want {
            return Err(format!("workload field {key} mismatch"));
        }
    }
    Ok((value, digest))
}

fn drive_processing(host: &mut PluginHost, handle: PluginHandle) -> Result<(), String> {
    let rate = SampleRate::new(48_000).map_err(|e| format!("sample rate: {e}"))?;
    let config =
        ProcessConfig::new(rate, 1, AUDIO_MAX_FRAMES).map_err(|e| format!("ProcessConfig: {e}"))?;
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

fn instantiate_perf(
    fixture: &Fixture,
    spawn_env: &[(&str, String)],
    stem: &str,
    mut spec: OutOfProcessSpec,
) -> Result<(PluginHost, PluginHandle, u32), String> {
    spec.isolation = OutOfProcessIsolation::Dedicated;
    spec.command_timeout = Duration::from_millis(500);
    let mut host = PluginHost::new();
    host.register_out_of_process(spec)
        .map_err(|e| format!("register_out_of_process: {e}"))?;
    let runner_file = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
    with_spawn_env(spawn_env, || {
        let before = win32::fixture_runners_named(&runner_file)?;
        let reply = host
            .execute(HostCommand::Instantiate {
                plugin_id: fixture.descriptor.id.to_string(),
            })
            .map_err(|e| format!("Instantiate: {e}"))?;
        let HostReply::Instantiated { handle } = reply else {
            return Err(format!("Instantiate replied {reply:?}"));
        };
        let after = win32::fixture_runners_named(&runner_file)?;
        let mut new: Vec<u32> = after
            .into_iter()
            .filter(|pid| !before.contains(pid))
            .collect();
        if new.len() != 1 {
            return Err(format!("expected one new {stem} runner, saw {}", new.len()));
        }
        let Some(child_pid) = new.pop() else {
            return Err("missing runner pid".into());
        };
        Ok((host, handle, child_pid))
    })
}

fn instantiate_b0(
    fixture: &Fixture,
    spawn_env: &[(&str, String)],
) -> Result<(PluginHost, PluginHandle, u32), String> {
    let program = runner_path(B0_RUNNER_STEM)?;
    let spec = OutOfProcessSpec::new(fixture.descriptor, program.into_os_string());
    instantiate_perf(fixture, spawn_env, B0_RUNNER_STEM, spec)
}

/// Builds the production explicit-artifact launch for the generic artifact
/// runner. There is no runner-directory lookup, environment override or
/// fallback artifact: the measured artifact path, digest and adapter identity
/// are the canonical argv payload, exactly as production hosts launch it.
fn production_spec(
    fixture: &Fixture,
    abi: Abi,
    fixture_path: &Path,
    stem: &str,
) -> Result<OutOfProcessSpec, String> {
    let program = runner_path(stem)?;
    let adapter = match abi {
        Abi::Vst3 => ruviform_plugin_vst3::host::ADAPTER_ABI,
        Abi::Clap => ruviform_plugin_clap::host::ADAPTER_ABI,
    };
    let identity = AdapterIdentity::new(adapter)
        .map_err(|error| format!("adapter identity {adapter}: {error}"))?;
    let launcher = L1ArtifactLauncher::measure(
        fixture.descriptor,
        program.into_os_string(),
        fixture_path,
        identity,
    )
    .map_err(|error| format!("measure artifact {}: {error}", fixture_path.display()))?;
    Ok(launcher.out_of_process_spec())
}

fn key_b(direction: GuiKeyDirection) -> GuiKeyEvent {
    GuiKeyEvent {
        direction,
        key: 'b',
        key_code: KEY_B,
        modifiers: GuiModifiers::NONE,
    }
}

fn editor_ops<'a, 'g: 'a>(
    host: &'a mut PluginHost,
    handle: PluginHandle,
    gui: &'g RealOsGuiTest,
    docked: bool,
) -> L1EditorOps<'a> {
    if docked {
        L1EditorOps::with_redeemer(
            host,
            handle,
            Box::new(move |session_lease| {
                gui.redeem_native_lease(session_lease.raw())
                    .map(|token| ParentLease::new(SlotLease::new(session_lease.raw()).seq(), token))
                    .map_err(|_| EditorOpError::LeaseRejected)
            }),
        )
    } else {
        L1EditorOps::new(host, handle)
    }
}

fn open_editor(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    parent: ParentSlotLease,
    arm: PerfArm,
) -> Result<PluginEditorSessionId, String> {
    let Some(mode) = arm.mode() else {
        return Err("closed arm has no editor mode".into());
    };
    let id = sessions
        .begin_session(handle)
        .map_err(|e| format!("begin_session: {e:?}"))?;
    let result = {
        let mut ops = editor_ops(host, handle, gui, arm.docked());
        sessions
            .session_mut(id)
            .ok_or("session missing after begin")?
            .open(&mut ops, &parent, editor_size(400.0, 300.0), mode)
    };
    result
        .map_err(|e| format!("open {}: {e:?}", arm.name()))
        .map(|_| id)
}

fn close_editor(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    id: PluginEditorSessionId,
    arm: PerfArm,
) -> Result<(), String> {
    let close = {
        let mut ops = editor_ops(host, handle, gui, arm.docked());
        sessions
            .session_mut(id)
            .ok_or("session missing before close")?
            .close(&mut ops)
    };
    close.map_err(|e| format!("close {}: {e:?}", arm.name()))?;
    sessions
        .end_session(id)
        .map_err(|e| format!("end_session {}: {e:?}", arm.name()))
}

fn wait_for_qpc(target: i64) -> Result<(), String> {
    while now()? < target {
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

fn write_activity_header(writer: &mut BufWriter<fs::File>, arm: PerfArm) -> Result<(), String> {
    serde_json::to_writer(
        &mut *writer,
        &json!({
            "kind":"activity-header",
            "schema":"rf1733-activity-v1",
            "arm":arm.name(),
            "input":"host-wire SendGuiKey; no SendInput; no physical input",
            "workload":"keys"
        }),
    )
    .map_err(|e| e.to_string())?;
    writer.write_all(b"\n").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

#[expect(clippy::too_many_arguments)]
fn drive_keys(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    gui: &RealOsGuiTest,
    handle: PluginHandle,
    session: Option<PluginEditorSessionId>,
    arm: PerfArm,
    start_qpc: i64,
    hz: i64,
    seconds: u32,
    writer: &mut BufWriter<fs::File>,
) -> Result<(), String> {
    write_activity_header(writer, arm)?;
    let end = start_qpc + i64::from(seconds) * hz;
    let Some(session) = session.filter(|_| arm.editor()) else {
        while now()? < end {
            thread::sleep(Duration::from_millis(10));
        }
        return Ok(());
    };
    let mut ops = editor_ops(host, handle, gui, arm.docked());
    let duration_qpc = |ticks: u64| -> Result<i64, String> {
        let ns = i128::from(TICK_NS) * i128::from(ticks);
        i64::try_from((ns * i128::from(hz) + 500_000_000) / 1_000_000_000)
            .map_err(|e| e.to_string())
    };
    let key_every_qpc = duration_qpc(KEY_EVERY_TICKS)?;
    let mut target = start_qpc + duration_qpc(WARMUP_TICKS)?;
    let mut input_id = 0_u64;
    while target < end {
        wait_for_qpc(target)?;
        let before = now()?;
        let down = sessions
            .session_mut(session)
            .ok_or("input session missing")?
            .send_key(&mut ops, key_b(GuiKeyDirection::Down));
        let after_down = now()?;
        let up = sessions
            .session_mut(session)
            .ok_or("input session missing")?
            .send_key(&mut ops, key_b(GuiKeyDirection::Up));
        let after_up = now()?;
        serde_json::to_writer(
            &mut *writer,
            &json!({
                "kind":"input",
                "arm":arm.name(),
                "input_id":input_id,
                "key":"b",
                "key_code":KEY_B,
                "scheduled_qpc":target,
                "down_start_qpc":before,
                "down_end_qpc":after_down,
                "up_end_qpc":after_up,
                "down_ok":down.is_ok(),
                "down_error":down.err().map(|e| format!("{e:?}")),
                "up_ok":up.is_ok(),
                "up_error":up.err().map(|e| format!("{e:?}")),
            }),
        )
        .map_err(|e| e.to_string())?;
        writer.write_all(b"\n").map_err(|e| e.to_string())?;
        input_id += 1;
        target += key_every_qpc;
    }
    serde_json::to_writer(
        &mut *writer,
        &json!({
            "kind":"activity-complete",
            "arm":arm.name(),
            "inputs":input_id,
            "end_qpc":now()?,
        }),
    )
    .map_err(|e| e.to_string())?;
    writer.write_all(b"\n").map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

fn endpoint_identity(token: EndpointDetachToken) -> Value {
    json!({
        "host_run": token.host_run().to_string(),
        "slot": token.slot(),
        "instance_generation": token.instance_generation(),
        "attach_sequence": token.attach_sequence(),
    })
}

fn arm_info(
    arm: PerfArm,
    handle: PluginHandle,
    child_pid: u32,
    editor_hwnd: u64,
    floating_container_hwnd: u64,
    host_container_hwnd: u64,
    child_exe: &str,
) -> Value {
    json!({
        "arm": arm.name(),
        "pid": child_pid,
        "host_pid": std::process::id(),
        "host_exe": "plugin-dock-b0-perf-rf1733.exe",
        "child_exe": child_exe,
        "handle": format!("{handle:?}"),
        "editor_hwnd": editor_hwnd,
        "dock_hwnd": if matches!(arm, PerfArm::Floating | PerfArm::FloatingSmall) { floating_container_hwnd } else { host_container_hwnd },
        "dock_owner_pid": if matches!(arm, PerfArm::Floating | PerfArm::FloatingSmall) { child_pid } else { std::process::id() },
        "generation": Value::Null,
        "sibling": Value::Null,
    })
}

#[expect(clippy::too_many_arguments)]
fn measure_arm(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    gui: &RealOsGuiTest,
    run: &mut Run,
    arm: PerfArm,
    abi: Abi,
    schema: &'static str,
    method: &'static str,
    child_exe: &str,
    order: ArmOrder,
    sequence_index: usize,
    sequence_len: usize,
    handle: PluginHandle,
    child_pid: u32,
    parent: ParentSlotLease,
    host_container_hwnd: u64,
    hz: i64,
    post_close_settle_ms: u64,
) -> Result<(), String> {
    let mut row = json!({
        "kind":"arm",
        "schema":schema,
        "method":method,
        "workload_sha256":WORKLOAD_SHA256,
        "arm":arm.name(),
        "arm_order":order.name(),
        "sequence_index":sequence_index,
        "sequence_len":sequence_len,
        "abi":abi.name(),
        "pid":child_pid,
        "host_pid":std::process::id(),
        "handle":format!("{handle:?}"),
        "sibling_pid":Value::Null,
        "sibling_handle":Value::Null,
    });
    let before_open_qpc = now()?;
    row["before_open_qpc"] = json!(before_open_qpc);
    run.publish_with_schema(
        arm_info(arm, handle, child_pid, 0, 0, host_container_hwnd, child_exe),
        "before",
        before_open_qpc,
        schema,
    )?;
    settle(1000);

    let mut editor_hwnd = 0_u64;
    let mut floating_container = 0_u64;
    let mut session_id = None;
    if arm.editor() {
        let id = open_editor(host, sessions, gui, handle, parent, arm)?;
        session_id = Some(id);
        {
            let mut ops = editor_ops(host, handle, gui, arm.docked());
            sessions
                .session_mut(id)
                .ok_or("visibility session missing")?
                .set_visibility(&mut ops, true)
                .map_err(|e| format!("show {}: {e:?}", arm.name()))?;
        }
        if arm.normalized_size() {
            let mut ops = editor_ops(host, handle, gui, arm.docked());
            sessions
                .session_mut(id)
                .ok_or("surface-control session missing")?
                .set_size(
                    &mut ops,
                    editor_size(CONTROL_SURFACE_WIDTH, CONTROL_SURFACE_HEIGHT),
                )
                .map_err(|e| format!("normalize {} surface: {e:?}", arm.name()))?;
            row["surface_control"] = json!({
                "set_gui_size":[CONTROL_SURFACE_WIDTH,CONTROL_SURFACE_HEIGHT],
                "before_measurement":true,
            });
        }
        settle(250);
        let (parent_hwnd, same_pid) = if matches!(arm, PerfArm::Floating | PerfArm::FloatingSmall) {
            floating_container = win32::container(child_pid).ok_or("floating container missing")?;
            (floating_container, true)
        } else {
            (host_container_hwnd, false)
        };
        editor_hwnd = wait_editor_child(parent_hwnd, abi.editor_class(), Some(child_pid), same_pid)
            .ok_or("editor HWND missing")?;
        row["visibility_setup"] = json!({
            "set_gui_visibility":true,
            "input_injection":false,
        });
        if matches!(arm, PerfArm::Floating | PerfArm::FloatingSmall) {
            win32::set_window_pos(
                floating_container,
                0,
                0,
                0,
                0,
                win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
                win32::HWND_TOPMOST,
            )
            .map_err(|e| format!("raise floating container: {e}"))?;
            row["visibility_setup"]["floating_z_order"] = json!("HWND_TOPMOST");
            settle(100);
        }
    }
    let mut live = arm_info(
        arm,
        handle,
        child_pid,
        editor_hwnd,
        floating_container,
        host_container_hwnd,
        child_exe,
    );
    run.publish_with_schema(live.clone(), "ready", now()?, schema)?;
    settle(2000);

    let endpoint = host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: AUDIO_MAX_FRAMES,
                channels: 2,
            },
        )
        .map_err(|e| format!("prepare endpoint: {e:?}"))?;
    let token = endpoint
        .detach_token()
        .ok_or("missing endpoint detach token")?;
    live["endpoint"] = endpoint_identity(token);
    row["endpoint"] = endpoint_identity(token);

    let audio_path = run.dir.join(format!("{}.audio.jsonl", arm.name()));
    let worker = DeviceArm::start(endpoint, None, SECONDS, audio_path.clone())
        .map_err(|e| format!("WASAPI start: {e}"))?;
    let start = i64::try_from(worker.start_qpc()).map_err(|e| e.to_string())?;
    row["start_qpc"] = json!(start);
    live["start_qpc"] = json!(start);
    run.publish_with_schema(live.clone(), "start", start, schema)?;

    let activity_path = run.dir.join(format!("{}.activity.jsonl", arm.name()));
    let activity_file =
        fs::File::create_new(&activity_path).map_err(|e| format!("activity create: {e}"))?;
    let mut activity = BufWriter::new(activity_file);
    let drive_result = drive_keys(
        host,
        sessions,
        gui,
        handle,
        session_id,
        arm,
        start,
        hz,
        SECONDS,
        &mut activity,
    );
    if drive_result.is_err() {
        worker.cancel();
    } else {
        let wait_end = std::time::Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() && std::time::Instant::now() < wait_end {
            thread::sleep(Duration::from_millis(1));
        }
        if !worker.is_finished() {
            worker.cancel();
        }
    }
    let end = now()?;
    row["end_qpc"] = json!(end);
    live["end_qpc"] = json!(end);
    let publish_stop = run.publish_with_schema(live.clone(), "stop", end, schema);
    let (endpoint, sibling, audio) = worker.stop().map_err(|e| format!("WASAPI stop: {e}"))?;
    if sibling.is_some() {
        return Err("unexpected sibling endpoint".into());
    }
    settle(120);
    drop(endpoint);
    let receipt = host.finalize_endpoint_detach_receipt(token);
    let endpoint_returned = receipt.status == EndpointDetachStatus::Success;
    row["endpoint_detach"] = json!({
        "status": format!("{:?}", receipt.status),
        "returned": endpoint_returned,
    });
    row["endpoint_returned"] = json!(endpoint_returned);
    let mut audio = audio;
    audio["streams"] = json!([{
        "pid":child_pid,
        "handle":format!("{handle:?}"),
        "generation":handle.generation(),
        "host_run":token.host_run().to_string(),
        "slot":token.slot(),
        "instance_generation":token.instance_generation(),
        "attach_sequence":token.attach_sequence(),
    }]);
    row["audio"] = audio;
    row["audio_path"] = json!(audio_path.display().to_string());
    row["activity_path"] = json!(activity_path.display().to_string());
    row["input_drive_error"] = json!(drive_result.as_ref().err().map(ToString::to_string));
    publish_stop?;
    drive_result?;

    if let Some(id) = session_id {
        close_editor(host, sessions, gui, handle, id, arm)?;
    }
    if editor_hwnd != 0 {
        row["editor_destroyed"] = json!(wait_window_gone(editor_hwnd));
    }
    row["ownership"] = json!({
        "sessions_registered_end": sessions.session_for_instance(handle).is_none(),
    });
    let post_close_qpc = now()?;
    row["post_close_qpc"] = json!(post_close_qpc);
    run.row(row)?;
    run.publish_with_schema(
        arm_info(
            arm,
            handle,
            child_pid,
            0,
            floating_container,
            host_container_hwnd,
            child_exe,
        ),
        "post-close",
        post_close_qpc,
        schema,
    )?;
    settle(post_close_settle_ms);
    Ok(())
}

#[expect(clippy::too_many_arguments)]
fn measure_production_soak(
    host: &mut PluginHost,
    sessions: &mut PluginEditorSessions,
    gui: &RealOsGuiTest,
    run: &mut Run,
    abi: Abi,
    schema: &'static str,
    method: &'static str,
    child_exe: &str,
    handle: PluginHandle,
    child_pid: u32,
    parent: ParentSlotLease,
    host_container_hwnd: u64,
    hz: i64,
) -> Result<(), String> {
    let arm = PerfArm::ProdDirect;
    let before_open_qpc = now()?;
    run.publish_with_schema(
        arm_info(arm, handle, child_pid, 0, 0, host_container_hwnd, child_exe),
        "before",
        before_open_qpc,
        schema,
    )?;
    settle(1000);

    let session_id = open_editor(host, sessions, gui, handle, parent, arm)?;
    {
        let mut ops = editor_ops(host, handle, gui, arm.docked());
        sessions
            .session_mut(session_id)
            .ok_or("visibility session missing")?
            .set_visibility(&mut ops, true)
            .map_err(|e| format!("show {}: {e:?}", arm.name()))?;
    }
    settle(250);
    let editor_hwnd = wait_editor_child(
        host_container_hwnd,
        abi.editor_class(),
        Some(child_pid),
        false,
    )
    .ok_or("editor HWND missing")?;
    let mut live = arm_info(
        arm,
        handle,
        child_pid,
        editor_hwnd,
        0,
        host_container_hwnd,
        child_exe,
    );
    live["visibility_setup"] = json!({
        "set_gui_visibility":true,
        "input_injection":false,
    });
    run.publish_with_schema(live.clone(), "ready", now()?, schema)?;
    settle(2000);

    let endpoint = host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: AUDIO_MAX_FRAMES,
                channels: 2,
            },
        )
        .map_err(|e| format!("prepare endpoint: {e:?}"))?;
    let token = endpoint
        .detach_token()
        .ok_or("missing endpoint detach token")?;
    let mut endpoint = Some(endpoint);
    for segment_index in 0..SOAK_SEGMENTS {
        let filestem = format!("{}.seg{segment_index}", arm.name());
        let audio_path = run.dir.join(format!("{filestem}.audio.jsonl"));
        let segment_endpoint = endpoint.take().ok_or("endpoint missing before segment")?;
        let worker = DeviceArm::start(
            segment_endpoint,
            None,
            SOAK_SEGMENT_SECONDS,
            audio_path.clone(),
        )
        .map_err(|e| format!("WASAPI start segment {segment_index}: {e}"))?;
        let start = i64::try_from(worker.start_qpc()).map_err(|e| e.to_string())?;
        live["endpoint"] = endpoint_identity(token);
        live["start_qpc"] = json!(start);
        live["segment_index"] = json!(segment_index);
        live["segment_count"] = json!(SOAK_SEGMENTS);
        run.publish_with_schema(live.clone(), "start", start, schema)?;

        let activity_path = run.dir.join(format!("{filestem}.activity.jsonl"));
        let activity_file =
            fs::File::create_new(&activity_path).map_err(|e| format!("activity create: {e}"))?;
        let mut activity = BufWriter::new(activity_file);
        let drive_result = drive_keys(
            host,
            sessions,
            gui,
            handle,
            Some(session_id),
            arm,
            start,
            hz,
            SOAK_SEGMENT_SECONDS,
            &mut activity,
        );
        if drive_result.is_err() {
            worker.cancel();
        } else {
            let wait_end = std::time::Instant::now() + Duration::from_secs(5);
            while !worker.is_finished() && std::time::Instant::now() < wait_end {
                thread::sleep(Duration::from_millis(1));
            }
            if !worker.is_finished() {
                worker.cancel();
            }
        }
        let end = now()?;
        live["end_qpc"] = json!(end);
        let publish_stop = run.publish_with_schema(live.clone(), "stop", end, schema);
        let (returned_endpoint, sibling, audio) = worker
            .stop()
            .map_err(|e| format!("WASAPI stop segment {segment_index}: {e}"))?;
        endpoint = Some(returned_endpoint);
        if sibling.is_some() {
            return Err("unexpected sibling endpoint".into());
        }
        let mut audio = audio;
        audio["streams"] = json!([{
            "pid":child_pid,
            "handle":format!("{handle:?}"),
            "generation":handle.generation(),
            "host_run":token.host_run().to_string(),
            "slot":token.slot(),
            "instance_generation":token.instance_generation(),
            "attach_sequence":token.attach_sequence(),
        }]);
        run.row(json!({
            "kind":"arm-segment",
            "schema":schema,
            "method":method,
            "workload_sha256":WORKLOAD_SHA256,
            "arm":arm.name(),
            "arm_order":"forward",
            "sequence_index":0,
            "sequence_len":1,
            "segment_index":segment_index,
            "segment_count":SOAK_SEGMENTS,
            "segment_seconds":SOAK_SEGMENT_SECONDS,
            "abi":abi.name(),
            "pid":child_pid,
            "host_pid":std::process::id(),
            "handle":format!("{handle:?}"),
            "sibling_pid":Value::Null,
            "sibling_handle":Value::Null,
            "endpoint":endpoint_identity(token),
            "start_qpc":start,
            "end_qpc":end,
            "audio":audio,
            "audio_path":audio_path.display().to_string(),
            "activity_path":activity_path.display().to_string(),
            "input_drive_error":drive_result.as_ref().err().map(ToString::to_string),
        }))?;
        publish_stop?;
        drive_result?;
    }

    settle(120);
    drop(endpoint);
    let receipt = host.finalize_endpoint_detach_receipt(token);
    let endpoint_returned = receipt.status == EndpointDetachStatus::Success;
    close_editor(host, sessions, gui, handle, session_id, arm)?;
    let editor_destroyed = wait_window_gone(editor_hwnd);
    let post_close_qpc = now()?;
    run.row(json!({
        "kind":"soak-close",
        "schema":schema,
        "method":method,
        "arm":arm.name(),
        "abi":abi.name(),
        "pid":child_pid,
        "host_pid":std::process::id(),
        "endpoint_detach":{
            "status":format!("{:?}", receipt.status),
            "returned":endpoint_returned,
        },
        "endpoint_returned":endpoint_returned,
        "editor_destroyed":editor_destroyed,
        "ownership":{
            "sessions_registered_end":sessions.session_for_instance(handle).is_none(),
        },
        "post_close_qpc":post_close_qpc,
    }))?;
    run.publish_with_schema(
        arm_info(arm, handle, child_pid, 0, 0, host_container_hwnd, child_exe),
        "post-close",
        post_close_qpc,
        schema,
    )?;
    settle(PRODUCTION_POST_CLOSE_SETTLE_MS);
    Ok(())
}

/// Prints the active WASAPI render inventory as JSON for environment
/// diagnosis. This is read-only and never alters endpoint settings.
///
/// # Errors
/// Returns WASAPI enumeration or serialization errors.
pub fn audio_inventory() -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(&render_inventory()?).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// Runs the bounded private-stream audio glitch detector control and prints
/// its raw session metadata as JSON. The control never manipulates machine
/// priority or the measured MMCSS path.
///
/// # Errors
/// Returns WASAPI setup/control errors or serialization errors.
pub fn audio_glitch_control() -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(&DeviceArm::control()?).map_err(|e| e.to_string())?
    );
    Ok(())
}

#[derive(Default)]
struct GpuiSurfaceControlState {
    before_create_qpc: Option<i64>,
    after_create_qpc: Option<i64>,
    window: Option<WindowId>,
    create_error: Option<String>,
}

fn surface_window_spec(width: u32, height: u32, title: &str) -> WindowSpec {
    WindowSpec {
        title: title.to_string(),
        logical_size: LogicalSize::new(width, height),
        position: None,
        resizable: true,
    }
}

/// Runs the bounded GPUI-composited surface lifetime control and prints raw
/// QPC metadata as JSON. The control is independent of the native plugin
/// editor: it exists to test whether the `Direct3D11` object oracle can observe
/// a real GPUI surface when the surface itself is GPU-rendered.
///
/// # Errors
/// Returns real-window setup, close or serialization errors.
pub fn gpui_surface_control() -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("NotRun: use --release".into());
    }
    let hz = qpc_hz()?;
    let state = Arc::new(Mutex::new(GpuiSurfaceControlState::default()));
    let setup_state = Arc::clone(&state);
    let outcome = RealOsGuiTest::run_with_app(
        ruviform_ui_gpui::RealWindowOptions::default(),
        move |driver| {
            driver
                .create_window(&surface_window_spec(
                    640,
                    480,
                    "rf1733 gpui surface control noise window",
                ))
                .map_err(|error| ruviform_ui::UiError::host(error.to_string()))?;
            let handler_state = Arc::clone(&setup_state);
            let mut ticks = 0_u32;
            let mut created = false;
            Ok(move |event, driver: &mut dyn WindowDriver| {
                if created || !matches!(event, DriverEvent::Tick) {
                    return;
                }
                ticks += 1;
                if ticks < 10 {
                    return;
                }
                created = true;
                let before = now().unwrap_or(0);
                let created_window = driver.create_window(&surface_window_spec(
                    CONTROL_SURFACE_WIDTH as u32,
                    CONTROL_SURFACE_HEIGHT as u32,
                    "rf1733 gpui surface control",
                ));
                let after = now().unwrap_or(0);
                let mut guard = handler_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.before_create_qpc = Some(before);
                guard.after_create_qpc = Some(after);
                match created_window {
                    Ok(window) => guard.window = Some(window),
                    Err(error) => guard.create_error = Some(error.to_string()),
                }
            })
        },
        |gui, _| gpui_surface_control_body(gui, &state, hz),
    );
    match outcome {
        Ok(Ok(value)) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        Ok(Err(error)) => Err(error),
        Err(error) => Err(format!("real-window GPUI surface session: {error}")),
    }
}

fn gpui_surface_control_body(
    gui: &mut RealOsGuiTest,
    state: &Arc<Mutex<GpuiSurfaceControlState>>,
    hz: i64,
) -> Result<Value, String> {
    let mut window = None;
    for _ in 0..100 {
        gui.settle()
            .map_err(|e| format!("surface create settle: {e}"))?;
        let guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(error) = &guard.create_error {
            return Err(format!("surface create: {error}"));
        }
        if let Some(id) = guard.window {
            window = Some(id);
            if gui
                .window_events(id)
                .iter()
                .any(|event| matches!(event, WindowLifecycleEvent::Ready))
            {
                break;
            }
        }
    }
    let Some(window) = window else {
        return Err("timed out waiting for controlled GPUI surface creation".into());
    };
    if !gui
        .window_events(window)
        .iter()
        .any(|event| matches!(event, WindowLifecycleEvent::Ready))
    {
        return Err("timed out waiting for controlled GPUI surface Ready".into());
    }
    let ready_qpc = now()?;
    let physical_size = gui
        .window_events(window)
        .iter()
        .find_map(|event| match event {
            WindowLifecycleEvent::Resized { width, height } => Some([*width, *height]),
            _ => None,
        });
    let before_close_request_qpc = now()?;
    gui.request_close(window)
        .map_err(|e| format!("surface request_close: {e}"))?;
    let after_close_request_qpc = now()?;
    for _ in 0..30 {
        gui.settle()
            .map_err(|e| format!("surface close settle: {e}"))?;
        if gui
            .window_events(window)
            .iter()
            .any(|event| matches!(event, WindowLifecycleEvent::Destroyed))
        {
            break;
        }
    }
    let after_close_wait_qpc = now()?;
    let events = gui
        .window_events(window)
        .iter()
        .map(|event| format!("{event:?}"))
        .collect::<Vec<_>>();
    if !gui
        .window_events(window)
        .iter()
        .any(|event| matches!(event, WindowLifecycleEvent::Destroyed))
    {
        return Err("controlled GPUI surface did not destroy after close".into());
    }
    let guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(json!({
        "schema":"rf1733-gpui-surface-control-v1",
        "qpc_hz":hz,
        "host_pid":std::process::id(),
        "host_exe":"plugin-dock-b0-perf-rf1733.exe",
        "surface_window":window.get(),
        "logical_size":[CONTROL_SURFACE_WIDTH,CONTROL_SURFACE_HEIGHT],
        "physical_size":physical_size,
        "before_create_qpc":guard.before_create_qpc,
        "after_create_qpc":guard.after_create_qpc,
        "ready_qpc":ready_qpc,
        "before_close_request_qpc":before_close_request_qpc,
        "after_close_request_qpc":after_close_request_qpc,
        "after_close_wait_qpc":after_close_wait_qpc,
        "lifecycle_events":events,
    }))
}

/// Runs the bounded native-editor surface lifetime control and prints raw QPC
/// metadata as JSON. This control creates no verdict; it only gives an ETW
/// capture exact open/resize/close windows for the real test editor child.
///
/// # Errors
/// Returns fixture, real-window, editor or serialization errors.
pub fn texture_control(abi: Abi) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("NotRun: use --release".into());
    }
    let hz = qpc_hz()?;
    let fixture = load_fixture(abi)?;
    let mounts = real_window_mounts("rf1733 texture lifetime control")?;
    let mut body_result = None;
    let outcome = RealOsGuiTest::run(
        mounts,
        ruviform_ui_gpui::RealWindowOptions::default(),
        |gui| {
            body_result = Some(texture_control_body(gui, abi, &fixture, hz));
        },
    );
    if let Err(error) = outcome {
        return Err(format!("real-window session: {error}"));
    }
    match body_result {
        Some(Ok(value)) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
            );
            Ok(())
        }
        Some(Err(error)) => Err(error),
        None => Err("real-window texture control body did not run".into()),
    }
}

fn texture_control_body(
    gui: &mut RealOsGuiTest,
    abi: Abi,
    fixture: &Fixture,
    hz: i64,
) -> Result<Value, String> {
    let Some(window) = gui.windows().into_iter().next() else {
        return Err("real-window session mounted no window".into());
    };
    let _ = gui.request_focus(window, true);
    settle(240);
    let view = ViewInstanceId::new(17_331).expect("non-zero view id");
    let native_lease = lease_native_slot(gui, window, view)?;
    let parent = native_lease.session;
    let host_container = native_lease.container;
    let spawn_env: Vec<(&str, String)> = vec![("RVF_B0_PLUGIN_ABI", abi.name().to_string())];
    let (mut host, handle, child_pid) = instantiate_b0(fixture, &spawn_env)?;
    drive_processing(&mut host, handle)?;
    let mut sessions = PluginEditorSessions::new();
    let id = sessions
        .begin_session(handle)
        .map_err(|e| format!("begin_session: {e:?}"))?;
    let before_open_qpc = now()?;
    {
        let mut ops = editor_ops(&mut host, handle, gui, true);
        sessions
            .session_mut(id)
            .ok_or("session missing after begin")?
            .open(
                &mut ops,
                &parent,
                editor_size(400.0, 300.0),
                AttachMode::Docked,
            )
            .map_err(|e| format!("texture control open: {e:?}"))?;
        sessions
            .session_mut(id)
            .ok_or("visibility session missing")?
            .set_visibility(&mut ops, true)
            .map_err(|e| format!("texture control show: {e:?}"))?;
    }
    let after_open_qpc = now()?;
    settle(500);
    let editor_hwnd = wait_editor_child(host_container, abi.editor_class(), Some(child_pid), false)
        .ok_or("editor HWND missing")?;
    let before_resize_qpc = now()?;
    {
        let mut ops = editor_ops(&mut host, handle, gui, true);
        sessions
            .session_mut(id)
            .ok_or("surface-control session missing")?
            .set_size(
                &mut ops,
                editor_size(CONTROL_SURFACE_WIDTH, CONTROL_SURFACE_HEIGHT),
            )
            .map_err(|e| format!("texture control resize: {e:?}"))?;
    }
    let after_resize_qpc = now()?;
    settle(500);
    let before_close_qpc = now()?;
    close_editor(&mut host, &mut sessions, gui, handle, id, PerfArm::B0Small)?;
    let after_close_qpc = now()?;
    let editor_destroyed = wait_window_gone(editor_hwnd);
    settle(500);
    let after_destroy_wait_qpc = now()?;
    let cleanup = json!({
        "close_gui": format!("{:?}", host.execute(HostCommand::CloseGui { handle })),
        "stop_processing": format!("{:?}", host.execute(HostCommand::StopProcessing { handle })),
        "deactivate": format!("{:?}", host.execute(HostCommand::Deactivate { handle })),
        "destroy": format!("{:?}", host.execute(HostCommand::Destroy { handle })),
    });
    settle(250);
    drop(host);
    let release = release_native_slot(gui, window, &native_lease);
    Ok(json!({
        "schema":"rf1733-texture-control-v1",
        "abi":abi.name(),
        "qpc_hz":hz,
        "host_pid":std::process::id(),
        "child_pid":child_pid,
        "host_container_hwnd":host_container,
        "editor_hwnd":editor_hwnd,
        "initial_size":[400,300],
        "controlled_size":[CONTROL_SURFACE_WIDTH,CONTROL_SURFACE_HEIGHT],
        "before_open_qpc":before_open_qpc,
        "after_open_qpc":after_open_qpc,
        "before_resize_qpc":before_resize_qpc,
        "after_resize_qpc":after_resize_qpc,
        "before_close_qpc":before_close_qpc,
        "after_close_qpc":after_close_qpc,
        "after_destroy_wait_qpc":after_destroy_wait_qpc,
        "editor_destroyed":editor_destroyed,
        "cleanup":cleanup,
        "lease_release":release,
    }))
}

/// Runs the real-window acquisition. This function acquires raw evidence only;
/// it intentionally returns no Pass/Fail oracle verdict.
///
/// # Errors
/// Returns setup/acquisition errors. Independent audit decides NotRun/Fail.
pub fn run(options: &Options) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err("NotRun: use --release".into());
    }
    let (workload, workload_digest) = validate_workload(&options.workload)?;
    let hz = qpc_hz()?;
    let fixture = load_fixture(options.abi)?;
    let explicit = std::env::var_os(options.abi.path_env()).map(PathBuf::from);
    let fixture_path =
        artifact::candidate_paths_named(explicit.as_deref(), &options.abi.lib_name())
            .into_iter()
            .find(|path| path.exists())
            .ok_or("fixture artifact missing")?;
    let runner = runner_path(options.suite.runner_stem(options.abi))?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let fixture_sha = artifact::sha256_hex(&fixture_path).map_err(|e| e.to_string())?;
    let runner_sha = artifact::sha256_hex(&runner).map_err(|e| e.to_string())?;
    let executable_sha = artifact::sha256_hex(&executable).map_err(|e| e.to_string())?;

    let run_seconds = if options.suite == Suite::ProductionSoak {
        SOAK_SEGMENT_SECONDS
    } else {
        SECONDS
    };
    let mut run = Run::create(&options.out_dir, run_seconds, hz)?;
    let inventory = serde_json::to_vec_pretty(&render_inventory()?).map_err(|e| e.to_string())?;
    fs::write(run.dir.join("wasapi-render-inventory.json"), inventory)
        .map_err(|e| format!("WASAPI inventory write: {e}"))?;
    let machine = std::env::var("RVF_C4_MACHINE").unwrap_or_else(|_| "unrecorded".into());
    let schema = options.suite.schema();
    let arm_order = PerfArm::sequence(options.suite, options.order)
        .iter()
        .map(|arm| arm.name())
        .collect::<Vec<_>>();
    let mut header = json!({
        "kind":"run",
        "schema":schema,
        "method":options.suite.method(),
        "workload":"keys",
        "workload_sha256":workload_digest,
        "workload_json":workload,
        "abi":options.abi.name(),
        "suite":options.suite.name(),
        "arm_order":options.order.name(),
        "arm_sequence":arm_order,
        "machine":machine,
        "os":"windows",
        "release":true,
        "seconds":if options.suite == Suite::ProductionSoak { SOAK_SECONDS } else { SECONDS },
        "host_pid":std::process::id(),
        "fixture_sha256":fixture_sha,
        "runner_sha256":runner_sha,
        "executable_sha256":executable_sha,
        "thresholds":options.suite.thresholds_doc(),
        "oracle":"independent raw-row auditor; artifact verdict fields are ignored",
    });
    if options.suite == Suite::ProductionSoak {
        header["segment_seconds"] = json!(SOAK_SEGMENT_SECONDS);
        header["segment_count"] = json!(SOAK_SEGMENTS);
        header["workload_repetition"] =
            json!("the pinned 60 second key cadence repeats for each 1800 second segment");
    }
    run.row(header)?;

    let mounts = real_window_mounts("rf1733 B0 performance oracle acquisition")?;
    let mut body_result = None;
    let outcome = RealOsGuiTest::run(
        mounts,
        ruviform_ui_gpui::RealWindowOptions::default(),
        |gui| {
            body_result = Some(acquire_body(
                gui,
                &mut run,
                options,
                &fixture,
                &fixture_path,
                hz,
            ));
        },
    );
    if let Err(error) = outcome {
        return Err(format!("real-window session: {error}"));
    }
    match body_result {
        Some(Ok(())) => Ok(()),
        Some(Err(error)) => Err(error),
        None => Err("real-window body did not run".into()),
    }
}

fn acquire_body(
    gui: &mut RealOsGuiTest,
    run: &mut Run,
    options: &Options,
    fixture: &Fixture,
    fixture_path: &Path,
    hz: i64,
) -> Result<(), String> {
    let abi = options.abi;
    let schema = options.suite.schema();
    let Some(window) = gui.windows().into_iter().next() else {
        return Err("real-window session mounted no window".into());
    };
    let _ = gui.request_focus(window, true);
    settle(240);
    let view = ViewInstanceId::new(1733).expect("non-zero view id");
    let native_lease = lease_native_slot(gui, window, view)?;
    let parent = native_lease.session;
    let host_container = native_lease.container;

    if options.suite.production() {
        // The docked candidate lives inside the GPUI host window, so a
        // foreign desktop window can occlude the fixture token unless the
        // host is raised — the same control the floating reference arm
        // applies to its own container. Applied once before the first arm
        // so every arm of the run shares one z-order precondition, and
        // restricted to this process tree: no foreign window is touched.
        let host_root = win32::root_ancestor(host_container);
        win32::set_window_pos(
            host_root,
            0,
            0,
            0,
            0,
            win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            win32::HWND_TOPMOST,
        )
        .map_err(|e| format!("raise host window: {e}"))?;
        run.row(json!({
            "kind":"z-order-control",
            "schema":schema,
            "host_root_hwnd":host_root,
            "z_order":"HWND_TOPMOST",
            "scope":"own process tree only; uniform z-order precondition for every arm of the production run",
            "qpc":now()?,
        }))?;
    }

    let input_log = run.dir.join(format!("{}-fixture-input.jsonl", abi.name()));
    let mut spawn_env: Vec<(&str, String)> = match abi {
        Abi::Vst3 => vec![
            ("RVF_C4_MARKER", "1".to_string()),
            ("RVF_TEST_EDITOR_INPUT_LOG", input_log.display().to_string()),
        ],
        Abi::Clap => vec![(
            "RVF_CLAP_FUNCTIONAL_INPUT_LOG",
            input_log.display().to_string(),
        )],
    };
    let stem = options.suite.runner_stem(abi);
    let spec = if options.suite.production() {
        // The production launch must not depend on the test-only runner's
        // ABI environment switch: artifact, digest and adapter identity are
        // bound into the explicit launch argv instead.
        production_spec(fixture, abi, fixture_path, stem)?
    } else {
        spawn_env.insert(0, ("RVF_B0_PLUGIN_ABI", abi.name().to_string()));
        let program = runner_path(stem)?;
        OutOfProcessSpec::new(fixture.descriptor, program.into_os_string())
    };
    let (mut host, handle, child_pid) = instantiate_perf(fixture, &spawn_env, stem, spec)?;
    drive_processing(&mut host, handle)?;
    let mut sessions = PluginEditorSessions::new();
    let child_exe = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
    let method = options.suite.method();

    if options.suite == Suite::ProductionSoak {
        measure_production_soak(
            &mut host,
            &mut sessions,
            gui,
            run,
            abi,
            schema,
            method,
            &child_exe,
            handle,
            child_pid,
            parent,
            host_container,
            hz,
        )?;
    } else {
        let sequence = PerfArm::sequence(options.suite, options.order);
        let post_close_settle_ms = if options.suite.production() {
            PRODUCTION_POST_CLOSE_SETTLE_MS
        } else {
            2_000
        };
        for (sequence_index, arm) in sequence.iter().copied().enumerate() {
            measure_arm(
                &mut host,
                &mut sessions,
                gui,
                run,
                arm,
                abi,
                schema,
                method,
                &child_exe,
                options.order,
                sequence_index,
                sequence.len(),
                handle,
                child_pid,
                parent,
                host_container,
                hz,
                post_close_settle_ms,
            )?;
        }
    }

    let cleanup = json!({
        "close_gui": format!("{:?}", host.execute(HostCommand::CloseGui { handle })),
        "stop_processing": format!("{:?}", host.execute(HostCommand::StopProcessing { handle })),
        "deactivate": format!("{:?}", host.execute(HostCommand::Deactivate { handle })),
        "destroy": format!("{:?}", host.execute(HostCommand::Destroy { handle })),
    });
    settle(250);
    drop(host);
    run.row(json!({
        "kind":"cleanup",
        "schema":schema,
        "api":cleanup,
    }))?;
    let release = release_native_slot(gui, window, &native_lease);
    run.row(json!({"kind":"lease-release","schema":schema,"result":release}))?;
    run.publish_with_schema(json!({"arm":"end"}), "end", now()?, schema)?;
    Ok(())
}
