//! The `test_stateful` CLAP fixture — the suite's real-state plugin
//! (Issue #630 `test_stateful` slice).
//!
//! `test_stateful` carries the same port shape, parameter contract
//! and DSP law as `test_gain` (`out[c][n] = in[c][n] * gain(n)`),
//! but adds the `clap.ext.state` extension so the production host
//! bridge's `save_state`/`restore_state` verbs exercise a **real**
//! plugin-defined byte stream instead of the stateless fixtures'
//! `Unsupported` decline.
//!
//! ## State law
//!
//! The persistent state is the gain parameter's plain value, held in
//! the shared [`ParamMirror`] (an atomic `f64` cell) — the same cell
//! the `params` extension reports and each `process` block syncs
//! through. `clap.ext.state` `save` serializes it as one
//! plugin-defined byte stream:
//!
//! ```text
//! [u32 LE magic "RFST"][u32 LE version = 1][f64 LE plain gain]
//! ```
//!
//! — 16 bytes, no adapter framing (CLAP state is a single stream,
//! unlike the VST3 component/controller pair). `load` accepts exactly
//! that length: wrong length, magic, version or a non-finite value
//! is a defined `PluginError` rejection; a finite out-of-range value
//! clamps to the `ParamInfo` plain range, matching
//! `text_to_value`'s law. A `load` that changes the mirrored value
//! requests `clap_host_params.rescan(CLAP_PARAM_RESCAN_VALUES)` —
//! the CLAP-required announcement for parameter changes made outside
//! param events (the main thread stores the host handle for exactly
//! this call).
//!
//! Unlike `test_gain` — whose activation deterministically resets
//! the parameter to its default — `test_stateful`'s activation
//! **preserves** the mirror: a restored (or `load`-written) gain
//! survives `activate`, which is what makes save → mutate → restore
//! → save meaningful across host re-activation.
//!
//! State verbs run on the CLAP main thread and are non-RT: they may
//! allocate and do bounded I/O through the host-provided streams.
//! The RT `process` path is untouched — it still performs only the
//! three atomic mirror ops per block and never allocates.

use core::fmt::Write as _;
use std::ffi::{CStr, CString};
use std::io::{Read, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use clack_common::events::io::{InputEvents, OutputEvents};
use clack_common::plugin::features;
use clack_common::stream::{InputStream, OutputStream};
use clack_common::utils::{ClapId, Cookie};
use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfo, AudioPortInfoWriter, AudioPortType, PluginAudioPorts,
    PluginAudioPortsImpl,
};
use clack_extensions::params::{
    HostParams, ParamDisplayWriter, ParamInfoFlags, ParamInfoWriter, ParamRescanFlags,
    PluginAudioProcessorParams, PluginMainThreadParams, PluginParams,
};
use clack_extensions::preset_discovery::prelude::{
    HostPresetLoad, Location, PluginPresetLoad, PluginPresetLoadImpl,
};
use clack_extensions::state::{HostState, PluginState, PluginStateImpl};
use clack_extensions::tail::{PluginTail, PluginTailImpl, TailLength};
use clack_plugin::extensions::PluginExtensions;
use clack_plugin::extensions::prelude::{
    Extension, ExtensionImplementation, PluginExtensionSide, PluginWrapper, RawExtension,
    RawExtensionImplementation, clap_plugin,
};
use clack_plugin::host::{HostAudioProcessorHandle, HostMainThreadHandle, HostSharedHandle};
use clack_plugin::plugin::{
    Plugin, PluginAudioProcessor, PluginDescriptor, PluginError, PluginMainThread, PluginShared,
};
use clack_plugin::process::{
    Audio, Events, PluginAudioConfiguration, Process, ProcessStatus as ClapProcessStatus,
};
#[cfg(windows)]
use windows_sys::Win32::System::Com::CoGetApartmentType;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

use ruviform_plugin_core::{
    EventKind, LifecycleEvent, PluginProcessor, ProcessConfig, ProcessContext,
};

use crate::block::{self, AtomicLifecycle, BlockScratch, BlockViews, ParamMirror};
use crate::gain::{GAIN_PARAM, TestGainProcessor};
use crate::preset::preset_by_load_key;

// ---------------------------------------------------------------------------
// State blob codec
// ---------------------------------------------------------------------------

/// The state blob's magic — `"RFST"` little-endian, identifying the
/// fixture's state format to `load`'s validator.
const STATE_MAGIC: u32 = u32::from_le_bytes(*b"RFST");

/// The blob's current format version — `2` appends a `u32` checksum
/// over the core fields to the v1 layout.
const STATE_VERSION: u32 = 2;

/// The legacy format version — the original 16-byte
/// `[magic][version][f64]` layout with no checksum field.
const STATE_VERSION_V1: u32 = 1;

/// The shared core: magic + version + one `f64` — the field span the
/// v2 checksum covers and the exact length of a legacy v1 blob.
const STATE_CORE_LEN: usize = 16;

/// The state blob's current exact length: the 16-byte core plus the
/// `u32` checksum.
pub(crate) const STATE_BLOB_LEN: usize = 20;

/// FNV-1a-32 over the blob's core fields — the deterministic
/// integrity tag that lets `load` tell a corrupt payload (rejection)
/// from an older-format one (migration). Same algorithm the VST3
/// twin's `state_checksum` runs so saved blobs are interchangeable.
fn state_checksum(core: &[u8]) -> u32 {
    const FNV_OFFSET: u32 = 0x811C_9DC5;
    const FNV_PRIME: u32 = 0x0100_0193;
    let mut hash = FNV_OFFSET;
    for &byte in core {
        hash = (hash ^ u32::from(byte)).wrapping_mul(FNV_PRIME);
    }
    hash
}

/// Serializes the plain gain into the fixture's 20-byte v2 state
/// blob — deterministic and byte-exact for a given value.
pub(crate) fn encode_state_blob(plain: f64) -> [u8; STATE_BLOB_LEN] {
    let mut blob = [0u8; STATE_BLOB_LEN];
    blob[0..4].copy_from_slice(&STATE_MAGIC.to_le_bytes());
    blob[4..8].copy_from_slice(&STATE_VERSION.to_le_bytes());
    blob[8..16].copy_from_slice(&plain.to_le_bytes());
    let checksum = state_checksum(&blob[0..16]);
    blob[16..20].copy_from_slice(&checksum.to_le_bytes());
    blob
}

/// Serializes `plain` into the legacy 16-byte v1 blob — the payload a
/// pre-checksum fixture saved. Exists so tests can hand `load` a real
/// older-format payload and observe the migration path.
#[cfg(test)]
fn encode_state_blob_v1(plain: f64) -> [u8; STATE_CORE_LEN] {
    let mut blob = [0u8; STATE_CORE_LEN];
    blob[0..4].copy_from_slice(&STATE_MAGIC.to_le_bytes());
    blob[4..8].copy_from_slice(&STATE_VERSION_V1.to_le_bytes());
    blob[8..16].copy_from_slice(&plain.to_le_bytes());
    blob
}

/// How an accepted blob related to the current format — the restore
/// path's provenance report, mirroring the VST3 twin's
/// `StateProvenance`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StateProvenance {
    /// A current-version blob with a valid checksum.
    Canonical,
    /// A legacy v1 blob — accepted; the next save re-serializes the
    /// migrated value in the v2 layout.
    Migrated,
    /// A v2 core with a valid checksum followed by unknown extension
    /// bytes — accepted with the tail dropped (forward-compat
    /// degrade); the next save re-serializes the canonical layout.
    Degraded,
}

/// Why a blob was rejected — one defined outcome per violation, all
/// of which `load` maps to `PluginError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StateRejection {
    /// Bad magic, a length no known layout admits, or a non-finite
    /// `f64` payload.
    Malformed,
    /// A version this build does not know — including newer formats
    /// the fixture cannot interpret.
    UnsupportedVersion,
    /// A v2 blob whose stored checksum does not cover its core —
    /// corruption, not an unknown format.
    ChecksumMismatch,
}

/// A decoded blob: the plain-domain value plus its provenance.
#[derive(Clone, Copy, Debug, PartialEq)]
struct DecodedState {
    /// The decoded `f64` payload, before domain clamping.
    value: f64,
    /// How the blob related to the current format.
    provenance: StateProvenance,
}

/// Decodes a blob with full provenance — the restore contract shared
/// with the VST3 twin: canonical acceptance, v1 migration,
/// forward-compat degrade, and typed rejections.
fn inspect_state_blob(blob: &[u8]) -> Result<DecodedState, StateRejection> {
    if blob.len() < 8 {
        return Err(StateRejection::Malformed);
    }
    if u32::from_le_bytes(
        blob[0..4]
            .try_into()
            .map_err(|_| StateRejection::Malformed)?,
    ) != STATE_MAGIC
    {
        return Err(StateRejection::Malformed);
    }
    let version = u32::from_le_bytes(
        blob[4..8]
            .try_into()
            .map_err(|_| StateRejection::Malformed)?,
    );
    match version {
        STATE_VERSION_V1 => {
            if blob.len() != STATE_CORE_LEN {
                return Err(StateRejection::Malformed);
            }
            let value = f64::from_le_bytes(
                blob[8..16]
                    .try_into()
                    .map_err(|_| StateRejection::Malformed)?,
            );
            if !value.is_finite() {
                return Err(StateRejection::Malformed);
            }
            Ok(DecodedState {
                value,
                provenance: StateProvenance::Migrated,
            })
        }
        STATE_VERSION => {
            if blob.len() < STATE_BLOB_LEN {
                return Err(StateRejection::Malformed);
            }
            let stored = u32::from_le_bytes(
                blob[16..20]
                    .try_into()
                    .map_err(|_| StateRejection::Malformed)?,
            );
            if stored != state_checksum(&blob[0..16]) {
                return Err(StateRejection::ChecksumMismatch);
            }
            let value = f64::from_le_bytes(
                blob[8..16]
                    .try_into()
                    .map_err(|_| StateRejection::Malformed)?,
            );
            if !value.is_finite() {
                return Err(StateRejection::Malformed);
            }
            Ok(DecodedState {
                value,
                provenance: if blob.len() == STATE_BLOB_LEN {
                    StateProvenance::Canonical
                } else {
                    StateProvenance::Degraded
                },
            })
        }
        _ => Err(StateRejection::UnsupportedVersion),
    }
}

/// Decodes and validates a state blob — `None` on any rejection
/// [`inspect_state_blob`] reports (malformed, unsupported version, or
/// checksum mismatch). Canonical, migrated, and degraded inputs all
/// decode. Finite out-of-range values clamp to the parameter's plain
/// range, the same law `text_to_value` applies. Test-side codec
/// surface — `load` calls `inspect_state_blob` directly.
#[cfg(test)]
fn decode_state_blob(blob: &[u8]) -> Option<f64> {
    inspect_state_blob(blob).ok().map(|decoded| {
        decoded
            .value
            .clamp(GAIN_PARAM.min_value, GAIN_PARAM.max_value)
    })
}

// ---------------------------------------------------------------------------
// Instance state
// ---------------------------------------------------------------------------

/// Plugin-wide, thread-safe state (`[thread-safe]` in the CLAP model):
/// the shared lifecycle machine and the gain parameter mirror — the
/// mirror doubles as the persisted state cell.
pub(crate) struct TestStatefulShared {
    // Only the isolated #1379 integration child opts in. The observation is
    // a regular dirty notice; no private wire opcode or audio-side logging.
    probe_owner: Option<std::thread::ThreadId>,
    /// Strict owner oracle only for the explicit state-barrier fixture.
    #[cfg(any(windows, target_os = "linux"))]
    state_gate_owner: Option<std::thread::ThreadId>,
    queued_again: AtomicBool,
    /// The neutral lifecycle state machine, shared across threads.
    lifecycle: AtomicLifecycle,
    /// The gain parameter's current plain value, mirrored for the
    /// main-thread `params`/`state` extensions and synced through
    /// each `process` block.
    gain_mirror: ParamMirror,
    /// The capture seam's last acknowledgement — main-thread only by
    /// the CLAP extension contract, so the lock never contends and
    /// never blocks the RT path.
    capture_ack: Mutex<Option<RvfCaptureAck>>,
    /// Instance-scoped wrong-echo control, armed only by a successful
    /// state restore of [`WRONG_ECHO_ARMING_GAIN`]. It is independent
    /// of the acknowledgement table and never blocks the RT path.
    wrong_echo_armed: AtomicBool,
}

impl PluginShared<'_> for TestStatefulShared {}

impl TestStatefulShared {
    /// The `plugin.init` hook's fallible core: Created → Initialize
    /// is unconditional; the mirror starts at the parameter default.
    ///
    /// **RT contract:** non-RT only — runs at instance creation.
    ///
    /// # Errors
    ///
    /// `PluginError::Message` — the lifecycle machine rejected
    /// `Initialize` (a re-init host protocol violation).
    fn initialize() -> Result<Self, PluginError> {
        let shared = Self {
            probe_owner: None,
            #[cfg(any(windows, target_os = "linux"))]
            state_gate_owner: None,
            queued_again: AtomicBool::new(false),
            lifecycle: AtomicLifecycle::new(),
            gain_mirror: ParamMirror::new(GAIN_PARAM.default_value),
            capture_ack: Mutex::new(None),
            wrong_echo_armed: AtomicBool::new(false),
        };
        shared
            .lifecycle
            .transition(LifecycleEvent::Initialize)
            .map_err(|_| PluginError::Message("init outside Created state"))?;
        Ok(shared)
    }

    /// The `plugin.destroy` transition — invoked from [`Drop`].
    fn destroy(&self) {
        let _ = self.lifecycle.transition(LifecycleEvent::Destroy);
    }
}

impl Drop for TestStatefulShared {
    fn drop(&mut self) {
        self.destroy();
    }
}

/// The plugin's main-thread object (`[main-thread]`): audio-port,
/// parameter metadata and the `clap.ext.state` surface live here.
pub(crate) struct TestStatefulMainThread<'a> {
    shared: &'a TestStatefulShared,
    /// The host handle `state.load` needs to request a params rescan
    /// when a restored blob changes parameter values — `Some` on the
    /// real factory path, `None` only in unit tests that construct
    /// the main thread directly.
    host: Option<HostMainThreadHandle<'a>>,
}

/// The rf#1736 callback probe's instance tag. The plugin ABI has no
/// wire-instance concept, so the dedicated single-instance runner lane
/// supplies the tag it expects through this test-only environment value.
/// Ordinary plugin operation never reads it.
#[cfg(windows)]
const RF1379_PROBE_INSTANCE_ENV: &str = "RUVIFORM_RF1379_PROBE_INSTANCE";

/// Records the OS thread and COM apartment inside the real
/// `on_main_thread` callback. This is evidence-only rf#1736 fixture
/// instrumentation: it initializes no COM apartment, changes no plugin
/// decision, and runs only when `probe_owner` opted the fixture into
/// the isolated probe. Logging precedes the existing thread comparison
/// so a wrong-thread callback is recorded instead of disappearing.
#[cfg(windows)]
#[expect(unsafe_code)]
fn record_owner_callback_affinity() {
    let Some(path) = std::env::var_os("RUVIFORM_OWNER_AFFINITY_LOG").map(std::path::PathBuf::from)
    else {
        return;
    };
    let instance = std::env::var(RF1379_PROBE_INSTANCE_ENV)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .map_or_else(|| "-".to_owned(), |value| value.to_string());
    let mut apartment = -1;
    let mut qualifier = -1;
    // SAFETY: both out-pointers are valid stack slots. The query is
    // thread-local, initializes no apartment, and may fail without
    // writing the outputs; the initialized -1 sentinels keep that
    // failure visible rather than masquerading as STA.
    let hresult = unsafe { CoGetApartmentType(&raw mut apartment, &raw mut qualifier) };
    // SAFETY: reads only the calling thread's Win32 id and has no
    // preconditions or object lifetime constraints.
    let tid = unsafe { GetCurrentThreadId() };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "rvf-owner-affinity-v1 event=control.callback instance={instance} pid={} tid={tid} apartment={apartment} qualifier={qualifier} apt_hresult=0x{:08x}",
            std::process::id(),
            hresult.cast_unsigned()
        );
    }
}

impl<'a> PluginMainThread<'a, TestStatefulShared> for TestStatefulMainThread<'a> {
    fn on_main_thread(&self) {
        #[cfg(windows)]
        if self.shared.probe_owner.is_some() {
            record_owner_callback_affinity();
        }
        if self.shared.probe_owner != Some(std::thread::current().id()) {
            return;
        }
        let Some(host) = self.host else {
            return;
        };
        if !self.shared.queued_again.swap(true, Ordering::Relaxed) {
            host.shared().request_callback();
        } else if let Some(extension) = host.get_extension::<HostState>() {
            extension.mark_dirty(&host);
        }
    }
}

/// The audio-thread object (`[audio-thread]`): owns the neutral
/// [`TestGainProcessor`] (the shared gain DSP law), its context and
/// all per-block scratch.
pub(crate) struct TestStatefulAudioProcessor<'a> {
    probe: Option<HostSharedHandle<'a>>,
    shared: &'a TestStatefulShared,
    processor: TestGainProcessor,
    context: ProcessContext,
    config: ProcessConfig,
    scratch: BlockScratch,
    quiesced_process_gate: Option<std::path::PathBuf>,
    quiesced_process_gate_seen: bool,
}

// ---------------------------------------------------------------------------
// Plugin type + factory
// ---------------------------------------------------------------------------

/// The fixtures share the same state codec and pointwise gain processor.
/// Only the explicitly opted-in sibling registers `clap.tail`.
#[derive(Copy, Clone, Debug)]
pub(crate) struct StatefulClapPlugin<const EXPLICIT_TAIL: bool>;

pub(crate) type TestStatefulClapPlugin = StatefulClapPlugin<false>;
#[cfg(feature = "stateful-tail-fixture")]
pub(crate) type TestStatefulTailClapPlugin = StatefulClapPlugin<true>;

impl PluginTailImpl for TestStatefulAudioProcessor<'_> {
    fn get(&self) -> TailLength {
        // The gain state is a scalar parameter, not audio history. Every
        // output sample is the current input times gain; silent input
        // cannot emit delayed audio. L1 lookahead is not plugin tail.
        TailLength::Finite(0)
    }
}

impl<const EXPLICIT_TAIL: bool> Plugin for StatefulClapPlugin<EXPLICIT_TAIL> {
    type AudioProcessor<'a> = TestStatefulAudioProcessor<'a>;
    type Shared<'a> = TestStatefulShared;
    type MainThread<'a> = TestStatefulMainThread<'a>;

    fn declare_extensions(
        builder: &mut PluginExtensions<Self>,
        _shared: Option<&TestStatefulShared>,
    ) {
        builder
            .register::<PluginAudioPorts>()
            .register::<PluginParams>()
            .register::<PluginState>()
            .register::<PluginPresetLoad>()
            .register::<RuviformStateCapture>();
        if EXPLICIT_TAIL {
            builder.register::<PluginTail>();
        }
    }
}

impl<const EXPLICIT_TAIL: bool> clack_plugin::entry::DefaultPluginFactory
    for StatefulClapPlugin<EXPLICIT_TAIL>
{
    fn get_descriptor() -> PluginDescriptor {
        let (id, name, description) = if EXPLICIT_TAIL {
            (
                "org.ruviform-test.clap-test-stateful-tail",
                "test_stateful_tail",
                "Ruviform test-suite CLAP fixture — persistent gain state with explicit zero tail",
            )
        } else {
            (
                "org.ruviform-test.clap-test-stateful",
                "test_stateful",
                "Ruviform test-suite CLAP fixture — persistent gain state for host save/restore verification",
            )
        };
        PluginDescriptor::new(id, name)
            .with_vendor("Ruviform Test")
            .with_version("0.0.0")
            .with_description(description)
            .with_features([features::AUDIO_EFFECT, features::STEREO])
    }

    fn new_shared(_host: HostSharedHandle<'_>) -> Result<TestStatefulShared, PluginError> {
        // The optional owner probe records the init thread, never a host pointer.
        let mut shared = TestStatefulShared::initialize()?;
        if std::env::var_os("RUVIFORM_RF1379_PROBE").is_some() {
            shared.probe_owner = Some(std::thread::current().id());
        }
        #[cfg(any(windows, target_os = "linux"))]
        if std::env::var_os("RUVIFORM_FIXTURE_STATE_GATE_DIR").is_some() {
            shared.state_gate_owner = Some(std::thread::current().id());
        }
        Ok(shared)
    }

    fn new_main_thread<'a>(
        host: HostMainThreadHandle<'a>,
        shared: &'a TestStatefulShared,
    ) -> Result<TestStatefulMainThread<'a>, PluginError> {
        if shared.probe_owner.is_some() {
            host.shared().request_callback();
        }
        Ok(TestStatefulMainThread {
            shared,
            host: Some(host),
        })
    }
}

// ---------------------------------------------------------------------------
// Audio ports extension (main thread)
// ---------------------------------------------------------------------------

impl PluginAudioPortsImpl for TestStatefulMainThread<'_> {
    fn count(&self, _is_input: bool) -> u32 {
        1
    }

    fn get(&self, index: u32, is_input: bool, writer: &mut AudioPortInfoWriter) {
        if index != 0 {
            return;
        }
        writer.set(&AudioPortInfo {
            // Both directions share id 0 — legal per CLAP (ids must be
            // unique *within* a direction) and required for
            // `in_place_pair` pairing.
            id: ClapId::new(0),
            name: if is_input {
                b"Audio In" as &[u8]
            } else {
                b"Audio Out" as &[u8]
            },
            channel_count: 2,
            flags: AudioPortFlags::IS_MAIN,
            port_type: Some(AudioPortType::STEREO),
            in_place_pair: Some(ClapId::new(0)),
        });
    }
}

// ---------------------------------------------------------------------------
// Params extension
// ---------------------------------------------------------------------------

impl PluginMainThreadParams for TestStatefulMainThread<'_> {
    fn count(&self) -> u32 {
        1
    }

    fn get_info(&self, param_index: u32, info: &mut ParamInfoWriter) {
        if param_index != 0 {
            return;
        }
        info.set(&clack_extensions::params::ParamInfo {
            id: ClapId::new(GAIN_PARAM.id.0),
            flags: ParamInfoFlags::IS_AUTOMATABLE | ParamInfoFlags::REQUIRES_PROCESS,
            cookie: Cookie::empty(),
            name: GAIN_PARAM.name.as_bytes(),
            module: b"",
            min_value: GAIN_PARAM.min_value,
            max_value: GAIN_PARAM.max_value,
            default_value: GAIN_PARAM.default_value,
        });
    }

    fn get_value(&self, param_id: ClapId) -> Option<f64> {
        (param_id.get() == GAIN_PARAM.id.0).then(|| self.shared.gain_mirror.load())
    }

    fn value_to_text(
        &self,
        param_id: ClapId,
        value: f64,
        writer: &mut ParamDisplayWriter,
    ) -> core::fmt::Result {
        if param_id.get() != GAIN_PARAM.id.0 {
            return Err(core::fmt::Error);
        }
        write!(writer, "{value:.4}x")
    }

    fn text_to_value(&self, param_id: ClapId, text: &CStr) -> Option<f64> {
        if param_id.get() != GAIN_PARAM.id.0 {
            return None;
        }
        let text = text.to_str().ok()?.trim().trim_end_matches('x').trim();
        let value: f64 = text.parse().ok()?;
        // `clamp` propagates NaN — a non-finite parse is rejected,
        // never handed to the host as a value.
        value
            .is_finite()
            .then(|| value.clamp(GAIN_PARAM.min_value, GAIN_PARAM.max_value))
    }

    fn flush(&self, input_parameter_changes: &InputEvents, _output: &mut OutputEvents) {
        // Main-thread flush (e.g. changes applied while inactive):
        // fold every ParamValue for our param into the mirror;
        // offsets carry no meaning outside a process block. The scan
        // is bounded like the process path's.
        for unknown in input_parameter_changes
            .iter()
            .take(block::MAX_EVENTS_PER_BLOCK)
        {
            if let Some(event) = block::translate_param_event(unknown, &GAIN_PARAM)
                && let EventKind::ParamValue(param_event) = event.kind()
            {
                self.shared
                    .gain_mirror
                    .store(GAIN_PARAM.denormalize(param_event.value));
            }
        }
    }
}

impl PluginAudioProcessorParams for TestStatefulAudioProcessor<'_> {
    fn flush(&mut self, input_parameter_changes: &InputEvents, _output: &mut OutputEvents) {
        // Audio-thread flush: mirror the change and resync the live
        // processor — CLAP does not guarantee offsets here. The scan
        // is bounded like the process path's.
        for unknown in input_parameter_changes
            .iter()
            .take(block::MAX_EVENTS_PER_BLOCK)
        {
            if let Some(event) = block::translate_param_event(unknown, &GAIN_PARAM)
                && let EventKind::ParamValue(param_event) = event.kind()
            {
                self.shared
                    .gain_mirror
                    .store(GAIN_PARAM.denormalize(param_event.value));
            }
        }
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
    }
}

// ---------------------------------------------------------------------------
// State extension (main thread)
// ---------------------------------------------------------------------------

/// L1 deferred-owner state-exclusion fixture barrier. Only test subprocesses
/// explicitly given this environment enter it; regular plugin behavior and
/// the audio hook are untouched. Arm inside the real non-RT ABI state call.
#[cfg(any(windows, target_os = "linux"))]
fn state_exclusion_gate(phase: &str) {
    if std::env::var("RUVIFORM_FIXTURE_STATE_GATE_PHASE").as_deref() != Ok(phase) {
        return;
    }
    let Some(dir) = std::env::var_os("RUVIFORM_FIXTURE_STATE_GATE_DIR") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::write(dir.join("armed"), phase).expect("write ABI state gate");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !dir.join("go").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "ABI state gate never released"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl Drop for TestStatefulMainThread<'_> {
    fn drop(&mut self) {
        if let Some(owner) = self.shared.state_gate_owner {
            assert_eq!(
                owner,
                std::thread::current().id(),
                "CLAP main object dropped on wrong owner"
            );
        }
    }
}

impl PluginStateImpl for TestStatefulMainThread<'_> {
    /// `clap.ext.state` `save` — writes the fixture's 16-byte blob:
    /// the persisted plain gain, serialized deterministically.
    ///
    /// **RT contract:** non-RT only — runs on the main thread; the
    /// host-provided stream may allocate.
    ///
    /// # Errors
    ///
    /// `PluginError::Message` — the host stream declined the write.
    fn save(&self, output: &mut OutputStream) -> Result<(), PluginError> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(owner) = self.shared.state_gate_owner {
            assert_eq!(
                owner,
                std::thread::current().id(),
                "CLAP state hook changed owner"
            );
            state_exclusion_gate("save");
        }
        let blob = encode_state_blob(self.shared.gain_mirror.load());
        output
            .write_all(&blob)
            .map_err(|_| PluginError::Message("state save stream failed"))
    }

    /// `clap.ext.state` `load` — drains the stream (the format may
    /// legitimately carry bytes beyond the canonical length: legacy
    /// v1 payloads are shorter, extension tails are longer and
    /// degrade), validates the blob through [`inspect_state_blob`],
    /// and stores the decoded plain gain into the mirror. A rejected
    /// blob leaves the mirror untouched.
    ///
    /// **RT contract:** non-RT only — runs on the main thread; the
    /// host-provided stream may allocate.
    ///
    /// # Errors
    ///
    /// `PluginError::Message` — stream failure or a blob failing
    /// codec validation (malformed shape, unsupported version, or
    /// checksum mismatch).
    fn load(&self, input: &mut InputStream) -> Result<(), PluginError> {
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(owner) = self.shared.state_gate_owner {
            assert_eq!(
                owner,
                std::thread::current().id(),
                "CLAP state hook changed owner"
            );
            state_exclusion_gate("restore");
        }
        let mut blob = Vec::new();
        input
            .read_to_end(&mut blob)
            .map_err(|_| PluginError::Message("state stream failed"))?;
        let decoded =
            inspect_state_blob(&blob).map_err(|_| PluginError::Message("malformed state blob"))?;
        let gain = decoded
            .value
            .clamp(GAIN_PARAM.min_value, GAIN_PARAM.max_value);
        self.apply_restored_gain(gain);
        self.shared.wrong_echo_armed.store(
            gain.to_bits() == WRONG_ECHO_ARMING_GAIN.to_bits(),
            Ordering::Release,
        );
        Ok(())
    }
}

impl TestStatefulMainThread<'_> {
    /// Stores a restored plain gain into the mirror and owes the host
    /// a `VALUES` params rescan plus a `clap_host_state.mark_dirty`
    /// when the value changed — the shared tail of `clap.ext.state`
    /// `load` and `clap.ext.preset-load`, both of which restore
    /// parameter state outside param events.
    ///
    /// **RT contract:** non-RT only — runs on the main thread.
    fn apply_restored_gain(&self, gain: f64) {
        let previous = self.shared.gain_mirror.load();
        self.shared.gain_mirror.store(gain);
        // CLAP contract: parameter values changed outside param events
        // (a state restore) must be announced through
        // `clap_host_params.rescan` so the host re-reads them — hosts
        // without the params extension simply never see the request.
        // A restore also makes the document dirty, so the same change
        // edge drives `clap_host_state.mark_dirty` — the plugin→host
        // state-dirty notification Issue #891 wires to the consumer.
        if previous.to_bits() != gain.to_bits()
            && let Some(host) = self.host
        {
            if let Some(params) = host.get_extension::<HostParams>() {
                params.rescan(&host, ParamRescanFlags::VALUES);
            }
            if let Some(state) = host.get_extension::<HostState>() {
                state.mark_dirty(&host);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Preset-load extension (main thread)
// ---------------------------------------------------------------------------

impl PluginPresetLoadImpl for TestStatefulMainThread<'_> {
    /// `clap.ext.preset-load` `from_location` — restores a catalog
    /// preset's gain for `Location::Plugin` plus a known `load_key`,
    /// through the same store+rescan law `clap.ext.state` `load`
    /// applies. File locations (never declared by the provider's
    /// indexer), a missing key and unknown keys are defined
    /// rejections; every outcome is reported back to the host
    /// through `clap.ext.preset-load`'s `loaded`/`on_error` host
    /// callbacks when the host implements them.
    ///
    /// **RT contract:** non-RT only — runs on the main thread.
    ///
    /// # Errors
    ///
    /// `PluginError::Message` — non-`Plugin` location, missing or
    /// unknown `load_key`.
    fn load_from_location(
        &self,
        location: Location,
        load_key: Option<&CStr>,
    ) -> Result<(), PluginError> {
        let result = self.restore_catalog_preset(location, load_key);
        if let Some(host) = self.host
            && let Some(preset_load) = host.get_extension::<HostPresetLoad>()
        {
            match &result {
                Ok(()) => preset_load.loaded(&host, location, load_key),
                Err(PluginError::Message(message)) => {
                    let message = CString::new(*message).ok();
                    preset_load.on_error(&host, location, load_key, 0, message.as_deref());
                }
                Err(PluginError::Error(_)) => {
                    preset_load.on_error(&host, location, load_key, 0, None);
                }
            }
        }
        result
    }
}

impl TestStatefulMainThread<'_> {
    /// The `clap.ext.preset-load` dispatch core — `Location::Plugin`
    /// plus a catalog `load_key` maps to its preset gain, restored
    /// through [`Self::apply_restored_gain`].
    fn restore_catalog_preset(
        &self,
        location: Location,
        load_key: Option<&CStr>,
    ) -> Result<(), PluginError> {
        let Location::Plugin = location else {
            return Err(PluginError::Message(
                "preset load supports built-in presets only",
            ));
        };
        let load_key = load_key.ok_or(PluginError::Message("preset load requires a load key"))?;
        let preset = preset_by_load_key(load_key)
            .ok_or(PluginError::Message("preset load: unknown preset"))?;
        self.apply_restored_gain(preset.gain);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Private coordinated state-capture extension `ruviform.state-capture` (v1)
// ---------------------------------------------------------------------------

/// ABI discriminants of the v1 private capture contract, mirrored by
/// `ruviform-plugin-clap` `host.rs`: scope `InstanceState = 0` and the
/// lifecycle boundary values `Created = 0` … `Destroyed = 5`.
const RVF_CAPTURE_SCOPE_INSTANCE_STATE: u32 = 0;
const RVF_CAPTURE_MAX_BOUNDARY: u32 = 5;
const RVF_CAPTURE_CONTRACT_VERSION: u32 = 1;

/// Fixture-private wrong-echo arming value. Restoring this exact
/// finite plain gain is the explicit, instance-scoped control that
/// arms the next capture echo mismatch; the default fixture path and
/// every other gain keep exact echo. The value uses the existing
/// RFST f64 payload only — no blob format or agreement metadata
/// extension.
const WRONG_ECHO_ARMING_GAIN: f64 = f64::MIN_POSITIVE;

/// The acknowledgement tuple the fixture records for exact echo
/// participation. `expires_at_ticks` is an opaque issuer-local value —
/// the plugin never interprets it as a deadline.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct RvfCaptureAck {
    generation: u64,
    nonce: u64,
    scope: u32,
    boundary: u32,
    expires_at_ticks: u64,
}

/// The `begin_state_capture` ABI signature (v1).
type RvfCaptureBeginFn = unsafe extern "C" fn(
    plugin: *const clap_plugin,
    generation: u64,
    nonce: u64,
    scope: u32,
    boundary: u32,
    expires_at_ticks: u64,
    reserved: u32,
) -> bool;

/// The `capture_state_echo` ABI signature (v1).
type RvfCaptureEchoFn = unsafe extern "C" fn(
    plugin: *const clap_plugin,
    generation: u64,
    nonce: u64,
    scope: u32,
    boundary: u32,
    expires_at_ticks: u64,
    reserved: u32,
    out_generation: *mut u64,
    out_nonce: *mut u64,
    out_scope: *mut u32,
    out_expires_at_ticks: *mut u64,
) -> bool;

/// The `#[repr(C)]` vtable of `ruviform.state-capture`.
///
/// **ABI contract — mirrored verbatim by the adapter**
/// (`ruviform-plugin-clap` `host.rs`):
///
/// - extension id: `ruviform.state-capture`
/// - field order: `contract_version`, `begin_state_capture`,
///   `capture_state_echo`
/// - `contract_version(plugin) -> u32` returns `1`.
/// - `begin_state_capture(plugin, generation, nonce, scope, boundary,
///   expires_at_ticks, reserved) -> bool` records the host-minted
///   context as the fixture's last acknowledgement. `false` for
///   unknown scope/boundary discriminants or non-zero `reserved`.
/// - `capture_state_echo(plugin, …same token inputs…, out_generation,
///   out_nonce, out_scope, out_expires_at_ticks) -> bool` succeeds
///   only when the presented token fields exactly match the last
///   acknowledgement; on success the exact token values are written
///   through the out pointers, except that an instance explicitly
///   armed by restoring [`WRONG_ECHO_ARMING_GAIN`] deliberately echoes
///   `nonce.wrapping_add(1)`. Null out pointers or a mismatch are
///   `false`.
///
/// The seam carries no state bytes: capture bytes flow through the
/// standard `clap.ext.state` `save` verb after the echo succeeds, so
/// the byte stream is byte-identical to ordinary save.
#[repr(C)]
#[derive(Copy, Clone)]
struct ClapPluginRuviformStateCapture {
    contract_version: Option<unsafe extern "C" fn(plugin: *const clap_plugin) -> u32>,
    begin_state_capture: Option<RvfCaptureBeginFn>,
    capture_state_echo: Option<RvfCaptureEchoFn>,
}

/// The extension type `declare_extensions` registers — the plugin
/// side only produces this pointer, so `from_raw` is never reached.
#[derive(Copy, Clone)]
struct RuviformStateCapture;

// SAFETY: `IDENTIFIERS` names the private seam whose vtable layout
// `ClapPluginRuviformStateCapture` pins down; the plugin side only
// produces the implementation and never consumes an incoming pointer.
#[expect(unsafe_code)]
unsafe impl Extension for RuviformStateCapture {
    const IDENTIFIERS: &[&CStr] = &[c"ruviform.state-capture"];
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(_raw: RawExtension<Self::ExtensionSide>) -> Self {
        Self
    }
}

/// The main-thread implementer surface of the capture seam.
trait RuviformStateCaptureImpl {
    fn begin_state_capture(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> bool;
    /// Returns the nonce the ABI should write on acceptance. Returning
    /// `None` is the validation rejection; `Some(nonce)` is exact echo,
    /// while the explicitly armed wrong-echo instance returns
    /// `Some(nonce.wrapping_add(1))` so the successful ABI response is
    /// observably mismatched.
    fn capture_state_echo(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> Option<u64>;
}

fn capture_fields_valid(scope: u32, boundary: u32, reserved: u32) -> bool {
    scope == RVF_CAPTURE_SCOPE_INSTANCE_STATE
        && boundary <= RVF_CAPTURE_MAX_BOUNDARY
        && reserved == 0
}

/// Routes the ABI `contract_version` call. The version is constant;
/// routing through the wrapper still validates the plugin object.
///
/// # Safety
/// `plugin` must be a live `clap_plugin` of this plugin type — the
/// `get_extension` → vtable contract guarantees it.
#[expect(unsafe_code)]
unsafe extern "C" fn state_capture_version<P: Plugin>(plugin: *const clap_plugin) -> u32 {
    // SAFETY: upheld by the caller contract; failure answers version 0
    // so the host refuses to use the seam.
    unsafe {
        PluginWrapper::<P>::handle(plugin, |_p| Ok(())).map_or(0, |()| RVF_CAPTURE_CONTRACT_VERSION)
    }
}

/// Routes the ABI acknowledgement to the main-thread object.
///
/// # Safety
/// Same contract as [`state_capture_version`].
#[expect(unsafe_code)]
unsafe extern "C" fn state_capture_begin<P: Plugin>(
    plugin: *const clap_plugin,
    generation: u64,
    nonce: u64,
    scope: u32,
    boundary: u32,
    expires_at_ticks: u64,
    reserved: u32,
) -> bool
where
    for<'a> P::MainThread<'a>: RuviformStateCaptureImpl,
{
    // SAFETY: same contract as `state_capture_version`.
    unsafe {
        PluginWrapper::<P>::handle(plugin, |p| {
            Ok(p.main_thread().begin_state_capture(
                generation,
                nonce,
                scope,
                boundary,
                expires_at_ticks,
                reserved,
            ))
        })
        .unwrap_or(false)
    }
}

/// Routes the ABI echo request. On acceptance the exact input token
/// values are written through the out pointers — the exact echo the
/// host requires.
///
/// # Safety
/// Same contract as [`state_capture_version`]; the out pointers must
/// be valid for writes for the call's duration per the private ABI.
#[expect(unsafe_code)]
unsafe extern "C" fn state_capture_echo<P: Plugin>(
    plugin: *const clap_plugin,
    generation: u64,
    nonce: u64,
    scope: u32,
    boundary: u32,
    expires_at_ticks: u64,
    reserved: u32,
    out_generation: *mut u64,
    out_nonce: *mut u64,
    out_scope: *mut u32,
    out_expires_at_ticks: *mut u64,
) -> bool
where
    for<'a> P::MainThread<'a>: RuviformStateCaptureImpl,
{
    if out_generation.is_null()
        || out_nonce.is_null()
        || out_scope.is_null()
        || out_expires_at_ticks.is_null()
    {
        return false;
    }
    // SAFETY: same contract as `state_capture_version`.
    let echo_nonce = unsafe {
        PluginWrapper::<P>::handle(plugin, |p| {
            Ok(p.main_thread().capture_state_echo(
                generation,
                nonce,
                scope,
                boundary,
                expires_at_ticks,
                reserved,
            ))
        })
        .unwrap_or(None)
    };
    let Some(echo_nonce) = echo_nonce else {
        return false;
    };
    // SAFETY: all out pointers were checked non-null and are valid
    // for the call under the private ABI contract.
    unsafe {
        *out_generation = generation;
        *out_nonce = echo_nonce;
        *out_scope = scope;
        *out_expires_at_ticks = expires_at_ticks;
    }
    true
}

// SAFETY: `IMPLEMENTATION` points at the `#[repr(C)]` static vtable
// whose layout is the documented `ruviform.state-capture` ABI.
#[expect(unsafe_code)]
unsafe impl<P: Plugin> ExtensionImplementation<P> for RuviformStateCapture
where
    for<'a> P::MainThread<'a>: RuviformStateCaptureImpl,
{
    const IMPLEMENTATION: RawExtensionImplementation =
        RawExtensionImplementation::new(&ClapPluginRuviformStateCapture {
            contract_version: Some(state_capture_version::<P>),
            begin_state_capture: Some(state_capture_begin::<P>),
            capture_state_echo: Some(state_capture_echo::<P>),
        });
}

impl RuviformStateCaptureImpl for TestStatefulMainThread<'_> {
    fn begin_state_capture(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> bool {
        if !capture_fields_valid(scope, boundary, reserved) {
            return false;
        }
        let Ok(mut ack) = self.shared.capture_ack.lock() else {
            return false;
        };
        *ack = Some(RvfCaptureAck {
            generation,
            nonce,
            scope,
            boundary,
            expires_at_ticks,
        });
        true
    }

    fn capture_state_echo(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> Option<u64> {
        if !capture_fields_valid(scope, boundary, reserved) {
            return None;
        }
        let presented = RvfCaptureAck {
            generation,
            nonce,
            scope,
            boundary,
            expires_at_ticks,
        };
        let accepted = self
            .shared
            .capture_ack
            .lock()
            .is_ok_and(|ack| *ack == Some(presented));
        accepted.then(|| {
            if self.shared.wrong_echo_armed.load(Ordering::Acquire) {
                nonce.wrapping_add(1)
            } else {
                nonce
            }
        })
    }
}

// ---------------------------------------------------------------------------
// Audio processor
// ---------------------------------------------------------------------------

impl<'a> TestStatefulAudioProcessor<'a> {
    /// The body of [`PluginAudioProcessor::activate`], minus the host
    /// handles the trait signature carries (unused by this fixture) —
    /// kept as one authoritative body so tests drive the same
    /// `Activate`/`ActivateFailed` mapping the ABI callback does.
    ///
    /// **RT contract:** non-RT only — allocates per-block scratch.
    ///
    /// # Errors
    ///
    /// As [`PluginAudioProcessor::activate`]: config or preparation
    /// failure reports `ActivateFailed` (staying `Initialized`); a
    /// lifecycle rejection is a host protocol violation.
    fn activate_inner(
        shared: &'a TestStatefulShared,
        audio_config: &PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        // Fallible work happens while still Initialized so a failure
        // can honestly report `ActivateFailed` (legal from
        // Initialized only).
        let fail = |message| -> PluginError {
            let _ = shared.lifecycle.transition(LifecycleEvent::ActivateFailed);
            PluginError::Message(message)
        };
        let config = block::to_process_config(audio_config)
            .map_err(|_| fail("unsupported audio configuration"))?;
        let mut processor = TestGainProcessor::new();
        let mut context = ProcessContext::new();
        processor
            .prepare(&config, &mut context)
            .map_err(|_| fail("processor preparation failed"))?;
        shared
            .lifecycle
            .transition(LifecycleEvent::Activate)
            .map_err(|_| PluginError::Message("activate outside Initialized state"))?;
        // Unlike `test_gain`'s deterministic per-activation reset,
        // `test_stateful` preserves the mirror across activation —
        // the persisted (possibly `load`-restored) gain is the state
        // under test and must survive re-activation.
        Ok(Self {
            probe: None,
            shared,
            processor,
            context,
            config,
            scratch: BlockScratch::new(block::MAX_CHANNELS, block::MAX_EVENTS_PER_BLOCK),
            quiesced_process_gate: std::env::var_os("RUVIFORM_FIXTURE_PROCESS_GATE_DIR")
                .map(std::path::PathBuf::from),
            quiesced_process_gate_seen: false,
        })
    }
}

fn quiesced_capture_process_gate(dir: &std::path::Path) {
    // Test-only opt-in: a real ABI process invocation is inside this
    // barrier until the host's admission lease is observed by the test.
    let armed = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join("process-armed"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return,
        Err(error) => panic!("cannot arm ABI process gate: {error}"),
    };
    drop(armed);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !dir.join("process-go").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "ABI process gate never released"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn quiesced_capture_lifecycle_marker(dir: Option<&std::path::Path>, name: &str) {
    if let Some(dir) = dir {
        std::fs::write(dir.join(name), b"called").expect("write ABI lifecycle marker");
    }
}

impl<'a> PluginAudioProcessor<'a, TestStatefulShared, TestStatefulMainThread<'a>>
    for TestStatefulAudioProcessor<'a>
{
    fn activate(
        host: HostAudioProcessorHandle<'a>,
        _main_thread: &TestStatefulMainThread<'a>,
        shared: &'a TestStatefulShared,
        audio_config: PluginAudioConfiguration,
    ) -> Result<Self, PluginError> {
        let mut processor = Self::activate_inner(shared, &audio_config)?;
        if shared.probe_owner.is_some() {
            processor.probe = Some(host.shared());
        }
        Ok(processor)
    }

    fn process(
        &mut self,
        _process: Process,
        mut audio: Audio,
        events: Events,
    ) -> Result<ClapProcessStatus, PluginError> {
        // Lifecycle gate — the per-block self-loop; `Process` is
        // illegal outside `Processing`, surfacing host protocol
        // violations as CLAP_PROCESS_ERROR.
        self.shared
            .lifecycle
            .transition(LifecycleEvent::Process)
            .map_err(|_| PluginError::Message("process outside processing state"))?;

        if let Some(dir) = &self.quiesced_process_gate
            && !self.quiesced_process_gate_seen
        {
            self.quiesced_process_gate_seen = true;
            quiesced_capture_process_gate(dir);
        }
        if let Some(host) = self.probe {
            host.request_callback();
        }
        // Frame-count bound vs the activation-negotiated maximum.
        let frames_count = audio.frames_count();
        if frames_count > self.config.max_frames() {
            return Err(PluginError::Message(
                "frames_count exceeds negotiated maximum",
            ));
        }

        // Borrowed views over the single declared port pair. A missing
        // pair is processed as an empty block (events still flush).
        let mut views = match audio.port_pair(0) {
            Some(mut pair) => {
                block::build_block_views(&mut pair, &mut self.scratch, self.config.max_frames())?
            }
            None => BlockViews::empty(),
        };
        // Caller-owned reborrow array — see `block::planar_views`.
        let mut output_list: [&mut [f32]; block::MAX_CHANNELS] = [&mut [], &mut []];
        let (input_view, output_view) = block::planar_views(&mut views, &mut output_list)?;

        // Mirror sync-in, then sample-accurate event application, then
        // sync-out — keeps `params.value` honest on the main thread.
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
        let event_list =
            block::translate_events(events.input, &mut self.scratch, frames_count, |unknown| {
                block::translate_param_event(unknown, &GAIN_PARAM)
            })?;
        let inputs = [input_view];
        let mut outputs = [output_view];
        let result =
            self.processor
                .process(&inputs, &mut outputs, event_list, None, &mut self.context);
        self.shared.gain_mirror.store(self.processor.gain_plain());
        block::map_process_status(result)
    }

    fn deactivate(self, _main_thread: &TestStatefulMainThread<'a>) {
        quiesced_capture_lifecycle_marker(
            self.quiesced_process_gate.as_deref(),
            "deactivate-called",
        );
        // Activated → Initialized. A deactivate while Processing is a
        // host protocol violation: the transition is rejected and the
        // machine keeps its honest state for the eventual Destroy
        // check (which will then also reject — by design).
        let _ = self.shared.lifecycle.transition(LifecycleEvent::Deactivate);
    }

    fn reset(&mut self) {
        // CLAP `reset` clears processing state but not parameter
        // values — the gain state *is* the parameter value, so reset
        // resyncs from the authoritative mirror.
        self.processor
            .set_gain_plain(self.shared.gain_mirror.load());
    }

    fn start_processing(&mut self) -> Result<(), PluginError> {
        self.shared
            .lifecycle
            .transition(LifecycleEvent::StartProcessing)
            .map_err(|_| PluginError::Message("start_processing outside Activated state"))?;
        Ok(())
    }

    fn stop_processing(&mut self) {
        quiesced_capture_lifecycle_marker(self.quiesced_process_gate.as_deref(), "stop-called");
        if let Some(host) = self.probe {
            host.request_restart();
            host.request_process();
            host.request_callback();
        }
        // No error channel — an illegal stop (e.g. never started) is a
        // recorded rejection; the machine stays honest.
        let _ = self
            .shared
            .lifecycle
            .transition(LifecycleEvent::StopProcessing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use clack_common::events::Pckn;
    use clack_common::events::event_types::ParamValueEvent;
    use clack_common::events::io::EventBuffer;
    use clack_extensions::params::{
        HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags,
        ParamRescanFlags,
    };
    use clack_host::entry::PluginEntry;
    use clack_host::host::{
        HostExtensions, HostHandlers, HostInfo, MainThreadHandler, SharedHandler,
    };
    use clack_host::plugin::PluginInstance;
    use clack_host::process::audio_buffers::{
        AudioPortBuffer, AudioPortBufferType, AudioPorts, InputAudioBuffers, InputChannel,
        OutputAudioBuffers,
    };

    use crate::block::MAX_CHANNELS;
    use ruviform_plugin_core::LifecycleState;

    // `plugin.rs`'s test module owns the crate's single
    // `#[global_allocator]` (`AllocDisabler`) — `assert_no_alloc`
    // below observes allocations through that shared swap.

    const FRAMES: u32 = 64;
    const FRAMES_USIZE: usize = 64;
    const RATE: u32 = 48_000;

    /// An activation config at 48 kHz bounded to `max_frames`.
    fn config(max_frames: u32) -> PluginAudioConfiguration {
        PluginAudioConfiguration {
            sample_rate: f64::from(RATE),
            min_frames_count: 1,
            max_frames_count: max_frames,
        }
    }

    /// A `ParamValue` event for our gain parameter — `value` is the
    /// *plain* multiplier (the CLAP wire domain).
    const fn gain_event(time: u32, value: f64) -> ParamValueEvent {
        ParamValueEvent::new(time, ClapId::new(GAIN_PARAM.id.0), Pckn::match_all(), value)
    }

    /// One `process` call against `ap` — the smallest complete
    /// `Process`/`Events` plumbing a host builds for `clap_process`.
    fn process_block(
        ap: &mut TestStatefulAudioProcessor<'_>,
        audio: Audio<'_>,
        input_buffer: &EventBuffer,
        output_buffer: &mut EventBuffer,
    ) -> Result<ClapProcessStatus, PluginError> {
        let input_events = input_buffer.as_input();
        let mut output_events = output_buffer.as_output();
        ap.process(
            Process {
                transport: None,
                steady_time: None,
            },
            audio,
            Events {
                input: &input_events,
                output: &mut output_events,
            },
        )
    }

    /// An `Audio` with no ports at all — legal CLAP input (audio may
    /// be absent); `port_pair(0)` is `None` → the empty-block path.
    fn empty_audio() -> Audio<'static> {
        InputAudioBuffers::empty().as_plugin_audio()
    }

    /// Initialized shared state plus an activated audio processor —
    /// the legal path every test starts from.
    fn activated(shared: &TestStatefulShared, max_frames: u32) -> TestStatefulAudioProcessor<'_> {
        TestStatefulAudioProcessor::activate_inner(shared, &config(max_frames)).unwrap()
    }

    /// A stereo `f32` port pair: distinct input/output backing `Vec`s
    /// plus the `AudioPorts` descriptor storage a host would own for
    /// one `process` call — the same fixture shape `plugin.rs`'s
    /// tests build through clack-host's safe builders.
    struct StereoFixture {
        inputs: [Vec<f32>; MAX_CHANNELS],
        outputs: [Vec<f32>; MAX_CHANNELS],
        input_ports: AudioPorts,
        output_ports: AudioPorts,
    }

    impl StereoFixture {
        fn new(frames: usize) -> Self {
            Self {
                inputs: [vec![0.5; frames], vec![-0.25; frames]],
                outputs: [vec![0.0; frames], vec![0.0; frames]],
                input_ports: AudioPorts::with_capacity(MAX_CHANNELS, 1),
                output_ports: AudioPorts::with_capacity(MAX_CHANNELS, 1),
            }
        }

        fn guards(&mut self) -> (InputAudioBuffers<'_>, OutputAudioBuffers<'_>) {
            let Self {
                inputs,
                outputs,
                input_ports,
                output_ports,
            } = self;
            let input_buffers = input_ports.with_input_buffers([AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_input_only(
                    inputs.iter_mut().map(InputChannel::variable),
                ),
            }]);
            let output_buffers = output_ports.with_output_buffers([AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_output_only(
                    outputs.iter_mut().map(Vec::as_mut_slice),
                ),
            }]);
            (input_buffers, output_buffers)
        }
    }

    // -- State blob codec ---------------------------------------------------

    #[test]
    fn state_blob_round_trips_plain_gain() {
        let blob = encode_state_blob(0.75);
        assert_eq!(blob.len(), STATE_BLOB_LEN);
        assert_eq!(&blob[0..4], b"RFST");
        assert_eq!(decode_state_blob(&blob), Some(0.75));
        // Default and extremes round-trip exactly.
        for gain in [1.0_f64, 0.0, 2.0] {
            assert_eq!(decode_state_blob(&encode_state_blob(gain)), Some(gain));
        }
    }

    #[test]
    fn state_blob_rejects_malformed_input() {
        let valid = encode_state_blob(1.0);
        // Wrong length — a truncated core is malformed. (A *longer*
        // payload is no longer malformed: valid-core extension tails
        // degrade — `inspect_reports_provenance_and_typed_rejections`.)
        assert_eq!(decode_state_blob(&valid[..8]), None);
        // Corrupted magic / version.
        let mut bad_magic = valid;
        bad_magic[0] ^= 0xFF;
        assert_eq!(decode_state_blob(&bad_magic), None);
        let mut bad_version = valid;
        bad_version[7] = 2;
        assert_eq!(decode_state_blob(&bad_version), None);
        // Non-finite payload — the stale checksum makes these fail
        // integrity before the value check; either way a rejection.
        for bits in [f64::NAN.to_bits(), f64::INFINITY.to_bits()] {
            let mut bad = valid;
            bad[8..16].copy_from_slice(&bits.to_le_bytes());
            assert_eq!(decode_state_blob(&bad), None);
        }
    }

    /// `inspect_state_blob` reports the full restore contract shared
    /// with the VST3 twin: canonical acceptance, v1 migration,
    /// forward-compat degrade, and one typed rejection per violation
    /// class.
    #[test]
    fn inspect_reports_provenance_and_typed_rejections() {
        let blob = encode_state_blob(0.75);
        assert_eq!(
            inspect_state_blob(&blob),
            Ok(DecodedState {
                value: 0.75,
                provenance: StateProvenance::Canonical,
            })
        );

        // A legacy v1 payload — no checksum field — migrates.
        let v1 = encode_state_blob_v1(0.75);
        assert_eq!(v1.len(), STATE_CORE_LEN);
        assert_eq!(
            inspect_state_blob(&v1),
            Ok(DecodedState {
                value: 0.75,
                provenance: StateProvenance::Migrated,
            })
        );

        // A v2 core + unknown extension tail degrades — accepted.
        let mut extended = blob.to_vec();
        extended.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
        assert_eq!(
            inspect_state_blob(&extended),
            Ok(DecodedState {
                value: 0.75,
                provenance: StateProvenance::Degraded,
            })
        );

        // Truncated v2 (no checksum field) — malformed.
        assert_eq!(
            inspect_state_blob(&blob[..STATE_CORE_LEN]),
            Err(StateRejection::Malformed)
        );
        // Corrupt core or corrupt checksum — integrity failure.
        let mut corrupt_core = blob;
        corrupt_core[9] ^= 0xFF;
        assert_eq!(
            inspect_state_blob(&corrupt_core),
            Err(StateRejection::ChecksumMismatch)
        );
        let mut corrupt_sum = blob;
        corrupt_sum[16] ^= 0xFF;
        assert_eq!(
            inspect_state_blob(&corrupt_sum),
            Err(StateRejection::ChecksumMismatch)
        );
        // Unknown version — unsupported.
        let mut future = blob;
        future[4..8].copy_from_slice(&3_u32.to_le_bytes());
        assert_eq!(
            inspect_state_blob(&future),
            Err(StateRejection::UnsupportedVersion)
        );
    }

    #[test]
    fn state_blob_clamps_finite_out_of_range() {
        // Finite out-of-range values clamp to the plain range — the
        // `text_to_value` law — rather than rejecting.
        assert_eq!(decode_state_blob(&encode_state_blob(5.0)), Some(2.0));
        assert_eq!(decode_state_blob(&encode_state_blob(-1.0)), Some(0.0));
    }

    // -- State extension verbs (direct, pre-ABI) ----------------------------

    /// `save` writes exactly the codec blob; `load` restores it into
    /// the mirror — the plugin-defined stream contract the host
    /// bridge forwards unchanged.
    #[test]
    fn state_extension_saves_and_loads_plain_gain() {
        let shared = TestStatefulShared::initialize().unwrap();
        shared.gain_mirror.store(0.75);
        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };

        let mut bytes = Vec::new();
        {
            let mut stream = OutputStream::from_writer(&mut bytes);
            main.save(&mut stream).unwrap();
        }
        assert_eq!(bytes, encode_state_blob(0.75));

        shared.gain_mirror.store(1.0);
        let mut reader = std::io::Cursor::new(&bytes);
        {
            let mut stream = InputStream::from_reader(&mut reader);
            main.load(&mut stream).unwrap();
        }
        assert_eq!(shared.gain_mirror.load(), 0.75);
        assert_eq!(main.get_value(ClapId::new(0)), Some(0.75));
    }

    /// `load` rejections are defined errors and leave the mirror
    /// untouched: truncated, bad magic, checksum mismatch, unknown
    /// version, non-finite. (A valid-core extension tail is *not* a
    /// rejection — it degrades; see `v1_and_degraded_blobs_load`.)
    #[test]
    fn state_extension_load_rejects_malformed_blobs() {
        let shared = TestStatefulShared::initialize().unwrap();
        shared.gain_mirror.store(1.0);
        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };

        let try_load = |bytes: &[u8]| {
            let mut reader = std::io::Cursor::new(bytes);
            let mut stream = InputStream::from_reader(&mut reader);
            main.load(&mut stream)
        };

        let valid = encode_state_blob(0.5);
        // Truncated — below the version field, and truncated v2.
        assert!(try_load(&valid[..8]).is_err());
        assert!(try_load(&valid[..STATE_CORE_LEN]).is_err());
        // Bad magic.
        let mut bad_magic = valid;
        bad_magic[0] ^= 0xFF;
        assert!(try_load(&bad_magic).is_err());
        // Checksum mismatch.
        let mut corrupt = valid;
        corrupt[16] ^= 0xFF;
        assert!(try_load(&corrupt).is_err());
        // Unknown version.
        let mut future = valid;
        future[4..8].copy_from_slice(&7_u32.to_le_bytes());
        assert!(try_load(&future).is_err());
        // Non-finite (stale checksum — fails integrity regardless).
        let mut nan = valid;
        nan[8..16].copy_from_slice(&f64::NAN.to_bits().to_le_bytes());
        assert!(try_load(&nan).is_err());

        // Every rejection left the mirror at its prior value.
        assert_eq!(shared.gain_mirror.load(), 1.0);
    }

    /// Migration and degrade through the real `load` verb: a legacy
    /// v1 payload restores and the next `save` re-serializes v2; a
    /// v2 core plus an unknown extension tail restores with the tail
    /// dropped and also re-saves canonical.
    #[test]
    fn v1_and_degraded_blobs_load_and_resave_canonical() {
        let shared = TestStatefulShared::initialize().unwrap();
        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };
        let load = |bytes: &[u8]| {
            let mut reader = std::io::Cursor::new(bytes);
            let mut stream = InputStream::from_reader(&mut reader);
            main.load(&mut stream)
        };
        let saved = |main: &TestStatefulMainThread<'_>| {
            let mut bytes = Vec::new();
            let mut stream = OutputStream::from_writer(&mut bytes);
            main.save(&mut stream).unwrap();
            bytes
        };

        // v1 in → v2 out: the migration path end-to-end.
        shared.gain_mirror.store(1.0);
        load(&encode_state_blob_v1(1.25)).unwrap();
        assert_eq!(shared.gain_mirror.load(), 1.25);
        assert_eq!(saved(&main), encode_state_blob(1.25).to_vec());

        // v2 core + extension tail → accepted, tail dropped.
        let mut extended = encode_state_blob(0.5).to_vec();
        extended.extend_from_slice(&[0xAB, 0xCD]);
        load(&extended).unwrap();
        assert_eq!(shared.gain_mirror.load(), 0.5);
        assert_eq!(saved(&main), encode_state_blob(0.5).to_vec());
    }

    // -- Params rescan contract (state load) ---------------------------------

    /// Recording host side: every `clap_host_params.rescan` the plugin
    /// issues lands in `rescans` and every `clap_host_state.mark_dirty`
    /// lands in `dirty_marks` — the observable halves of the CLAP
    /// contract that a state `load` changing parameter values must
    /// announce a values rescan and a dirty document.
    struct RescanProbeShared {
        rescans: Arc<Mutex<Vec<ParamRescanFlags>>>,
        dirty_marks: Arc<Mutex<u32>>,
    }

    struct RescanProbeMainThread<'a> {
        shared: &'a RescanProbeShared,
    }

    struct RescanProbeHost;

    impl SharedHandler<'_> for RescanProbeShared {
        fn request_restart(&self) {}
        fn request_process(&self) {}
        fn request_callback(&self) {}
    }

    impl HostParamsImplShared for RescanProbeShared {
        fn request_flush(&self) {}
    }

    impl<'a> MainThreadHandler<'a> for RescanProbeMainThread<'a> {}

    impl HostParamsImplMainThread for RescanProbeMainThread<'_> {
        fn rescan(&self, flags: ParamRescanFlags) {
            self.shared
                .rescans
                .lock()
                .expect("rescan recorder poisoned")
                .push(flags);
        }

        fn clear(&self, _param_id: ClapId, _flags: ParamClearFlags) {}
    }

    impl clack_extensions::state::HostStateImpl for RescanProbeMainThread<'_> {
        fn mark_dirty(&self) {
            *self
                .shared
                .dirty_marks
                .lock()
                .expect("dirty recorder poisoned") += 1;
        }
    }

    impl HostHandlers for RescanProbeHost {
        type Shared<'a> = RescanProbeShared;
        type MainThread<'a> = RescanProbeMainThread<'a>;
        type AudioProcessor<'a> = ();

        fn declare_extensions(builder: &mut HostExtensions<Self>, _shared: &Self::Shared<'_>) {
            builder.register::<HostParams>();
            builder.register::<HostState>();
        }
    }

    /// `clap.ext.state` `load` runs the real ABI path — instantiate
    /// `test_stateful` through the suite entry via clack-host, restore
    /// a blob that changes the gain, and assert the plugin requested a
    /// `VALUES` params rescan and a `mark_dirty` exactly once (and not
    /// again when the restored value is already current).
    #[test]
    fn state_load_requests_params_values_rescan() {
        let rescans = Arc::new(Mutex::new(Vec::new()));
        let dirty_marks = Arc::new(Mutex::new(0_u32));
        let entry =
            PluginEntry::load_from_clack::<crate::TestSuiteEntry>(c"stateful.clap").unwrap();
        let host_info = HostInfo::new("test host", "ruviform", "", "0.0.1").unwrap();
        let mut instance = PluginInstance::<RescanProbeHost>::new(
            {
                let rescans = Arc::clone(&rescans);
                let dirty_marks = Arc::clone(&dirty_marks);
                move |()| RescanProbeShared {
                    rescans,
                    dirty_marks,
                }
            },
            |shared| RescanProbeMainThread { shared },
            &entry,
            c"org.ruviform-test.clap-test-stateful",
            &host_info,
        )
        .unwrap();

        let handle = instance.plugin_handle();
        let state = handle.get_extension::<PluginState>().unwrap();

        // Restore gain 0.5 — different from the 1.0 default → rescan.
        let mut reader = std::io::Cursor::new(encode_state_blob(0.5));
        state.load(&handle, &mut reader).unwrap();
        assert_eq!(
            *rescans.lock().expect("rescan recorder poisoned"),
            vec![ParamRescanFlags::VALUES]
        );
        assert_eq!(*dirty_marks.lock().expect("dirty recorder poisoned"), 1);

        // Re-load the identical value — nothing changed → no rescan.
        let mut reader = std::io::Cursor::new(encode_state_blob(0.5));
        state.load(&handle, &mut reader).unwrap();
        assert_eq!(rescans.lock().expect("rescan recorder poisoned").len(), 1);
        assert_eq!(*dirty_marks.lock().expect("dirty recorder poisoned"), 1);
    }

    // -- Activation preserves persisted state -------------------------------

    /// The stateful fixture's defining law: a `load`-written (or
    /// mutated) gain survives `activate` — unlike `test_gain`, whose
    /// activation deterministically resets to the default.
    #[test]
    fn activation_preserves_loaded_gain() {
        let shared = TestStatefulShared::initialize().unwrap();
        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };

        // Restore gain 0.75 through the state surface before activation.
        let mut bytes = Vec::new();
        shared.gain_mirror.store(0.75);
        {
            let mut stream = OutputStream::from_writer(&mut bytes);
            main.save(&mut stream).unwrap();
        }
        shared.gain_mirror.store(1.0);
        let mut reader = std::io::Cursor::new(&bytes);
        {
            let mut stream = InputStream::from_reader(&mut reader);
            main.load(&mut stream).unwrap();
        }
        assert_eq!(shared.gain_mirror.load(), 0.75);

        // Activate — the mirror must NOT reset to the default.
        let mut ap = activated(&shared, FRAMES);
        assert_eq!(shared.gain_mirror.load(), 0.75);
        ap.start_processing().unwrap();

        // And the restored gain drives the DSP on the first block.
        let mut fixture = StereoFixture::new(FRAMES_USIZE);
        let input_buffer = EventBuffer::new();
        let mut output_buffer = EventBuffer::new();
        {
            let (input_buffers, mut output_buffers) = fixture.guards();
            let audio = output_buffers.as_plugin_audio_with_inputs(&input_buffers);
            assert_eq!(
                process_block(&mut ap, audio, &input_buffer, &mut output_buffer).unwrap(),
                ClapProcessStatus::Continue
            );
        }
        assert_eq!(fixture.outputs[0], vec![0.375; FRAMES_USIZE]);
        assert_eq!(fixture.outputs[1], vec![-0.1875; FRAMES_USIZE]);
    }

    // -- Real process path ---------------------------------------------------

    #[test]
    fn rt_process_drives_paired_stereo_block_allocation_free() {
        // RT-contract test: the full `process` path — lifecycle gate,
        // frame bound, borrowed planar views, event translation,
        // processor, mirror sync and status map — is bounded and
        // performs no allocation (scratch is pre-allocated at
        // activate). The Issue #22 lane *observes* that:
        // `assert_no_alloc` aborts the test binary on any
        // (de)allocation inside the window. Setup — fixture/
        // `EventBuffer` allocation — stays outside.
        let shared = TestStatefulShared::initialize().unwrap();
        let mut ap = activated(&shared, FRAMES);
        ap.start_processing().unwrap();
        shared.gain_mirror.store(1.5);

        let mut fixture = StereoFixture::new(FRAMES_USIZE);
        let input_buffer = EventBuffer::new();
        let mut output_buffer = EventBuffer::new();
        {
            let (input_buffers, mut output_buffers) = fixture.guards();
            let audio = output_buffers.as_plugin_audio_with_inputs(&input_buffers);
            let status = assert_no_alloc::assert_no_alloc(|| {
                process_block(&mut ap, audio, &input_buffer, &mut output_buffer)
            })
            .unwrap();
            assert_eq!(status, ClapProcessStatus::Continue);
        }
        // The output buffers — the host's own memory, zero copy —
        // carry input × gain (plain 1.5 from the mirror).
        assert_eq!(fixture.outputs[0], vec![0.75; FRAMES_USIZE]);
        assert_eq!(fixture.outputs[1], vec![-0.375; FRAMES_USIZE]);
        assert_eq!(shared.gain_mirror.load(), 1.5);
    }

    #[test]
    fn process_applies_param_event_sample_accurately() {
        let shared = TestStatefulShared::initialize().unwrap();
        let mut ap = activated(&shared, FRAMES);
        ap.start_processing().unwrap();
        shared.gain_mirror.store(1.0);

        let mut fixture = StereoFixture::new(FRAMES_USIZE);
        let mut input_buffer = EventBuffer::new();
        // Plain 0.5 on the wire from frame 32 → normalized 0.25.
        input_buffer.push(&gain_event(32, 0.5));
        let mut output_buffer = EventBuffer::new();
        {
            let (input_buffers, mut output_buffers) = fixture.guards();
            let audio = output_buffers.as_plugin_audio_with_inputs(&input_buffers);
            assert_eq!(
                process_block(&mut ap, audio, &input_buffer, &mut output_buffer).unwrap(),
                ClapProcessStatus::Continue
            );
        }
        // Frames 0..32 at the block-start gain (1.0), frames 32.. at
        // the event's plain 0.5 — input left channel is 0.5 everywhere.
        assert_eq!(fixture.outputs[0][..32], [0.5; 32]);
        assert_eq!(fixture.outputs[0][32..], [0.25; 32]);
        // And the mirror carries the post-block value for params/state.
        assert_eq!(shared.gain_mirror.load(), 0.5);
    }

    // -- Params surface ------------------------------------------------------

    /// The `params` extension's main-thread surface: `get_value`
    /// reports the mirrored plain gain, and `flush` folds `ParamValue`
    /// events into it — observable without a process block.
    #[test]
    fn params_extension_reports_and_flushes_gain() {
        let shared = TestStatefulShared::initialize().unwrap();
        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };
        assert_eq!(main.get_value(ClapId::new(0)), Some(1.0));
        assert_eq!(main.get_value(ClapId::new(7)), None);

        let mut input_buffer = EventBuffer::new();
        input_buffer.push(&gain_event(0, 1.5)); // plain 1.5 on the wire
        let input_events = input_buffer.as_input();
        let mut output_events = OutputEvents::void();
        main.flush(&input_events, &mut output_events);
        assert_eq!(shared.gain_mirror.load(), 1.5);
        assert_eq!(main.get_value(ClapId::new(0)), Some(1.5));
    }

    // -- Lifecycle mapping ---------------------------------------------------

    #[test]
    fn lifecycle_happy_path_maps_created_to_destroyed() {
        let shared = TestStatefulShared::initialize().unwrap();
        assert_eq!(shared.lifecycle.state(), LifecycleState::Initialized);

        let mut ap = activated(&shared, FRAMES);
        assert_eq!(shared.lifecycle.state(), LifecycleState::Activated);

        ap.start_processing().unwrap();
        assert_eq!(shared.lifecycle.state(), LifecycleState::Processing);

        let input_buffer = EventBuffer::new();
        let mut output_buffer = EventBuffer::new();
        assert_eq!(
            process_block(&mut ap, empty_audio(), &input_buffer, &mut output_buffer).unwrap(),
            ClapProcessStatus::Sleep
        );
        assert_eq!(shared.lifecycle.state(), LifecycleState::Processing);

        ap.stop_processing();
        assert_eq!(shared.lifecycle.state(), LifecycleState::Activated);

        let main = TestStatefulMainThread {
            shared: &shared,
            host: None,
        };
        ap.deactivate(&main); // consumes the audio processor
        assert_eq!(shared.lifecycle.state(), LifecycleState::Initialized);

        shared.destroy();
        assert_eq!(shared.lifecycle.state(), LifecycleState::Destroyed);
    }
}
