//! Host-side CLAP bridge (`feature = "host"`): loads a real `.clap`
//! shared object in-process via `clack-host` and maps its descriptors,
//! parameters and lifecycle onto the neutral
//! [`PluginFactory`]/[`Plugin`] contracts for the L1 out-of-process
//! runner (Issue #114).
//!
//! ## Lifecycle mapping (neutral → CLAP)
//!
//! | Neutral verb | CLAP call |
//! | --- | --- |
//! | [`Plugin::init`] | `PluginInstance::new` (fused `create_plugin` + `plugin.init`) |
//! | [`PluginProcessor::prepare`] | `PluginInstance::activate` |
//! | [`Plugin::start_processing`] | `start_processing` (`Stopped` → `Started`) |
//! | [`PluginProcessor::process`] | `StartedPluginAudioProcessor::process` |
//! | [`Plugin::stop_processing`] | `stop_processing` (`Started` → `Stopped`) |
//! | [`Plugin::deactivate`] | `PluginInstance::deactivate` (consumes the stopped processor) |
//! | [`Plugin::open_gui`] | `clap.ext.gui`: `is_api_supported` → `create` → `set_parent` → `show` |
//! | [`Plugin::close_gui`]/`Drop` | `clap.ext.gui`: `hide` (best-effort) → `destroy`, before instance teardown |
//! | `Drop` | best-effort `stop_processing` → `deactivate` → `plugin.destroy` |
//!
//! Destruction is `Drop`-driven, with best-effort stop and deactivate
//! if normal lifecycle descent did not run.
//!
//! ## `'static` metadata (bounded intern-once)
//!
//! [`PluginDescriptor`] and [`ParamInfo`] fields are `&'static`, but
//! scanned plugin metadata arrives as runtime `String`/`Vec`. The
//! bridge materializes `'static` storage with `String::leak`/`Vec::leak`
//! **only** at `ClapLibrary::load` scan time (descriptors and
//! per-plugin param tables — one throwaway instance per descriptor,
//! once per load). This is the
//! sanctioned exception to plugin-core's no-forged-statics rule: the
//! leak is *bounded* (~5 + N strings per descriptor, 2 per param),
//! *once-per-load*, *process-scoped* (the L1 runner is a short-lived
//! child process reclaimed on exit), and *feature-sealed* inside
//! `host`. `descriptors()`/`descriptor()`/`params()` only ever return
//! these cached values — no per-call growth.
//!
//! ## RT path (`process`)
//!
//! `process` performs no allocation: every buffer the CLAP call needs
//! is pre-sized in `prepare`.
//!
//! - **Input bounce** — `HostInput` yields `&[f32]` per channel, but
//!   `clap_audio_buffer` input channels are `*mut` (a plugin may write
//!   its input in place). Feeding immutable input through
//!   `InputAudioBuffers::from_raw_buffers` as a fake `*mut` is
//!   UB-adjacent and rejected: the bridge copies host input into an
//!   owned scratch (`declared channels × max_frames`, allocated at
//!   `prepare`) and hands the plugin the scratch. An unconnected
//!   input channel delivers silence.
//! - **Output bounce** — `HostOutput::channel_mut` could in principle
//!   alias `OutputAudioBuffers` directly, but a `&mut dyn BufferViewMut`
//!   yields only one `&mut [f32]` per live borrow, so wiring more than
//!   one channel per bus needs raw-pointer assembly (`unsafe`). The
//!   bridge keeps `PluginEntry::load` as its single `unsafe` boundary
//!   and bounces outputs through scratch, copying back after the call;
//!   an unconnected output channel is dropped by definition.
//! - **Events** — `EventKind::ParamValue` maps to `ParamValueEvent`
//!   (normalized → plain via [`ParamInfo::denormalize`]) pushed into a
//!   persistent [`EventBuffer`], bounded at `MAX_INPUT_EVENTS`;
//!   `EventKind::Midi` maps to structured `NoteOn`/`NoteOff` events
//!   or raw `clap_event_midi` bytes for the remaining channel-voice
//!   kinds (canonical `u32` ↔ CLAP unit/`u7` via [`MidiValue`]).
//! - **Output reports** (plugin → host, Issue #842) — the plugin's
//!   `events.output` is a persistent [`EventBuffer`] behind a
//!   [`BoundedOutputBuffer`]: pushes past the count/byte bounds are
//!   refused at `try_push` (the plugin-visible back-pressure), so the
//!   backing `Vec` never reallocates on the RT path. After the call
//!   the buffered events translate into `pending_reports`, which
//!   accumulates across blocks until
//!   [`PluginProcessor::drain_output_reports`] moves it into the
//!   caller's `Vec` — a non-RT verb per the neutral contract
//!   (Issue #253 report wire). `ParamValue`/structured notes go
//!   through [`translate_output_event`]; `Midi`/`Midi2` decode
//!   through [`decode_clap_midi`] into a bounded batch collected by
//!   [`collect_midi_reports`] — one input event can yield several
//!   canonical events, a shape the single-`Event` translator cannot
//!   carry (Issue #317). Each block's newly appended reports are
//!   stable-sorted by its relative frame offset
//!   ([`sort_events_by_frame_offset`]), preserving earlier blocks'
//!   backlog order and decoder attribute→note causal order at ties.
//!   Untranslatable payloads (non-finite value, unknown param,
//!   unsupported kind/space) and buffer
//!   overflows are defined skips counted in `report_stats`; frame
//!   stamps translate faithfully — a `u32::MAX` stamp stays
//!   observable evidence rather than a silent drop. Gesture events
//!   are not reports: [`translate_output_notice`] maps them to
//!   [`ParamNotice`] gesture edges in the reserved
//!   `pending_param_notices` (Issue #912), drained by
//!   [`Plugin::drain_param_notices`] — capacity refusals surface as
//!   [`ParamNotice::Dropped`].
//! - **`steady_time`/`transport`** — `steady_time` stays `None` (no
//!   monotonic counter is tracked); a caller-supplied
//!   [`TransportInfo`] maps to `clap_event_transport` — playing
//!   status, seconds/beats positions, tempo, loop bounds and time
//!   signature all derive from the neutral snapshot's own fields
//!   (musical timing when present).
//!
//! ## Thread-check policy
//!
//! `BridgeHandlers::declare_extensions` registers only the
//! plugin→host notification channels (`HostGui`, `HostState`,
//! `HostParams`, `HostPresetLoad`) — in particular not
//! `HostThreadCheck`. The runner drives
//! `process` from a single command thread that is not an RT audio
//! thread, so answering `is_audio_thread = true` would be a false
//! capability claim; the fixture plugin resolves `thread-check` at
//! `plugin.init` and falls back to no check when the extension is
//! absent (`plugin.rs` `GainShared::initialize_with_host`).
//!
//! ## Defined boundaries (v1)
//!
//! - Load/scan/instantiate/lifecycle failures converge to
//!   `Err(ClapHostError)`/`Err(HostError)`/`Err(PrepareError)` — never
//!   a panic.
//! - `save_state`/`restore_state` drive the plugin's `clap.ext.state`
//!   extension through the `PluginState` host calls (design
//!   `f0fccbd03243:docs/designs/issue-630-adapter-state-bridge.md`): the plugin's
//!   bytes pass through unchanged in both directions — the neutral
//!   blob is opaque. A plugin without the extension answers the
//!   honest `Err(HostError::Unsupported)`; a declined `save`/`load`
//!   call answers `Err(HostError::PluginFailed)`. These are non-RT
//!   verbs — the `Vec`/`Cursor` buffers exist only inside the call.
//!   The host-side `HostState`/`mark_dirty` notification path is
//!   registered (Issue #891): a plugin's `mark_dirty` enqueues a
//!   neutral [`DirtyNotice`] into the instance-local bounded
//!   [`DirtyNoticeQueue`] that `drain_dirty_notices` empties on the
//!   host's pull cadence — never a process-path `Event` report.
//! - `HostParams` (`rescan`/`clear`/`request_flush`) and
//!   `HostPresetLoad` (`loaded`/`on_error`) are registered
//!   (Issue #912): each call enqueues a neutral [`ParamNotice`] into
//!   the instance-local bounded [`ParamNoticeQueue`] that
//!   `drain_param_notices` empties. Delivery is not fulfillment —
//!   the bridge rescans/clears/flushes nothing itself. Preset
//!   strings are truncated to [`WIRE_MAX_STRING_BYTES`] at a char
//!   boundary.
//! - `open_gui`/`close_gui` drive the plugin's `clap.ext.gui`
//!   extension through the `PluginGui` host calls (design
//!   `f0fccbd03243:docs/designs/issue-389-clap-l0-editor-attach.md`): Windows
//!   `win32` embedded attach only. A plugin without the extension,
//!   or without `win32` embedded support, answers `Unsupported`;
//!   lifecycle misuse (pre-`init` open, double open) answers
//!   `PluginFailed`; hook declines answer `PluginFailed` after a
//!   symmetric `destroy` rollback.
//! - `send_gui_key`/`set_gui_focus`/`set_gui_focus_target`/
//!   `set_gui_popup` deliver through the private
//!   `ruviform.editor-ops` extension (Issue #630 K1 —
//!   `clap.ext.gui` carries no key/focus/popup verbs, so a
//!   ruviform-namespaced seam is queried per verb via
//!   `get_extension`): a plugin without the seam answers the honest
//!   `Unsupported`, the same as a closed GUI; a declined vtable
//!   call answers `PluginFailed`; an unrepresentable value
//!   (supplementary-plane `key`, unknown direction/target/kind)
//!   answers `InvalidValue` host-side. `GuiFocusTarget::HostWindow`
//!   is the adapter-side leg — on Windows, verify the session-redeemed
//!   container HWND (`gui_parent`) has focus before notifying the
//!   plugin via `apply_focus(false, Editor)`. Key delivery is synthetic.
//! - `create_sendable` keeps its `None` default — `PluginInstance` is
//!   `!Send`/`!Sync` (`PhantomData<*const ()>`), so no `Send` instance
//!   can be honestly produced.
//! - A block whose declared length falls outside the negotiated
//!   `[min_frames, max_frames]` bound — `0 < min` included — or
//!   `process` outside the started state, answers
//!   `ProcessStatus::Error`.
//! - A wired channel whose slice length differs from the declared
//!   block length violates the neutral equal-length contract — a
//!   caller bug answered `ProcessStatus::Error`, never silently
//!   clamped.
//! - `steady_time` is always `None` — no monotonic counter is
//!   tracked; `transport` is `None` only when the caller supplies no
//!   [`TransportInfo`] snapshot (the free-running boundary).
//! - The public bus table is the faithful audio-ports topology
//!   projection captured once after successful `init`, not a multi-bus
//!   processing capability claim. A missing `clap.ext.audio-ports`
//!   extension is `Some(&[])` ("declared none") because the CLAP
//!   extension contract defines such a plugin as having no audio ports;
//!   a present but inconsistent or unrepresentable table is
//!   `None`/unavailable instead. ABI port names are dynamic and do not
//!   satisfy `BusDescriptor.name`'s `'static` ownership contract, so
//!   v1 projects every name as the empty string. CLAP audio ports have
//!   no host activation flag, so presence in the table means the port
//!   is available and `enabled` is `true`.
//! - Plugin-reported enumeration counts (descriptors, params, audio
//!   ports, per-port channels) are clamped to `MAX_SCAN_*` caps before
//!   they can size an allocation or a scan loop.

mod notes;
pub use notes::{L0Note, L0NoteDialect, L0NoteSession, TimedNote};

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_void};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use clack_common::events::event_types::{
    Midi2Event, MidiEvent as ClapMidiEvent, NoteOffEvent, NoteOnEvent, ParamValueEvent,
    TransportEvent, TransportFlags,
};
use clack_common::events::io::{EventBuffer, OutputEventBuffer, OutputEvents, TryPushError};
use clack_common::events::spaces::CoreEventSpace;
use clack_common::events::{EventFlags, EventHeader, Match, Pckn, UnknownEvent};
use clack_common::extensions::{Extension, PluginExtensionSide, RawExtension};
use clack_common::process::ProcessStatus as ClapProcessStatus;
use clack_common::utils::{ClapId, FixedPoint};
use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfoBuffer, AudioPortType, PluginAudioPorts,
};
use clack_extensions::gui::{
    GuiApiType, GuiConfiguration, GuiSize as ClapGuiSize, HostGui, HostGuiImpl, PluginGui, Window,
};
use clack_extensions::latency::{HostLatency, HostLatencyImpl, PluginLatency};
use clack_extensions::params::{
    HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags, ParamInfoBuffer,
    ParamInfoFlags, ParamRescanFlags, PluginParams,
};
use clack_extensions::preset_discovery::preset_data::Location;
use clack_extensions::preset_discovery::{HostPresetLoad, HostPresetLoadImpl};
use clack_extensions::state::{HostState, HostStateImpl, PluginState};
use clack_extensions::tail::{HostTail, HostTailImpl, PluginTail};
use clack_host::entry::{PluginEntry, PluginEntryError};
use clack_host::host::{
    HostError as ClackHostError, HostExtensions, HostHandlers, HostInfo, MainThreadHandler,
    SharedHandler,
};
use clack_host::plugin::{
    PluginDescriptor as ClapPluginDescriptor, PluginInstance, PluginMainThreadHandle,
    PluginSharedHandle,
};
use clack_host::process::audio_buffers::{
    AudioPortBuffer, AudioPortBufferType, AudioPorts, InputChannel,
};
use clack_host::process::{
    PluginAudioConfiguration, PluginAudioProcessor, StoppedPluginAudioProcessor,
};
use clack_plugin::extensions::prelude::clap_plugin;
use clap_sys::ext::gui::clap_plugin_gui;

use ruviform_audio_core::ChannelLayout;
use ruviform_media_core::{
    MidiEvent, MidiGroup, MidiKind, MidiValue, TransportStatus, UmpEncode, UmpEncoder,
};
use ruviform_plugin_core::wire::{WIRE_MAX_FRAMES, WIRE_MAX_STRING_BYTES};
use ruviform_plugin_core::{
    ActivationFacts, AdapterLoadProvenance, BufferView, BufferViewMut, BusDescriptor, BusDirection,
    BusRole, ClearAspects, ControlService, DeclaredTail, DirtyNotice, DirtyNoticeQueue,
    ErasedAudioPlugin, ErasedControlPlugin, ErasedPlugin, Event, EventKind, EventList,
    GuiFocusTarget, GuiHandle, GuiKeyDirection, GuiKeyEvent, GuiPopupKind, GuiRequest, GuiSize,
    HostError, HostInput, HostOutput, LifecycleState, ParamFlags, ParamId, ParamInfo,
    ParamInfoOwned, ParamNotice, ParamNoticeQueue, ParamQuantization, ParentLease,
    PluginArtifactIdentity, PluginDescriptor, PluginFactory, PluginInstanceFaces, PrepareError,
    PresetLocation, ProcessConfig, ProcessContext, ProcessResult, ProcessStatus, ProcessorLatency,
    RescanAspects, ServiceToken, StateCaptureCapability, StateCaptureContext, StateCaptureResponse,
    StateCaptureScope, TailFact, TransportInfo, erase_faces, resolve_workspace_fixture_artifact,
    sha256_hex, sort_events_by_frame_offset,
};

use crate::adapt::{
    UmpDecoderPool, decode_clap_midi, translate_output_event, translate_output_notice,
};

/// Input must fit the entire L1 wire batch, including priming and authored
/// events sharing offsets with grid points. Output retains its own bound.
const MAX_INPUT_EVENTS: usize = crate::adapt::MAX_EVENTS_PER_BLOCK;
/// Maximum output reports accepted from a plugin in one callback.
const MAX_EVENTS_PER_BLOCK: usize = 256;

/// Defensive caps on plugin-reported enumeration counts. `count()` /
/// `channel_count` come from loaded plugin code — untrusted: a garbage
/// value would turn `Vec::with_capacity`/`vec![…]` into an abort, so
/// every scan-side allocation and `get_info` loop clamps first. The
/// magnitudes sit well above any honest plugin (a factory advertising
/// more than this keeps only its leading entries — the same
/// truncation the wire protocol's own `WIRE_MAX_*` ceilings impose
/// downstream).
const MAX_SCAN_DESCRIPTORS: u32 = 1_024;
/// See [`MAX_SCAN_DESCRIPTORS`].
const MAX_SCAN_PARAMS: u32 = 4_096;
/// See [`MAX_SCAN_DESCRIPTORS`].
const MAX_SCAN_PORTS: u32 = 64;
/// See [`MAX_SCAN_DESCRIPTORS`].
const MAX_SCAN_CHANNELS: u32 = 64;

/// Defensive iteration bound for faithful public bus enumeration. This
/// is deliberately separate from the `MAX_SCAN_*` clamps used to size
/// prepare scratch: a plugin exceeding it makes the whole public table
/// unavailable instead of publishing a truncated topology.
const MAX_ENUMERATED_AUDIO_PORTS: u32 = 1_024;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why loading or driving a CLAP plugin through the bridge failed.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy — new variants may be added without breaking downstream
/// `match` arms.
///
/// **RT contract:** non-RT only — load/scan/instantiate errors.
#[non_exhaustive]
#[derive(Debug)]
pub enum ClapHostError {
    /// `PluginEntry::load` failed — dlopen error, missing or
    /// incompatible `clap_entry`, or entry init failure. Carries the
    /// underlying error erased as `Box<dyn Error>`: diagnostics survive
    /// through `Display`/`source()` while no binding-crate type appears
    /// in the public signature (crate policy).
    Entry(Box<dyn std::error::Error + Send + Sync + 'static>),
    /// The entry does not expose a `clap_plugin_factory` — a
    /// misbehaving or non-plugin binary.
    MissingPluginFactory,
    /// A scanned descriptor lacks its mandatory `id` field — the
    /// plugin cannot be addressed for instantiation.
    MissingPluginId,
    /// Instantiation or a lifecycle call into the plugin failed —
    /// same erased payload as [`Self::Entry`].
    Instance(Box<dyn std::error::Error + Send + Sync + 'static>),
}

impl ClapHostError {
    /// Erases a `clack` entry error into the opaque [`Self::Entry`]
    /// payload — conversion lives on the crate side so the public
    /// surface never names a binding-crate type (no public
    /// `From<PluginEntryError>` impl).
    fn entry(error: PluginEntryError) -> Self {
        Self::Entry(Box::new(error))
    }
}

impl fmt::Display for ClapHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry(error) => write!(f, "CLAP entry load failed: {error}"),
            Self::MissingPluginFactory => f.write_str("entry exposes no clap_plugin_factory"),
            Self::MissingPluginId => f.write_str("scanned descriptor lacks a plugin id"),
            Self::Instance(error) => write!(f, "CLAP instance error: {error}"),
        }
    }
}

impl std::error::Error for ClapHostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Entry(error) | Self::Instance(error) => Some(&**error),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Bounded intern-once helpers
// ---------------------------------------------------------------------------

/// Materializes a `&'static str` for one scanned string — see the
/// module-level intern-once policy for why this leak is sanctioned.
/// Empty input returns the `'static` literal without leaking.
fn intern_str(text: &str) -> &'static str {
    if text.is_empty() {
        ""
    } else {
        String::leak(text.to_owned())
    }
}

/// `intern_str` over a `&CStr` — lossy UTF-8, bounded once.
fn intern_cstr(text: &CStr) -> &'static str {
    intern_str(&text.to_string_lossy())
}

/// `intern_str` over a `&[u8]` (CLAP metadata byte fields) — lossy
/// UTF-8, bounded once.
fn intern_bytes(bytes: &[u8]) -> &'static str {
    intern_str(&String::from_utf8_lossy(bytes))
}

/// Maps one scanned `clap_plugin_descriptor` to the neutral
/// [`PluginDescriptor`], interning every field once. `features` keep
/// their declared order.
fn intern_descriptor(raw: &ClapPluginDescriptor, id: &CStr) -> PluginDescriptor {
    let features: Vec<&'static str> = raw.features().map(intern_cstr).collect();
    PluginDescriptor {
        id: intern_cstr(id),
        name: intern_cstr(raw.name().unwrap_or(c"")),
        vendor: intern_cstr(raw.vendor().unwrap_or(c"")),
        version: intern_cstr(raw.version().unwrap_or(c"")),
        features: if features.is_empty() {
            &[]
        } else {
            features.leak()
        },
    }
}

// ---------------------------------------------------------------------------
// Host callbacks
// ---------------------------------------------------------------------------

/// Upper bound of queued plugin→host GUI requests — the
/// `clap_host_gui` verbs are `[thread-safe]` and may enqueue from any
/// thread, so an undrained backlog is a defined refusal rather than
/// unbounded growth.
const MAX_GUI_REQUESTS: usize = 64;

/// Shared pending GUI-request queue — the plugin's `clap_host_gui`
/// verbs enqueue here from arbitrary threads; the session layer
/// drains through `ClapPlugin::drain_gui_requests` and adjudicates
/// each [`GuiRequest`] (Issue #873).
type GuiRequestQueue = Arc<Mutex<VecDeque<GuiRequest>>>;

/// Shared pending dirty-notification queue — the plugin's
/// `clap_host_state` `mark_dirty` enqueues here on the `[main-thread]`
/// surface; `ClapPlugin::drain_dirty_notices` empties it on the
/// host's pull cadence (Issue #891).
type DirtyNoticeQueueShared = Arc<Mutex<DirtyNoticeQueue>>;

/// Shared pending param-notification queue — the plugin's
/// `clap_host_params` (`rescan`/`clear` `[main-thread]`,
/// `request_flush` `[thread-safe]`) and `clap_host_preset_load`
/// (`loaded`/`on_error` `[main-thread]`) verbs enqueue here;
/// `ClapPlugin::drain_param_notices` empties it on the host's pull
/// cadence (Issue #912). Never touched on the `process` path — RT
/// gesture notices ride `ClapPlugin::pending_param_notices`.
type ParamNoticeQueueShared = Arc<Mutex<ParamNoticeQueue>>;

/// The bridge's `[thread-safe]` host handler — acknowledges the
/// plugin's restart/process/callback requests without acting on them
/// (the runner drives everything from its single command thread) and
/// queues `clap_host_gui` requests for the session layer.
struct BridgeShared {
    requests: Requests,
    facts: Arc<ActivationFacts>,
    /// The instance's pending GUI-request queue — shared with the
    /// owning `ClapPlugin`; a throwaway instance (param enumeration)
    /// owns a dead-end queue.
    gui_requests: GuiRequestQueue,
    /// The instance's pending dirty-notification queue — shared with
    /// the owning `ClapPlugin`; a throwaway instance owns a dead-end
    /// queue the same way.
    dirty_notices: DirtyNoticeQueueShared,
    /// The instance's pending param-notification queue — shared with
    /// the owning `ClapPlugin`; dead-ended the same way for a
    /// throwaway instance.
    param_notices: ParamNoticeQueueShared,
}

impl BridgeShared {
    /// A handler with a fresh queue — `init` passes the owning
    /// plugin's queue instead (`enumerate_params`'s throwaway).
    fn new() -> Self {
        Self {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::new(Mutex::new(VecDeque::new())),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
        }
    }

    /// Enqueues one param notice into the bounded queue — a poisoned
    /// lock takes the defined drop (the `mark_dirty` precedent: never
    /// a fabricated ack of delivery).
    fn enqueue_param_notice(&self, notice: ParamNotice) {
        if let Ok(mut queue) = self.param_notices.lock() {
            queue.enqueue(notice);
        }
    }

    /// Bounded enqueue — `false` when the queue is full or the lock
    /// poisoned: `request_*` maps it to the honest `Err`/`false`,
    /// notifications take the defined drop.
    fn enqueue(&self, request: GuiRequest) -> bool {
        let Ok(mut queue) = self.gui_requests.lock() else {
            return false;
        };
        if queue.len() >= MAX_GUI_REQUESTS {
            return false;
        }
        queue.push_back(request);
        true
    }
}

const CALLBACK: u8 = 1;
const RESTART: u8 = 2;
const PROCESS: u8 = 4;
const REQUESTS: u8 = CALLBACK | RESTART | PROCESS;
// Preserve declaration invalidation through a service, even if a control
// consumer has yet to observe it. Only a new activation clears this latch.
const RESTART_DIRTY: u8 = 8;

#[derive(Default, Clone)]
struct Requests(Arc<std::sync::atomic::AtomicU8>);
impl Requests {
    fn token(&self) -> ServiceToken {
        ServiceToken::new(Arc::clone(&self.0), REQUESTS)
    }
    fn notify(&self, bit: u8) {
        self.0.fetch_or(bit, Ordering::Release);
    }
    fn begin_activation(&self) {
        self.0.fetch_and(!RESTART_DIRTY, Ordering::AcqRel);
    }
    fn dirty(&self) -> bool {
        self.0.load(Ordering::Acquire) & RESTART_DIRTY != 0
    }
    fn service(&self, callback: impl FnOnce()) -> Option<ControlService> {
        let bits = self.0.fetch_and(!REQUESTS, Ordering::AcqRel) & REQUESTS;
        if bits == 0 {
            return None;
        }
        if bits & CALLBACK != 0 {
            callback();
        }
        Some(ControlService {
            callback_dispatched: bits & CALLBACK != 0,
            restart_requested: bits & RESTART != 0,
            process_requested: bits & PROCESS != 0,
        })
    }
}

impl SharedHandler<'_> for BridgeShared {
    fn request_restart(&self) {
        self.requests.notify(RESTART | RESTART_DIRTY);
    }
    fn request_process(&self) {
        self.requests.notify(PROCESS);
    }
    fn request_callback(&self) {
        self.requests.notify(CALLBACK);
    }
}

/// `ClapPlugin::drain_gui_requests`' body — moves the shared
/// queue's pending plugin→host requests into `out` (Issue #873). A
/// poisoned lock yields nothing: the queue's contents survive
/// behind `into_inner`, but a panic while holding it would already
/// have left the adapter undefined — the honest answer is silence.
fn drain_gui_request_queue(queue: &GuiRequestQueue, out: &mut Vec<GuiRequest>) {
    if let Ok(mut queue) = queue.lock() {
        out.extend(queue.drain(..));
    }
}

/// `ClapPlugin::drain_dirty_notices`' body — moves the shared
/// queue's pending plugin→host dirty notifications into `out`
/// (Issue #891). A poisoned lock yields nothing: same honest-silence
/// rule as [`drain_gui_request_queue`].
fn drain_dirty_notice_queue(queue: &DirtyNoticeQueueShared, out: &mut Vec<DirtyNotice>) {
    if let Ok(mut queue) = queue.lock() {
        queue.drain(out);
    }
}

/// The shared half of `ClapPlugin::drain_param_notices` — moves the
/// queue's pending main-thread/lifecycle param notices into `out`
/// (Issue #912). A poisoned lock yields nothing: same honest-silence
/// rule as [`drain_gui_request_queue`].
fn drain_param_notice_queue(queue: &ParamNoticeQueueShared, out: &mut Vec<ParamNotice>) {
    if let Ok(mut queue) = queue.lock() {
        queue.drain(out);
    }
}

/// CLAP `clap_param_rescan_flags` → [`RescanAspects`] bit pairs.
const RESCAN_ASPECT_MAP: [(u32, u32); 4] = [
    (
        ParamRescanFlags::VALUES.bits(),
        RescanAspects::VALUES.bits(),
    ),
    (ParamRescanFlags::INFO.bits(), RescanAspects::INFO.bits()),
    (ParamRescanFlags::TEXT.bits(), RescanAspects::TEXT.bits()),
    (ParamRescanFlags::ALL.bits(), RescanAspects::ALL.bits()),
];

/// CLAP `clap_param_clear_flags` → [`ClearAspects`] bit pairs —
/// `CLAP_PARAM_CLEAR_ALL` names both references.
const CLEAR_ASPECT_MAP: [(u32, u32); 3] = [
    (
        ParamClearFlags::ALL.bits(),
        ClearAspects::AUTOMATION.bits() | ClearAspects::MODULATION.bits(),
    ),
    (
        ParamClearFlags::AUTOMATIONS.bits(),
        ClearAspects::AUTOMATION.bits(),
    ),
    (
        ParamClearFlags::MODULATIONS.bits(),
        ClearAspects::MODULATION.bits(),
    ),
];

/// Maps a CLAP flag word onto neutral aspect bits through `map` — a
/// source bit no entry names collapses into `other`, the honest lossy
/// terminal (clack 0.2.0 truncates unknown bits before the host
/// callback, so `other` only fires for a retained-bits flag value).
fn map_aspect_bits(source: u32, map: &[(u32, u32)], other: u32) -> u32 {
    let mut mapped = 0;
    let mut unmapped = source;
    for &(clap, neutral) in map {
        if source & clap != 0 {
            mapped |= neutral;
        }
        unmapped &= !clap;
    }
    if unmapped == 0 {
        mapped
    } else {
        mapped | other
    }
}

/// A plugin-supplied C string as an owned notice payload — lossy
/// UTF-8 (the `intern_cstr` rule), truncated at a char boundary to
/// [`WIRE_MAX_STRING_BYTES`]. The wire encode does not bound strings,
/// so an over-long payload would make the peer reject the whole
/// frame; the delivered prefix is the honest loss.
fn bounded_notice_string(text: &CStr) -> String {
    let text = text.to_string_lossy();
    let mut end = text
        .len()
        .min(usize::try_from(WIRE_MAX_STRING_BYTES).unwrap_or(usize::MAX));
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// `clap_preset_discovery_location` → [`PresetLocation`], the path
/// bounded by [`bounded_notice_string`].
fn preset_location(location: Location<'_>) -> PresetLocation {
    match location {
        Location::Plugin => PresetLocation::Plugin,
        Location::File { path } => PresetLocation::File {
            path: bounded_notice_string(path),
        },
    }
}

impl HostGuiImpl for BridgeShared {
    /// The plugin's resize constraints changed — a notification with
    /// no verdict; a full queue takes the defined drop.
    fn resize_hints_changed(&self) {
        let _ = self.enqueue(GuiRequest::ResizeHintsChanged);
    }

    /// `Ok` is the enqueue ack — the CLAP async-ack contract: the
    /// session adjudicates the drained request and answers through
    /// the plugin's `set_size`. A full queue declines honestly.
    fn request_resize(&self, new_size: ClapGuiSize) -> Result<(), ClackHostError> {
        if self.enqueue(GuiRequest::Resize {
            size: GuiSize {
                width: f64::from(new_size.width),
                height: f64::from(new_size.height),
            },
        }) {
            Ok(())
        } else {
            Err(ClackHostError::Message("GUI request queue full"))
        }
    }

    /// See [`Self::request_resize`] — the enqueue ack contract.
    fn request_show(&self) -> Result<(), ClackHostError> {
        if self.enqueue(GuiRequest::Show) {
            Ok(())
        } else {
            Err(ClackHostError::Message("GUI request queue full"))
        }
    }

    /// See [`Self::request_resize`] — the enqueue ack contract.
    fn request_hide(&self) -> Result<(), ClackHostError> {
        if self.enqueue(GuiRequest::Hide) {
            Ok(())
        } else {
            Err(ClackHostError::Message("GUI request queue full"))
        }
    }

    /// The plugin's floating window closed or its GUI connection was
    /// lost — a notification; a full queue takes the defined drop.
    fn closed(&self, was_destroyed: bool) {
        let _ = self.enqueue(GuiRequest::Closed { was_destroyed });
    }
}

impl HostParamsImplShared for BridgeShared {
    /// `request_flush` — the bridge owns no flush verb, so the
    /// request is delivered as [`ParamNotice::FlushRequested`] only;
    /// a consumer answers it by draining the report surfaces.
    fn request_flush(&self) {
        self.enqueue_param_notice(ParamNotice::FlushRequested);
    }
}

/// Audio-thread tail invalidation; never queries the plugin.
struct BridgeAudioProcessor(Arc<ActivationFacts>);
impl HostTailImpl for BridgeAudioProcessor {
    fn changed(&mut self) {
        self.0.invalidate_tail();
    }
}
impl HostLatencyImpl for BridgeMainThread<'_> {
    fn changed(&self) {
        self.shared.facts.invalidate_latency();
    }
}

impl clack_host::host::AudioProcessorHandler<'_> for BridgeAudioProcessor {}

/// The bridge's `[main-thread]` host handler — carries the
/// `clap_host_state` `mark_dirty` surface (Issue #891) and the
/// `clap_host_params`/`clap_host_preset_load` notification surface
/// (Issue #912) back to the instance-local queues the owning
/// `ClapPlugin` drains.
struct BridgeMainThread<'a> {
    /// The instance's `[thread-safe]` shared handler — borrows the
    /// same `BridgeShared` the instance constructs it with.
    shared: &'a BridgeShared,
}

impl<'a> MainThreadHandler<'a> for BridgeMainThread<'a> {}

impl HostStateImpl for BridgeMainThread<'_> {
    /// `mark_dirty` latches the dirty flag — the call carries no
    /// payload and CLAP declares a parameter change implicitly
    /// dirties the state, so [`DirtyNotice::StateDirty`] is the whole
    /// notice. A poisoned lock takes the defined drop — the queue
    /// stays honest (never a fabricated ack of delivery).
    fn mark_dirty(&self) {
        if let Ok(mut queue) = self.shared.dirty_notices.lock() {
            queue.enqueue(DirtyNotice::StateDirty);
        }
    }
}

impl HostParamsImplMainThread for BridgeMainThread<'_> {
    /// `rescan` → [`ParamNotice::RescanRequested`] — delivery, not
    /// fulfillment: the consumer re-reads through the report
    /// surfaces.
    fn rescan(&self, flags: ParamRescanFlags) {
        let aspects = map_aspect_bits(
            flags.bits(),
            &RESCAN_ASPECT_MAP,
            RescanAspects::OTHER.bits(),
        );
        self.shared
            .enqueue_param_notice(ParamNotice::RescanRequested {
                aspects: RescanAspects::from_bits_retain(aspects),
            });
    }

    /// `clear` → [`ParamNotice::ClearReferences`]. `ClapId` cannot
    /// hold `CLAP_INVALID_ID` — clack rejects it before this call.
    fn clear(&self, param_id: ClapId, flags: ParamClearFlags) {
        let aspects = map_aspect_bits(flags.bits(), &CLEAR_ASPECT_MAP, ClearAspects::OTHER.bits());
        self.shared
            .enqueue_param_notice(ParamNotice::ClearReferences {
                param_id: ParamId(param_id.get()),
                aspects: ClearAspects::from_bits_retain(aspects),
            });
    }
}

impl HostPresetLoadImpl for BridgeMainThread<'_> {
    /// `on_error` → [`ParamNotice::PresetLoadFailed`] — strings are
    /// bounded by [`bounded_notice_string`].
    fn on_error(
        &self,
        location: Location,
        load_key: Option<&CStr>,
        os_error: i32,
        message: Option<&CStr>,
    ) {
        self.shared
            .enqueue_param_notice(ParamNotice::PresetLoadFailed {
                location: preset_location(location),
                load_key: load_key.map(bounded_notice_string),
                os_error,
                message: message.map(bounded_notice_string),
            });
    }

    /// `loaded` → [`ParamNotice::PresetLoaded`].
    fn loaded(&self, location: Location, load_key: Option<&CStr>) {
        self.shared.facts.invalidate_generation();
        self.shared.enqueue_param_notice(ParamNotice::PresetLoaded {
            location: preset_location(location),
            load_key: load_key.map(bounded_notice_string),
        });
    }
}

/// Handler-type bundle tying
/// `BridgeShared`/`BridgeMainThread`/`BridgeAudioProcessor` together
/// for [`PluginInstance`].
struct BridgeHandlers;

impl HostHandlers for BridgeHandlers {
    type Shared<'a> = BridgeShared;
    type MainThread<'a> = BridgeMainThread<'a>;
    type AudioProcessor<'a> = BridgeAudioProcessor;

    fn declare_extensions(builder: &mut HostExtensions<Self>, _shared: &BridgeShared) {
        // `HostGui` — the plugin→host GUI request channel (Issue #873);
        // `BridgeShared`'s `HostGuiImpl` queues every verb for the
        // session's drain→arbitration loop. `HostState` — the
        // plugin→host dirty-notification channel (Issue #891);
        // `BridgeMainThread`'s `HostStateImpl` latches `mark_dirty`
        // into the instance's pull-drained queue. `HostParams` +
        // `HostPresetLoad` — the plugin→host param notification
        // channel (Issue #912); `rescan`/`clear`/`request_flush`/
        // `loaded`/`on_error` enqueue `ParamNotice`s. Still not
        // `HostThreadCheck` — see the module-level thread-check
        // policy: absence of the extension is the honest answer, and
        // the fixture's `None` fallback keeps behavior unchanged.
        builder.register::<HostGui>();
        builder.register::<HostState>();
        builder.register::<HostParams>();
        builder.register::<HostPresetLoad>();
        builder.register::<HostLatency>();
        builder.register::<HostTail>();
    }
}

/// The host identity presented to loaded plugins.
fn bridge_host_info() -> HostInfo {
    // `HostInfo::new` fails only on interior NULs — every argument is a
    // NUL-free literal or `CARGO_PKG_VERSION` (NUL-free by cargo).
    HostInfo::new(
        "ruviform-clap-host",
        "Ruviform",
        "",
        env!("CARGO_PKG_VERSION"),
    )
    .expect("host info fields are NUL-free")
}

// ---------------------------------------------------------------------------
// Library / descriptor scan
// ---------------------------------------------------------------------------

/// A loaded `.clap` shared object: wraps [`PluginEntry`] and carries
/// the load-time descriptor scan (interned once — see module docs).
///
/// The entry handle is `Arc`-backed; factories and instances clone it
/// so the library stays mapped for as long as anything derived from it
/// lives (clack keeps the provider alive per instance).
pub struct ClapLibrary {
    entry: PluginEntry,
    host_info: HostInfo,
    /// Index-aligned with `descriptors` — the instantiation id for each
    /// scanned plugin.
    plugin_ids: Box<[CString]>,
    /// Cached, interned-once descriptors — `descriptors()` returns this
    /// slice verbatim.
    descriptors: Vec<PluginDescriptor>,
    /// Index-aligned with `descriptors` — the interned param table per
    /// scanned plugin, enumerated once at load (see `enumerate_params`
    /// for why discovery needs a throwaway instance).
    params_tables: Vec<&'static [ParamInfo]>,
    /// Lowercase SHA-256 of the file bytes at the path this library was
    /// loaded from, measured after a successful load. `None` means the
    /// measurement was unavailable; it is not a registration declaration.
    artifact_sha256: Option<String>,
}

impl ClapLibrary {
    /// Loads a `.clap` shared object and performs the descriptor scan.
    ///
    /// **RT contract:** non-RT only — dlopen, entry init, factory scan.
    ///
    /// Note: on macOS `PluginEntry::load` performs `.clap` *bundle*
    /// resolution, while the fixture/runner convention resolves the
    /// raw `.dylib` — that path is exercised on Windows/Linux and
    /// remains unverified on macOS.
    ///
    /// # Errors
    ///
    /// [`ClapHostError::Entry`] when the file cannot be loaded or its
    /// `clap_entry` is missing/incompatible;
    /// [`ClapHostError::MissingPluginFactory`] when the entry exposes
    /// no plugin factory; [`ClapHostError::MissingPluginId`] when a
    /// scanned descriptor has no `id`.
    #[expect(unsafe_code)]
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ClapHostError> {
        // SAFETY: `PluginEntry::load` maps an external shared object
        // into this process — loading arbitrary plugin code is the
        // caller's contract (the same boundary as the OFX adapter's
        // `load_library`). The resulting entry is only exercised
        // through clack's checked APIs, and `host` keeps this the
        // crate's single unsafe boundary.
        let entry = unsafe { PluginEntry::load(path.as_ref()) }.map_err(ClapHostError::entry)?;
        let artifact_sha256 = std::fs::read(path.as_ref())
            .ok()
            .map(|bytes| sha256_hex(&bytes));
        Self::from_entry(entry, artifact_sha256)
    }

    /// Descriptor + params scan shared by `load` — queries the
    /// entry's `clap_plugin_factory` once, interns every returned
    /// `clap_plugin_descriptor`, and enumerates each plugin's param
    /// table here (once per load — `factories()` only reads the
    /// cache, so repeated calls neither re-instantiate a throwaway
    /// plugin nor leak a fresh table).
    fn from_entry(
        entry: PluginEntry,
        artifact_sha256: Option<String>,
    ) -> Result<Self, ClapHostError> {
        let factory = entry
            .get_plugin_factory()
            .ok_or(ClapHostError::MissingPluginFactory)?;

        let host_info = bridge_host_info();
        let mut plugin_ids = Vec::new();
        let mut descriptors = Vec::new();
        let mut params_tables = Vec::new();
        // `plugin_count` is plugin-reported — `.take` bounds the scan
        // (and the per-descriptor intern/instantiate cost) before it
        // can run away.
        for raw in factory
            .plugin_descriptors()
            .take(usize::try_from(MAX_SCAN_DESCRIPTORS).unwrap_or(usize::MAX))
        {
            let id = raw.id().ok_or(ClapHostError::MissingPluginId)?;
            plugin_ids.push(id.to_owned());
            descriptors.push(intern_descriptor(raw, id));
            params_tables.push(enumerate_params(&entry, id, &host_info));
        }
        Ok(Self {
            entry,
            host_info,
            plugin_ids: plugin_ids.into_boxed_slice(),
            descriptors,
            params_tables,
            artifact_sha256,
        })
    }

    /// The descriptors scanned at load time, in declaration order —
    /// the cached, interned slice (identical on every call; no re-scan
    /// or per-call leak growth).
    ///
    /// **RT contract:** non-RT only — borrowed cached slice.
    #[must_use]
    pub fn descriptors(&self) -> &[PluginDescriptor] {
        &self.descriptors
    }

    /// One bridge factory per scanned descriptor. Param tables come
    /// from the load-time enumeration cache (index-aligned with
    /// `descriptors`) so [`Plugin::params`] works at every lifecycle
    /// point including pre-`init`.
    ///
    /// **RT contract:** non-RT only — allocates the factory vec; no
    /// plugin instantiation or metadata scan happens here.
    #[must_use]
    pub fn factories(&self) -> Vec<ClapPluginFactory> {
        self.descriptors
            .iter()
            .zip(self.plugin_ids.iter())
            .zip(self.params_tables.iter())
            .map(|((&descriptor, plugin_id), &params)| ClapPluginFactory {
                descriptor,
                params,
                entry: self.entry.clone(),
                plugin_id: plugin_id.clone(),
                host_info: self.host_info.clone(),
                artifact_sha256: self.artifact_sha256.clone(),
            })
            .collect()
    }
}

/// Enumerates the plugin's `params` extension into an interned neutral
/// [`ParamInfo`] table.
///
/// Params discovery needs a live instance (`clap_plugin_params` is an
/// instance extension), so a throwaway [`PluginInstance`] is created —
/// bounded once per descriptor at `ClapLibrary::load` and dropped
/// immediately. A plugin that cannot instantiate, or that lacks the
/// extension, gets an honest empty table; the real failure surfaces at
/// [`Plugin::init`] instead of being fabricated here.
///
/// `unit` is always `""` — `clap_param_info` has no unit field, so the
/// table carries the honest synthetic value rather than a filler.
fn enumerate_params(
    entry: &PluginEntry,
    plugin_id: &CStr,
    host_info: &HostInfo,
) -> &'static [ParamInfo] {
    let Ok(mut instance) = PluginInstance::<BridgeHandlers>::new(
        |()| BridgeShared::new(),
        |shared| BridgeMainThread { shared },
        entry,
        plugin_id,
        host_info,
    ) else {
        return &[];
    };
    let handle = instance.plugin_handle();
    let Some(params) = handle.get_extension::<PluginParams>() else {
        return &[];
    };
    // `count` is plugin-reported — clamp before it sizes the
    // allocation or the `get_info` scan loop.
    let count = params.count(&handle).min(MAX_SCAN_PARAMS);
    let mut infos = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for index in 0..count {
        let mut buffer = ParamInfoBuffer::new();
        let Some(info) = params.get_info(&handle, index, &mut buffer) else {
            continue;
        };
        infos.push(ParamInfo {
            id: ParamId(info.id.get()),
            name: intern_bytes(info.name),
            unit: "",
            min_value: info.min_value,
            max_value: info.max_value,
            default_value: info.default_value,
            flags: map_param_flags(info.flags),
        });
    }
    infos.leak()
}

/// Clack maps a missing `count` callback to zero. A complete scan must
/// distinguish that malformed extension from an actual empty table.
#[derive(Clone, Copy)]
struct ScanParams(Option<PluginParams>);

// SAFETY: this is the same clap.params vtable as PluginParams.
#[expect(unsafe_code)]
unsafe impl Extension for ScanParams {
    const IDENTIFIERS: &[&CStr] = PluginParams::IDENTIFIERS;
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        type Count = unsafe extern "C" fn(*const clap_plugin) -> u32;
        // SAFETY: count is the first field of the repr(C) clap_plugin_params
        // returned by this live instance under the standard extension id.
        let count = unsafe { raw.as_ptr().cast::<Option<Count>>().read() };
        // SAFETY: raw is the same standard extension, not a different table.
        Self(count.map(|_| unsafe { PluginParams::from_raw(raw) }))
    }
}

/// `clap_param_info.flags` → neutral [`ParamFlags`]. CLAP-only
/// refinements (per-channel/key/note-id/port variants, `IS_PERIODIC`,
/// `REQUIRES_PROCESS`) have no neutral counterpart and are dropped —
/// the v1 defined boundary. `IS_ENUM` sets no flag bit; it is reported
/// through [`map_param_quantization`] instead.
fn map_param_flags(flags: ParamInfoFlags) -> ParamFlags {
    let mut mapped = ParamFlags::NONE;
    if flags.contains(ParamInfoFlags::IS_AUTOMATABLE) {
        mapped = mapped.union(ParamFlags::AUTOMATABLE);
    }
    if flags.contains(ParamInfoFlags::IS_MODULATABLE) {
        mapped = mapped.union(ParamFlags::MODULATABLE);
    }
    if flags.contains(ParamInfoFlags::IS_STEPPED) {
        mapped = mapped.union(ParamFlags::STEPPED);
    }
    if flags.contains(ParamInfoFlags::IS_HIDDEN) {
        mapped = mapped.union(ParamFlags::HIDDEN);
    }
    if flags.contains(ParamInfoFlags::IS_READONLY) {
        mapped = mapped.union(ParamFlags::READONLY);
    }
    if flags.contains(ParamInfoFlags::IS_BYPASS) {
        mapped = mapped.union(ParamFlags::BYPASS);
    }
    mapped
}

/// `clap_param_info.flags` → reported [`ParamQuantization`]
/// (design D4, Issue #318).
///
/// `IS_ENUM` names an enumeration of discrete values and maps to
/// [`ParamQuantization::Enumerated`] — the legal-value list is not
/// part of `clap_param_info`, so the kind is reported without values
/// (materialize stays an honest defined skip). `IS_STEPPED` alone
/// reports integer-valued steps *without a count* — the count is not
/// in `clap_param_info` and deriving one from the range would be a
/// guess, so the coarse kind stays on [`ParamFlags::STEPPED`] and the
/// rule stays `None`. Neither flag is the spec's continuous answer.
fn map_param_quantization(flags: ParamInfoFlags) -> Option<ParamQuantization> {
    if flags.contains(ParamInfoFlags::IS_ENUM) {
        return Some(ParamQuantization::Enumerated);
    }
    if flags.contains(ParamInfoFlags::IS_STEPPED) {
        return None;
    }
    Some(ParamQuantization::Continuous)
}

/// The declared channel count of every audio port in one direction —
/// empty for a plugin without the `audio-ports` extension.
fn port_channel_counts(handle: PluginMainThreadHandle<'_>, is_input: bool) -> Vec<u32> {
    let Some(ports) = handle.get_extension::<PluginAudioPorts>() else {
        return Vec::new();
    };
    // Plugin-reported counts are untrusted — clamp the port count and
    // each port's channel count before they size `prepare`'s scratch
    // (`MAX_SCAN_*` bounds both the alloc and this `get` loop).
    let count = ports.count(&handle, is_input).min(MAX_SCAN_PORTS);
    let mut channels = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
    for index in 0..count {
        let mut buffer = AudioPortInfoBuffer::new();
        let channel_count = ports
            .get(&handle, index, is_input, &mut buffer)
            .map_or(0, |info| info.channel_count.min(MAX_SCAN_CHANNELS));
        channels.push(channel_count);
    }
    channels
}

/// Projects one CLAP audio port onto the neutral layout vocabulary.
/// Mono and stereo are the only layouts the base `audio-ports`
/// extension can honestly determine without consulting type-specific
/// port details; count-only, custom, surround and ambisonic ports all
/// decline rather than inventing a layout.
fn layout_from_audio_port(
    channel_count: u32,
    port_type: Option<AudioPortType<'_>>,
) -> Option<ChannelLayout> {
    if port_type == Some(AudioPortType::MONO) && channel_count == 1 {
        Some(ChannelLayout::Mono)
    } else if port_type == Some(AudioPortType::STEREO) && channel_count == 2 {
        Some(ChannelLayout::Stereo)
    } else {
        None
    }
}

/// Queries the complete audio-port table on the deactivated main-thread
/// path immediately after successful `plugin.init`. Input ports precede
/// output ports, each in ascending ABI index order. A missing extension
/// is the CLAP-defined "no audio ports" answer (`Some(vec![])`); every
/// present-extension inconsistency — excessive counts, failed `get`,
/// zero channels, type/channel contradiction, or an `IS_MAIN` flag away
/// from index zero — discards the partial table and returns `None`.
fn enumerate_bus_table(handle: PluginMainThreadHandle<'_>) -> Option<Vec<BusDescriptor>> {
    let Some(ports) = handle.get_extension::<PluginAudioPorts>() else {
        return Some(Vec::new());
    };
    let mut buses = Vec::new();
    for (is_input, direction) in [(true, BusDirection::Input), (false, BusDirection::Output)] {
        let count = ports.count(&handle, is_input);
        if count > MAX_ENUMERATED_AUDIO_PORTS {
            return None;
        }
        for index in 0..count {
            let mut buffer = AudioPortInfoBuffer::new();
            let info = ports.get(&handle, index, is_input, &mut buffer)?;
            if info.channel_count == 0
                || (info.flags.contains(AudioPortFlags::IS_MAIN) && index != 0)
            {
                return None;
            }
            let layout = layout_from_audio_port(info.channel_count, info.port_type)?;
            buses.push(BusDescriptor {
                direction,
                layout,
                name: "",
                role: if info.flags.contains(AudioPortFlags::IS_MAIN) {
                    BusRole::Main
                } else {
                    BusRole::Aux
                },
                enabled: true,
            });
        }
    }
    Some(buses)
}

// ---------------------------------------------------------------------------
// Adapter provenance
// ---------------------------------------------------------------------------

/// Standard-neutral ABI identity this adapter reports through load provenance.
pub const ADAPTER_ABI: &str = "clap";

/// Adapter implementation revision reported through the rf#1071 provenance
/// query. rf#1071 defines this as this adapter crate's `CARGO_PKG_VERSION`,
/// not the caller's git checkout revision.
pub const ADAPTER_REVISION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

/// Bridge [`PluginFactory`] for one scanned descriptor — carries the
/// cached descriptor and interned param table from load/factory time.
///
/// **RT contract:** non-RT only — registration and instantiation.
pub struct ClapPluginFactory {
    descriptor: PluginDescriptor,
    params: &'static [ParamInfo],
    /// Shared handle on the loaded library — the instance created from
    /// this factory can never outlive its mapped code.
    entry: PluginEntry,
    plugin_id: CString,
    host_info: HostInfo,
    /// Artifact digest measured by this adapter at load time.
    artifact_sha256: Option<String>,
}

impl PluginFactory for ClapPluginFactory {
    fn descriptor(&self) -> PluginDescriptor {
        self.descriptor
    }

    fn adapter_load_provenance(&self) -> Option<AdapterLoadProvenance> {
        Some(AdapterLoadProvenance {
            artifact: self
                .artifact_sha256
                .clone()
                .map(PluginArtifactIdentity::BinarySha256),
            abi: ADAPTER_ABI.to_owned(),
            adapter_revision: ADAPTER_REVISION.to_owned(),
        })
    }

    fn create(&self) -> Box<dyn ErasedPlugin> {
        // The in-process host drives one instance on a single thread;
        // `erase_faces` presents the same two faces the out-of-process
        // runner splits as one `ErasedPlugin`.
        match self.create_faces() {
            Some(faces) => erase_faces(faces),
            None => unreachable!("ClapPluginFactory always produces faces"),
        }
    }

    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        let (control, audio) = self.faces();
        Some(PluginInstanceFaces {
            control: Box::new(control),
            audio: Box::new(audio),
        })
    }

    // `create_sendable` keeps its `None` default — the control face
    // is already `Send`, but the audio face owns the CLAP audio
    // processor whose thread affinity the runner pins to the command
    // thread, so a single `Send` erased plugin is not honestly
    // produced here.
}

impl ClapPluginFactory {
    fn faces(&self) -> (ClapControlPlugin, ClapAudioPlugin) {
        let shared = ClapShared::new(
            self.descriptor,
            self.params,
            self.host_info.clone(),
            self.entry.clone(),
            self.plugin_id.clone(),
        );
        (
            ClapControlPlugin::dormant(Arc::clone(&shared)),
            ClapAudioPlugin::dormant(shared),
        )
    }
}

/// Validates the neutral equal-length contract against the declared
/// block size ([`EventList::block_frames`]): every wired channel — any
/// `Some` slice within `channels()` — must carry exactly `declared`
/// frames. A `None` channel is the unconnected-pin boundary the bounce
/// maps to silence/drop, not a length violation. A `Some` channel of
/// any other length is a caller bug — `process` answers
/// `ProcessStatus::Error` rather than silently clamping.
fn channels_match_declared<I: BufferView, O: BufferViewMut>(
    inputs: &[I],
    outputs: &[O],
    declared: usize,
) -> bool {
    for bus in inputs {
        for index in 0..bus.channels() {
            if let Some(channel) = bus.channel(index)
                && channel.len() != declared
            {
                return false;
            }
        }
    }
    for bus in outputs {
        for index in 0..bus.channels() {
            if let Some(channel) = bus.channel(index)
                && channel.len() != declared
            {
                return false;
            }
        }
    }
    true
}

/// Input bounce — copy `frames` from every wired host channel into
/// scratch; a channel the host did not wire delivers silence.
fn bounce_input<I: BufferView>(scratch: &mut [Vec<Vec<f32>>], inputs: &[I], frames: usize) {
    for (port, port_scratch) in scratch.iter_mut().enumerate() {
        for (index, channel) in port_scratch.iter_mut().enumerate() {
            let buffer = &mut channel[..frames];
            match inputs.get(port).and_then(|bus| bus.channel(index)) {
                Some(source) if source.len() >= frames => {
                    buffer.copy_from_slice(&source[..frames]);
                }
                _ => buffer.fill(0.0),
            }
        }
    }
}

/// Output bounce — copy `frames` of processed scratch back to
/// host-visible channels; a channel the host did not wire is dropped
/// (unconnected-pin semantics).
fn bounce_output<O: BufferViewMut>(scratch: &[Vec<Vec<f32>>], outputs: &mut [O], frames: usize) {
    for (port, port_scratch) in scratch.iter().enumerate() {
        let Some(bus) = outputs.get_mut(port) else {
            break;
        };
        for (index, channel) in port_scratch.iter().enumerate() {
            if let Some(target) = bus.channel_mut(index) {
                let len = target.len().min(frames);
                target[..len].copy_from_slice(&channel[..len]);
            }
        }
    }
}

/// Canonical `u32` scale-to-max → CLAP `[0.0, 1.0]` unit value —
/// `v / u32::MAX` in `f64` (the note-event velocity domain).
fn unit_f64(value: u32) -> f64 {
    f64::from(value) / f64::from(u32::MAX)
}

/// One `GuiSize` logical-unit component → the `u32` pixel count
/// `clap.ext.gui` `set_size` speaks.
///
/// Boundary contract (Issue #759): the value rounds to the nearest
/// pixel and saturates into `[0, u32::MAX]` — negative, NaN and
/// non-finite inputs map to `0`; values above `u32::MAX` map to
/// `u32::MAX`. Saturation keeps `set_gui_size` total: a degenerate
/// size reaches the plugin's `set_size` as the nearest representable
/// pixel count and the plugin's own accept/decline judges it — the
/// same round-then-saturate approach the VST3 adapter applies to
/// `ViewRect`.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn gui_size_component(value: f64) -> u32 {
    value.round().clamp(0.0, f64::from(u32::MAX)) as u32
}

/// The PCKN targeting for a legacy channel-voice note: the bridge's
/// single note stream uses port 0. CLAP requires concrete port,
/// channel and key for `NoteOn`; only the unavailable note id remains
/// wild. No supplier identity is fabricated.
fn note_pckn(channel: u8, key: u8) -> Pckn {
    Pckn::new(
        Match::Specific(0),
        Match::Specific(u16::from(channel)),
        Match::Specific(u16::from(key)),
        Match::All,
    )
}

/// Canonical [`MidiKind`] → raw MIDI 1.0 status/data bytes for the
/// kinds CLAP has no structured core event for. `None` for kinds
/// with no MIDI 1.0 channel-voice encoding (defined skip).
fn midi_bytes(midi: &MidiEvent) -> Option<[u8; 3]> {
    let channel = midi.channel.get() & 0x0F;
    match midi.kind {
        MidiKind::ControlChange { controller, value } => {
            Some([0xB0 | channel, controller.get(), MidiValue::as_u7(value)])
        }
        MidiKind::PitchBend { value } => {
            let bend = MidiValue::bend_as_u14(value);
            Some([
                0xE0 | channel,
                u8::try_from(bend & 0x7F).unwrap_or(u8::MAX),
                u8::try_from(bend >> 7).unwrap_or(u8::MAX),
            ])
        }
        MidiKind::PolyPressure { key, pressure } => {
            Some([0xA0 | channel, key.get(), MidiValue::as_u7(pressure)])
        }
        MidiKind::ChannelPressure { pressure } => {
            Some([0xD0 | channel, MidiValue::as_u7(pressure), 0])
        }
        MidiKind::ProgramChange { program } => Some([0xC0 | channel, program.get(), 0]),
        _ => None,
    }
}

/// Whether the canonical payload survives the MIDI 1.0 byte width
/// exactly — the gate deciding between the legacy 3-byte form and a
/// UMP MT `0x4` packet (Issue #317 encode slice). A value that only
/// fits after `as_u7`/`bend_as_u14` narrowing is *not* exact: it
/// must travel as UMP so the full canonical width reaches the
/// plugin, never silently narrowed into a `translated` count.
fn midi1_value_exact(kind: &MidiKind) -> bool {
    match kind {
        // Structured note events carry normalized `f64` velocity —
        // no byte-width narrowing applies; `MidiProgram` is already
        // 7-bit — always exact.
        MidiKind::NoteOn { .. } | MidiKind::NoteOff { .. } | MidiKind::ProgramChange { .. } => true,
        MidiKind::ControlChange { value, .. } => {
            MidiValue::from_u7(MidiValue::as_u7(*value)) == *value
        }
        MidiKind::PitchBend { value } => {
            MidiValue::bend_from_u14(MidiValue::bend_as_u14(*value)) == *value
        }
        MidiKind::PolyPressure { pressure, .. } | MidiKind::ChannelPressure { pressure } => {
            MidiValue::from_u7(MidiValue::as_u7(*pressure)) == *pressure
        }
        _ => false,
    }
}

/// Kinds the legacy MIDI 1.0 delivery covers — the structured note
/// events plus the [`midi_bytes`] raw-byte set. Everything else —
/// MIDI 2.0-only vocabulary and `group != 0` channel voice — encodes
/// as a UMP MT `0x4` packet through [`UmpEncoder`].
fn is_midi1_channel_voice(kind: &MidiKind) -> bool {
    matches!(
        kind,
        MidiKind::NoteOn { .. }
            | MidiKind::NoteOff { .. }
            | MidiKind::ControlChange { .. }
            | MidiKind::PitchBend { .. }
            | MidiKind::PolyPressure { .. }
            | MidiKind::ChannelPressure { .. }
            | MidiKind::ProgramChange { .. }
    )
}

/// Pushes one canonical [`EventKind::Midi`] into the input buffer.
///
/// Delivery law (Issue #317 encode slice): a group-0 shared
/// channel-voice kind whose value survives the MIDI 1.0 byte width
/// exactly, with no pending note attribute at this offset, keeps
/// the MIDI 1.0 delivery — `NoteOn`/`NoteOff` as structured note
/// events (the idiomatic CLAP delivery), the rest as raw
/// [`ClapMidiEvent`] bytes — the form plugins already read.
/// Everything else encodes as a CLAP `Midi2` event carrying a UMP
/// MT `0x4` packet: the MIDI 2.0-only vocabulary (per-note
/// controllers, per-note pitch bend, per-note management, registered
/// controllers, banked program change), `group != 0` channel voice —
/// the group travels inside the packet words, never in CLAP
/// `port_index`, which stays `0` (the bridge exposes a single event
/// stream; port routing is the plugin's declared MIDI port, not the
/// UMP group) — shared channel voice whose canonical value does not
/// fit the MIDI 1.0 byte width ([`midi1_value_exact`]), and note
/// on/offs that must carry a pending attribute at this offset,
/// since the attribute is an inline field of the note packet and
/// cannot ride the MIDI 1.0 forms. `NoteExpression` has no UMP form
/// — a counted defined skip. CLAP 1.2 exposes no event-input
/// capability query in this binding, so delivery is per-event
/// richest-faithful: exactly-representable shared vocabulary keeps
/// its established form, everything MIDI 1.0 cannot express travels
/// as UMP.
fn push_midi_event(
    buffer: &mut EventBuffer,
    ump: &mut UmpEncoder,
    stats: &mut InputMidiStats,
    midi: &MidiEvent,
    offset: u32,
) {
    // A pending attribute at this offset forces its note through
    // UMP — splitting the attribute from its note would be the
    // silent attribute loss the wire contract forbids. An attribute
    // pending at a different offset cannot belong to this note; it
    // expires as a counted skip inside the encoder instead.
    let stranded = matches!(
        midi.kind,
        MidiKind::NoteOn { key, .. } | MidiKind::NoteOff { key, .. }
            if ump.has_pending_attribute(midi.group, midi.channel, key, offset)
    );
    if midi.group == MidiGroup::ZERO
        && is_midi1_channel_voice(&midi.kind)
        && midi1_value_exact(&midi.kind)
        && !stranded
    {
        let channel = midi.channel.get();
        match midi.kind {
            // The canonical legacy NoteOn with velocity zero is a
            // release. A structured CLAP NoteOn(0) is instead a
            // legitimate attack, so lower this before crossing the ABI.
            MidiKind::NoteOn { key, velocity: 0 } => {
                buffer.push(&NoteOffEvent::new(
                    offset,
                    note_pckn(channel, key.get()),
                    0.0,
                ));
                stats.translated = stats.translated.saturating_add(1);
            }
            MidiKind::NoteOn { key, velocity } => {
                buffer.push(&NoteOnEvent::new(
                    offset,
                    note_pckn(channel, key.get()),
                    unit_f64(velocity),
                ));
                stats.translated = stats.translated.saturating_add(1);
            }
            MidiKind::NoteOff { key, velocity } => {
                buffer.push(&NoteOffEvent::new(
                    offset,
                    note_pckn(channel, key.get()),
                    unit_f64(velocity),
                ));
                stats.translated = stats.translated.saturating_add(1);
            }
            _ => {
                if let Some(data) = midi_bytes(midi) {
                    buffer.push(&ClapMidiEvent::new(offset, 0, data));
                    stats.translated = stats.translated.saturating_add(1);
                } else {
                    // Unreachable for the guarded kinds — counted
                    // anyway so the skip law stays total.
                    stats.skipped = stats.skipped.saturating_add(1);
                }
            }
        }
        return;
    }
    match ump.encode(midi, offset) {
        UmpEncode::Packet { words } => {
            buffer.push(&Midi2Event::new(offset, 0, [words[0], words[1], 0, 0]));
            stats.translated = stats.translated.saturating_add(1);
        }
        UmpEncode::PendingAttribute => stats.translated = stats.translated.saturating_add(1),
        // `UmpEncoder::skipped` already counted this defined skip.
        UmpEncode::Skipped => {}
        // A future `UmpEncode` variant lands here — count it rather
        // than silently dropping.
        _ => stats.skipped = stats.skipped.saturating_add(1),
    }
}

/// Neutral → CLAP event translation into the persistent input buffer:
/// `EventKind::ParamValue` (normalized) → `ParamValueEvent` (plain via
/// the cached [`ParamInfo`]'s `denormalize`); `EventKind::Midi` →
/// structured note events, raw MIDI bytes or UMP `Midi2` packets
/// (see [`push_midi_event`]). Unknown parameter ids, non-event kinds,
/// out-of-block offsets are ignored. The caller rejects oversized lists in full
/// before translation; the local bound is a defensive cap.
/// MIDI defined skips accumulate in `stats` (see [`InputMidiStats`]).
fn push_events(
    buffer: &mut EventBuffer,
    params: &[ParamInfo],
    events: EventList<'_>,
    frames: usize,
    stats: &mut InputMidiStats,
) {
    buffer.clear();
    // One encoder per block: pending note attributes are transient
    // state whose attribute→note contract shares a frame offset, so
    // a legitimate pair cannot straddle a block boundary — and a
    // fresh encoder makes transport discontinuities (loop/seek/stop)
    // free, since stale attributes cannot leak across them.
    let mut ump = UmpEncoder::new();
    let frame_bound = u32::try_from(frames).unwrap_or(u32::MAX);
    for event in events.iter().take(MAX_INPUT_EVENTS) {
        if event.frame_offset() >= frame_bound {
            stats.skipped = stats.skipped.saturating_add(1);
            continue;
        }
        match event.kind() {
            EventKind::ParamValue(param) => {
                let (Some(id), Some(info)) = (
                    ClapId::from_raw(param.param_id.0),
                    params.iter().find(|info| info.id == param.param_id),
                ) else {
                    stats.skipped = stats.skipped.saturating_add(1);
                    continue;
                };
                buffer.push(&ParamValueEvent::new(
                    event.frame_offset(),
                    id,
                    Pckn::match_all(),
                    info.denormalize(param.value),
                ));
            }
            EventKind::Midi(midi) => {
                push_midi_event(buffer, &mut ump, stats, &midi, event.frame_offset());
            }
            _ => stats.skipped = stats.skipped.saturating_add(1),
        }
    }
    // Encoder-internal skips (overflow, displacement, unencodable
    // kinds) plus attributes whose note never arrived — counted
    // defined skips, never silent.
    stats.skipped = stats
        .skipped
        .saturating_add(u64::from(ump.skipped()))
        .saturating_add(u64::try_from(ump.pending_count()).unwrap_or(u64::MAX));
}

/// Neutral [`TransportInfo`] → CLAP [`TransportEvent`] — the inverse
/// of the plugin-side fixture's `transport_info` mapping.
///
/// Mapping law: `Playing` → `IS_PLAYING` (every other status →
/// stopped; CLAP has no paused state). `musical()` present →
/// `HAS_BEATS_TIMELINE | HAS_TEMPO | HAS_SECONDS_TIMELINE` with
/// `song_pos_beats` taken from the exact rational transport position
/// when present (falling back to `position_ticks / ppqn`), `tempo =
/// bpm_milli / 1000`, `bar_start` likewise; `sig_num`/`sig_den` nonzero →
/// `HAS_TIME_SIGNATURE`. `loop_range()` present → `IS_LOOP_ACTIVE`
/// with the seconds loop bounds projected through
/// [`ruviform_media_core::MediaTime::to_seconds_f64`]; beat-domain
/// loop bounds are filled only when musical timing exists (derived
/// via tempo — `seconds * bpm / 60`), otherwise left `0`. `bar_number`
/// has no neutral source and stays `0`; `tempo_inc` stays `0` (the
/// snapshot carries no slew). Non-finite/negative positions clamp to
/// `0` — a defined degradation, never a fabricated value.
fn transport_event(info: &TransportInfo) -> TransportEvent {
    let mut flags = TransportFlags::empty();
    if info.status() == TransportStatus::Playing {
        flags |= TransportFlags::IS_PLAYING;
    }
    let seconds = info.position().to_seconds_f64();
    let seconds = if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    };
    let mut event = TransportEvent {
        header: EventHeader::new_core(0, EventFlags::empty()),
        flags,
        song_pos_beats: FixedPoint::from_float(0.0),
        song_pos_seconds: FixedPoint::from_float(seconds),
        tempo: 0.0,
        tempo_inc: 0.0,
        loop_start_beats: FixedPoint::from_float(0.0),
        loop_end_beats: FixedPoint::from_float(0.0),
        loop_start_seconds: FixedPoint::from_float(0.0),
        loop_end_seconds: FixedPoint::from_float(0.0),
        bar_start: FixedPoint::from_float(0.0),
        bar_number: 0,
        time_signature_numerator: 0,
        time_signature_denominator: 0,
    };
    if let Some(musical) = info.musical() {
        flags |= TransportFlags::HAS_BEATS_TIMELINE
            | TransportFlags::HAS_TEMPO
            | TransportFlags::HAS_SECONDS_TIMELINE;
        let ppqn = f64::from(u32::from(musical.ppqn).max(1));
        #[expect(clippy::cast_precision_loss)]
        let (legacy_pos_beats, bar_beats) = (
            musical.position_ticks as f64 / ppqn,
            musical.bar_start_tick as f64 / ppqn,
        );
        let pos_beats = info
            .exact_musical_position()
            .map_or(legacy_pos_beats, ruviform_media_core::BeatPosition::to_f64);
        event.song_pos_beats = FixedPoint::from_float(pos_beats);
        event.bar_start = FixedPoint::from_float(bar_beats);
        let tempo = f64::from(musical.bpm_milli) / 1000.0;
        event.tempo = tempo;
        if musical.sig_num > 0 && musical.sig_den > 0 {
            flags |= TransportFlags::HAS_TIME_SIGNATURE;
            event.time_signature_numerator = u16::from(musical.sig_num);
            event.time_signature_denominator = u16::from(musical.sig_den);
        }
        if let Some(range) = info.loop_range() {
            let start = range.start().to_seconds_f64().max(0.0);
            let end = range.end().to_seconds_f64().max(start);
            event.loop_start_seconds = FixedPoint::from_float(start);
            event.loop_end_seconds = FixedPoint::from_float(end);
            if tempo > 0.0 {
                event.loop_start_beats = FixedPoint::from_float(start * tempo / 60.0);
                event.loop_end_beats = FixedPoint::from_float(end * tempo / 60.0);
            }
        }
    } else if let Some(range) = info.loop_range() {
        flags |= TransportFlags::IS_LOOP_ACTIVE | TransportFlags::HAS_SECONDS_TIMELINE;
        let start = range.start().to_seconds_f64().max(0.0);
        let end = range.end().to_seconds_f64().max(start);
        event.loop_start_seconds = FixedPoint::from_float(start);
        event.loop_end_seconds = FixedPoint::from_float(end);
    }
    if info.loop_range().is_some() {
        flags |= TransportFlags::IS_LOOP_ACTIVE;
    }
    event.flags = flags;
    event
}

// ---------------------------------------------------------------------------
// Output reports (plugin → host event drain, Issue #842)
// ---------------------------------------------------------------------------

/// Input-direction MIDI counters — the host→plugin share of the
/// defined skip law, the [`ReportStats`] mirror for `push_events`.
/// Cumulative across blocks; diagnostic state, never reset by the
/// bridge itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct InputMidiStats {
    /// Canonical MIDI events accepted into the plugin input buffer —
    /// structured note events, raw MIDI bytes, UMP `Midi2` packets, or
    /// attributes staged as pending note-attribute state.
    translated: u64,
    /// Canonical MIDI events defined-skipped — `NoteExpression` (no
    /// UMP form), reserved registered per-note controller indices,
    /// encoder pending-table overflow/displacement, or attributes
    /// still pending at block end.
    skipped: u64,
}

impl InputMidiStats {
    /// Zeroed counters.
    const fn new() -> Self {
        Self {
            translated: 0,
            skipped: 0,
        }
    }
}

/// Report-path counters — the observable side of the defined
/// skip/refusal law, cumulative across blocks (the VST3 bridge's
/// `MidiBridgeStats` shape). Counters are diagnostic state, never
/// reset by the bridge itself.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ReportStats {
    /// Output events translated into canonical reports and queued.
    translated: u64,
    /// Output events defined-skipped — untranslatable payload
    /// (non-finite value, unknown parameter, unsupported kind or
    /// event space) or `pending_reports` overflow.
    skipped: u64,
    /// Plugin `try_push` calls the bounded output buffer refused —
    /// the structural back-pressure bound seen plugin-side.
    refused: u64,
}

impl ReportStats {
    /// Zeroed counters.
    const fn new() -> Self {
        Self {
            translated: 0,
            skipped: 0,
            refused: 0,
        }
    }
}

/// Pushes a canonical report into `pending_reports` inside its
/// reserved capacity — a full buffer is a defined drop counted in
/// `stats.skipped`, never a reallocation (the VST3 bridge's
/// `push_report` law).
fn push_report(reports: &mut Vec<Event>, stats: &mut ReportStats, event: Event) {
    if reports.len() < reports.capacity() {
        reports.push(event);
        stats.translated = stats.translated.saturating_add(1);
    } else {
        stats.skipped = stats.skipped.saturating_add(1);
    }
}

/// Decodes one plugin-written CLAP `Midi`/`Midi2` output event into
/// canonical [`EventKind::Midi`] reports — the plugin→host direction's
/// share of the shared [`UmpDecoderPool`] decode authority (same
/// reserved-bit masking, per-note/attribute expansion, banked
/// program change and per-port group-dialect tracking as the
/// plugin-input path). Each decoded event pushes through
/// [`push_report`]'s capacity law; the decode's defined skips count
/// into `stats.skipped` per *message* — more precise than the old
/// per-entry count, and utility/timestamp messages are transport
/// internals, not skips.
///
/// **RT contract:** RT-suitable — bounded decode + bounded pushes,
/// no allocation.
fn collect_midi_reports(
    unknown: &UnknownEvent,
    pool: &mut UmpDecoderPool,
    reports: &mut Vec<Event>,
    stats: &mut ReportStats,
) {
    let Some(decode) = decode_clap_midi(unknown, pool) else {
        return;
    };
    let time = unknown.header().time();
    stats.skipped = stats.skipped.saturating_add(u64::from(decode.skipped));
    for midi in decode.events() {
        push_report(reports, stats, Event::new(time, EventKind::Midi(*midi)));
    }
}

/// A bounded [`OutputEventBuffer`] over the persistent
/// [`EventBuffer`] backing the plugin's `events.output`.
///
/// clack's stock `EventBuffer` accepts every push — its `Vec`
/// reallocates past capacity, which would let plugin code force a
/// host allocation on the RT path. This wrapper refuses `try_push`
/// with `Err(TryPushError)` — the back-pressure the CLAP contract
/// gives a bounded host — once either bound is hit:
///
/// - **count** ≥ [`MAX_EVENTS_PER_BLOCK`], or
/// - **byte size** of the single event > `size_of::<TransportEvent>`
///   (the "largest standard event" quantum
///   [`EventBuffer::with_capacity`] reserves per index slot — bigger
///   payloads like oversized `SysEx` dumps are refused, a defined
///   bound, not an unbounded store).
///
/// `with_capacity(N)` reserves `N` index slots and `N ×
/// size_of::<TransportEvent>` aligned header elements, so every
/// accepted push stays inside reserved capacity — the RT path never
/// reallocates. Refusals are counted per block and folded into
/// [`ReportStats::refused`] at collect time.
struct BoundedOutputBuffer {
    buffer: EventBuffer,
    refused: u64,
}

impl BoundedOutputBuffer {
    /// Empty buffer with the `prepare`-time reservation.
    fn with_capacity(events: usize) -> Self {
        Self {
            buffer: EventBuffer::with_capacity(events),
            refused: 0,
        }
    }

    /// Empties the buffer for the next block — capacity preserved.
    fn clear(&mut self) {
        self.buffer.clear();
    }

    /// Iterates the buffered events as `&UnknownEvent`.
    fn iter(&self) -> impl Iterator<Item = &UnknownEvent> + '_ {
        self.buffer.iter()
    }

    /// Takes the per-block refusal count (counters reset to 0).
    fn take_refused(&mut self) -> u64 {
        core::mem::take(&mut self.refused)
    }
}

impl OutputEventBuffer for BoundedOutputBuffer {
    fn try_push(&mut self, event: &UnknownEvent) -> Result<(), TryPushError> {
        if usize::try_from(self.buffer.len()).unwrap_or(usize::MAX) >= MAX_EVENTS_PER_BLOCK
            || event.as_bytes().len() > size_of::<TransportEvent>()
        {
            self.refused = self.refused.saturating_add(1);
            return Err(TryPushError::new());
        }
        self.buffer.push(event);
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Two-domain faces (rf#1316)
// ---------------------------------------------------------------------------
//
// The out-of-process runner splits one plugin instance into a control
// face ([`ClapControlPlugin`], `Send`, owned by the UI thread) and an
// audio face ([`ClapAudioPlugin`], owned by the command thread). The
// CLAP threading model already separates the plugin entry point
// (`plugin.*`, main thread) from the audio processor
// (`audio_processor.*`, audio thread); these faces map that split onto
// the runner's two threads so a wedged editor hook can never starve
// `process`. The faces share only genuinely cross-domain cells — the
// processor hand-off, the negotiated parameter table, and the
// plugin→host notice queues — through [`ClapShared`]'s `Arc`/`Mutex`
// cells; they never share a `&mut` to the same object.

/// The processor plus the declared port topology `prepare_control`
/// negotiates on the control thread and `prepare_audio` consumes on
/// the command thread. `processor` is always the `Stopped` variant at
/// a hand-off boundary — the enum's `Started` state only ever lives
/// on the audio face between `start_processing` and `stop_processing`.
struct ClapActivation {
    processor: PluginAudioProcessor<BridgeHandlers>,
    in_channels: Vec<u32>,
    out_channels: Vec<u32>,
}

/// RT-produced gesture notices ([`ParamNotice`]s the `process` path
/// collects) plus their capacity-overflow counter — shared so the
/// control face's `drain_param_notices` can merge them with the
/// main-thread `param_notices` queue. Written only by the audio face
/// (one producer), drained only by the control face; the lock is
/// uncontended and taken only when a gesture notice is actually
/// produced, never per-block on the steady path.
#[derive(Default)]
struct GestureNotices {
    pending: Vec<ParamNotice>,
    dropped: usize,
}

/// Cells shared between the control and audio faces of one CLAP
/// instance. Created once by the factory and `Arc`-cloned into both
/// faces; every field is either read-only identity or a `Mutex` cell
/// whose critical section is short and non-RT.
struct ClapShared {
    requests: Requests,
    facts: Arc<ActivationFacts>,
    descriptor: PluginDescriptor,
    params: &'static [ParamInfo],
    host_info: HostInfo,
    entry: PluginEntry,
    plugin_id: CString,
    /// `prepare_control` → `prepare_audio` hand-off: the activated
    /// (still `Stopped`) processor plus the port channel counts the
    /// main-thread-only `audio-ports` queries produced. `None` outside
    /// an in-flight `Activate`.
    activation: Mutex<Option<ClapActivation>>,
    /// The processor handed back by `deactivate_audio` for
    /// `deactivate_control`'s `instance.deactivate(stopped)` — always
    /// the `Stopped` variant. `None` outside an in-flight `Deactivate`.
    deactivation: Mutex<Option<StoppedPluginAudioProcessor<BridgeHandlers>>>,
    /// The live-table parameter routing metadata `enumerate_parameters`
    /// (control) publishes and `process` (audio) reads — snapshotted
    /// once into the audio face at `prepare_audio`, so the per-block
    /// read never takes this lock (re-enumeration is refused while the
    /// instance is active, so the table is frozen for the whole
    /// processing window).
    routing_params: Mutex<Option<Vec<ParamInfo>>>,
    /// RT-produced gesture notices — see [`GestureNotices`].
    gesture_notices: Mutex<GestureNotices>,
    /// Plugin→host GUI-request queue — shared with the instance's
    /// `BridgeShared`; the control face drains it.
    gui_requests: GuiRequestQueue,
    /// Plugin→host dirty-notification queue — shared with `BridgeShared`.
    dirty_notices: DirtyNoticeQueueShared,
    /// Plugin→host param-notification queue — shared with `BridgeShared`.
    param_notices: ParamNoticeQueueShared,
}

impl ClapShared {
    fn new(
        descriptor: PluginDescriptor,
        params: &'static [ParamInfo],
        host_info: HostInfo,
        entry: PluginEntry,
        plugin_id: CString,
    ) -> Arc<Self> {
        Arc::new(Self {
            requests: Requests::default(),
            facts: Arc::default(),
            descriptor,
            params,
            host_info,
            entry,
            plugin_id,
            activation: Mutex::new(None),
            deactivation: Mutex::new(None),
            routing_params: Mutex::new(None),
            gesture_notices: Mutex::new(GestureNotices::default()),
            gui_requests: Arc::new(Mutex::new(VecDeque::new())),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
        })
    }

    /// The `Stopped` processor `instance.deactivate` consumes —
    /// `deactivate_audio`/audio-`Drop` stage it into `deactivation`.
    /// When the audio half never ran — a destroy retiring the instance
    /// mid-`Activate`, or `prepare_audio` failing after `prepare_control`
    /// staged the hand-off — `deactivation` is empty but `activation`
    /// still holds the never-consumed `Stopped` processor and the
    /// instance stays `is_active()`. Draining `activation` here is what
    /// keeps that activated-then-abandoned instance from leaking its
    /// processor handle: clack requires the handle reach
    /// `instance.deactivate` before the `PluginInstance` drops
    /// (rf#1316 round 2).
    fn take_stopped_processor(&self) -> Option<StoppedPluginAudioProcessor<BridgeHandlers>> {
        if let Some(stopped) = self
            .deactivation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            return Some(stopped);
        }
        self.activation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            .map(|activation| activation.processor.into_stopped())
    }
}

/// Process-unique key source for [`CLAP_INSTANCES`] — one per control
/// face, minted at `dormant` so two faces on the same thread never
/// collide.
static NEXT_INSTANCE_KEY: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The live [`PluginInstance`]s owned by this thread, keyed by each
    /// control face's `instance_key`.
    ///
    /// clack marks `PluginInstance` `!Send` (`_no_send`) on purpose: the
    /// CLAP `plugin.*` main-thread entry points must stay on the one
    /// thread that created the instance. Every control-face verb runs
    /// on that single owning thread — the runner's UI thread on Windows,
    /// the command thread elsewhere — so the instance is born in `init`,
    /// used by the verbs, and dropped by `Drop`, all on the owning
    /// thread, and can never cross. Thread-local storage is the honest
    /// expression of that affinity: it is not a `Send` claim the type
    /// cannot keep, it is the type kept off every other thread.
    static CLAP_INSTANCES: RefCell<HashMap<u64, PluginInstance<BridgeHandlers>>> =
        RefCell::new(HashMap::new());
}

fn next_instance_key() -> u64 {
    NEXT_INSTANCE_KEY.fetch_add(1, Ordering::Relaxed)
}

/// Runs `f` against this thread's `PluginInstance` for `key` — the
/// shared read/write half of the [`CLAP_INSTANCES`] store. `absent` is
/// the error the caller maps a missing instance (no `init`, or a face
/// belonging to another thread — unreachable under the runner's marshal
/// contract) onto.
fn with_instance<R, E>(
    key: u64,
    absent: E,
    f: impl FnOnce(&PluginInstance<BridgeHandlers>) -> Result<R, E>,
) -> Result<R, E> {
    CLAP_INSTANCES.with(|cell| match cell.borrow().get(&key) {
        Some(instance) => f(instance),
        None => Err(absent),
    })
}

/// The `&mut` half of [`with_instance`] — for `plugin_handle()` and the
/// activate/deactivate verbs that need exclusive access.
fn with_instance_mut<R, E>(
    key: u64,
    absent: E,
    f: impl FnOnce(&mut PluginInstance<BridgeHandlers>) -> Result<R, E>,
) -> Result<R, E> {
    CLAP_INSTANCES.with(|cell| match cell.borrow_mut().get_mut(&key) {
        Some(instance) => f(instance),
        None => Err(absent),
    })
}

/// Keep the exact table used to create this editor: `can_resize` and
/// `set_size` are independent callbacks, and Clack only queries the former.
#[derive(Clone, Copy)]
struct EditorGui {
    api: PluginGui,
    table: RawExtension<PluginExtensionSide, clap_plugin_gui>,
}

// SAFETY: both representations use the standard plugin-side GUI extension.
#[expect(unsafe_code)]
unsafe impl Extension for EditorGui {
    const IDENTIFIERS: &[&CStr] = PluginGui::IDENTIFIERS;
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: the GUI identifier guarantees a clap_plugin_gui table.
        // Both handles retain the same instance identity for use_extension.
        unsafe {
            Self {
                api: PluginGui::from_raw(raw),
                table: raw.cast(),
            }
        }
    }
}

impl EditorGui {
    fn supports_docked_resize(&self, handle: PluginMainThreadHandle<'_>) -> bool {
        handle.use_extension(&self.table).set_size.is_some() && self.api.can_resize(&handle)
    }
}

/// The control/editor face of a split CLAP instance — owns the
/// `PluginInstance` (the `plugin.*` main-thread entry point), the GUI
/// surface, the bus projection and every non-audio verb. `Send`: the
/// runner moves it to the UI thread, where all CLAP main-thread calls
/// belong. The `!Send` `PluginInstance` itself never rides in the face —
/// it lives in [`CLAP_INSTANCES`] on the owning thread, reached through
/// `instance_key`, so the face stays `Send` without claiming the
/// instance is.
struct ClapControlPlugin {
    shared: Arc<ClapShared>,
    /// Key locating this face's `PluginInstance` in the owning thread's
    /// [`CLAP_INSTANCES`] — populated by `init`, absent until then.
    instance_key: u64,
    /// Faithful audio-port topology projected once at successful
    /// `init` — `None` when a present extension's query/projection is
    /// inconsistent or unrepresentable.
    bus_cache: Option<Vec<BusDescriptor>>,
    /// The plugin's `clap.ext.gui` extension handle — `Some` only
    /// while a GUI created by `open_gui` is alive.
    gui: Option<EditorGui>,
    /// The session-redeemed container parent this GUI is attached
    /// under — `Some` while `gui` is `Some`.
    gui_parent: Option<ParentLease>,
    /// Instance-local mint counter for [`GuiHandle`] tokens.
    gui_seq: u32,
}

/// The audio face of a split CLAP instance — owns the
/// `PluginAudioProcessor` and every RT buffer the `process` path
/// touches. Stays on the runner's command thread; a wedged editor hook
/// on the control face can never reach it.
struct ClapAudioPlugin {
    shared: Arc<ClapShared>,
    /// `Stopped`/`Started` processor produced by `prepare` — `None`
    /// until `prepare_audio` takes it from the activation hand-off.
    processor: Option<PluginAudioProcessor<BridgeHandlers>>,
    /// Negotiated block-size bounds from `prepare`.
    min_frames: usize,
    max_frames: usize,
    /// Routing metadata snapshotted from `shared.routing_params` at
    /// `prepare_audio` — frozen for the processing window.
    routing_params: Option<Vec<ParamInfo>>,
    /// Input bounce scratch — `ports → channels → max_frames`.
    input_scratch: Vec<Vec<Vec<f32>>>,
    /// Output bounce scratch — same shape.
    output_scratch: Vec<Vec<Vec<f32>>>,
    /// Persistent port-descriptor storage for `with_input_buffers`.
    input_ports: AudioPorts,
    output_ports: AudioPorts,
    /// Persistent input event buffer.
    input_events: EventBuffer,
    /// Persistent plugin→host output store (`BoundedOutputBuffer`).
    output_events: BoundedOutputBuffer,
    /// Canonical output reports collected after each `process`.
    pending_reports: Vec<Event>,
    /// Merge-sort scratch for the newest block's report suffix.
    report_sort_scratch: Vec<Event>,
    /// Report-path skip/refusal counters.
    report_stats: ReportStats,
    /// Input-path MIDI skip counters.
    input_midi_stats: InputMidiStats,
    /// Per-port UMP group-dialect state for the plugin's output stream.
    out_ump: UmpDecoderPool,
}

impl ClapControlPlugin {
    fn dormant(shared: Arc<ClapShared>) -> Self {
        Self {
            shared,
            instance_key: next_instance_key(),
            bus_cache: None,
            gui: None,
            gui_parent: None,
            gui_seq: 0,
        }
    }

    /// Tears down an open `clap.ext.gui` GUI: `hide` best-effort,
    /// then `destroy` — the symmetric pair `close_gui` runs and `Drop`
    /// repeats before the instance descent (design D3). `destroy` frees
    /// the plugin's GUI resources and is infallible; a declined
    /// `hide` must not skip it.
    fn teardown_gui(&mut self, gui: EditorGui) {
        // `gui` is only ever set while the instance is live; a missing
        // instance means `init` never ran on this thread — `gui` drops.
        let _ = with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_handle();
            let _ = gui.api.hide(&handle);
            gui.api.destroy(&handle);
            Ok(())
        });
    }

    /// Runs `f` with this face's `ruviform.editor-ops` extension and the
    /// live main-thread handle — the private seam the GUI key/focus/
    /// popup verbs deliver through (Issue #630 K1). Both defined
    /// declines land on `Err(Unsupported)`: no open GUI and a plugin
    /// that ships no `ruviform.editor-ops` extension. The handle borrows
    /// the thread-local instance, so it can only live inside `f`.
    fn with_editor_ops<R>(
        &mut self,
        f: impl FnOnce(PluginMainThreadHandle<'_>, RuviformEditorOps) -> Result<R, HostError>,
    ) -> Result<R, HostError> {
        if self.gui.is_none() {
            return Err(HostError::Unsupported);
        }
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_handle();
            let ops = handle
                .get_extension::<RuviformEditorOps>()
                .ok_or(HostError::Unsupported)?;
            f(handle, ops)
        })
    }

    /// `apply_focus` delivery — the focus half of the private seam,
    /// shared by `set_gui_focus`, the `Editor`/`EditorElement` arms
    /// of `set_gui_focus_target`, and `HostWindow`'s focus-loss
    /// notification.
    #[expect(unsafe_code)]
    fn apply_editor_focus(
        &mut self,
        focused: u8,
        target: u8,
        element: u32,
    ) -> Result<(), HostError> {
        self.with_editor_ops(|handle, ops| {
            let Some(apply_focus) = handle.use_extension(&ops.0).apply_focus else {
                return Err(HostError::Unsupported);
            };
            // SAFETY: `handle` is the live plugin instance the extension
            // pointer came from; the signature is the documented
            // `ruviform.editor-ops` ABI contract.
            if unsafe { apply_focus(handle.as_raw(), focused, target, element) } {
                Ok(())
            } else {
                Err(HostError::PluginFailed)
            }
        })
    }

    /// `GuiFocusTarget::HostWindow` — the adapter-owned leg of the
    /// target verb: `SetFocus` on the session-redeemed container HWND
    /// must succeed before the plugin's `apply_focus(false, Editor)`
    /// notification so its `f:0` delivery record stays honest.
    #[cfg(target_os = "windows")]
    #[expect(unsafe_code)]
    fn focus_host_window(this: &mut Self) -> Result<(), HostError> {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetFocus, SetFocus};
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        // The GUI-open gate and the container read must precede
        // `with_editor_ops` — its handle borrow lasts the whole call.
        if this.gui.is_none() {
            return Err(HostError::Unsupported);
        }
        let Some(parent) = this.gui_parent else {
            return Err(HostError::PluginFailed);
        };
        this.with_editor_ops(|handle, ops| {
            let Some(apply_focus) = handle.use_extension(&ops.0).apply_focus else {
                return Err(HostError::Unsupported);
            };
            let hwnd = parent.payload() as *mut c_void;
            // SAFETY: `IsWindow` is a pure handle-validity query.
            if unsafe { IsWindow(hwnd) } == 0 {
                return Err(HostError::PluginFailed);
            }
            // SAFETY: `hwnd` is the session-redeemed container the caller
            // keeps alive for the GUI's lifetime. `SetFocus` returns the
            // previous focus, so check the calling queue's current focus.
            unsafe {
                SetFocus(hwnd);
                if GetFocus() != hwnd {
                    return Err(HostError::PluginFailed);
                }
            }
            // SAFETY: same contract as `apply_editor_focus`.
            if unsafe { apply_focus(handle.as_raw(), 0, EDITOR_OPS_TARGET_EDITOR, 0) } {
                Ok(())
            } else {
                Err(HostError::PluginFailed)
            }
        })
    }

    /// Non-Windows — no HWND container exists.
    #[cfg(not(target_os = "windows"))]
    fn focus_host_window(_this: &mut Self) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }
}

#[derive(Clone, Copy)]
struct ScanLatency(Option<PluginLatency>);

// SAFETY: clap_plugin_latency has exactly one nullable function pointer.
// Like ScanParams we reject an advertised but missing entry before clack's zero fallback.
#[expect(unsafe_code)]
unsafe impl Extension for ScanLatency {
    const IDENTIFIERS: &[&CStr] = PluginLatency::IDENTIFIERS;
    type ExtensionSide = PluginExtensionSide;
    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: matched by the latency extension identifier.
        let get = unsafe { raw.as_ptr().cast::<Option<GetSamples>>().read() };
        // SAFETY: same identifier and owning plugin as the validated table.
        Self(get.map(|_| unsafe { PluginLatency::from_raw(raw) }))
    }
}
type GetSamples = unsafe extern "C" fn(*const clap_plugin) -> u32;

#[derive(Clone, Copy)]
struct ScanTail(Option<GetSamples>);
// SAFETY: clap_plugin_tail has exactly one nullable function pointer.
#[expect(unsafe_code)]
unsafe impl Extension for ScanTail {
    const IDENTIFIERS: &[&CStr] = PluginTail::IDENTIFIERS;
    type ExtensionSide = PluginExtensionSide;
    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: matched by the tail extension identifier.
        Self(unsafe { raw.as_ptr().cast::<Option<GetSamples>>().read() })
    }
}
fn block_result(status: Option<ClapProcessStatus>) -> ProcessResult {
    match status {
        Some(ClapProcessStatus::Continue | ClapProcessStatus::ContinueIfNotQuiet) => {
            ProcessResult::CONTINUE
        }
        Some(ClapProcessStatus::Tail) => {
            ProcessResult::new(ProcessStatus::Continue, ProcessResult::TAIL_INFINITE)
        }
        Some(ClapProcessStatus::Sleep) => ProcessResult::SLEEP,
        None => ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE),
    }
}

fn clap_tail(raw: Option<u32>) -> TailFact {
    TailFact::from_samples(
        raw,
        std::num::NonZeroU32::new(0x7fff_ffff).expect("positive threshold"),
    )
}

fn resolve_latency(
    table: Option<ScanLatency>,
    query: impl FnOnce(PluginLatency) -> u32,
) -> Result<ProcessorLatency, HostError> {
    match table {
        None => Ok(ProcessorLatency::Unsupported),
        Some(ScanLatency(None)) => Err(HostError::PluginFailed),
        Some(ScanLatency(Some(ext))) => Ok(ProcessorLatency::Reported(query(ext))),
    }
}

fn resolve_tail(table: Option<ScanTail>, query: impl FnOnce(GetSamples) -> u32) -> TailFact {
    clap_tail(table.and_then(|table| table.0).map(query))
}

#[expect(unsafe_code)]
fn read_tail_declaration(handle: PluginMainThreadHandle<'_>) -> TailFact {
    resolve_tail(handle.get_extension::<ScanTail>(), |get| {
        // SAFETY: tail.h permits main-thread get. The caller owns this live
        // activated instance, and its audio processor is not processing.
        unsafe { get(handle.as_raw()) }
    })
}

fn scan_declarations(
    handle: PluginMainThreadHandle<'_>,
) -> (Result<ProcessorLatency, HostError>, TailFact) {
    let latency = resolve_latency(handle.get_extension::<ScanLatency>(), |ext| {
        ext.get(&handle)
    });

    (latency, read_tail_declaration(handle))
}

impl ErasedControlPlugin for ClapControlPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        self.shared.descriptor
    }

    fn params(&self) -> &[ParamInfo] {
        self.shared.params
    }

    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.bus_cache.as_deref()
    }

    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            // stop_processing alone does not deactivate a CLAP instance.
            if instance.is_active() {
                return Err(HostError::PluginFailed);
            }
            let handle = instance.plugin_handle();
            if handle.as_raw().get_extension.is_none() {
                return Err(HostError::PluginFailed);
            }
            let Some(ScanParams(params)) = handle.get_extension::<ScanParams>() else {
                // No parameter extension: its live table is empty.
                *self
                    .shared
                    .routing_params
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Vec::new());
                return Ok(Vec::new());
            };
            let params = params.ok_or(HostError::PluginFailed)?;
            let count = params.count(&handle);
            if count > MAX_SCAN_PARAMS {
                return Err(HostError::PluginFailed);
            }
            let mut rows = Vec::new();
            for index in 0..count {
                let mut buffer = ParamInfoBuffer::new();
                let info = params
                    .get_info(&handle, index, &mut buffer)
                    .ok_or(HostError::PluginFailed)?;
                if !(info.min_value..=info.max_value).contains(&info.default_value) {
                    return Err(HostError::PluginFailed);
                }
                rows.push(ParamInfoOwned {
                    id: ParamId(info.id.get()),
                    name: String::from_utf8_lossy(info.name).into_owned(),
                    unit: String::new(),
                    min_value: info.min_value,
                    max_value: info.max_value,
                    default_value: info.default_value,
                    flags: map_param_flags(info.flags),
                    quantization: map_param_quantization(info.flags),
                });
            }
            ruviform_plugin_core::validate_parameter_table(&rows)
                .map_err(|_| HostError::PluginFailed)?;
            // Event translation needs numeric metadata, not display strings.
            *self
                .shared
                .routing_params
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(
                rows.iter()
                    .map(|row| ParamInfo {
                        id: row.id,
                        name: "",
                        unit: "",
                        min_value: row.min_value,
                        max_value: row.max_value,
                        default_value: row.default_value,
                        flags: row.flags,
                    })
                    .collect(),
            );
            Ok(rows)
        })
    }

    /// `init` → `PluginInstance::new` — the fused CLAP
    /// instantiate+`plugin.init`. `create()` never instantiates.
    fn init(&mut self) -> Result<(), HostError> {
        if CLAP_INSTANCES.with(|cell| cell.borrow().contains_key(&self.instance_key)) {
            return Err(HostError::PluginFailed);
        }
        let gui_requests = Arc::clone(&self.shared.gui_requests);
        let dirty_notices = Arc::clone(&self.shared.dirty_notices);
        let param_notices = Arc::clone(&self.shared.param_notices);
        let facts = Arc::clone(&self.shared.facts);
        let requests = self.shared.requests.clone();
        let mut instance = PluginInstance::<BridgeHandlers>::new(
            move |()| BridgeShared {
                requests,
                facts,
                gui_requests,
                dirty_notices,
                param_notices,
            },
            |shared| BridgeMainThread { shared },
            &self.shared.entry,
            &self.shared.plugin_id,
            &self.shared.host_info,
        )
        .map_err(|_| HostError::PluginFailed)?;
        let bus_cache = enumerate_bus_table(instance.plugin_handle());
        let key = self.instance_key;
        CLAP_INSTANCES.with(|cell| {
            cell.borrow_mut().insert(key, instance);
        });
        self.bus_cache = bus_cache;
        Ok(())
    }

    /// The control half of `prepare` → `activate`: validates the
    /// config, queries the declared port topology while still
    /// deactivated (the `audio-ports` extension is main-thread-only),
    /// runs `plugin.activate` to mint the `Stopped` processor, and
    /// stages the [`ClapActivation`] hand-off `prepare_audio` consumes.
    fn prepare_control(&mut self, config: &ProcessConfig) -> Result<(), PrepareError> {
        self.shared.facts.clear();
        self.shared.requests.begin_activation();
        if config.min_frames() == 0
            || config.max_frames() == 0
            || config.max_frames() > WIRE_MAX_FRAMES
        {
            return Err(PrepareError::UnsupportedConfig);
        }
        with_instance_mut(
            self.instance_key,
            PrepareError::ActivationFailed,
            |instance| {
                if instance.is_active() {
                    return Err(PrepareError::ActivationFailed);
                }
                if self
                    .shared
                    .activation
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_some()
                {
                    // A previous `Activate` left a staged hand-off — a protocol
                    // violation, rejected before touching the instance.
                    return Err(PrepareError::ActivationFailed);
                }

                // Declared topology sizes the scratch — queried while still
                // deactivated (main-thread handle, before activate).
                let in_channels = port_channel_counts(instance.plugin_handle(), true);
                let out_channels = port_channel_counts(instance.plugin_handle(), false);

                let stopped = instance
                    .activate(
                        |shared, _| BridgeAudioProcessor(Arc::clone(&shared.facts)),
                        PluginAudioConfiguration {
                            sample_rate: f64::from(config.sample_rate().get()),
                            min_frames_count: config.min_frames(),
                            max_frames_count: config.max_frames(),
                        },
                    )
                    .map_err(|_| PrepareError::ActivationFailed)?;
                self.shared
                    .facts
                    .stage(*config, || scan_declarations(instance.plugin_handle()));
                *self
                    .shared
                    .activation
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ClapActivation {
                    processor: PluginAudioProcessor::Stopped(stopped),
                    in_channels,
                    out_channels,
                });
                Ok(())
            },
        )
    }

    /// The control half of `deactivate`: takes the `Stopped` processor
    /// `deactivate_audio` released — or, when the audio half never ran,
    /// the never-consumed `activation` hand-off — and hands it to
    /// `instance.deactivate`.
    fn deactivate_control(&mut self) -> Result<(), HostError> {
        self.shared.facts.clear();
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            if !instance.is_active() {
                return Err(HostError::PluginFailed);
            }
            let Some(stopped) = self.shared.take_stopped_processor() else {
                return Err(HostError::PluginFailed);
            };
            instance.deactivate(stopped);
            Ok(())
        })
    }

    /// `save_state` → `clap.ext.state` `PluginState::save` — the
    /// plugin-defined bytes pass through unchanged.
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_handle();
            let Some(state) = handle.get_extension::<PluginState>() else {
                return Err(HostError::Unsupported);
            };
            let permission = handle.get_extension::<RuviformStatePermission>();
            let before = permission.and_then(|ops| state_permission_snapshot(handle, ops));
            let mut bytes = Vec::new();
            if let Err(_error) = state.save(&handle, &mut bytes) {
                let after = permission.and_then(|ops| state_permission_snapshot(handle, ops));
                return Err(classify_state_failure(before, after));
            }
            Ok(bytes)
        })
    }

    /// `restore_state` → `clap.ext.state` `PluginState::load` — the
    /// adapter forwards the blob unchanged.
    fn restore_state(&mut self, state_bytes: &[u8]) -> Result<(), HostError> {
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_handle();
            let Some(state) = handle.get_extension::<PluginState>() else {
                return Err(HostError::Unsupported);
            };
            let permission = handle.get_extension::<RuviformStatePermission>();
            let before = permission.and_then(|ops| state_permission_snapshot(handle, ops));
            let mut reader = std::io::Cursor::new(state_bytes);
            self.shared.facts.invalidate_generation();
            if let Err(_error) = state.load(&handle, &mut reader) {
                let after = permission.and_then(|ops| state_permission_snapshot(handle, ops));
                return Err(classify_state_failure(before, after));
            }
            Ok(())
        })
    }

    /// `state_capture_capability` — `Declared` only when the live
    /// instance exposes the fixture-private `ruviform.state-capture`
    /// extension.
    fn state_capture_capability(&self) -> StateCaptureCapability {
        CLAP_INSTANCES.with(|cell| match cell.borrow().get(&self.instance_key) {
            Some(instance) => {
                if capture_seam(instance.plugin_shared_handle()).is_some() {
                    StateCaptureCapability::declared()
                } else {
                    StateCaptureCapability::unsupported()
                }
            }
            None => StateCaptureCapability::unsupported(),
        })
    }

    /// `begin_state_capture` — passes the host-minted context through
    /// to the private seam unchanged.
    #[expect(unsafe_code)]
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError> {
        with_instance(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_shared_handle();
            let Some(seam) = capture_seam(handle) else {
                return Err(HostError::Unsupported);
            };
            let token = context.token();
            let (Some(scope), Some(boundary)) = (
                capture_scope_abi(token.scope()),
                capture_boundary_abi(context.boundary()),
            ) else {
                return Err(HostError::InvalidValue);
            };
            // SAFETY: `handle` is the live plugin instance the extension
            // pointer came from; the signature is the documented ABI.
            let acknowledged = unsafe {
                (seam.begin_state_capture)(
                    handle.as_raw(),
                    token.generation(),
                    token.nonce(),
                    scope,
                    boundary,
                    token.expires_at_ticks(),
                    0,
                )
            };
            if acknowledged {
                Ok(())
            } else {
                Err(HostError::PluginFailed)
            }
        })
    }

    /// `capture_state_with_agreement` — requests the exact echo
    /// through the seam, verifies it field-by-field, then reads the
    /// state bytes through `clap.ext.state`.
    #[expect(unsafe_code)]
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        let token = context.token();
        let (Some(scope), Some(boundary)) = (
            capture_scope_abi(token.scope()),
            capture_boundary_abi(context.boundary()),
        ) else {
            return Err(HostError::InvalidValue);
        };
        with_instance(self.instance_key, HostError::PluginFailed, |instance| {
            let handle = instance.plugin_shared_handle();
            let Some(seam) = capture_seam(handle) else {
                return Err(HostError::Unsupported);
            };
            let mut echo_generation = 0_u64;
            let mut echo_nonce = 0_u64;
            let mut echo_scope = 0_u32;
            let mut echo_expires = 0_u64;
            // SAFETY: `handle` is the live plugin instance the extension
            // pointer came from; the out pointers are live stack slots.
            let echoed = unsafe {
                (seam.capture_state_echo)(
                    handle.as_raw(),
                    token.generation(),
                    token.nonce(),
                    scope,
                    boundary,
                    token.expires_at_ticks(),
                    0,
                    &raw mut echo_generation,
                    &raw mut echo_nonce,
                    &raw mut echo_scope,
                    &raw mut echo_expires,
                )
            };
            if !echoed
                || echo_generation != token.generation()
                || echo_nonce != token.nonce()
                || echo_scope != scope
                || echo_expires != token.expires_at_ticks()
            {
                return Err(HostError::PluginFailed);
            }
            Ok(())
        })?;
        let bytes = self.save_state()?;
        Ok(StateCaptureResponse { bytes, token })
    }

    /// `open_gui` → `clap.ext.gui` negotiation → `create` →
    /// `set_parent` → `show` — Windows `win32` embedded attach only.
    #[expect(unsafe_code)]
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        if self.gui.is_some() {
            return Err(HostError::PluginFailed);
        }
        let gui = with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            // Validate lifecycle before answering platform capabilities.
            let api_type = EDITOR_GUI_API.ok_or(HostError::Unsupported)?;
            let handle = instance.plugin_handle();
            let Some(gui) = handle.get_extension::<EditorGui>() else {
                return Err(HostError::Unsupported);
            };
            // Embedded only — `is_floating = false`.
            let configuration = GuiConfiguration {
                api_type,
                is_floating: false,
            };
            if !gui.api.is_api_supported(&handle, configuration) {
                return Err(HostError::Unsupported);
            }
            gui.api
                .create(&handle, configuration)
                .map_err(|_| HostError::PluginFailed)?;
            // SAFETY: the payload is the session-redeemed parent HWND the
            // caller keeps alive for the GUI's lifetime.
            let window = unsafe { Window::from_win32_hwnd(parent.payload() as *mut c_void) };
            if unsafe { gui.api.set_parent(&handle, window) }.is_err() {
                gui.api.destroy(&handle);
                return Err(HostError::PluginFailed);
            }
            if gui.api.show(&handle).is_err() {
                gui.api.destroy(&handle);
                return Err(HostError::PluginFailed);
            }
            Ok(gui)
        })?;
        self.gui_seq = self.gui_seq.wrapping_add(1);
        self.gui = Some(gui);
        self.gui_parent = Some(parent);
        Ok(GuiHandle::new(self.gui_seq))
    }

    /// `close_gui` → `hide` (best-effort) → `destroy`.
    fn close_gui(&mut self) -> Result<(), HostError> {
        let Some(gui) = self.gui.take() else {
            return Err(HostError::Unsupported);
        };
        self.gui_parent = None;
        self.teardown_gui(gui);
        Ok(())
    }

    fn can_resize_docked_gui(&mut self) -> bool {
        let (Some(gui), Some(_)) = (self.gui.as_ref(), self.gui_parent) else {
            return false;
        };
        with_instance_mut(self.instance_key, (), |instance| {
            Ok(gui.supports_docked_resize(instance.plugin_handle()))
        })
        .unwrap_or(false)
    }

    fn can_focus_docked_gui(&mut self) -> bool {
        self.gui_parent.is_some()
            && self
                .with_editor_ops(|handle, ops| {
                    Ok(handle.use_extension(&ops.0).apply_focus.is_some())
                })
                .unwrap_or(false)
    }

    fn can_toggle_docked_gui(&mut self) -> bool {
        let (Some(gui), Some(_)) = (self.gui.as_ref(), self.gui_parent) else {
            return false;
        };
        with_instance_mut(self.instance_key, (), |instance| {
            let handle = instance.plugin_handle();
            let table = handle.use_extension(&gui.table);
            Ok(table.hide.is_some() && table.show.is_some())
        })
        .unwrap_or(false)
    }

    /// `set_gui_size` → `can_resize` gate → `set_size`.
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        let Some(gui) = self.gui.as_ref() else {
            return Err(HostError::Unsupported);
        };
        with_instance_mut(self.instance_key, HostError::Unsupported, |instance| {
            let handle = instance.plugin_handle();
            if !gui.api.can_resize(&handle) {
                return Err(HostError::Unsupported);
            }
            gui.api
                .set_size(
                    &handle,
                    ClapGuiSize {
                        width: gui_size_component(size.width),
                        height: gui_size_component(size.height),
                    },
                )
                .map_err(|_| HostError::PluginFailed)
        })
    }

    /// `set_gui_visibility` → `hide`/`show`.
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        let Some(gui) = self.gui.as_ref() else {
            return Err(HostError::Unsupported);
        };
        with_instance_mut(self.instance_key, HostError::Unsupported, |instance| {
            let handle = instance.plugin_handle();
            let result = if visible {
                gui.api.show(&handle)
            } else {
                gui.api.hide(&handle)
            };
            result.map_err(|_| HostError::PluginFailed)
        })
    }

    /// `set_gui_parent` → `set_parent` — re-embeds the live GUI under
    /// a freshly redeemed parent HWND.
    #[expect(unsafe_code)]
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        let Some(gui) = self.gui.as_ref() else {
            return Err(HostError::Unsupported);
        };
        with_instance_mut(self.instance_key, HostError::Unsupported, |instance| {
            let handle = instance.plugin_handle();
            // SAFETY: the payload is the session-redeemed parent HWND the
            // caller keeps alive for the GUI's lifetime.
            let window = unsafe { Window::from_win32_hwnd(parent.payload() as *mut c_void) };
            // SAFETY: `window` wraps the live redeemed HWND above.
            unsafe { gui.api.set_parent(&handle, window) }.map_err(|_| HostError::PluginFailed)?;
            Ok(())
        })?;
        self.gui_parent = Some(parent);
        Ok(())
    }

    /// `set_gui_focus` → `ruviform.editor-ops` `apply_focus`.
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        self.apply_editor_focus(u8::from(focused), EDITOR_OPS_TARGET_EDITOR, 0)
    }

    /// `send_gui_key` → `ruviform.editor-ops` `deliver_key`.
    #[expect(unsafe_code)]
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        let key = u16::try_from(u32::from(event.key)).map_err(|_| HostError::InvalidValue)?;
        let direction: u8 = match event.direction {
            GuiKeyDirection::Down => EDITOR_OPS_KEY_DOWN,
            GuiKeyDirection::Up => EDITOR_OPS_KEY_UP,
            _ => return Err(HostError::InvalidValue),
        };
        self.with_editor_ops(|handle, ops| {
            let Some(deliver_key) = handle.use_extension(&ops.0).deliver_key else {
                return Err(HostError::Unsupported);
            };
            // SAFETY: `handle` is the live plugin instance the extension
            // pointer came from; the signature is the documented ABI.
            let accepted = unsafe {
                deliver_key(
                    handle.as_raw(),
                    direction,
                    u32::from(key),
                    u32::from(event.key_code.cast_unsigned()),
                    u32::from(event.modifiers.bits),
                )
            };
            if accepted {
                Ok(())
            } else {
                Err(HostError::PluginFailed)
            }
        })
    }

    /// `set_gui_focus_target` → `ruviform.editor-ops` `apply_focus`.
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        match target {
            GuiFocusTarget::Editor => self.apply_editor_focus(1, EDITOR_OPS_TARGET_EDITOR, 0),
            GuiFocusTarget::EditorElement { element } => {
                self.apply_editor_focus(1, EDITOR_OPS_TARGET_ELEMENT, element)
            }
            GuiFocusTarget::HostWindow => Self::focus_host_window(self),
            _ => Err(HostError::InvalidValue),
        }
    }

    /// `set_gui_popup` → `ruviform.editor-ops` `popup`.
    #[expect(unsafe_code)]
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        let kind: u8 = match kind {
            GuiPopupKind::ChildWindow => EDITOR_OPS_POPUP_CHILD,
            GuiPopupKind::Dialog => EDITOR_OPS_POPUP_DIALOG,
            _ => return Err(HostError::InvalidValue),
        };
        self.with_editor_ops(|handle, ops| {
            let Some(popup) = handle.use_extension(&ops.0).popup else {
                return Err(HostError::Unsupported);
            };
            // SAFETY: `handle` is the live plugin instance the extension
            // pointer came from; the signature is the documented ABI.
            if unsafe { popup(handle.as_raw(), kind, u8::from(open)) } {
                Ok(())
            } else {
                Err(HostError::PluginFailed)
            }
        })
    }

    /// `drain_gui_requests` — moves the shared queue's pending
    /// plugin→host requests into `out` (Issue #873).
    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        drain_gui_request_queue(&self.shared.gui_requests, out);
    }

    /// `drain_dirty_notices` — moves the shared queue's pending
    /// plugin→host dirty notifications into `out` (Issue #891).
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        drain_dirty_notice_queue(&self.shared.dirty_notices, out);
    }

    /// `drain_param_notices` — merges the RT-produced gesture stream
    /// (a [`ParamNotice::Dropped`] ahead of it when the RT buffer
    /// refused notices since the last drain) with the shared
    /// main-thread/lifecycle queue (Issue #912).
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        let mut gesture = self
            .shared
            .gesture_notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if gesture.dropped > 0 {
            let count = u32::try_from(gesture.dropped).unwrap_or(u32::MAX);
            out.push(ParamNotice::Dropped { count });
            gesture.dropped = 0;
        }
        out.append(&mut gesture.pending);
        drop(gesture);
        drain_param_notice_queue(&self.shared.param_notices, out);
    }
    fn processor_latency(&mut self) -> Result<ProcessorLatency, HostError> {
        let value = self.shared.facts.latency();
        if value != Ok(ProcessorLatency::NotReady) && self.shared.requests.dirty() {
            return Ok(ProcessorLatency::Stale);
        }
        value
    }

    fn service_token(&mut self) -> Result<Option<ServiceToken>, HostError> {
        Ok(Some(self.shared.requests.token()))
    }

    fn service_control(&mut self) -> Result<Option<ControlService>, HostError> {
        with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            Ok(self
                .shared
                .requests
                .service(|| instance.call_on_main_thread_callback()))
        })
    }

    fn declared_tail(&mut self) -> Result<DeclaredTail, HostError> {
        let value = self.shared.facts.tail();
        if !matches!(value, DeclaredTail::Unavailable) {
            return with_instance(self.instance_key, HostError::PluginFailed, |_| {
                Ok(if self.shared.requests.dirty() {
                    DeclaredTail::Stale
                } else {
                    value
                })
            });
        }
        Ok(value)
    }

    fn query_live_declared_tail(&mut self) -> Result<DeclaredTail, HostError> {
        let cached = self.declared_tail()?;
        let DeclaredTail::Snapshot(snapshot) = cached else {
            return Ok(cached);
        };
        let live = with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            if !instance.is_active() {
                return Err(HostError::PluginFailed);
            }
            Ok(read_tail_declaration(instance.plugin_handle()))
        })?;
        if live != snapshot.fact {
            // A missed notification must not make an old declaration current
            // again, even if a later ABI read returns the old number.
            self.shared.facts.invalidate_tail();
        }
        // Also recheck the revision and restart request after calling the ABI.
        self.declared_tail()
    }

    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.shared.facts.invalidate_tail();
        Ok(())
    }
}

impl Drop for ClapControlPlugin {
    fn drop(&mut self) {
        // GUI teardown precedes the instance descent: `gui.destroy`
        // frees the plugin's window resources while the instance's
        // main-thread handle is still alive — CLAP requires GUI
        // destruction before `plugin.destroy` (design D3). A
        // `close_gui` that already ran makes this a defined no-op.
        if let Some(gui) = self.gui.take() {
            self.teardown_gui(gui);
        }
        // Fallback for an instance dropped before normal
        // deactivation: recover the `Stopped` processor — from
        // `deactivation` when the audio face released it, or from the
        // never-consumed `activation` hand-off when the instance was
        // retired mid-`Activate` — and deactivate honestly. When the
        // runner sequenced `deactivate_audio` → `deactivate_control`
        // this is already a no-op (`is_active()` is false).
        let _ = with_instance_mut(self.instance_key, HostError::PluginFailed, |instance| {
            if instance.is_active()
                && let Some(stopped) = self.shared.take_stopped_processor()
            {
                instance.deactivate(stopped);
            }
            Ok(())
        });
        // Releasing the thread-local entry drops the `PluginInstance`
        // here — on its owning thread — running `plugin.destroy` after
        // the GUI descent above, the CLAP-required order (design D3).
        CLAP_INSTANCES.with(|cell| {
            cell.borrow_mut().remove(&self.instance_key);
        });
    }
}

impl ClapAudioPlugin {
    fn dormant(shared: Arc<ClapShared>) -> Self {
        Self {
            shared,
            processor: None,
            min_frames: 0,
            max_frames: 0,
            routing_params: None,
            input_scratch: Vec::new(),
            output_scratch: Vec::new(),
            input_ports: AudioPorts::with_capacity(0, 0),
            output_ports: AudioPorts::with_capacity(0, 0),
            input_events: EventBuffer::new(),
            output_events: BoundedOutputBuffer::with_capacity(0),
            pending_reports: Vec::new(),
            report_sort_scratch: Vec::new(),
            report_stats: ReportStats::new(),
            input_midi_stats: InputMidiStats::new(),
            out_ump: UmpDecoderPool::new(),
        }
    }

    fn valid_block(
        &self,
        inputs: &[HostInput<'_>],
        outputs: &[HostOutput<'_>],
        frames: usize,
    ) -> bool {
        matches!(self.processor, Some(PluginAudioProcessor::Started(_)))
            && (self.min_frames..=self.max_frames).contains(&frames)
            && channels_match_declared(inputs, outputs, frames)
    }

    fn render(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        frames: usize,
        transport: Option<TransportInfo>,
    ) -> ProcessResult {
        let Some(PluginAudioProcessor::Started(started)) = self.processor.as_mut() else {
            // `process` outside Processing — a defined rejection.
            return ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE);
        };

        // Bounce the immutable host input into scratch.
        bounce_input(&mut self.input_scratch, inputs, frames);
        let input_buffers = self
            .input_ports
            .with_input_buffers(
                self.input_scratch
                    .iter_mut()
                    .map(|scratch| AudioPortBuffer {
                        latency: 0,
                        channels: AudioPortBufferType::f32_input_only(scratch.iter_mut().map(
                            |channel| InputChannel {
                                buffer: &mut channel[..frames],
                                is_constant: false,
                            },
                        )),
                    }),
            );
        let mut output_buffers =
            self.output_ports
                .with_output_buffers(self.output_scratch.iter_mut().map(|scratch| {
                    AudioPortBuffer {
                        latency: 0,
                        channels: AudioPortBufferType::f32_output_only(
                            scratch.iter_mut().map(|channel| &mut channel[..frames]),
                        ),
                    }
                }));

        let input_events = self.input_events.as_input();
        self.output_events.clear();
        let mut output_events = OutputEvents::from_buffer(&mut self.output_events);
        // `steady_time` stays `None`; `transport` maps the neutral
        // snapshot to a CLAP `clap_event_transport` when supplied.
        let clap_transport = transport.map(|info| transport_event(&info));

        let status = started.process(
            &input_buffers,
            &mut output_buffers,
            &input_events,
            &mut output_events,
            None,
            clap_transport.as_ref(),
        );

        // Bounce processed scratch back to the host-visible output.
        bounce_output(&self.output_scratch, outputs, frames);
        block_result(status.ok())
    }

    /// Translates the plugin's buffered output events into canonical
    /// [`Event`] reports appended to `pending_reports`. Gesture edges
    /// are not reports: [`translate_output_notice`] routes them into
    /// the shared `gesture_notices` cell under the same capacity law.
    ///
    /// **RT contract:** RT-suitable — bounded scan; the only lock is
    /// `gesture_notices`, taken solely when a gesture notice is
    /// produced (rare) and never contended (single producer).
    fn collect_output_reports(&mut self) {
        let block_start = self.pending_reports.len();
        let params = self.routing_params.as_deref().unwrap_or(self.shared.params);
        self.report_stats.refused = self
            .report_stats
            .refused
            .saturating_add(self.output_events.take_refused());
        for unknown in self.output_events.iter() {
            match unknown.as_core_event() {
                Some(CoreEventSpace::Midi(_) | CoreEventSpace::Midi2(_)) => {
                    collect_midi_reports(
                        unknown,
                        &mut self.out_ump,
                        &mut self.pending_reports,
                        &mut self.report_stats,
                    );
                }
                _ => {
                    if let Some(event) = translate_output_event(unknown, params) {
                        push_report(&mut self.pending_reports, &mut self.report_stats, event);
                    } else if let Some(notice) = translate_output_notice(unknown, params) {
                        let mut notices = self
                            .shared
                            .gesture_notices
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        if notices.pending.len() < notices.pending.capacity() {
                            notices.pending.push(notice);
                        } else {
                            notices.dropped += 1;
                        }
                    } else {
                        self.report_stats.skipped = self.report_stats.skipped.saturating_add(1);
                    }
                }
            }
        }
        let block_reports = &mut self.pending_reports[block_start..];
        self.report_sort_scratch.clear();
        self.report_sort_scratch.extend_from_slice(block_reports);
        sort_events_by_frame_offset(block_reports, &mut self.report_sort_scratch);
    }
}

impl ErasedAudioPlugin for ClapAudioPlugin {
    /// The audio half of `prepare` → takes the staged
    /// [`ClapActivation`] (the `Stopped` processor plus declared port
    /// topology), sizes every RT buffer, and snapshots the routing
    /// parameter table — all under `config`, non-RT.
    fn prepare_audio(
        &mut self,
        config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        let Some(activation) = self
            .shared
            .activation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        else {
            // `prepare_control` did not stage an activation — a
            // lifecycle violation, reported as an activation failure.
            return Err(PrepareError::ActivationFailed);
        };
        let ClapActivation {
            processor,
            in_channels,
            out_channels,
        } = activation;

        let max_frames = usize::try_from(config.max_frames()).unwrap_or(usize::MAX);
        self.min_frames = usize::try_from(config.min_frames()).unwrap_or(usize::MAX);
        self.max_frames = max_frames;
        self.processor = Some(processor);
        self.input_scratch = in_channels
            .iter()
            .map(|&count| vec![vec![0.0; max_frames]; usize::try_from(count).unwrap_or(0)])
            .collect();
        self.output_scratch = out_channels
            .iter()
            .map(|&count| vec![vec![0.0; max_frames]; usize::try_from(count).unwrap_or(0)])
            .collect();
        let total_in: usize = in_channels
            .iter()
            .map(|&count| usize::try_from(count).unwrap_or(usize::MAX))
            .sum();
        let total_out: usize = out_channels
            .iter()
            .map(|&count| usize::try_from(count).unwrap_or(usize::MAX))
            .sum();
        self.input_ports = AudioPorts::with_capacity(total_in, in_channels.len());
        self.output_ports = AudioPorts::with_capacity(total_out, out_channels.len());
        self.input_events = EventBuffer::with_capacity(MAX_INPUT_EVENTS);
        self.output_events = BoundedOutputBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        // Report collection buffers — reserved once; `process` pushes
        // inside capacity (defined drop past it).
        self.report_stats.skipped = self
            .report_stats
            .skipped
            .saturating_add(u64::try_from(self.pending_reports.len()).unwrap_or(u64::MAX));
        self.pending_reports.clear();
        self.pending_reports.reserve(MAX_EVENTS_PER_BLOCK);
        self.report_sort_scratch.clear();
        self.report_sort_scratch.reserve(MAX_EVENTS_PER_BLOCK);
        // The shared gesture-notice buffer's capacity bound is
        // reserved once here so `collect_output_reports`' capacity law
        // matches the retired `pending_param_notices` exactly.
        {
            let mut notices = self
                .shared
                .gesture_notices
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            notices.pending.clear();
            notices.pending.reserve(MAX_EVENTS_PER_BLOCK);
            notices.dropped = 0;
        }
        // Snapshot the routing table — frozen for the whole processing
        // window (re-enumeration is refused while active), so the
        // per-block read never touches the shared lock.
        self.routing_params.clone_from(
            &self
                .shared
                .routing_params
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        // A new processing session restarts the plugin's output
        // stream — dialect state must not leak across activations.
        self.out_ump.reset();
        self.shared.facts.publish(*config);
        Ok(())
    }

    /// `process` → `StartedPluginAudioProcessor::process` — see the
    /// module docs for the input/output bounce design, event mapping
    /// and the `None`/`None` steady-time/transport boundary.
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation, no blocking.
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult {
        let frames = usize::try_from(events.block_frames()).unwrap_or(usize::MAX);
        if events.len() > MAX_INPUT_EVENTS || !self.valid_block(inputs, outputs, frames) {
            return ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE);
        }

        let params = self.routing_params.as_deref().unwrap_or(self.shared.params);
        push_events(
            &mut self.input_events,
            params,
            events,
            frames,
            &mut self.input_midi_stats,
        );
        let result = self.render(inputs, outputs, frames, transport);
        self.collect_output_reports();
        result
    }

    /// `start_processing` → `Stopped` → `Started` transition.
    fn start_processing(&mut self) -> Result<(), HostError> {
        let Some(processor) = self.processor.as_mut() else {
            return Err(HostError::PluginFailed);
        };
        processor
            .start_processing()
            .map(|_| ())
            .map_err(|_| HostError::PluginFailed)
    }

    /// `stop_processing` → `Started` → `Stopped` transition.
    fn stop_processing(&mut self) -> Result<(), HostError> {
        let Some(processor) = self.processor.as_mut() else {
            return Err(HostError::PluginFailed);
        };
        processor
            .stop_processing()
            .map(|_| ())
            .map_err(|_| HostError::PluginFailed)
    }

    /// The audio half of `deactivate`: releases the processor back to
    /// the shared `deactivation` cell as `Stopped` (for the control
    /// face's `instance.deactivate`) and frees every RT buffer.
    fn deactivate_audio(&mut self) -> Result<(), HostError> {
        self.shared.facts.clear();
        let Some(processor) = self.processor.take() else {
            return Err(HostError::PluginFailed);
        };
        let stopped = processor.into_stopped();
        *self
            .shared
            .deactivation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stopped);
        self.min_frames = 0;
        self.max_frames = 0;
        self.routing_params = None;
        self.input_scratch = Vec::new();
        self.output_scratch = Vec::new();
        self.input_ports = AudioPorts::with_capacity(0, 0);
        self.output_ports = AudioPorts::with_capacity(0, 0);
        self.input_events = EventBuffer::new();
        self.output_events = BoundedOutputBuffer::with_capacity(0);
        Ok(())
    }

    /// Moves the accumulated canonical reports into `out`.
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.pending_reports);
    }

    fn event_loss_stats(&mut self) -> Option<ruviform_plugin_core::EventLossStats> {
        Some(ruviform_plugin_core::EventLossStats {
            input_skipped: self.input_midi_stats.skipped,
            output_skipped: self.report_stats.skipped,
            output_refused: self.report_stats.refused,
        })
    }
}

impl Drop for ClapAudioPlugin {
    fn drop(&mut self) {
        // Return an in-flight processor to the shared cell as `Stopped`
        // so the control face's `Drop`/`deactivate_control` can hand it
        // to `instance.deactivate`. On the runner's sequenced teardown
        // `deactivate_audio` already ran, so this is a defined no-op;
        // it is the backstop for an instance dropped mid-activation.
        if let Some(processor) = self.processor.take() {
            let stopped = processor.into_stopped();
            *self
                .shared
                .deactivation
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(stopped);
        }
    }
}

// ---------------------------------------------------------------------------
// Editor GUI platform API
// ---------------------------------------------------------------------------

/// The CLAP GUI API type this OS offers for embedded attach —
/// `Some(GuiApiType::WIN32)` only on Windows; other platforms hold
/// `None` so `open_gui` answers the honest `Unsupported` instead of
/// claiming an unverified Cocoa/X11/Wayland embed (design
/// `f0fccbd03243:docs/designs/issue-389-clap-l0-editor-attach.md` D4).
#[cfg(target_os = "windows")]
const EDITOR_GUI_API: Option<GuiApiType<'static>> = Some(GuiApiType::WIN32);

/// Non-Windows attach is not implemented — see the Windows arm.
#[cfg(not(target_os = "windows"))]
const EDITOR_GUI_API: Option<GuiApiType<'static>> = None;

// ---------------------------------------------------------------------------
// Private editor-ops extension (`ruviform.editor-ops`, host side)
// ---------------------------------------------------------------------------

/// `GuiKeyDirection::Down`'s `ruviform.editor-ops` discriminant —
/// the wire-v8 value both sides agree on.
const EDITOR_OPS_KEY_DOWN: u8 = 0;
/// `GuiKeyDirection::Up`'s `ruviform.editor-ops` discriminant.
const EDITOR_OPS_KEY_UP: u8 = 1;
/// `GuiFocusTarget::Editor`'s `ruviform.editor-ops` discriminant.
const EDITOR_OPS_TARGET_EDITOR: u8 = 0;
/// `GuiFocusTarget::EditorElement`'s `ruviform.editor-ops`
/// discriminant.
const EDITOR_OPS_TARGET_ELEMENT: u8 = 1;
/// `GuiPopupKind::ChildWindow`'s `ruviform.editor-ops` discriminant.
const EDITOR_OPS_POPUP_CHILD: u8 = 0;
/// `GuiPopupKind::Dialog`'s `ruviform.editor-ops` discriminant.
const EDITOR_OPS_POPUP_DIALOG: u8 = 1;

/// The `#[repr(C)]` vtable of the private `ruviform.editor-ops`
/// plugin extension — the fixture-private seam (Issue #630 K1)
/// through which the host-side GUI verbs `send_gui_key`/
/// `set_gui_focus`/`set_gui_focus_target`/`set_gui_popup` reach the
/// plugin, `clap.ext.gui` carrying no key/focus/popup verbs of its
/// own. This is **synthetic verb delivery**: the values land in the
/// plugin's vtable, never an OS input queue or focus routing.
///
/// **ABI contract — mirrored verbatim by the fixture**
/// (`ruviform-plugin-test-clap` `editor.rs`; the two crates cannot
/// share the type, so this layout plus the discriminant consts
/// above is the contract):
///
/// - extension id: `ruviform.editor-ops`
/// - field order: `deliver_key`, `apply_focus`, `popup`
/// - `deliver_key(plugin, direction, key, key_code, modifiers) ->
///   bool` — `direction` is `GuiKeyDirection`'s discriminant
///   (`Down` = 0, `Up` = 1); `key` the UTF-16 code unit; `key_code`
///   the Win32 virtual-key value (the `i16` bit pattern
///   zero-extended); `modifiers` the `GuiModifiers` bitmask — all
///   16-bit values in `u32` slots.
/// - `apply_focus(plugin, focused, target, element) -> bool` —
///   `focused` is strict `{0,1}`; `target` is `GuiFocusTarget`'s
///   discriminant (`Editor` = 0, `EditorElement` = 1; `HostWindow`
///   = 2 never reaches the plugin — the adapter consumes it);
///   `element` the opaque id, `0` for non-element targets.
/// - `popup(plugin, kind, open) -> bool` — `kind` is
///   `GuiPopupKind`'s discriminant (`ChildWindow` = 0, `Dialog` = 1);
///   `open` is strict `{0,1}`.
/// - every member returns `false` on a defined rejection
///   (unassigned byte, out-of-range value, no created GUI) — the
///   adapter maps `false` to `HostError::PluginFailed`.
#[repr(C)]
#[derive(Copy, Clone)]
struct ClapPluginRuviformEditorOps {
    deliver_key: Option<
        unsafe extern "C" fn(
            plugin: *const clap_plugin,
            direction: u8,
            key: u32,
            key_code: u32,
            modifiers: u32,
        ) -> bool,
    >,
    apply_focus: Option<
        unsafe extern "C" fn(
            plugin: *const clap_plugin,
            focused: u8,
            target: u8,
            element: u32,
        ) -> bool,
    >,
    popup: Option<unsafe extern "C" fn(plugin: *const clap_plugin, kind: u8, open: u8) -> bool>,
}

/// The host-side handle to the plugin's `ruviform.editor-ops`
/// extension — wraps the [`RawExtension`] `plugin.get_extension`
/// returns; [`ClapPluginRuviformEditorOps`] documents the ABI
/// contract this points at.
#[derive(Copy, Clone)]
struct RuviformEditorOps(RawExtension<PluginExtensionSide, ClapPluginRuviformEditorOps>);

// SAFETY: `IDENTIFIERS` names the private seam whose vtable layout
// `ClapPluginRuviformEditorOps` pins down; `from_raw` only re-wraps
// the raw pointer the host fetched under that id — the
// `RawExtension::cast` contract's `T` is exactly that vtable type.
#[expect(unsafe_code)]
unsafe impl Extension for RuviformEditorOps {
    const IDENTIFIERS: &[&CStr] = &[c"ruviform.editor-ops"];
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: the caller guarantees the raw extension answers to
        // `ruviform.editor-ops`, whose pointee is
        // `ClapPluginRuviformEditorOps` by the documented contract.
        Self(unsafe { raw.cast() })
    }
}

// ---------------------------------------------------------------------------
// Private state-permission diagnostic extension (`ruviform.state-permission`)
// ---------------------------------------------------------------------------

/// The `#[repr(C)]` vtable of the private
/// `ruviform.state-permission` extension — the explicit fixture/adapter
/// contract that lets the plugin classify a state-verb rejection
/// without overloading CLAP's boolean failure.
///
/// **ABI contract — mirrored verbatim by the fixture**
/// (`ruviform-plugin-test-clap` `fault.rs`):
///
/// - extension id: `ruviform.state-permission`
/// - field order: `contract_version`, `state_rejection`
/// - `contract_version(plugin) -> u32` returns `1`.
/// - `state_rejection(plugin) -> u64` returns a packed diagnostic:
///   high 32 bits a generation incremented by every rejected state
///   verb, low 32 bits `1` for plugin-originated permission denial or
///   `2` for ordinary state rejection. `0` means no rejection yet.
/// - The adapter snapshots the packed value before one serialized
///   state verb and consults it after a failure. Only a changed
///   generation may classify that failure; a bare CLAP `false` is
///   never evidence of permission denial by itself.
#[repr(C)]
#[derive(Copy, Clone)]
struct ClapPluginRuviformStatePermission {
    contract_version: Option<unsafe extern "C" fn(plugin: *const clap_plugin) -> u32>,
    state_rejection: Option<unsafe extern "C" fn(plugin: *const clap_plugin) -> u64>,
}

/// Host-side handle to `ruviform.state-permission`.
#[derive(Copy, Clone)]
struct RuviformStatePermission(
    RawExtension<PluginExtensionSide, ClapPluginRuviformStatePermission>,
);

// SAFETY: `IDENTIFIERS` names the private seam whose vtable layout
// `ClapPluginRuviformStatePermission` pins down; `from_raw` only
// re-wraps the raw pointer fetched under that id.
#[expect(unsafe_code)]
unsafe impl Extension for RuviformStatePermission {
    const IDENTIFIERS: &[&CStr] = &[c"ruviform.state-permission"];
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: the caller guarantees the raw extension answers to
        // `ruviform.state-permission`, whose pointee is
        // `ClapPluginRuviformStatePermission` by the documented contract.
        Self(unsafe { raw.cast() })
    }
}

/// Reads the seam's packed diagnostic when the vtable is complete and
/// speaks contract version 1. `None` means the seam is unusable, never
/// evidence by itself.
#[expect(unsafe_code)]
fn state_permission_snapshot(
    handle: PluginMainThreadHandle<'_>,
    ops: RuviformStatePermission,
) -> Option<u64> {
    let raw = handle.use_extension(&ops.0);
    let contract_version = raw.contract_version?;
    let state_rejection = raw.state_rejection?;
    // SAFETY: `handle` is the live plugin instance the extension
    // pointer came from; both signatures are the documented ABI.
    (unsafe { contract_version(handle.as_raw()) } == 1)
        // SAFETY: same object and ABI contract as above.
        .then(|| unsafe { state_rejection(handle.as_raw()) })
}

/// Maps one failed CLAP state verb using only the explicit fresh
/// diagnostic. Generic rejection (`2`), a stale diagnostic, an absent
/// seam and every other outcome stay `PluginFailed`.
fn classify_state_failure(before: Option<u64>, after: Option<u64>) -> HostError {
    const STATE_REJECTION_PERMISSION_DENIED: u64 = 1;
    match (before, after) {
        (Some(before), Some(after))
            if after != before
                && (after & u64::from(u32::MAX)) == STATE_REJECTION_PERMISSION_DENIED =>
        {
            HostError::PermissionDenied
        }
        _ => HostError::PluginFailed,
    }
}

#[cfg(test)]
mod state_permission_classification_tests {
    use super::*;

    /// A failure that the plugin did not freshly classify — including
    /// a host/store-side stream or permission failure, which cannot
    /// advance the plugin-owned diagnostic generation — is never
    /// reclassified as plugin-originated `PermissionDenied`.
    #[test]
    fn failure_without_fresh_plugin_diagnostic_is_not_permission_denied() {
        let permission = (1_u64 << 32) | 1;
        let generic = (1_u64 << 32) | 2;
        assert_eq!(
            classify_state_failure(Some(0), Some(permission)),
            HostError::PermissionDenied
        );
        for (before, after) in [
            (None, None),
            (Some(0), Some(0)),
            (Some(0), Some(generic)),
            (Some(permission), Some(permission)),
            (Some(0), None),
        ] {
            assert_eq!(
                classify_state_failure(before, after),
                HostError::PluginFailed
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Private coordinated state-capture extension (`ruviform.state-capture`)
// ---------------------------------------------------------------------------

/// The `#[repr(C)]` vtable of the private `ruviform.state-capture`
/// extension — the explicit fixture/adapter contract through which a
/// plugin participates in coordinated state capture acknowledgement
/// and exact token echo (rf#1072).
///
/// **ABI contract — mirrored verbatim by the fixture**
/// (`ruviform-plugin-test-clap` `stateful.rs`):
///
/// - extension id: `ruviform.state-capture`
/// - field order: `contract_version`, `begin_state_capture`,
///   `capture_state_echo`
/// - `contract_version(plugin) -> u32` returns `1`.
/// - `begin_state_capture(plugin, generation, nonce, scope, boundary,
///   expires_at_ticks, reserved) -> bool` records the host-minted
///   context; `false` for unknown discriminants or non-zero reserved.
/// - `capture_state_echo(plugin, …same inputs…, out_generation,
///   out_nonce, out_scope, out_expires_at_ticks) -> bool` succeeds
///   only when the presented token exactly matches the acknowledgement
///   and writes the exact token values through the out pointers.
///
/// v1 encoding: `generation`/`nonce`/`expires_at_ticks` are `u64`,
/// `scope`/`boundary`/`reserved` are `u32`. Scope `0` is
/// `InstanceState`; boundaries are `Created = 0` … `Destroyed = 5` —
/// fixed ABI values, never Rust enum layout. `expires_at_ticks` is an
/// opaque issuer-local value the plugin echoes but never interprets.
/// The seam carries no state bytes: after a successful exact echo the
/// adapter reads bytes through `clap.ext.state`, so capture bytes are
/// byte-identical to `save_state`. The adapter never mints, reuses or
/// validates tokens — the host-side issuer owns that bookkeeping.
#[repr(C)]
#[derive(Copy, Clone)]
struct ClapPluginRuviformStateCapture {
    contract_version: Option<unsafe extern "C" fn(plugin: *const clap_plugin) -> u32>,
    begin_state_capture: Option<RvfCaptureBeginFn>,
    capture_state_echo: Option<RvfCaptureEchoFn>,
}

/// Host-side handle to `ruviform.state-capture`.
#[derive(Copy, Clone)]
struct RuviformStateCapture(RawExtension<PluginExtensionSide, ClapPluginRuviformStateCapture>);

// SAFETY: `IDENTIFIERS` names the private seam whose vtable layout
// `ClapPluginRuviformStateCapture` pins down; `from_raw` only
// re-wraps the raw pointer fetched under that id.
#[expect(unsafe_code)]
unsafe impl Extension for RuviformStateCapture {
    const IDENTIFIERS: &[&CStr] = &[c"ruviform.state-capture"];
    type ExtensionSide = PluginExtensionSide;

    unsafe fn from_raw(raw: RawExtension<Self::ExtensionSide>) -> Self {
        // SAFETY: the caller guarantees the raw extension answers to
        // `ruviform.state-capture`, whose pointee is
        // `ClapPluginRuviformStateCapture` by the documented contract.
        Self(unsafe { raw.cast() })
    }
}

/// The capture seam's resolved vtable entries — `Some` only when the
/// extension exists, every vtable slot is populated and the version
/// handshake answers the contract version this adapter implements.
/// Missing extensions, incomplete vtables and unsupported versions all
/// answer `None`: no promotion path exists.
struct CaptureSeam {
    begin_state_capture: RvfCaptureBeginFn,
    capture_state_echo: RvfCaptureEchoFn,
}

/// v1 private-contract constants shared by both ABI mirrors.
const RVF_CAPTURE_CONTRACT_VERSION: u32 = 1;
const RVF_CAPTURE_SCOPE_INSTANCE_STATE_ABI: u32 = 0;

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

/// Resolves the capture seam of a live plugin instance.
#[expect(unsafe_code)]
fn capture_seam(handle: PluginSharedHandle<'_>) -> Option<CaptureSeam> {
    let ops = handle.get_extension::<RuviformStateCapture>()?;
    let raw = handle.use_extension(&ops.0);
    let contract_version = raw.contract_version?;
    let begin_state_capture = raw.begin_state_capture?;
    let capture_state_echo = raw.capture_state_echo?;
    // SAFETY: `handle` is the live plugin instance the extension
    // pointer came from; the signature is the documented ABI.
    if unsafe { contract_version(handle.as_raw()) } != RVF_CAPTURE_CONTRACT_VERSION {
        return None;
    }
    Some(CaptureSeam {
        begin_state_capture,
        capture_state_echo,
    })
}

/// Maps the neutral scope to its fixed v1 ABI discriminant — `None`
/// for any scope this contract version does not know (fail-closed).
fn capture_scope_abi(scope: StateCaptureScope) -> Option<u32> {
    match scope {
        StateCaptureScope::InstanceState => Some(RVF_CAPTURE_SCOPE_INSTANCE_STATE_ABI),
        _ => None,
    }
}

/// Maps the host-observed lifecycle boundary to its fixed v1 ABI
/// discriminant — `None` for any future variant (fail-closed).
fn capture_boundary_abi(boundary: LifecycleState) -> Option<u32> {
    match boundary {
        LifecycleState::Created => Some(0),
        LifecycleState::Initialized => Some(1),
        LifecycleState::Activated => Some(2),
        LifecycleState::Processing => Some(3),
        LifecycleState::Failed => Some(4),
        LifecycleState::Destroyed => Some(5),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Fixture resolution helper (shared with the Task-3 runner / Task-4 E2E)
// ---------------------------------------------------------------------------

/// The workspace-built CLAP fixture's dynamic-library file name:
/// `{DLL_PREFIX}ruviform_plugin_clap{DLL_SUFFIX}` — the shared
/// convention the L1 runner and the contract tests resolve by.
#[must_use]
pub fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Resolves the workspace-built fixture cdylib path.
///
/// `dir_override` wins verbatim. Otherwise the current executable's directory
/// and its ancestors are searched for [`fixture_lib_name`]. Cargo uplifts the
/// fixture cdylib into `target/<profile>/` as a final artifact, while test
/// executables live in Cargo's internal build directory whose layout is not a
/// stable interface. Searching ancestors keeps resolution dependent on the
/// final-artifact contract rather than on any one build-dir layout.
///
/// # Errors
///
/// Returns an error when the current executable cannot be resolved or no
/// candidate names an existing file. The error lists every searched path.
pub fn resolve_fixture_path(dir_override: Option<&Path>) -> Result<PathBuf, String> {
    resolve_workspace_fixture_artifact(dir_override, &fixture_lib_name())
}

// ---------------------------------------------------------------------------
// Tests — in-process dlopen of the workspace-built fixture cdylib
// ---------------------------------------------------------------------------

#[cfg(all(test, feature = "host"))]
mod tests {
    use super::*;
    use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
    use ruviform_plugin_core::{Event, HostInput, HostOutput, ParamEvent, ParamValue};
    use std::path::PathBuf;
    use std::ptr::NonNull;
    use std::sync::atomic::AtomicUsize;

    /// rf#1316: the control face is the object the runner marshals to
    /// the UI thread — it must be `Send`. `create_faces` already
    /// enforces this by boxing it as `Box<dyn ErasedControlPlugin>`
    /// (`ErasedControlPlugin: Send`), but pin the concrete type so a
    /// future `!Send` field fails compilation here rather than
    /// silently breaking the marshal. The `!Send` `PluginInstance`
    /// itself stays out of this face — it lives in the thread-local
    /// `CLAP_INSTANCES` store, keyed by `instance_id`.
    #[test]
    fn control_face_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<ClapControlPlugin>();
    }

    const FRAMES: usize = 64;
    const FRAMES_U32: u32 = 64;

    /// The test spec's fixture resolution; a missing binary is a
    /// failure, never a silent skip.
    fn fixture_path() -> PathBuf {
        resolve_fixture_path(None).expect("fixture cdylib resolution succeeds")
    }

    fn load_fixture() -> ClapLibrary {
        let path = fixture_path();
        ClapLibrary::load(&path).expect("fixture dlopen succeeds")
    }

    /// Stereo input pair `0.5 / -0.25` through the fixture and back.
    fn drive_block(
        plugin: &mut dyn ErasedPlugin,
        events: EventList<'_>,
    ) -> (ProcessResult, [Vec<f32>; 2]) {
        let in_left = vec![0.5_f32; FRAMES];
        let in_right = vec![-0.25_f32; FRAMES];
        let in_channels = [&in_left[..], &in_right[..]];
        let in_view = PlanarBufferView::new(&in_channels).unwrap();
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        let result = {
            let mut out_channels = [&mut out_left[..], &mut out_right[..]];
            let mut out_view = PlanarBufferViewMut::new(&mut out_channels).unwrap();
            let inputs = [HostInput(&in_view)];
            let mut outputs = [HostOutput(&mut out_view)];
            plugin.process_host(
                &inputs,
                &mut outputs,
                events,
                None,
                &mut ProcessContext::new(),
            )
        };
        (result, [out_left, out_right])
    }

    fn prepared_plugin() -> Box<dyn ErasedPlugin> {
        let library = load_fixture();
        let factories = library.factories();
        assert_eq!(factories.len(), 1);
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
        plugin
            .prepare(&config, &mut ProcessContext::new())
            .expect("prepare");
        plugin.start_processing().expect("start_processing");
        plugin
    }

    #[test]
    fn activation_declarations_use_the_real_extension_and_preserve_missing() {
        use crate::plugin::{DECLARATION_QUERIES, REPORT_TAIL_ONCE};
        use clack_plugin::entry::SinglePluginEntry;
        use std::num::NonZeroU32;
        assert_eq!(
            resolve_latency(Some(ScanLatency(None)), |_| panic!()),
            Err(HostError::PluginFailed)
        );
        for table in [None, Some(ScanTail(None))] {
            assert_eq!(resolve_tail(table, |_| panic!()), TailFact::Unavailable);
        }
        let finite = |n| TailFact::Finite(NonZeroU32::new(n).unwrap());
        assert_eq!(
            [
                None,
                Some(0),
                Some(1),
                Some(0x7fff_fffe),
                Some(0x7fff_ffff),
                Some(0xffff_fffe),
                Some(u32::MAX)
            ]
            .map(clap_tail),
            [
                TailFact::Unavailable,
                TailFact::Zero,
                finite(1),
                finite(0x7fff_fffe),
                TailFact::Unbounded,
                TailFact::Unbounded,
                TailFact::Unbounded
            ]
        );
        let mut absent = prepared_plugin();
        assert_eq!(
            absent.processor_latency(),
            Ok(ProcessorLatency::Unsupported)
        );
        let Ok(DeclaredTail::Snapshot(tail)) = absent.declared_tail() else {
            panic!()
        };
        assert_eq!(tail.fact, TailFact::Unavailable);
        let entry = PluginEntry::load_from_clack::<SinglePluginEntry<crate::GainClapPlugin>>(
            c"declared.clap",
        )
        .unwrap();
        let library = ClapLibrary::from_entry(entry, None).unwrap();
        let mut p = library.factories()[0].create();
        assert_eq!(p.declared_tail(), Ok(DeclaredTail::Unavailable));
        p.init().unwrap();
        DECLARATION_QUERIES.set((0, 0));
        for (index, rate) in [(1, 48000), (2, 44100)] {
            assert_eq!(p.processor_latency(), Ok(ProcessorLatency::NotReady));
            let cfg = ProcessConfig::new(SampleRate::new(rate).unwrap(), 1, FRAMES_U32).unwrap();
            p.prepare(&cfg, &mut ProcessContext::new()).unwrap();
            assert_eq!(p.processor_latency(), Ok(ProcessorLatency::Reported(23)));
            let Ok(DeclaredTail::Snapshot(tail)) = p.declared_tail() else {
                panic!()
            };
            assert_eq!(tail.fact, finite(96));
            assert_eq!(tail.rate_hz.get(), rate);
            p.start_processing().unwrap();
            REPORT_TAIL_ONCE.set(true);
            for expected in [ProcessResult::TAIL_INFINITE, ProcessResult::TAIL_NONE] {
                let (report, [left, right]) = drive_block(&mut *p, EventList::empty(FRAMES_U32));
                assert_eq!(
                    report,
                    ProcessResult::new(ProcessStatus::Continue, expected)
                );
                assert_eq!(left, [0.5; FRAMES]);
                assert_eq!(right, [-0.25; FRAMES]);
                assert_eq!(p.declared_tail(), Ok(DeclaredTail::Snapshot(tail)));
                assert_eq!(p.processor_latency(), Ok(ProcessorLatency::Reported(23)));
            }
            p.stop_processing().unwrap();
            assert_eq!(DECLARATION_QUERIES.get(), (index, index));
            p.deactivate().unwrap();
            assert_eq!(p.declared_tail(), Ok(DeclaredTail::Unavailable));
        }
    }

    #[test]
    fn split_tail_is_bound_to_the_owner_and_one_live_instance() {
        let library = load_fixture();
        let factory = &library.factories()[0];
        let mut first = factory.create_faces().unwrap();
        let mut other = factory.create_faces().unwrap();
        let cfg = ProcessConfig::new(SampleRate::new(48000).unwrap(), 1, FRAMES_U32).unwrap();
        for faces in [&mut first, &mut other] {
            faces.control.init().unwrap();
            faces.control.prepare_control(&cfg).unwrap();
            assert_eq!(faces.control.declared_tail(), Ok(DeclaredTail::Unavailable));
            faces
                .audio
                .prepare_audio(&cfg, &mut ProcessContext::new())
                .unwrap();
            assert!(matches!(
                faces.control.declared_tail(),
                Ok(DeclaredTail::Snapshot(_))
            ));
        }
        std::thread::scope(|scope| {
            let control = &mut first.control;
            let wrong = scope.spawn(move || control.declared_tail());
            assert_eq!(wrong.join().unwrap(), Err(HostError::PluginFailed));
        });
        let before = other.control.declared_tail().unwrap();
        first.control.invalidate_tail().unwrap();
        assert_eq!(first.control.declared_tail(), Ok(DeclaredTail::Stale));
        assert_eq!(other.control.declared_tail(), Ok(before));
        for faces in [&mut first, &mut other] {
            faces.audio.deactivate_audio().unwrap();
            faces.control.deactivate_control().unwrap();
            assert_eq!(faces.control.declared_tail(), Ok(DeclaredTail::Unavailable));
        }
    }

    #[test]
    fn mailbox_all_prefixes_coalesce_and_preserve_reentrant_requests() {
        let mut cases = 0;
        for n in 1..=6_u32 {
            for encoded in 0..3_u32.pow(n) {
                let sequence: Vec<_> = (0..n)
                    .map(|i| 1_u8 << ((encoded / 3_u32.pow(i)) % 3))
                    .collect();
                for split in 0..=sequence.len() {
                    cases += 1;
                    let requests = Requests::default();
                    let expected = |seq: &[u8], extra: bool| {
                        (!seq.is_empty() || extra).then_some(ControlService {
                            callback_dispatched: seq.contains(&1) || extra,
                            restart_requested: seq.contains(&2),
                            process_requested: seq.contains(&4),
                        })
                    };
                    let (first, last) = sequence.split_at(split);
                    for &bit in first {
                        requests.notify(bit);
                    }
                    assert_eq!(
                        requests.service(|| requests.notify(CALLBACK)),
                        expected(first, false)
                    );
                    for &bit in last {
                        requests.notify(bit);
                    }
                    assert_eq!(requests.service(|| {}), expected(last, first.contains(&1)));
                    assert!(!requests.token().pending());
                    assert_eq!(requests.service(|| panic!()), None);
                }
            }
        }
        assert_eq!(cases, 7107);
    }

    #[test]
    fn requests_before_and_after_clear_are_distinct_batches() {
        let bridge = BridgeShared::new();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..10_000 {
                    bridge.request_callback();
                }
                barrier.wait();
                barrier.wait();
                bridge.request_process();
                bridge.request_restart();
                barrier.wait();
            });
            barrier.wait();
            let batch = bridge
                .requests
                .service(|| {
                    barrier.wait();
                    barrier.wait();
                })
                .unwrap();
            assert!(
                batch.callback_dispatched && !batch.restart_requested && !batch.process_requested
            );
            let next = bridge.requests.service(|| panic!()).unwrap();
            assert!(next.restart_requested && next.process_requested);
            assert!(!bridge.requests.token().pending());
            assert!(bridge.requests.dirty());
        });
    }

    #[test]
    fn owner_drains_init_requests_only_after_successful_lookup() {
        use crate::plugin::CALLBACK_COUNT;
        use clack_plugin::entry::SinglePluginEntry;
        let entry = PluginEntry::load_from_clack::<SinglePluginEntry<crate::GainClapPlugin>>(
            c"requests.clap",
        )
        .unwrap();
        let library = ClapLibrary::from_entry(entry, None).unwrap();
        let factory = &library.factories()[0];
        let mut faces = factory.create_faces().unwrap();
        let mut sibling = factory.create_faces().unwrap();
        let token = faces.control.service_token().unwrap().unwrap();
        assert!(
            !token.pending(),
            "scanner requests are not instance requests"
        );
        assert_eq!(
            faces.control.service_control(),
            Err(HostError::PluginFailed)
        );
        CALLBACK_COUNT.set(0);
        faces.control.init().unwrap();
        sibling.control.init().unwrap();
        assert!(token.pending());
        std::thread::scope(|scope| {
            let control = &mut faces.control;
            assert_eq!(
                scope
                    .spawn(move || control.service_control())
                    .join()
                    .unwrap(),
                Err(HostError::PluginFailed)
            );
        });
        assert!(token.pending());
        let first = faces.control.service_control().unwrap().unwrap();
        assert!(first.callback_dispatched && first.process_requested);
        assert_eq!(CALLBACK_COUNT.get(), 1);
        assert!(!token.pending());
        assert!(sibling.control.service_token().unwrap().unwrap().pending());
        assert_eq!(faces.control.service_control(), Ok(None));
    }

    #[test]
    fn callbacks_mark_only_their_instance_without_querying() {
        let bridge = BridgeShared::new();
        let other = BridgeShared::new();
        let cfg = ProcessConfig::new(SampleRate::new(48000).unwrap(), 1, FRAMES_U32).unwrap();
        let stage = || {
            bridge.facts.clear();
            bridge
                .facts
                .stage(cfg, || (Ok(ProcessorLatency::Reported(0)), TailFact::Zero));
            bridge.facts.publish(cfg);
        };
        stage();
        let main = BridgeMainThread { shared: &bridge };
        let mut audio = BridgeAudioProcessor(Arc::clone(&bridge.facts));
        audio.changed();
        audio.changed();
        assert_eq!(bridge.facts.tail(), DeclaredTail::Stale);
        assert_eq!(bridge.facts.latency(), Ok(ProcessorLatency::Reported(0)));
        main.changed();
        assert_eq!(bridge.facts.latency(), Ok(ProcessorLatency::Stale));
        stage();
        main.loaded(Location::Plugin, Some(c"init"));
        assert_eq!(bridge.facts.tail(), DeclaredTail::Stale);
        assert_eq!(bridge.facts.latency(), Ok(ProcessorLatency::Stale));
        stage();
        other.request_restart();
        assert_eq!(bridge.facts.latency(), Ok(ProcessorLatency::Reported(0)));
        bridge.request_restart();
        assert!(bridge.requests.dirty());
        assert!(
            bridge
                .requests
                .service(|| panic!())
                .unwrap()
                .restart_requested
        );
        assert!(bridge.requests.dirty());
        bridge.requests.begin_activation();
        assert!(!bridge.requests.dirty());
    }

    #[test]
    fn descriptors_match_fixture_known_values() {
        let library = load_fixture();
        let descriptors = library.descriptors();
        assert_eq!(descriptors.len(), 1);
        let descriptor = descriptors[0];
        assert_eq!(descriptor.id, "org.ruviform.clap-gain-poc");
        assert_eq!(descriptor.name, "Ruviform Gain PoC");
        assert_eq!(descriptor.vendor, "Ruviform");
        assert_eq!(descriptor.version, env!("CARGO_PKG_VERSION"));
        // Feature order is preserved from the declared list.
        assert_eq!(descriptor.features, ["audio-effect", "stereo"]);
    }

    #[test]
    fn descriptors_are_cached_across_calls() {
        let library = load_fixture();
        let first = library.descriptors();
        let second = library.descriptors();
        // The intern-once cached slice — same pointer, same values, no
        // per-call scan or leak growth.
        assert!(std::ptr::eq(first.as_ptr(), second.as_ptr()));
        assert_eq!(first, second);
    }

    #[test]
    fn load_missing_path_returns_error() {
        let result = ClapLibrary::load("definitely/not/a/plugin.clap");
        assert!(matches!(result, Err(ClapHostError::Entry(_))));
    }

    #[test]
    fn entry_error_keeps_erased_display_and_source() {
        // Erased payload — diagnostics survive via `Display` +
        // `source()` while no binding-crate type appears in the
        // public signature (crate policy: binding-neutral API).
        let Err(error) = ClapLibrary::load("definitely/not/a/plugin.clap") else {
            panic!("missing path must fail");
        };
        assert!(matches!(error, ClapHostError::Entry(_)));
        assert_ne!(error.to_string(), "");
        assert!(std::error::Error::source(&error).is_some());
    }

    #[test]
    fn load_non_clap_binary_returns_error() {
        // The running test binary is a loadable image without
        // `clap_entry` — a defined `Err`, never a panic.
        let exe = std::env::current_exe().expect("current_exe");
        assert!(ClapLibrary::load(&exe).is_err());
    }

    #[test]
    fn factory_reports_cached_descriptor_and_no_sendable() {
        let library = load_fixture();
        let factories = library.factories();
        assert_eq!(factories.len(), 1);
        let factory = &factories[0];
        assert_eq!(factory.descriptor(), library.descriptors()[0]);
        // `PluginInstance` is `!Send` — the opt-in stays `None`.
        assert!(factory.create_sendable().is_none());
    }

    #[test]
    fn params_table_matches_fixture_at_every_lifecycle_point() {
        let library = load_fixture();
        let factories = library.factories();
        let plugin = factories[0].create();
        // Pre-init — the eager factory-time enumeration already caches
        // the table (lazy enumeration could not answer here).
        let params = plugin.params();
        assert_eq!(params.len(), 1);
        let param = params[0];
        assert_eq!(param.id, ParamId(0));
        assert_eq!(param.name, "Gain");
        // `unit` is the honest synthetic value — CLAP param_info has
        // no unit field (not a filler string).
        assert_eq!(param.unit, "");
        assert_eq!(param.min_value, 0.0);
        assert_eq!(param.max_value, 2.0);
        assert_eq!(param.default_value, 1.0);

        // Post-init and activated — still the same cached table.
        let mut plugin = prepared_plugin();
        assert_eq!(plugin.params()[0], param);
        plugin.stop_processing().expect("stop_processing");
        assert_eq!(plugin.params()[0], param);
    }

    /// Neutral `EventKind::Midi` must reach the CLAP input buffer —
    /// `NoteOn`/`NoteOff` as structured note events, CC as raw MIDI
    /// bytes, `group != 0` channel voice as a UMP `Midi2` packet.
    /// This is the fixture-facing half of the MIDI bridge the
    /// `test_instrument` L1 oracle exercises end to end.
    #[test]
    fn foreign_parameter_events_increment_input_loss() {
        let events = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(999),
                value: ParamValue::new(0.5).unwrap(),
            }),
        ); 20];
        let mut buffer = EventBuffer::with_capacity(MAX_INPUT_EVENTS);
        let mut stats = InputMidiStats::default();
        push_events(
            &mut buffer,
            &[],
            EventList::new(&events, 64).unwrap(),
            64,
            &mut stats,
        );
        assert_eq!(stats.skipped, 20);
        assert_eq!(buffer.len(), 0);
    }

    #[test]
    fn push_events_encodes_midi_kinds() {
        use clack_common::events::spaces::CoreEventSpace;
        use ruviform_media_core::{
            MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, NoteKey,
        };

        let events = [
            Event::new(
                0,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::NoteOn {
                        key: NoteKey::new(69).unwrap(),
                        velocity: u32::MAX,
                    },
                }),
            ),
            Event::new(
                4,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::NoteOff {
                        key: NoteKey::new(69).unwrap(),
                        velocity: 0,
                    },
                }),
            ),
            Event::new(
                8,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::ControlChange {
                        controller: MidiController::new(7).unwrap(),
                        value: 0,
                    },
                }),
            ),
            // `group != 0` has no MIDI 1.0 encoding — it travels as a
            // UMP MT `0x4` packet inside a CLAP `Midi2` event, the
            // group carried in the packet words (Issue #317).
            Event::new(
                12,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::new(3).unwrap(),
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::NoteOn {
                        key: NoteKey::new(60).unwrap(),
                        velocity: u32::MAX,
                    },
                }),
            ),
        ];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);
        let input = buffer.as_input();
        let kinds: Vec<_> = input
            .iter()
            .filter_map(|unknown| {
                unknown.as_core_event().map(|space| match space {
                    CoreEventSpace::NoteOn(_) => "note_on",
                    CoreEventSpace::NoteOff(_) => "note_off",
                    CoreEventSpace::Midi(_) => "midi",
                    CoreEventSpace::Midi2(_) => "midi2",
                    _ => "other",
                })
            })
            .collect();
        assert_eq!(kinds, ["note_on", "note_off", "midi", "midi2"]);
        assert_eq!(stats.translated, 4);
        assert_eq!(stats.skipped, 0);
    }

    /// The five-event fixture for
    /// [`push_events_encodes_midi2_vocabulary_as_ump`]: MIDI 2.0-only
    /// vocabulary on group 0, a banked program change, an
    /// attribute→note pair whose note must ride UMP, and a
    /// registered controller on a nonzero group.
    fn midi2_vocabulary_events() -> [Event; 5] {
        use ruviform_media_core::{
            MidiBankSelect, MidiChannel, MidiController14, MidiControllerSpace, MidiEvent,
            MidiGroup, MidiKind, MidiProgram, NoteKey, PerNoteController,
        };

        let midi = |offset, group: u8, channel: u8, kind| {
            Event::new(
                offset,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::new(group).unwrap(),
                    channel: MidiChannel::new(channel).unwrap(),
                    kind,
                }),
            )
        };
        [
            midi(
                0,
                0,
                0,
                MidiKind::PerNoteControlChange {
                    key: NoteKey::new(60).unwrap(),
                    controller: PerNoteController {
                        space: MidiControllerSpace::Registered,
                        index: 1,
                    },
                    value: 0x0000_1234,
                },
            ),
            midi(
                4,
                0,
                0,
                MidiKind::BankedProgramChange {
                    program: MidiProgram::new(5).unwrap(),
                    bank_msb: MidiBankSelect::new(1).unwrap(),
                    bank_lsb: MidiBankSelect::new(2).unwrap(),
                },
            ),
            midi(
                8,
                0,
                0,
                MidiKind::NoteAttribute {
                    key: NoteKey::new(64).unwrap(),
                    attribute_type: 0x03,
                    data: 0x1234,
                },
            ),
            midi(
                8,
                0,
                0,
                MidiKind::NoteOn {
                    key: NoteKey::new(64).unwrap(),
                    velocity: MidiValue::from_u16(0x5678),
                },
            ),
            midi(
                12,
                2,
                7,
                MidiKind::RegisteredController {
                    space: MidiControllerSpace::Registered,
                    number: MidiController14::new(0x1234).unwrap(),
                    value: 0x42,
                },
            ),
        ]
    }

    /// MIDI 2.0-only vocabulary and attribute-carrying notes must
    /// reach the plugin as CLAP `Midi2` events whose UMP MT `0x4`
    /// packets decode back to the same canonical events — the
    /// encode direction's round-trip oracle (Issue #317).
    #[test]
    fn push_events_encodes_midi2_vocabulary_as_ump() {
        use clack_common::events::spaces::CoreEventSpace;
        use ruviform_media_core::{MidiGroup, MidiKind, NoteKey, UmpDecoder};

        let events = midi2_vocabulary_events();
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);

        // Four CLAP events: three standalone packets plus the
        // attribute-carrying note (the attribute itself pushes
        // nothing — it merges into the note packet).
        let input = buffer.as_input();
        let mut decoded = Vec::new();
        let mut midi2_count = 0;
        for unknown in input.iter() {
            let Some(CoreEventSpace::Midi2(event)) = unknown.as_core_event() else {
                panic!("every pushed event must be a Midi2 packet");
            };
            midi2_count += 1;
            assert_eq!(event.port_index(), 0);
            let data = event.data();
            let mut ump = UmpDecoder::new();
            decoded.extend(ump.decode_packet(&data[..2]).events().iter().copied());
        }
        assert_eq!(midi2_count, 4);
        // Decode order matches canonical order: per-note CC, banked
        // PC, attribute→note pair, registered controller.
        assert_eq!(decoded.len(), 5);
        assert!(matches!(
            decoded[0].kind,
            MidiKind::PerNoteControlChange { key: k, .. } if k == NoteKey::new(60).unwrap()
        ));
        assert!(matches!(
            decoded[1].kind,
            MidiKind::BankedProgramChange { program, .. } if program.get() == 5
        ));
        assert!(matches!(
            decoded[2].kind,
            MidiKind::NoteAttribute { key: k, attribute_type: 0x03, data: 0x1234 }
                if k == NoteKey::new(64).unwrap()
        ));
        assert!(matches!(
            decoded[3].kind,
            MidiKind::NoteOn { key: k, .. } if k == NoteKey::new(64).unwrap()
        ));
        assert!(matches!(
            decoded[4].kind,
            MidiKind::RegisteredController { number, .. } if number.get() == 0x1234
        ));
        assert_eq!(decoded[4].group, MidiGroup::new(2).unwrap());
        // 5 canonical events → 4 pushed packets (attribute merged);
        // every event accounted for.
        assert_eq!(stats.translated, 5);
        assert_eq!(stats.skipped, 0);
    }

    /// `NoteExpression` has no UMP form and no other CLAP delivery —
    /// a counted defined skip, never a silent drop (Issue #317).
    #[test]
    fn push_events_skips_note_expression() {
        use ruviform_media_core::{
            MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteExpressionKind, NoteExpressionValue,
            NoteId, NoteKey,
        };

        let events = [Event::new(
            0,
            EventKind::Midi(MidiEvent {
                group: MidiGroup::ZERO,
                channel: MidiChannel::new(0).unwrap(),
                kind: MidiKind::NoteExpression {
                    key: NoteKey::new(60).unwrap(),
                    note_id: Some(NoteId(7)),
                    kind: NoteExpressionKind::Volume,
                    value: NoteExpressionValue::new(1.0).unwrap(),
                },
            }),
        )];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);
        assert!(buffer.as_input().iter().next().is_none());
        assert_eq!(stats.translated, 0);
        assert_eq!(stats.skipped, 1);
    }

    /// A `NoteAttribute` whose note never arrives is undelivered —
    /// counted as a defined skip at block end, never silent.
    #[test]
    fn push_events_orphaned_attribute_counts_skip() {
        use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};

        let events = [Event::new(
            0,
            EventKind::Midi(MidiEvent {
                group: MidiGroup::ZERO,
                channel: MidiChannel::new(0).unwrap(),
                kind: MidiKind::NoteAttribute {
                    key: NoteKey::new(60).unwrap(),
                    attribute_type: 0x02,
                    data: 9,
                },
            }),
        )];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);
        assert!(buffer.as_input().iter().next().is_none());
        assert_eq!(stats.translated, 1, "the attribute was accepted");
        assert_eq!(stats.skipped, 1, "...then lost at block end");
    }

    /// A group-0 shared-voice kind keeps the MIDI 1.0 form only when
    /// its canonical value survives the byte width exactly; a wider
    /// UMP-originated value must travel as a `Midi2` packet verbatim
    /// — never silently narrowed into `translated` (Issue #317).
    #[test]
    fn push_events_routes_inexact_group0_voice_through_ump() {
        use clack_common::events::spaces::CoreEventSpace;
        use ruviform_media_core::{
            MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue, UmpDecoder,
        };

        let midi = |offset, kind| {
            Event::new(
                offset,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind,
                }),
            )
        };
        let events = [
            // Full-width CC value — off the 7-bit lattice → UMP.
            midi(
                0,
                MidiKind::ControlChange {
                    controller: MidiController::new(7).unwrap(),
                    value: 0x1234_5678,
                },
            ),
            // On-lattice CC value → legacy MIDI bytes.
            midi(
                4,
                MidiKind::ControlChange {
                    controller: MidiController::new(7).unwrap(),
                    value: MidiValue::from_u7(5),
                },
            ),
            // Off-lattice bend → UMP.
            midi(8, MidiKind::PitchBend { value: -0x4000 }),
            // On-lattice bend → legacy MIDI bytes.
            midi(
                12,
                MidiKind::PitchBend {
                    value: MidiValue::bend_from_u14(0x1000),
                },
            ),
        ];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);

        let input = buffer.as_input();
        let mut kinds = Vec::new();
        let mut midi_payloads = Vec::new();
        let mut decoded_cc = None;
        let mut decoded_bend = None;
        for unknown in input.iter() {
            let Some(space) = unknown.as_core_event() else {
                panic!("every pushed event must be a core event");
            };
            match space {
                CoreEventSpace::Midi2(event) => {
                    kinds.push("midi2");
                    let mut ump = UmpDecoder::new();
                    let decoded = ump.decode_packet(&event.data()[..2]);
                    match decoded.events()[0].kind {
                        MidiKind::ControlChange { value, .. } => decoded_cc = Some(value),
                        MidiKind::PitchBend { value } => decoded_bend = Some(value),
                        ref other => panic!("unexpected decoded kind {other:?}"),
                    }
                }
                CoreEventSpace::Midi(event) => {
                    kinds.push("midi");
                    midi_payloads.push(event.data());
                }
                _ => panic!("unexpected event space"),
            }
        }
        assert_eq!(kinds, ["midi2", "midi", "midi2", "midi"]);
        // The lattice values keep their established byte forms.
        assert_eq!(midi_payloads, [[0xB0, 7, 5], [0xE0, 0x00, 0x20]]);
        // The inexact values arrive verbatim — no narrowing.
        assert_eq!(decoded_cc, Some(0x1234_5678));
        assert_eq!(decoded_bend, Some(-0x4000));
        assert_eq!(stats.translated, 4);
        assert_eq!(stats.skipped, 0);
    }

    /// The attribute→note contract is same-timestamp: an attribute at
    /// one offset cannot merge into a note at another. The note keeps
    /// its MIDI 1.0 delivery and the stranded attribute is a counted
    /// defined skip at block end (Issue #317).
    #[test]
    fn push_events_binds_attributes_to_frame_offset() {
        use clack_common::events::spaces::CoreEventSpace;
        use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};

        let midi = |offset, kind| {
            Event::new(
                offset,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind,
                }),
            )
        };
        let events = [
            midi(
                0,
                MidiKind::NoteAttribute {
                    key: NoteKey::new(60).unwrap(),
                    attribute_type: 0x02,
                    data: 9,
                },
            ),
            // Different offset — the attribute's window has passed.
            midi(
                8,
                MidiKind::NoteOn {
                    key: NoteKey::new(60).unwrap(),
                    velocity: MidiValue::from_u16(0x4000),
                },
            ),
        ];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        let mut buffer = EventBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = InputMidiStats::new();
        push_events(&mut buffer, &[], list, FRAMES, &mut stats);

        let input = buffer.as_input();
        let pushed: Vec<_> = input
            .iter()
            .filter_map(|unknown| {
                unknown.as_core_event().map(|space| match space {
                    CoreEventSpace::NoteOn(_) => "note_on",
                    CoreEventSpace::Midi2(_) => "midi2",
                    _ => "other",
                })
            })
            .collect();
        // Only the note pushes — as a structured NoteOn, not UMP —
        // because the attribute cannot belong to it.
        assert_eq!(pushed, ["note_on"]);
        assert_eq!(stats.translated, 2, "attribute accepted, note delivered");
        assert_eq!(stats.skipped, 1, "...attribute expired at block end");
    }

    #[test]
    fn lifecycle_roundtrip_processes_passthrough_block() {
        let mut plugin = prepared_plugin();
        let (result, [left, right]) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32));
        assert_eq!(result.status, ProcessStatus::Continue);
        // Default gain 1.0 — input carried verbatim.
        assert_eq!(left, vec![0.5_f32; FRAMES]);
        assert_eq!(right, vec![-0.25_f32; FRAMES]);
        plugin.stop_processing().expect("stop_processing");
        // `drop` runs the symmetric teardown — stop (already stopped),
        // deactivate, `plugin.destroy`.
    }

    #[test]
    fn complete_wire_batch_or_reject_before_processing() {
        let mut plugin = prepared_plugin();
        let limit = ruviform_plugin_core::wire::WIRE_MAX_EVENTS as usize;
        let point = |value| {
            Event::new(
                0,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(value).unwrap(),
                }),
            )
        };
        let mut points = vec![point(0.0); limit];
        points[limit - 1] = point(0.25);
        let list = EventList::new(&points, FRAMES_U32).unwrap();
        let (ok, [left, _]) = drive_block(&mut *plugin, list);
        assert_eq!(ok.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.25_f32; FRAMES]);
        points[limit - 1] = point(0.0);
        points.push(point(0.0));
        let list = EventList::new(&points, FRAMES_U32).unwrap();
        let (failed, _) = drive_block(&mut *plugin, list);
        assert_eq!(failed.status, ProcessStatus::Error);
        let (next, [left, _]) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32));
        assert_eq!(next.status, ProcessStatus::Continue);
        assert_eq!(
            left,
            vec![0.25_f32; FRAMES],
            "failed batch must not mutate gain"
        );
    }

    #[test]
    fn param_event_reaches_plugin_denormalized() {
        let mut plugin = prepared_plugin();
        // Normalized 0.25 over [0.0, 2.0] → plain 0.5 gain.
        let events = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.25).unwrap(),
            }),
        )];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, right]) = drive_block(&mut *plugin, events);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.25_f32; FRAMES]);
        assert_eq!(right, vec![-0.125_f32; FRAMES]);
    }

    #[test]
    fn prepare_while_processing_is_defined_error() {
        let mut plugin = prepared_plugin();
        // A second `prepare` while activated+started must be rejected
        // before the main-thread `audio-ports` queries — CLAP forbids
        // them during processing.
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
        assert_eq!(
            plugin.prepare(&config, &mut ProcessContext::new()),
            Err(PrepareError::ActivationFailed)
        );
    }

    #[test]
    fn prepare_above_wire_max_frames_is_unsupported() {
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        // `max_frames` beyond the wire protocol's `WIRE_MAX_FRAMES`
        // ceiling is rejected before it can size scratch.
        let config =
            ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, WIRE_MAX_FRAMES + 1).unwrap();
        assert_eq!(
            plugin.prepare(&config, &mut ProcessContext::new()),
            Err(PrepareError::UnsupportedConfig)
        );
    }

    #[test]
    fn process_below_min_frames_is_defined_error() {
        let mut plugin = prepared_plugin();
        // `frames == 0` is below the negotiated `min_frames = 1` —
        // rejected before `clap_process` sees a must-bound violation
        // (and before events could be silently dropped).
        let (result, _) = drive_block(&mut *plugin, EventList::empty(0));
        assert_eq!(result.status, ProcessStatus::Error);
    }

    #[test]
    fn process_above_max_frames_is_defined_error() {
        let mut plugin = prepared_plugin();
        // Beyond negotiated `max_frames` — the pre-existing bound,
        // still a defined rejection.
        let (result, _) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32 * 2));
        assert_eq!(result.status, ProcessStatus::Error);
    }

    #[test]
    fn process_with_mismatched_channel_length_is_defined_error() {
        let mut plugin = prepared_plugin();
        // A wired channel shorter than the declared block violates the
        // equal-length contract — an honest `Error`, not a silent
        // clamp. (`PlanarBufferView::new` itself enforces uniform
        // channel lengths; the mismatch is view-vs-`block_frames`.)
        let short = FRAMES / 2;
        let in_left = vec![0.5_f32; short];
        let in_right = vec![-0.25_f32; short];
        let in_channels = [&in_left[..], &in_right[..]];
        let in_view = PlanarBufferView::new(&in_channels).unwrap();
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        let result = {
            let mut out_channels = [&mut out_left[..], &mut out_right[..]];
            let mut out_view = PlanarBufferViewMut::new(&mut out_channels).unwrap();
            let inputs = [HostInput(&in_view)];
            let mut outputs = [HostOutput(&mut out_view)];
            plugin.process_host(
                &inputs,
                &mut outputs,
                EventList::empty(FRAMES_U32),
                None,
                &mut ProcessContext::new(),
            )
        };
        assert_eq!(result.status, ProcessStatus::Error);
    }

    /// Issue #22 RT-verification lane — the bridge `process` path
    /// (input/output bounce into pre-sized scratch, `with_*_buffers`
    /// within reserved capacity, `push_events`, the bounded output
    /// buffer plus `collect_output_reports`)
    /// performs no allocation after `prepare`; `assert_no_alloc`
    /// aborts the test binary on any (de)allocation inside the
    /// window. The `#[global_allocator]` `AllocDisabler` armed in
    /// `plugin.rs`'s test module covers this binary. Warm-up
    /// (first-touch initialization in the loaded plugin / clack
    /// paths) and every buffer fixture stay outside the window.
    #[test]
    fn rt_process_drives_fixture_block_allocation_free() {
        let mut plugin = prepared_plugin();
        let _ = drive_block(&mut *plugin, EventList::empty(FRAMES_U32));

        let in_left = vec![0.5_f32; FRAMES];
        let in_right = vec![-0.25_f32; FRAMES];
        let in_channels = [&in_left[..], &in_right[..]];
        let in_view = PlanarBufferView::new(&in_channels).unwrap();
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        let mut out_channels = [&mut out_left[..], &mut out_right[..]];
        let mut out_view = PlanarBufferViewMut::new(&mut out_channels).unwrap();
        let inputs = [HostInput(&in_view)];
        let mut outputs = [HostOutput(&mut out_view)];
        let mut context = ProcessContext::new();
        let events = EventList::empty(FRAMES_U32);

        let result = assert_no_alloc::assert_no_alloc(|| {
            plugin.process_host(&inputs, &mut outputs, events, None, &mut context)
        });
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(out_left, vec![0.5_f32; FRAMES]);
        assert_eq!(out_right, vec![-0.25_f32; FRAMES]);
    }

    #[test]
    fn process_before_start_is_defined_error() {
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap();
        plugin
            .prepare(&config, &mut ProcessContext::new())
            .expect("prepare");
        // Activated but never started — defined rejection, no panic.
        let (result, _) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32));
        assert_eq!(result.status, ProcessStatus::Error);
    }

    #[test]
    fn state_verbs_gate_and_fixture_declines() {
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        // Pre-init — `instance=None`, the same bad-state refusal as
        // `open_gui` (`PluginFailed`), not a capability answer.
        assert_eq!(plugin.save_state(), Err(HostError::PluginFailed));
        assert_eq!(
            plugin.restore_state(&[1, 2, 3]),
            Err(HostError::PluginFailed)
        );
        plugin.init().expect("init");
        // The workspace fixture declares no `clap.ext.state`
        // extension → the honest capability decline (`Unsupported`),
        // never a fabricated success — the answer the L1 e2e pins.
        assert_eq!(plugin.save_state(), Err(HostError::Unsupported));
        assert_eq!(
            plugin.restore_state(&[1, 2, 3]),
            Err(HostError::Unsupported)
        );
    }

    #[test]
    #[expect(unsafe_code)]
    fn docked_resize_requires_both_callbacks_without_calling_the_setter() {
        static SETS: AtomicUsize = AtomicUsize::new(0);
        extern "C" fn resizable(_: *const clap_plugin) -> bool {
            true
        }
        extern "C" fn fixed(_: *const clap_plugin) -> bool {
            false
        }
        extern "C" fn set_size(_: *const clap_plugin, _: u32, _: u32) -> bool {
            SETS.fetch_add(1, Ordering::Relaxed);
            true
        }
        static LIVE: clap_plugin_gui = clap_plugin_gui {
            is_api_supported: None,
            get_preferred_api: None,
            create: None,
            destroy: None,
            set_scale: None,
            get_size: None,
            can_resize: Some(resizable),
            get_resize_hints: None,
            adjust_size: None,
            set_size: Some(set_size),
            set_parent: None,
            set_transient: None,
            suggest_title: None,
            show: None,
            hide: None,
        };
        static NO_SETTER: clap_plugin_gui = clap_plugin_gui {
            set_size: None,
            ..LIVE
        };
        static FIXED: clap_plugin_gui = clap_plugin_gui {
            can_resize: Some(fixed),
            ..LIVE
        };

        let library = load_fixture();
        let factory = &library.factories()[0];
        let mut instance = PluginInstance::<BridgeHandlers>::new(
            |()| BridgeShared::new(),
            |shared| BridgeMainThread { shared },
            &factory.entry,
            &factory.plugin_id,
            &factory.host_info,
        )
        .unwrap();
        let handle = instance.plugin_handle();
        for (table, expected) in [(&LIVE, true), (&NO_SETTER, false), (&FIXED, false)] {
            // SAFETY: these typed static GUI tables outlive the real fixture
            // instance. Their callbacks never dereference plugin data.
            let gui = unsafe {
                EditorGui::from_raw(RawExtension::from_raw_plugin_extension(
                    NonNull::from(table).cast(),
                    NonNull::from(handle.as_raw()),
                ))
            };
            assert_eq!(gui.supports_docked_resize(handle), expected);
        }
        assert_eq!(SETS.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn docked_resize_requires_a_created_editor_on_this_instance() {
        let library = load_fixture();
        let mut faces = library.factories()[0].create_faces().unwrap();
        assert!(!faces.control.can_resize_docked_gui());
        faces.control.init().unwrap();
        assert!(!faces.control.can_resize_docked_gui());
        assert!(!faces.control.can_focus_docked_gui());
        assert!(!faces.control.can_toggle_docked_gui());
        assert_eq!(
            faces.control.open_gui(ParentLease::new(0, 0)),
            Err(HostError::Unsupported)
        );
        assert!(!faces.control.can_resize_docked_gui());
    }

    #[test]
    fn open_gui_before_init_is_plugin_failed() {
        // `instance=None` — `open_gui` before `init` is the same
        // bad-state refusal as `prepare`/`start_processing` misuse
        // (`PluginFailed`), not a capability answer (test-spec CA-01).
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        assert_eq!(
            plugin.open_gui(ParentLease::new(0, 0)),
            Err(HostError::PluginFailed)
        );
        // close with nothing open is the honest refusal (CA-03).
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
        // Neither refusal may leave editor state on the same instance.
        plugin.init().expect("init after dormant refusal");
        assert_eq!(
            plugin.open_gui(ParentLease::new(0, 0)),
            Err(HostError::Unsupported)
        );
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
    }

    #[test]
    fn open_gui_without_gui_extension_is_unsupported() {
        // The workspace fixture ships no `clap.ext.gui` extension —
        // the adapter maps that to the honest `Unsupported`, never a
        // fabricated success (test-spec CA-02). The failed open
        // leaves no GUI: close is the same refusal (CA-03).
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        assert_eq!(
            plugin.open_gui(ParentLease::new(0, 0)),
            Err(HostError::Unsupported)
        );
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
        // `drop` then runs `close_gui`-equivalent teardown — a defined
        // no-op here — before the pinned instance descent.
    }

    /// `gui_size_component` boundary contract (Issue #759): round to
    /// the nearest pixel, saturate into `[0, u32::MAX]` — negative,
    /// NaN and non-finite inputs map to `0`; values above `u32::MAX`
    /// map to `u32::MAX`.
    #[test]
    fn gui_size_component_saturates_at_pixel_bounds() {
        assert_eq!(gui_size_component(800.4), 800);
        assert_eq!(gui_size_component(800.5), 801);
        assert_eq!(gui_size_component(-3.0), 0);
        assert_eq!(gui_size_component(f64::NAN), 0);
        assert_eq!(gui_size_component(f64::INFINITY), u32::MAX);
        assert_eq!(gui_size_component(f64::NEG_INFINITY), 0);
        assert_eq!(gui_size_component(f64::from(u32::MAX) + 0.4), u32::MAX);
        assert_eq!(gui_size_component(1e30), u32::MAX);
    }

    /// `BoundedOutputBuffer` is the structural bound the stock
    /// `EventBuffer` lacks (Issue #842): `try_push` accepts up to
    /// `MAX_EVENTS_PER_BLOCK` events then refuses with
    /// `Err(TryPushError)` — never reallocating on the RT path — and
    /// the refusal count is handed to `ReportStats` per block.
    #[test]
    fn bounded_output_buffer_refuses_past_count_bound() {
        let mut buffer = BoundedOutputBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        let event = ParamValueEvent::new(0, ClapId::new(0), Pckn::match_all(), 0.5);
        for _ in 0..MAX_EVENTS_PER_BLOCK {
            assert!(buffer.try_push(event.as_ref()).is_ok());
        }
        assert_eq!(buffer.iter().count(), MAX_EVENTS_PER_BLOCK);

        // Every push past the bound is refused — never reallocated —
        // and each refusal is counted once.
        assert!(buffer.try_push(event.as_ref()).is_err());
        assert!(buffer.try_push(event.as_ref()).is_err());
        assert_eq!(buffer.take_refused(), 2);
        assert_eq!(buffer.take_refused(), 0, "refusal count is per-block");

        // `clear` empties for the next block without releasing the
        // reserved capacity — the accept bound resets with it.
        buffer.clear();
        assert!(buffer.try_push(event.as_ref()).is_ok());
        assert_eq!(buffer.iter().count(), 1);
    }

    /// `collect_midi_reports` routes `Midi`/`Midi2` output events
    /// through the shared [`UmpDecoderPool`] — a multi-message UMP packet
    /// lands every decoded event as a canonical report under the same
    /// capacity/skip law, and decode-level skips count per message
    /// (Issue #317).
    #[test]
    fn collect_midi_reports_decodes_midi2_packet() {
        use clack_common::events::Event as _;
        use clack_common::events::event_types::Midi2Event;

        let mut pool = UmpDecoderPool::new();
        let mut reports = Vec::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut stats = ReportStats::new();

        // MT 0x4 Note On (channel 2, note 60, attribute type 0x02,
        // velocity 0x4000, attribute data 0x1234) — one CLAP event
        // decodes to attribute + note at the same stamp.
        let event = Midi2Event::new(7, 0, [0x4092_3C02, 0x4000_1234, 0, 0]);
        collect_midi_reports(event.as_unknown(), &mut pool, &mut reports, &mut stats);
        assert_eq!(reports.len(), 2, "attribute + note reports");
        assert!(matches!(
            reports[0].kind(),
            EventKind::Midi(midi)
                if matches!(midi.kind, MidiKind::NoteAttribute { key, attribute_type: 0x02, data: 0x1234 }
                    if key == ruviform_media_core::NoteKey::new(60).unwrap())
        ));
        assert!(matches!(
            reports[1].kind(),
            EventKind::Midi(midi)
                if matches!(midi.kind, MidiKind::NoteOn { key, .. }
                    if key == ruviform_media_core::NoteKey::new(60).unwrap())
        ));
        assert!(reports.iter().all(|event| event.frame_offset() == 7));
        assert_eq!(stats.translated, 2);
        assert_eq!(stats.skipped, 0);

        // An all-skip packet (MT 0x1 system message) contributes its
        // skip count — never a silent drop.
        reports.clear();
        stats = ReportStats::new();
        let skipped = Midi2Event::new(9, 0, [0x1120_0000, 0, 0, 0]);
        collect_midi_reports(skipped.as_unknown(), &mut pool, &mut reports, &mut stats);
        assert_eq!(reports.len(), 0, "an all-skip packet emits no reports");
        assert_eq!(stats.skipped, 1, "decode-level skip is counted");
    }

    fn report_order_fixture() -> ClapAudioPlugin {
        use crate::GainClapPlugin;
        use clack_plugin::entry::SinglePluginEntry;

        // `collect_output_reports` touches only the event buffers and
        // counters — a dormant instance (no CLAP instance) suffices;
        // the buffers are sized exactly as `prepare` reserves them.
        let entry = PluginEntry::load_from_clack::<SinglePluginEntry<GainClapPlugin>>(c"gain.clap")
            .expect("in-crate fixture entry loads");
        let shared = ClapShared::new(
            PluginDescriptor {
                id: "org.ruviform.test.report-order",
                name: "Report Order",
                vendor: "Ruviform",
                version: "0.0.0",
                features: &[],
            },
            &[],
            bridge_host_info(),
            entry,
            CString::new("org.ruviform.test.report-order").expect("NUL-free id"),
        );
        let mut plugin = ClapAudioPlugin::dormant(shared);
        plugin.output_events = BoundedOutputBuffer::with_capacity(MAX_EVENTS_PER_BLOCK);
        plugin.pending_reports.reserve(MAX_EVENTS_PER_BLOCK);
        plugin.report_sort_scratch.reserve(MAX_EVENTS_PER_BLOCK);

        plugin
    }

    #[test]
    fn collect_output_reports_preserves_block_order_and_bounded_prefix() {
        use clack_common::events::Event as _;
        use ruviform_media_core::{MidiChannel, NoteKey};

        let mut plugin = report_order_fixture();
        let event = |offset, key| {
            Event::new(
                offset,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::NoteOn {
                        key: NoteKey::new(key).unwrap(),
                        velocity: MidiValue::from_u7(127),
                    },
                }),
            )
        };
        // Intentionally adversarial within-block order. Equal offsets
        // distinguish source order from an unstable sort.
        for block in [[(18, 60), (10, 61), (10, 62)], [(2, 63), (0, 64), (0, 65)]] {
            plugin.output_events.clear();
            for (offset, key) in block {
                assert!(
                    plugin
                        .output_events
                        .try_push(ClapMidiEvent::new(offset, 0, [0x90, key, 127]).as_unknown())
                        .is_ok()
                );
            }
            plugin.collect_output_reports();
        }
        let expected = [
            event(10, 61),
            event(10, 62),
            event(18, 60),
            event(0, 64),
            event(0, 65),
            event(2, 63),
        ];
        assert_eq!(plugin.pending_reports, expected);
        assert_eq!(plugin.event_loss_stats().unwrap().output_skipped, 0);

        // Fill the remaining bounded backlog, then overflow it. Every
        // newer report has a lower relative offset than the old prefix.
        assert_eq!(plugin.pending_reports.capacity(), MAX_EVENTS_PER_BLOCK);
        let remaining = MAX_EVENTS_PER_BLOCK - expected.len();
        plugin.output_events.clear();
        for _ in 0..remaining + 2 {
            assert!(
                plugin
                    .output_events
                    .try_push(ClapMidiEvent::new(0, 0, [0x90, 66, 127]).as_unknown())
                    .is_ok()
            );
        }
        plugin.collect_output_reports();
        assert_eq!(plugin.pending_reports.len(), MAX_EVENTS_PER_BLOCK);
        assert_eq!(&plugin.pending_reports[..expected.len()], &expected);
        assert!(
            plugin.pending_reports[expected.len()..]
                .iter()
                .all(|report| *report == event(0, 66))
        );
        let stats = plugin.event_loss_stats().unwrap();
        assert_eq!(stats.output_skipped, 2);
        assert_eq!(stats.output_refused, 0);

        let mut drained = Vec::new();
        plugin.drain_output_reports(&mut drained);
        assert_eq!(drained.len(), MAX_EVENTS_PER_BLOCK);
        assert_eq!(&drained[..expected.len()], &expected);
        assert_eq!(plugin.pending_reports, [] as [Event; 0]);
        assert_eq!(plugin.event_loss_stats(), Some(stats));
    }

    /// End-to-end through `collect_output_reports`: report ordering is
    /// the *stable* merge sort, so the `NoteAttribute`→note causal
    /// pair the `UmpDecoder` emits at one frame stamp survives into
    /// `pending_reports` — the canonical contract requires the
    /// attribute immediately before its note (media-core `midi.rs`).
    /// Forty same-stamp attribute+note packets (80 reports at one
    /// offset — well past any small-sort threshold) interleaved with
    /// out-of-order stamps prove decode order is preserved, not just
    /// frame order (Issue #317).
    #[test]
    fn collect_output_reports_preserves_attribute_note_causal_order() {
        use clack_common::events::Event as _;
        use clack_common::events::event_types::Midi2Event;
        use ruviform_media_core::NoteKey;
        let mut plugin = report_order_fixture();

        // MT 0x4 Note On ch 1, attribute type 0x02 — decodes to
        // attribute + note at the event's stamp, in that order.
        // `index16` = [r:1][note:7][attr:8].
        let note_on = |time: u32, index16: u32| {
            Midi2Event::new(
                time,
                0,
                [
                    0x4000_0000 | (0x9 << 20) | (1 << 16) | index16,
                    0x4000_1234,
                    0,
                    0,
                ],
            )
        };
        // Scattered plain notes at pseudo-random offsets (never 8 —
        // the pair run's stamp), pushed before and after the pair
        // bulk — defeats presorted-run detection so the sort does
        // real partitioning work.
        for i in 0..40_u32 {
            let stamp = (i * 37 + 11) % 240 + 9;
            assert!(
                plugin
                    .output_events
                    .try_push(note_on(stamp, 90 << 8).as_unknown())
                    .is_ok()
            );
        }
        // 80 identical attribute+note packets — 160 reports at one
        // offset, so any unstable reordering breaks the alternation.
        for _ in 0..80 {
            assert!(
                plugin
                    .output_events
                    .try_push(note_on(8, (60 << 8) | 0x02).as_unknown())
                    .is_ok()
            );
        }
        for i in 0..40_u32 {
            let stamp = (i * 53 + 97) % 240 + 9;
            assert!(
                plugin
                    .output_events
                    .try_push(note_on(stamp, 90 << 8).as_unknown())
                    .is_ok()
            );
        }

        plugin.collect_output_reports();

        let reports = &plugin.pending_reports;
        // 80 scattered notes + 80 attribute/note pairs.
        assert_eq!(reports.len(), 240, "every decoded event is reported");
        assert!(
            reports
                .windows(2)
                .all(|pair| pair[0].frame_offset() <= pair[1].frame_offset()),
            "reports are frame-ordered"
        );

        // The offset-8 run must strictly alternate attribute, note —
        // stability, not just sorting.
        let offset8: Vec<MidiKind> = reports
            .iter()
            .filter(|event| event.frame_offset() == 8)
            .map(|event| match event.kind() {
                EventKind::Midi(midi) => midi.kind,
                _ => panic!("every pushed event decodes to Midi"),
            })
            .collect();
        assert_eq!(offset8.len(), 160);
        let key = NoteKey::new(60).unwrap();
        for (index, kind) in offset8.iter().enumerate() {
            if index % 2 == 0 {
                assert!(
                    matches!(
                        kind,
                        MidiKind::NoteAttribute {
                            key: k,
                            attribute_type: 0x02,
                            data: 0x1234
                        } if *k == key
                    ),
                    "offset-8[{index}] must be the attribute"
                );
            } else {
                assert!(
                    matches!(kind, MidiKind::NoteOn { key: k, .. } if *k == key),
                    "offset-8[{index}] must be its note"
                );
            }
        }
    }

    /// `HostGuiImpl` verbs enqueue neutral [`GuiRequest`]s in call
    /// order — the `request_*` `Ok` is the enqueue ack (Issue #873);
    /// `drain_gui_request_queue` moves them out on the plugin side.
    #[test]
    fn host_gui_verbs_enqueue_then_drain() {
        let queue: GuiRequestQueue = Arc::new(Mutex::new(VecDeque::new()));
        let shared = BridgeShared {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::clone(&queue),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
        };

        assert!(
            shared
                .request_resize(ClapGuiSize {
                    width: 640,
                    height: 480,
                })
                .is_ok()
        );
        assert!(shared.request_show().is_ok());
        assert!(shared.request_hide().is_ok());
        shared.resize_hints_changed();
        shared.closed(true);

        let mut out = Vec::new();
        drain_gui_request_queue(&queue, &mut out);
        assert_eq!(
            out,
            vec![
                GuiRequest::Resize {
                    size: GuiSize {
                        width: 640.0,
                        height: 480.0,
                    }
                },
                GuiRequest::Show,
                GuiRequest::Hide,
                GuiRequest::ResizeHintsChanged,
                GuiRequest::Closed {
                    was_destroyed: true
                },
            ]
        );
        // Drained — a second pull yields nothing.
        let mut again = Vec::new();
        drain_gui_request_queue(&queue, &mut again);
        assert_eq!(again, Vec::new());
    }

    /// The bounded queue declines honestly: past `MAX_GUI_REQUESTS`
    /// the `request_*` verbs answer `Err` and notifications take the
    /// defined drop — never unbounded growth.
    #[test]
    fn host_gui_request_queue_bound_refuses() {
        let queue: GuiRequestQueue = Arc::new(Mutex::new(VecDeque::new()));
        let shared = BridgeShared {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::clone(&queue),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
        };

        let size = ClapGuiSize {
            width: 640,
            height: 480,
        };
        for _ in 0..MAX_GUI_REQUESTS {
            assert!(shared.request_resize(size).is_ok());
        }
        // Full — every `request_*` answers the honest `Err`.
        assert!(shared.request_resize(size).is_err());
        assert!(shared.request_show().is_err());
        assert!(shared.request_hide().is_err());
        // Notifications take the defined drop — the queue stays at
        // the bound.
        shared.resize_hints_changed();
        shared.closed(false);
        assert_eq!(
            queue.lock().map_or(0, |queue| queue.len()),
            MAX_GUI_REQUESTS
        );
    }

    /// `HostStateImpl::mark_dirty` latches the neutral flag —
    /// `drain_dirty_notice_queue` emits one `StateDirty` per pending
    /// flag and a second pull yields nothing (Issue #891).
    #[test]
    fn host_state_mark_dirty_enqueues_then_drains() {
        let queue: DirtyNoticeQueueShared = Arc::new(Mutex::new(DirtyNoticeQueue::new()));
        let shared = BridgeShared {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::new(Mutex::new(VecDeque::new())),
            dirty_notices: Arc::clone(&queue),
            param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
        };
        let main_thread = BridgeMainThread { shared: &shared };

        main_thread.mark_dirty();
        main_thread.mark_dirty();

        let mut out = Vec::new();
        drain_dirty_notice_queue(&queue, &mut out);
        // Two marks coalesce into one latched flag edge — "re-save
        // me" is a state, not an occurrence count.
        assert_eq!(out, vec![DirtyNotice::StateDirty]);
        let mut again = Vec::new();
        drain_dirty_notice_queue(&queue, &mut again);
        assert_eq!(again, []);
    }

    /// `HostParams`/`HostPresetLoad` verbs enqueue neutral
    /// [`ParamNotice`]s in call order (Issue #912) —
    /// `drain_param_notice_queue` emits the occurrence stream
    /// verbatim and a second pull yields nothing.
    #[test]
    fn host_params_and_preset_load_enqueue_then_drain() {
        let queue: ParamNoticeQueueShared = Arc::new(Mutex::new(ParamNoticeQueue::new()));
        let shared = BridgeShared {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::new(Mutex::new(VecDeque::new())),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::clone(&queue),
        };
        let main_thread = BridgeMainThread { shared: &shared };

        main_thread.rescan(ParamRescanFlags::VALUES);
        main_thread.clear(
            ClapId::new(7),
            ParamClearFlags::AUTOMATIONS | ParamClearFlags::MODULATIONS,
        );
        shared.request_flush();
        main_thread.loaded(Location::Plugin, Some(c"init"));
        main_thread.on_error(
            Location::File { path: c"/tmp/x" },
            Some(c"missing"),
            -2,
            Some(c"not found"),
        );

        let mut out = Vec::new();
        drain_param_notice_queue(&queue, &mut out);
        assert_eq!(
            out,
            vec![
                ParamNotice::RescanRequested {
                    aspects: RescanAspects::VALUES,
                },
                ParamNotice::ClearReferences {
                    param_id: ParamId(7),
                    aspects: ClearAspects::from_bits_retain(
                        ClearAspects::AUTOMATION.bits() | ClearAspects::MODULATION.bits(),
                    ),
                },
                ParamNotice::FlushRequested,
                ParamNotice::PresetLoaded {
                    location: PresetLocation::Plugin,
                    load_key: Some("init".to_owned()),
                },
                ParamNotice::PresetLoadFailed {
                    location: PresetLocation::File {
                        path: "/tmp/x".to_owned(),
                    },
                    load_key: Some("missing".to_owned()),
                    os_error: -2,
                    message: Some("not found".to_owned()),
                },
            ]
        );
        let mut again = Vec::new();
        drain_param_notice_queue(&queue, &mut again);
        assert_eq!(again, []);
    }

    /// `IS_ENUM` reports the enumeration kind, `IS_STEPPED` alone
    /// stays unreported (no count exists in `clap_param_info`), and
    /// neither flag is the spec's continuous answer.
    #[test]
    fn param_quantization_maps_enum_stepped_and_continuous() {
        assert_eq!(
            map_param_quantization(ParamInfoFlags::empty()),
            Some(ParamQuantization::Continuous)
        );
        assert_eq!(map_param_quantization(ParamInfoFlags::IS_STEPPED), None);
        assert_eq!(
            map_param_quantization(ParamInfoFlags::IS_ENUM | ParamInfoFlags::IS_STEPPED),
            Some(ParamQuantization::Enumerated)
        );
        // `IS_ENUM` names the kind even if a plugin omits the required
        // `IS_STEPPED` companion flag.
        assert_eq!(
            map_param_quantization(ParamInfoFlags::IS_ENUM),
            Some(ParamQuantization::Enumerated)
        );
    }

    /// The flag maps keep unmapped source bits honest — a
    /// `ParamRescanFlags`/`ParamClearFlags` value outside the named
    /// vocabulary still reaches the notice as `OTHER`, and composite
    /// values map every named bit.
    #[test]
    fn host_params_flag_maps_cover_named_and_unknown_bits() {
        let queue: ParamNoticeQueueShared = Arc::new(Mutex::new(ParamNoticeQueue::new()));
        let shared = BridgeShared {
            requests: Requests::default(),
            facts: Arc::default(),
            gui_requests: Arc::new(Mutex::new(VecDeque::new())),
            dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
            param_notices: Arc::clone(&queue),
        };
        let main_thread = BridgeMainThread { shared: &shared };

        main_thread.rescan(ParamRescanFlags::VALUES | ParamRescanFlags::TEXT);
        main_thread.clear(ClapId::new(3), ParamClearFlags::ALL);
        // clack truncates unknown bits on the FFI path, but the map
        // itself keeps them honest — a retained unknown bit folds
        // into `OTHER`.
        main_thread.rescan(ParamRescanFlags::from_bits_retain(1 << 20));

        let mut out = Vec::new();
        drain_param_notice_queue(&queue, &mut out);
        assert_eq!(
            out,
            vec![
                ParamNotice::RescanRequested {
                    aspects: RescanAspects::from_bits_retain(
                        RescanAspects::VALUES.bits() | RescanAspects::TEXT.bits(),
                    ),
                },
                ParamNotice::ClearReferences {
                    param_id: ParamId(3),
                    aspects: ClearAspects::from_bits_retain(
                        ClearAspects::AUTOMATION.bits() | ClearAspects::MODULATION.bits(),
                    ),
                },
                ParamNotice::RescanRequested {
                    aspects: RescanAspects::OTHER,
                },
            ]
        );
    }

    #[test]
    fn transport_event_prefers_exact_musical_position() {
        let base = ruviform_media_core::TimeBase::sample_rate(48_000).unwrap();
        let exact = ruviform_media_core::BeatPosition::new(7_603, 960).unwrap();
        let transport = TransportInfo::new(
            TransportStatus::Playing,
            ruviform_media_core::MediaTime::new(7_603, base),
        )
        .with_musical(ruviform_media_core::MusicalTimeInfo {
            position_ticks: 3_802,
            bar_start_tick: 0,
            bpm_milli: 3_000_000,
            ppqn: 480,
            sig_num: 4,
            sig_den: 4,
        })
        .with_exact_musical_position(exact);
        let event = transport_event(&transport);
        assert_eq!(
            event.song_pos_beats,
            FixedPoint::from_float(7_603.0 / 960.0)
        );
        let legacy = transport_event(
            &TransportInfo::new(
                TransportStatus::Playing,
                ruviform_media_core::MediaTime::new(7_603, base),
            )
            .with_musical(transport.musical().unwrap()),
        );
        assert_eq!(
            legacy.song_pos_beats,
            FixedPoint::from_float(3_802.0 / 480.0)
        );
    }
}
