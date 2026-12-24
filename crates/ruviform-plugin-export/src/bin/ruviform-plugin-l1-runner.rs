//! Reference L1 runner binary (`ruviform-plugin-l1-runner`) — the
//! spawn fixture for the `ruviform-plugin-export` E2E tests
//! (`tests/l1_runner_e2e.rs`, via `CARGO_BIN_EXE_*`).
//!
//! It embeds three mock factories:
//!
//! - `GainPlugin` (`dev.ruviform.mock.gain`) — a deterministic gain
//!   plugin: planar `f32` input × a single normalized gain parameter —
//!   each `ParamValue` event sets the block-wide gain (the latest
//!   event in the block wins; there is no per-offset ramp). Every
//!   input event is echoed into its output-report backlog in arrival
//!   order and each processed block closes with one deterministic
//!   `Midi` marker, so `drain_output_reports` (wire v4) returns both
//!   `EventKind`s oldest-first. Implements the full `Plugin` surface
//!   — `init`/`start_processing`/`stop_processing`/`save_state`/
//!   `restore_state` plus the wire-v11 state-capture agreement hooks —
//!   so the E2E can drive the lifecycle, the state round-trip and the
//!   positive coordinated-capture path. Its capture echo is exact by
//!   default; the test-only `RUVIFORM_GAIN_CAPTURE_WRONG_ECHO` opt-in
//!   makes the capture hook echo a mismatched token so the runner's
//!   fail-closed echo check has a deterministic negative fixture.
//! - `PanicPlugin` (`dev.ruviform.mock.panic`) — panics inside `init`;
//!   the deterministic fixture for the panic →
//!   `Err(HostError::PluginFailed)` contract (the child must survive
//!   and keep serving commands). Its *factory* `descriptor()` also
//!   panics when `RUVIFORM_PANIC_DESCRIPTOR` is set, and `create()`
//!   panics when `RUVIFORM_PANIC_CREATE` is set — the fixtures for
//!   guarded factory calls (`Scan`/`CreateInstance` →
//!   `Err(HostError::PluginFailed)` on the wire, child alive).
//! - `UnderwritePlugin` (`dev.ruviform.mock.underwrite`) — writes
//!   every output channel on its first `process` call but only
//!   channel 0 afterwards; the fixture proving the runner re-zeroes
//!   `staging_out` each block (a legal under-write must not leak the
//!   previous block's samples into the out-slot).
//! - `GuiPlugin` (`dev.ruviform.mock.gui`) — window-independent GUI
//!   fixture (wire v6's surface verbs plus wire v8's
//!   `SetGuiFocusTarget`/`SetGuiPopup`, Issue #630): `open_gui`
//!   returns a minted `GuiHandle` token (no HWND involved — the
//!   marshal/reply round-trip is what the E2E pins), the
//!   `close_gui`/`set_gui_*`/`send_gui_key` hooks answer `Ok` while
//!   a surface is logically open — the same `view.is_some()`
//!   vocabulary the VST3 adapter carries — and
//!   `RUVIFORM_GUI_WEDGE` parks `open_gui` forever, the wedged-hook
//!   convergence fixture (the marshal reply never arrives, while the
//!   command loop keeps serving other work until the parent kills the
//!   child). `RUVIFORM_TEST_FOREIGN_OWNER_HWND` is a test-only decimal
//!   HWND opt-in that reconstructs the rejected foreign-owner topology
//!   on the container before that wedge; production dispatch never
//!   accepts such an owner through `OpenGui`.
//!
//! Wire v2 takes no spawn arguments — the binary is spawned bare and
//! the host picks a plugin id per `CreateInstance`.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};
use ruviform_plugin_core::{
    AudioFaceFromErased, BufferView, BufferViewMut, BusDescriptor, ControlFaceFromSendErased,
    ErasedAudioPlugin, ErasedControlPlugin, Event, EventKind, EventList, GuiFocusTarget, GuiHandle,
    GuiKeyEvent, GuiPopupKind, GuiSize, HostError, HostInput, HostOutput, ParamFlags, ParamId,
    ParamInfo, ParamInfoOwned, ParentLease, Plugin, PluginDescriptor, PluginFactory,
    PluginInstanceFaces, PluginProcessor, PrepareError, ProcessConfig, ProcessContext,
    ProcessResult, StateCaptureCapability, StateCaptureContext, StateCaptureResponse,
    StateCaptureToken, TransportInfo, erase, erase_sendable,
};

fn main() -> ExitCode {
    ruviform_plugin_export::run(vec![
        Box::new(GainFactory),
        Box::new(PanicFactory),
        Box::new(UnderwriteFactory),
        Box::new(GuiFactory),
        Box::new(LifecycleFactory),
    ])
}

const GAIN_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.gain",
    name: "Gain",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["audio-effect"],
};

/// The `Gain` parameter: plain range `[0.0, 2.0]` (linear
/// multiplier), default `1.0` — normalized `ParamValue` events are
/// denormalized through this table.
const GAIN_PARAMS: &[ParamInfo] = &[ParamInfo {
    id: ParamId(0),
    name: "Gain",
    unit: "",
    min_value: 0.0,
    max_value: 2.0,
    default_value: 1.0,
    flags: ParamFlags::AUTOMATABLE,
}];

/// The `save_state` blob: `"RFG1"` magic + `f32` LE gain.
const STATE_MAGIC: &[u8; 4] = b"RFG1";

/// Test-only negative fixture switch: when present in the child
/// environment, `capture_state_with_agreement` deliberately echoes a
/// mismatched token. Default fixture behavior is unchanged because the
/// mode is opt-in and the default remains an exact echo.
const GAIN_CAPTURE_WRONG_ECHO_ENV: &str = "RUVIFORM_GAIN_CAPTURE_WRONG_ECHO";

/// The mock gain plugin — multiplies every input channel by the
/// current gain. `gain` is an `Arc<Mutex<f32>>` shared cell: the
/// two-domain split (rf#1316) gives `create_faces` a control-face
/// instance and an audio-face instance, and the value the audio side
/// writes through `ParamValue` events is the value `save_state`/
/// `restore_state` on the control side must observe — the cell is the
/// only place that crosses the thread boundary.
struct GainPlugin {
    /// Plain-domain gain multiplier, shared across the two faces.
    gain: Arc<Mutex<f32>>,
    /// Whether the test-only wrong-echo fixture mode is enabled.
    wrong_capture_echo: bool,
    /// Reports queued for the next `drain_output_reports` pull:
    /// every input event echoed in arrival order, plus one
    /// deterministic `Midi` marker per processed block.
    pending_reports: Vec<Event>,
    /// Blocks processed so far — seeds the marker's note key and
    /// velocity so the E2E can predict the exact report stream.
    blocks: u32,
}

impl GainPlugin {
    fn new() -> Self {
        Self::sharing(
            Arc::new(Mutex::new(1.0)),
            std::env::var_os(GAIN_CAPTURE_WRONG_ECHO_ENV).is_some(),
        )
    }

    /// One face of a `create_faces` pair: `gain` is the shared cell
    /// both faces hold; `wrong_capture_echo` is control-side fixture
    /// state (only `capture_state_with_agreement` reads it).
    fn sharing(gain: Arc<Mutex<f32>>, wrong_capture_echo: bool) -> Self {
        Self {
            gain,
            wrong_capture_echo,
            pending_reports: Vec::new(),
            blocks: 0,
        }
    }

    /// Reads the shared gain — the lock is held only for the copy, so
    /// a `process` panic can never poison it across a block.
    fn gain_value(&self) -> f32 {
        *self
            .gain
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Writes the shared gain — same brief-lock discipline.
    fn set_gain_value(&self, gain: f32) {
        *self
            .gain
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = gain;
    }

    /// The deterministic per-block `Midi` marker — `None` only if a
    /// constructor rejects an in-range literal (unreachable; the
    /// fixture never panics inside `process`).
    fn report_marker(blocks: u32) -> Option<Event> {
        // Key cycles 60..=71, velocity counts processed blocks.
        let key = NoteKey::new(u8::try_from(60 + (blocks - 1) % 12).ok()?).ok()?;
        let channel = MidiChannel::new(0).ok()?;
        Some(Event::new(
            0,
            EventKind::Midi(MidiEvent {
                group: MidiGroup::ZERO,
                channel,
                kind: MidiKind::NoteOn {
                    key,
                    velocity: blocks,
                },
            }),
        ))
    }
}

impl PluginProcessor for GainPlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        for event in events.iter() {
            // Report fixture (wire v4): echo every input event into
            // the output-report backlog in arrival order — both
            // `EventKind`s reach `drain_output_reports` unchanged.
            self.pending_reports.push(event);
            if let EventKind::ParamValue(param) = event.kind()
                && param.param_id == ParamId(0)
            {
                // The latest event wins and applies to the whole
                // block — no per-offset ramp. Plain range [0.0, 2.0]
                // fits an f32 losslessly at the f64→f32 boundary the
                // mock needs; denormalize is the ParamInfo contract.
                #[expect(clippy::cast_possible_truncation)]
                {
                    self.set_gain_value(GAIN_PARAMS[0].denormalize(param.value) as f32);
                }
            }
        }
        self.blocks += 1;
        if let Some(marker) = Self::report_marker(self.blocks) {
            self.pending_reports.push(marker);
        }
        let (Some(input), Some(output)) = (inputs.first(), outputs.first_mut()) else {
            return ProcessResult::CONTINUE;
        };
        // Read the shared gain once — the cell is the cross-face
        // state, so the sample loop uses a plain `f32` copy.
        let gain = self.gain_value();
        for channel in 0..input.channels().min(output.channels()) {
            let (Some(src), Some(dst)) = (input.channel(channel), output.channel_mut(channel))
            else {
                continue;
            };
            for (input_sample, output_sample) in src.iter().zip(dst.iter_mut()) {
                *output_sample = *input_sample * gain;
            }
        }
        ProcessResult::CONTINUE
    }

    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.pending_reports);
    }
}

impl Plugin for GainPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        GAIN_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        GAIN_PARAMS
    }

    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        Ok(GAIN_PARAMS.iter().map(ParamInfoOwned::from).collect())
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        let mut bytes = Vec::with_capacity(STATE_MAGIC.len() + 4);
        bytes.extend_from_slice(STATE_MAGIC);
        bytes.extend_from_slice(&self.gain_value().to_le_bytes());
        Ok(bytes)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        let Some(gain_bytes) = state
            .strip_prefix(STATE_MAGIC.as_slice())
            .and_then(|rest| <[u8; 4]>::try_from(rest).ok())
        else {
            return Err(HostError::PluginFailed);
        };
        let gain = f32::from_le_bytes(gain_bytes);
        if !gain.is_finite() {
            return Err(HostError::PluginFailed);
        }
        self.set_gain_value(gain);
        Ok(())
    }

    fn state_capture_capability(&self) -> StateCaptureCapability {
        StateCaptureCapability::declared()
    }

    fn begin_state_capture(&mut self, _context: StateCaptureContext) -> Result<(), HostError> {
        Ok(())
    }

    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        let presented = context.token();
        let echoed = if self.wrong_capture_echo {
            StateCaptureToken::new(
                presented.generation(),
                presented.nonce().wrapping_add(1),
                presented.scope(),
                presented.expires_at_ticks(),
            )
        } else {
            presented
        };
        Ok(StateCaptureResponse {
            bytes: self.save_state()?,
            token: echoed,
        })
    }
}

struct GainFactory;

impl PluginFactory for GainFactory {
    fn descriptor(&self) -> PluginDescriptor {
        GAIN_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_core::ErasedPlugin> {
        erase(GainPlugin::new())
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        // Two `GainPlugin` instances sharing the `gain` cell — the
        // mock's only cross-domain state. `wrong_capture_echo` is
        // control-side fixture state; the audio instance's copy is
        // dormant (its capture hooks are never reached through the
        // audio face). `pending_reports`/`blocks` are audio-local and
        // start empty on both.
        let gain = Arc::new(Mutex::new(1.0));
        let wrong_capture_echo = std::env::var_os(GAIN_CAPTURE_WRONG_ECHO_ENV).is_some();
        Some(PluginInstanceFaces {
            control: Box::new(ControlFaceFromSendErased(erase_sendable(
                GainPlugin::sharing(gain.clone(), wrong_capture_echo),
            ))),
            audio: Box::new(AudioFaceFromErased(erase(GainPlugin::sharing(
                gain,
                wrong_capture_echo,
            )))),
        })
    }
}

const PANIC_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.panic",
    name: "Panic",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["test-fixture"],
};

/// Deterministic panic fixture: `init` panics so the E2E can verify
/// the panic → `Err(HostError::PluginFailed)` mapping and that the
/// child keeps serving commands afterwards.
struct PanicPlugin;

impl PluginProcessor for PanicPlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        _inputs: &[I],
        _outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        ProcessResult::CONTINUE
    }
}

impl Plugin for PanicPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        PANIC_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }

    fn init(&mut self) -> Result<(), HostError> {
        panic!("ruviform-plugin-l1-runner: PanicPlugin init (deterministic E2E fixture)");
    }
}

struct PanicFactory;

impl PluginFactory for PanicFactory {
    fn descriptor(&self) -> PluginDescriptor {
        // Env-gated fixture for the guarded `descriptor()` paths:
        // `Scan` and the `CreateInstance` factory lookup both catch
        // this → `Err(HostError::PluginFailed)` on the wire.
        assert!(
            std::env::var_os("RUVIFORM_PANIC_DESCRIPTOR").is_none(),
            "ruviform-plugin-l1-runner: PanicFactory::descriptor (deterministic E2E fixture)"
        );
        PANIC_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_core::ErasedPlugin> {
        // Env-gated fixture for the guarded `create()` path inside
        // `CreateInstance` — same `PluginFailed` normalization as a
        // hook panic; the registry entry is never inserted.
        assert!(
            std::env::var_os("RUVIFORM_PANIC_CREATE").is_none(),
            "ruviform-plugin-l1-runner: PanicFactory::create (deterministic E2E fixture)"
        );
        erase(PanicPlugin)
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        // Same env-gated panic as `create()` — the runner calls
        // `create_faces`, so the fixture gate must live here for the
        // `CreateInstance` `catch_unwind` to normalize it to
        // `Err(PluginFailed)`.
        assert!(
            std::env::var_os("RUVIFORM_PANIC_CREATE").is_none(),
            "ruviform-plugin-l1-runner: PanicFactory::create_faces (deterministic E2E fixture)"
        );
        // `PanicPlugin` is stateless — the control face's `init`
        // panic is the fixture; the audio face's `process` is a
        // `CONTINUE` no-op. No shared cell is needed.
        Some(PluginInstanceFaces {
            control: Box::new(ControlFaceFromSendErased(erase_sendable(PanicPlugin))),
            audio: Box::new(AudioFaceFromErased(erase(PanicPlugin))),
        })
    }
}

const UNDERWRITE_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.underwrite",
    name: "Underwrite",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["test-fixture"],
};

/// Under-write fixture: copies input to output but only for channel 0
/// after the first `process` call — the runner must re-zero the
/// staging buffer every block so unwritten channels come out as
/// silence, never as the previous block's leftovers.
struct UnderwritePlugin {
    processed: u32,
}

impl PluginProcessor for UnderwritePlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        self.processed += 1;
        // First call fills every channel (seeding stale content into
        // the runner's staging buffer); later calls under-write.
        let channels_to_write = if self.processed == 1 { usize::MAX } else { 1 };
        let (Some(input), Some(output)) = (inputs.first(), outputs.first_mut()) else {
            return ProcessResult::CONTINUE;
        };
        for channel in 0..input
            .channels()
            .min(output.channels())
            .min(channels_to_write)
        {
            let (Some(src), Some(dst)) = (input.channel(channel), output.channel_mut(channel))
            else {
                continue;
            };
            dst.copy_from_slice(src);
        }
        ProcessResult::CONTINUE
    }
}

impl Plugin for UnderwritePlugin {
    fn descriptor(&self) -> PluginDescriptor {
        UNDERWRITE_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }
}

struct UnderwriteFactory;

impl PluginFactory for UnderwriteFactory {
    fn descriptor(&self) -> PluginDescriptor {
        UNDERWRITE_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_core::ErasedPlugin> {
        erase(UnderwritePlugin { processed: 0 })
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        // `processed` is audio-local (only `process` reads/writes it)
        // — the control face needs no share of it, so the two faces
        // are independent instances.
        Some(PluginInstanceFaces {
            control: Box::new(ControlFaceFromSendErased(erase_sendable(
                UnderwritePlugin { processed: 0 },
            ))),
            audio: Box::new(AudioFaceFromErased(erase(UnderwritePlugin {
                processed: 0,
            }))),
        })
    }
}

const GUI_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.gui",
    name: "Gui",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["test-fixture"],
};

/// The wedge switch: `RUVIFORM_GUI_WEDGE` in the child env parks
/// `open_gui` forever — the wedged-hook fixture.
const GUI_WEDGE_ENV: &str = "RUVIFORM_GUI_WEDGE";

/// Test-only foreign-owner reconstruction input: a decimal host HWND
/// supplied by the rf#1727 contrast lane. This is deliberately not a
/// wire parent hint — the production `OpenGui` path refuses nonzero
/// floating owners before this hook ever runs.
#[cfg(windows)]
const TEST_FOREIGN_OWNER_ENV: &str = "RUVIFORM_TEST_FOREIGN_OWNER_HWND";

/// Applies the rf#1727 fixture's explicit foreign-owner reconstruction
/// to the runner-local container. `parent.payload()` is that container:
/// the plugin never receives the host HWND through the wire. The lane
/// verifies the topology by independent readback; a malformed or zero
/// value is simply absent evidence, never a fallback owner.
#[cfg(windows)]
fn apply_test_foreign_owner(parent: ParentLease) {
    if std::env::var_os(GUI_WEDGE_ENV).is_none() {
        return;
    }
    let Some(owner) = std::env::var(TEST_FOREIGN_OWNER_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|owner| *owner != 0)
        .and_then(|owner| isize::try_from(owner).ok())
    else {
        return;
    };
    // SAFETY: this fixture hook runs on the UI thread while `parent`'s
    // payload is the live runner-local container. The numeric owner is
    // opaque test input; Windows validates it. `GWLP_HWNDPARENT` on an
    // overlapped window is exactly the dangerous owner slot under test.
    #[expect(unsafe_code)]
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
            parent.payload() as windows_sys::Win32::Foundation::HWND,
            windows_sys::Win32::UI::WindowsAndMessaging::GWLP_HWNDPARENT,
            owner,
        );
    }
}

/// Window-independent GUI fixture (wire v6): the hooks mirror the
/// VST3 adapter's vocabulary — `open_gui` mints a `GuiHandle` token
/// and remembers it as the logical surface (`view`), the other GUI
/// hooks require it (`view.is_none()` → `Err(Unsupported)`), and a
/// second `open_gui` is the defined decline `Err(PluginFailed)` —
/// the "one live surface per instance" rule lives in the hook
/// contract, never in a runner gate. No window is ever created:
/// what the E2E pins is the marshal/reply round-trip and the reply
/// vocabulary, not the HWND — that stays with the Windows lane.
struct GuiPlugin {
    /// The logical surface token — `Some` while a surface is open.
    view: Option<GuiHandle>,
    /// `GuiHandle` mint sequence — 1, 2, … per accepted open.
    gui_seq: u32,
    /// Opt-in close fault from the fixture's private state blob. The
    /// unarmed fixture still declines `SaveState`/`RestoreState` as before.
    close_fault: Option<u8>,
    close_attempts: u8,
}

impl GuiPlugin {
    fn new() -> Self {
        Self {
            view: None,
            gui_seq: 0,
            close_fault: None,
            close_attempts: 0,
        }
    }
}

impl PluginProcessor for GuiPlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        _inputs: &[I],
        _outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        ProcessResult::CONTINUE
    }
}

impl Plugin for GuiPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        GUI_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }

    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        #[cfg(windows)]
        apply_test_foreign_owner(parent);
        #[cfg(not(windows))]
        let _ = parent;
        if std::env::var_os(GUI_WEDGE_ENV).is_some() {
            // Wedged hook — parks forever inside `open_gui`; the
            // marshal reply never arrives. rf#1316 keeps the command
            // loop serving other commands and `BlockIn`; the parent's
            // `command_timeout` → kill is still what converges the
            // wedged hook itself (the E2E kills the child itself).
            loop {
                std::thread::park();
            }
        }
        if self.view.is_some() {
            // One live surface per instance — the adapter contract's
            // decline (the VST3 `view.is_some()` → `PluginFailed`
            // precedent).
            return Err(HostError::PluginFailed);
        }
        self.gui_seq = self.gui_seq.wrapping_add(1);
        let gui = GuiHandle::new(self.gui_seq);
        self.view = Some(gui);
        Ok(gui)
    }

    // Test fixture state, not a product plugin setting. RFC + mode
    // (1 = fail first, 2 = fail always, 3 = wedge) + close-attempt count.
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        let [b'R', b'F', b'C', mode @ 1..=3, attempts] = state else {
            return Err(HostError::Unsupported);
        };
        self.close_fault = Some(*mode);
        self.close_attempts = *attempts;
        Ok(())
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.close_fault
            .map(|mode| vec![b'R', b'F', b'C', mode, self.close_attempts])
            .ok_or(HostError::Unsupported)
    }

    fn close_gui(&mut self) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        if let Some(mode) = self.close_fault {
            self.close_attempts = self.close_attempts.saturating_add(1);
            // Optional cross-process evidence; raw-wire tests observe
            // the attempt even if retirement drops the control face.
            if let Some(path) = std::env::var_os("RUVIFORM_GUI_CLOSE_LOG") {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(|_| HostError::PluginFailed)?;
                writeln!(file, "close").map_err(|_| HostError::PluginFailed)?;
            }
            if mode == 3 {
                loop {
                    std::thread::park();
                }
            }
            if mode == 2 || (mode == 1 && self.close_attempts == 1) {
                return Err(HostError::PluginFailed);
            }
        }
        self.view = None;
        Ok(())
    }

    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        // Test-only finite editor occupancy: only the distinguished
        // width blocks; the sibling's normal resize remains ungated.
        if (320.5..321.5).contains(&size.width)
            && let Some(dir) = std::env::var_os("RUVIFORM_GUI_RESIZE_GATE_DIR").map(PathBuf::from)
        {
            std::fs::write(dir.join("armed"), b"gui.resize\n")
                .map_err(|_| HostError::PluginFailed)?;
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while !dir.join("go").exists() {
                if std::time::Instant::now() >= deadline {
                    return Err(HostError::PluginFailed);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(())
    }

    fn set_gui_visibility(&mut self, _visible: bool) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        Ok(())
    }

    fn set_gui_focus(&mut self, _focused: bool) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        Ok(())
    }

    fn send_gui_key(&mut self, _event: GuiKeyEvent) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        Ok(())
    }

    fn set_gui_focus_target(&mut self, _target: GuiFocusTarget) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        Ok(())
    }

    fn set_gui_popup(&mut self, _kind: GuiPopupKind, _open: bool) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        Ok(())
    }
}

struct GuiFactory;

impl PluginFactory for GuiFactory {
    fn descriptor(&self) -> PluginDescriptor {
        GUI_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_core::ErasedPlugin> {
        erase(GuiPlugin::new())
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        // `view`/`gui_seq` are control-local — every GUI hook runs on
        // the control face (the UI thread), and the audio face's
        // `process` is a `CONTINUE` no-op that never touches them, so
        // the two faces are independent instances.
        Some(PluginInstanceFaces {
            control: Box::new(ControlFaceFromSendErased(erase_sendable(GuiPlugin::new()))),
            audio: Box::new(AudioFaceFromErased(erase(GuiPlugin::new()))),
        })
    }
}

// ---------------------------------------------------------------------------
// Lifecycle-teardown fixture (rf#1316 round 2)
// ---------------------------------------------------------------------------

const LIFECYCLE_ID: &str = "dev.ruviform.mock.lifecycle";

const LIFECYCLE_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: LIFECYCLE_ID,
    name: "Lifecycle",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["test-fixture"],
};

/// `RUVIFORM_LIFECYCLE_LOG` — append-target file every hook tag lands
/// in, so the E2E reads the teardown descent order across the process
/// boundary. Absent → recording disabled.
const LIFECYCLE_LOG_ENV: &str = "RUVIFORM_LIFECYCLE_LOG";
/// `RUVIFORM_LIFECYCLE_GATE_DIR` — directory the gated control hooks
/// rendezvous through (rf#1316 round 6). Each gated hook appends its
/// tag to `<dir>/armed` — the E2E's "this hook is genuinely in flight"
/// signal — then blocks until `<dir>/go` exists. The E2E polls
/// `armed` for the tag it needs in flight and creates `go` to release
/// it: a deterministic barrier that replaces the fixed-ms sleeps,
/// which made the deferred/held interleavings probabilistic rather
/// than structural. Absent → hooks run straight through.
const LIFECYCLE_GATE_DIR_ENV: &str = "RUVIFORM_LIFECYCLE_GATE_DIR";
/// `RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL` — presence makes
/// `prepare_audio` arm the processor then decline: the mid-`Activate`
/// failure that leaves the processor held until the audio face's
/// `Drop` hands it back (rf#1316 round 4).
const LIFECYCLE_PREPARE_AUDIO_FAIL_ENV: &str = "RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL";
/// `RUVIFORM_LIFECYCLE_DROP_PANIC` — presence makes the control face's
/// `Drop` panic: the UI-thread death-by-panic fixture (rf#1316 round
/// 7). The panic unwinds through `retire_control` on the pump thread —
/// outside every per-hook `guarded` — so only the pump's panic
/// boundary can report it as `UiDied`.
const LIFECYCLE_DROP_PANIC_ENV: &str = "RUVIFORM_LIFECYCLE_DROP_PANIC";
/// `RUVIFORM_LIFECYCLE_UI_QUIT` — presence makes `restore_state` post
/// `WM_QUIT` to its own (UI) thread queue after logging: the
/// abnormal-pump-exit fixture (rf#1316 round 7) — `GetMessageW`
/// returns 0 with no `Shutdown` request, the other `UiDied` trigger.
/// Windows-only: the marshal seam it kills exists only there.
#[cfg(windows)]
const LIFECYCLE_UI_QUIT_ENV: &str = "RUVIFORM_LIFECYCLE_UI_QUIT";

/// Serializes `LifecycleProbe::log` appends — the control face drops on
/// the UI thread while the audio face drops on the command thread, so
/// without a lock their final `Drop` tags can interleave mid-line.
static LIFECYCLE_LOG_LOCK: Mutex<()> = Mutex::new(());

/// Shared probe the two faces record through — the log path, the
/// gated-hook barrier directory, the mid-`Activate` failure switch and
/// the processor hand-off flag, read once from the child environment
/// at `create_faces`.
struct LifecycleProbe {
    log: Option<PathBuf>,
    /// `RUVIFORM_LIFECYCLE_GATE_DIR` — the gated-hook rendezvous
    /// directory (rf#1316 round 6).
    gate_dir: Option<PathBuf>,
    /// `RUVIFORM_LIFECYCLE_PREPARE_AUDIO_FAIL` — `prepare_audio` arms
    /// the processor then declines (rf#1316 round 4).
    prepare_audio_fail: bool,
    /// `RUVIFORM_LIFECYCLE_DROP_PANIC` — the control face's `Drop`
    /// panics (rf#1316 round 7 UI-death fixture).
    drop_panic: bool,
    /// `RUVIFORM_LIFECYCLE_UI_QUIT` — `restore_state` posts `WM_QUIT`
    /// on the UI thread (rf#1316 round 7 abnormal-exit fixture).
    #[cfg(windows)]
    ui_quit: bool,
    /// The audio→control processor hand-off — set when the audio face
    /// returns a still-armed processor into the shared cell (its
    /// `Drop`, the mid-`Activate` fallback). The control face's `Drop`
    /// collects it: still `entry_active` with the cell empty is the
    /// leak signature (rf#1316 round 4).
    processor_returned: AtomicBool,
    /// Optional adversarial state fixture: independent cells let a
    /// process hook midway through save/restore produce a torn state
    /// without introducing an unsafe Rust shared-memory race.
    race_cells: Option<[AtomicU64; 8]>,
}

impl LifecycleProbe {
    fn from_env() -> Self {
        Self {
            log: std::env::var_os(LIFECYCLE_LOG_ENV).map(PathBuf::from),
            gate_dir: std::env::var_os(LIFECYCLE_GATE_DIR_ENV).map(PathBuf::from),
            prepare_audio_fail: std::env::var_os(LIFECYCLE_PREPARE_AUDIO_FAIL_ENV).is_some(),
            drop_panic: std::env::var_os(LIFECYCLE_DROP_PANIC_ENV).is_some(),
            #[cfg(windows)]
            ui_quit: std::env::var_os(LIFECYCLE_UI_QUIT_ENV).is_some(),
            processor_returned: AtomicBool::new(false),
            race_cells: std::env::var_os("RUVIFORM_LIFECYCLE_STATE_RACE")
                .is_some()
                .then(|| std::array::from_fn(|_| AtomicU64::new(0))),
        }
    }

    /// Appends one hook tag — open-append-write-close per line so the
    /// UI-thread (control) and command-thread (audio) writers never
    /// share a handle and every line is durable the moment it lands.
    /// `LOG_LOCK` serializes the open/write/close so two faces dropping
    /// concurrently cannot interleave a line.
    fn log(&self, tag: &str) {
        let Some(path) = &self.log else {
            return;
        };
        let _guard = LIFECYCLE_LOG_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{tag}");
        }
    }

    /// The in-flight barrier for the marshaled control hooks. With
    /// `RUVIFORM_LIFECYCLE_GATE_DIR` set, appends `tag` to
    /// `<dir>/armed` — telling the E2E this hook is genuinely in
    /// flight — then blocks until `<dir>/go` exists. The E2E polls
    /// `armed` for the tag it needs blocked, queues the commands that
    /// must land mid-transaction, then creates `go`: a rendezvous the
    /// child and test meet deterministically, with no fixed-ms sleep
    /// deciding whether the interleaving under test actually happened
    /// (rf#1316 round 6). With no gate dir the hook runs straight
    /// through.
    fn pause(&self, tag: &str) {
        let Some(dir) = &self.gate_dir else {
            return;
        };
        if let Ok(mut armed) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("armed"))
        {
            let _ = writeln!(armed, "{tag}");
        }
        while !dir.join("go").exists() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// The armed audio processor — `prepare_audio` mints it,
/// `deactivate_audio` releases it. Its `Drop` logs the release so the
/// E2E can prove the processor is freed before the instance's control
/// face finishes tearing down.
struct ProcessorToken {
    probe: Arc<LifecycleProbe>,
}

impl Drop for ProcessorToken {
    fn drop(&mut self) {
        self.probe.log("a.processor.release");
    }
}

/// The control face — owns the plugin-entry activation state. Every
/// lifecycle hook logs its tag; `prepare_control`/`deactivate_control`/
/// `restore_state` additionally pass the gated-hook barrier so the E2E
/// can hold the marshal genuinely in flight (rf#1316 round 6).
struct LifecycleControl {
    probe: Arc<LifecycleProbe>,
    /// `prepare_control` set / `deactivate_control` cleared — `Drop`
    /// logs `c.drop_active` when still set, the signature of a control
    /// half torn down without its deactivation.
    entry_active: bool,
    /// `enumerate_parameters` invocations seen. Call #1 is
    /// `Initialize`'s post-attach scan — it must never gate or every
    /// lifecycle E2E would deadlock at `Initialize`; only call #2+
    /// (`ReenumerateParameters`, the sole re-enumeration wire path)
    /// passes the gated-hook barrier (rf#1316 round 8).
    enumerate_calls: usize,
}

impl ErasedControlPlugin for LifecycleControl {
    fn descriptor(&self) -> PluginDescriptor {
        LIFECYCLE_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }

    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        // Call #1 rides `Initialize`'s post-attach scan and must run
        // ungated; call #2+ is `ReenumerateParameters` — the only
        // wire path that re-enumerates — and passes the same
        // gated-hook barrier as the lifecycle hooks so the E2E can
        // hold the publish genuinely in flight (rf#1316 round 8).
        self.enumerate_calls += 1;
        if self.enumerate_calls > 1 {
            self.probe.pause("c.enumerate_parameters");
            self.probe.log("c.enumerate_parameters");
        }
        Ok(Vec::new())
    }

    fn buses(&self) -> Option<&[BusDescriptor]> {
        None
    }

    fn init(&mut self) -> Result<(), HostError> {
        self.probe.log("c.init");
        Ok(())
    }

    fn prepare_control(&mut self, _config: &ProcessConfig) -> Result<(), PrepareError> {
        self.probe.pause("c.prepare_control");
        self.probe.log("c.prepare_control");
        self.entry_active = true;
        Ok(())
    }

    fn deactivate_control(&mut self) -> Result<(), HostError> {
        self.probe.pause("c.deactivate_control");
        self.probe.log("c.deactivate_control");
        self.entry_active = false;
        Ok(())
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        let Some(cells) = &self.probe.race_cells else {
            return Ok(Vec::new());
        };
        let mut bytes = Vec::with_capacity(64);
        for (i, cell) in cells.iter().enumerate() {
            if i == 4 {
                self.probe.pause("c.save_state.midpoint");
            }
            bytes.extend_from_slice(&cell.load(Ordering::SeqCst).to_le_bytes());
        }
        Ok(bytes)
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        if let Some(cells) = &self.probe.race_cells {
            if state.len() != 64 {
                return Err(HostError::PluginFailed);
            }
            for (i, (cell, bytes)) in cells.iter().zip(state.as_chunks::<8>().0).enumerate() {
                if i == 4 {
                    self.probe.pause("c.restore_state.midpoint");
                }
                cell.store(u64::from_le_bytes(*bytes), Ordering::SeqCst);
            }
            return Ok(());
        }
        // A non-lifecycle control op the E2E pipelines ahead of
        // `Activate`: it marshals like any other verb but commits no
        // lifecycle transition, so its `ControlReply` is exactly the
        // op the deferred destroy must not mistake for the transaction
        // it waits on. `pause` gates it so the E2E can hold it in
        // flight deterministically (rf#1316 rounds 3/6).
        self.probe.pause("c.restore_state");
        self.probe.log("c.restore_state");
        // rf#1316 round 7 abnormal-exit fixture: posting `WM_QUIT` to
        // this thread's own queue makes the pump's next `GetMessageW`
        // return 0 with no `Shutdown` request — the `UiDied` trigger
        // that is not a panic.
        #[cfg(windows)]
        if self.probe.ui_quit {
            // SAFETY: `PostQuitMessage` takes a plain exit code and
            // posts `WM_QUIT` to the calling thread's queue — the UI
            // thread this hook is running on. No pointers, no
            // preconditions beyond a live thread, which the marshal
            // guarantees.
            #[expect(unsafe_code)]
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
            }
        }
        Ok(())
    }

    fn state_capture_capability(&self) -> StateCaptureCapability {
        StateCaptureCapability::unsupported()
    }

    fn begin_state_capture(&mut self, _context: StateCaptureContext) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    fn capture_state_with_agreement(
        &mut self,
        _context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        Err(HostError::Unsupported)
    }

    fn open_gui(&mut self, _parent: ParentLease) -> Result<GuiHandle, HostError> {
        Err(HostError::Unsupported)
    }

    fn close_gui(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    fn set_gui_size(&mut self, _size: GuiSize) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    fn set_gui_visibility(&mut self, _visible: bool) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    fn set_gui_parent(&mut self, _parent: ParentLease) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    fn set_gui_focus(&mut self, _focused: bool) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    fn send_gui_key(&mut self, _event: GuiKeyEvent) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }
}

impl Drop for LifecycleControl {
    fn drop(&mut self) {
        // `c.drop_active` is the leak signature: the face dropped while
        // its plugin-entry activation was still live — `deactivate_control`
        // never ran for it. rf#1316 round 4: an active drop can still
        // descend honestly *if* the audio face already handed its
        // processor back into the shared cell — the control face
        // collects it and deactivates (`c.deactivate_fallback`). An
        // active drop with the cell still empty means the runner
        // retired this face before the audio teardown completed, so the
        // processor leaks.
        let tag = if self.entry_active {
            if self.probe.processor_returned.swap(false, Ordering::SeqCst) {
                "c.deactivate_fallback"
            } else {
                "c.drop_active"
            }
        } else {
            "c.drop"
        };
        self.probe.log(tag);
        // rf#1316 round 7 panic-death fixture: `Drop` runs inside
        // `retire_control` on the UI thread — outside every per-hook
        // `guarded` — so this panic unwinds the pump and only the
        // panic boundary can report it as `UiDied`.
        assert!(
            !self.probe.drop_panic,
            "lifecycle fixture: control-face Drop panic (rf#1316)"
        );
    }
}

/// The audio face — owns the processor token. `prepare_audio` arms it,
/// `deactivate_audio` releases it; `Drop` hands a still-armed processor
/// back into the shared cell before the face is gone (rf#1316 round 4).
struct LifecycleAudio {
    probe: Arc<LifecycleProbe>,
    processor: Option<ProcessorToken>,
}

impl ErasedAudioPlugin for LifecycleAudio {
    fn prepare_audio(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.probe.log("a.prepare_audio");
        self.processor = Some(ProcessorToken {
            probe: self.probe.clone(),
        });
        // rf#1316 round 4: the mid-`Activate` failure — arm the
        // processor then decline, leaving it held until the audio
        // face's `Drop` hands it back. This is the path that exposes
        // whether the runner completes the audio teardown before the
        // control retirement.
        if self.probe.prepare_audio_fail {
            return Err(PrepareError::ActivationFailed);
        }
        Ok(())
    }

    fn process_host(
        &mut self,
        _inputs: &[HostInput<'_>],
        _outputs: &mut [HostOutput<'_>],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult {
        if let Some(cells) = &self.probe.race_cells {
            for cell in cells {
                cell.fetch_add(1, Ordering::SeqCst);
            }
        }
        ProcessResult::CONTINUE
    }

    fn start_processing(&mut self) -> Result<(), HostError> {
        self.probe.log("a.start_processing");
        Ok(())
    }

    fn stop_processing(&mut self) -> Result<(), HostError> {
        self.probe.log("a.stop_processing");
        Ok(())
    }

    fn deactivate_audio(&mut self) -> Result<(), HostError> {
        self.probe.log("a.deactivate_audio");
        // `None` drops the token → `a.processor.release` logs the
        // release before the instance's control face finishes.
        self.processor = None;
        Ok(())
    }
}

impl Drop for LifecycleAudio {
    fn drop(&mut self) {
        // rf#1316 round 4: the audio face's teardown/hand-back. A
        // still-armed processor is returned into the shared cell the
        // control face's `Drop` collects — this completion is what the
        // runner must order before the control retirement reaches the
        // UI thread. The runner drops this `Box` synchronously before
        // queueing `RetireControl`, so `a.handoff`/`a.drop` precede the
        // control face's retirement by construction (rf#1316 round 6 —
        // no sleep needed to prove a structural ordering).
        if let Some(processor) = self.processor.take() {
            self.probe.processor_returned.store(true, Ordering::SeqCst);
            self.probe.log("a.handoff");
            drop(processor);
        }
        self.probe.log("a.drop");
        assert!(
            std::env::var_os("RUVIFORM_LIFECYCLE_AUDIO_DROP_PANIC").is_none(),
            "lifecycle fixture: audio-face Drop panic"
        );
    }
}

/// The factory — `create_faces` is the only path the audio runner
/// drives, so `create` is unreachable here and panics loudly rather
/// than silently half-serve a split it cannot express.
struct LifecycleFactory;

impl PluginFactory for LifecycleFactory {
    fn descriptor(&self) -> PluginDescriptor {
        LIFECYCLE_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_core::ErasedPlugin> {
        panic!("LifecycleFactory is create_faces-only (rf#1316 fixture)")
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        // The two faces implement `ErasedControlPlugin`/`ErasedAudioPlugin`
        // *directly* — the `…FromSendErased` adapters leave
        // `prepare_control`/`deactivate_control` as no-op defaults, which
        // would hide exactly the control-half activation this fixture
        // exists to observe. Both faces share the probe `Arc` for
        // logging; the control face additionally owns `entry_active`,
        // the audio face owns the processor token.
        let probe = Arc::new(LifecycleProbe::from_env());
        Some(PluginInstanceFaces {
            control: Box::new(LifecycleControl {
                probe: probe.clone(),
                entry_active: false,
                enumerate_calls: 0,
            }),
            audio: Box::new(LifecycleAudio {
                probe,
                processor: None,
            }),
        })
    }
}
