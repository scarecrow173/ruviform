//! Host-side VST3 bridge (`feature = "host"`): dlopens a real VST3
//! module in-process via `libloading`, scans its class table through
//! the raw `vst3`-crate COM bindings and maps descriptors, parameters
//! and the component/controller lifecycle onto the neutral
//! [`PluginFactory`]/[`Plugin`] contracts for the L1 out-of-process
//! runner (Issue #114 — `f0fccbd03243:docs/evidence/plugin-l1-evidence.md`).
//!
//! ## Lifecycle mapping (neutral → VST3)
//!
//! | Neutral verb | VST3 calls |
//! | --- | --- |
//! | [`Plugin::init`] | `createInstance`(component CID) → QI `IComponent`/`IAudioProcessor` → `getControllerClassId` → `createInstance`(controller CID) — or QI `IEditController` on the component itself when it reports its own CID (single-component plugin) → `initialize(context)` (once on a shared object) → `setComponentHandler` |
//! | [`PluginProcessor::prepare`] | `canProcessSampleSize(kSample32)` → `setupProcessing` while inactive → `setActive(true)` on the control owner → one-shot audio handoff (the export also accepts post-activation setup for compatibility) |
//! | [`Plugin::start_processing`] | `IAudioProcessor::setProcessing(true)` |
//! | [`PluginProcessor::process`] | `IAudioProcessor::process(ProcessData)` |
//! | [`Plugin::stop_processing`] | `IAudioProcessor::setProcessing(false)` |
//! | [`Plugin::deactivate`] | `IComponent::setActive(false)` |
//! | `Drop` | best-effort `setProcessing(false)` → `setActive(false)` → `terminate` on both objects → COM `release` → module exit hook → unmap |
//!
//! Destruction is `Drop`-driven, with best-effort stop and deactivate
//! if normal lifecycle descent did not run. The fixture rejects
//! `setActive(false)` while `Processing` and `terminate` while
//! `Activated`, so the descent order is pinned, not optional.
//!
//! ## `'static` metadata (bounded intern-once)
//!
//! [`PluginDescriptor`] and [`ParamInfo`] fields are `&'static`, but
//! scanned plugin metadata arrives as runtime `String`/`Vec`. The
//! bridge materializes `'static` storage with `String::leak`/`Vec::leak`
//! **only** at `Vst3Library::load` scan time (descriptors and param
//! tables — `factories()` only reads the cache, so repeated calls
//! neither re-instantiate a throwaway pair nor leak a fresh table).
//! This is the
//! sanctioned exception to plugin-core's no-forged-statics rule: the
//! leak is *bounded* (~5 + N strings per descriptor, 2 per param),
//! *once-per-load*, *process-scoped* (the L1 runner is a short-lived
//! child process reclaimed on exit), and *feature-sealed* inside
//! `host`. `descriptors()`/`descriptor()`/`params()` only ever return
//! these cached values — no per-call growth.
//!
//! ## COM host objects
//!
//! The bridge implements its minimal host objects with
//! `Class`/`ComWrapper` — the same pattern as `component.rs`'s test
//! `TestQueue`/`TestChanges`:
//!
//! - `BridgeHostApplication` — `IHostApplication`; supplies the
//!   `initialize` context. `getName` reports the bridge identity;
//!   `createInstance` serves the standard host classes the spec
//!   assigns to it (`IMessage` — required by `IConnectionPoint`
//!   notify — and `IAttributeList`) and declines others honestly.
//! - `BridgeMessage`/`BridgeAttributeList` — the `IMessage`/
//!   `IAttributeList` host classes `createInstance` serves.
//! - `BridgePlugFrame` — `IPlugFrame` handed to the view's `setFrame`;
//!   `resizeView` is a defined refusal (`kResultFalse`).
//! - `BridgeComponentHandler` — `IComponentHandler` +
//!   `IComponentHandler2`, injected via `setComponentHandler`: the
//!   plugin→host notification surface, fanned out over two
//!   instance-local queues the host empties on its pull cadence.
//!   Dirty surface (Issue #891): `performEdit` →
//!   `DirtyNotice::ParamEdited`, `setDirty(bool)` →
//!   `StateDirty`/`StateClean` and
//!   `restartComponent(kParamValuesChanged)` → `StateDirty` enqueue
//!   into the [`DirtyNoticeQueue`] `drain_dirty_notices` empties.
//!   Param-report surface (Issue #912, wire v9): the same
//!   `performEdit` also enqueues `ParamNotice::ValueChanged` (a
//!   non-finite value skips it — the dirty side's `StateDirty`
//!   degrade already reports the divergence), `beginEdit`/`endEdit`
//!   → `GestureBegin`/`GestureEnd` (`frame_offset: None` — a
//!   main-thread call carries no block offset) and *every*
//!   `restartComponent` → `RescanRequested` with the flags mapped
//!   onto [`RescanAspects`], all into the [`ParamNoticeQueue`]
//!   `drain_param_notices` empties. Delivery is not fulfillment:
//!   `restartComponent` answers `kResultOk` only for exactly
//!   `kParamValuesChanged`; any other flag set, `requestOpenEditor`
//!   and the group-edit pair answer `kNotImplemented` — `kResultOk`
//!   there would promise a reload, resend or surface the bridge
//!   never performs. `beginEdit`/`endEdit` still answer `kResultOk`
//!   (a refused edit could wedge the plugin's UI thread).
//! - `BridgeParamQueue` / `BridgeParameterChanges` —
//!   `IParamValueQueue`/`IParameterChanges` supplied as
//!   `ProcessData.inputParameterChanges`. One queue per *declared*
//!   param is built at `prepare` (with reserved point capacity), so
//!   `process` only `clear()`s and `push()`es inside existing
//!   capacity — no allocation on the RT path.
//!
//! ## RT path (`process`)
//!
//! `process` performs no allocation: every buffer the VST3 call needs
//! is pre-sized in `prepare`.
//!
//! - **Input bounce** — `HostInput` yields `&[f32]` per channel, but
//!   `AudioBusBuffers.channelBuffers32` is `*mut *mut Sample32`
//!   (a plugin may write its input in place). Reinterpreting the
//!   immutable host slices as `*mut` is rejected: the bridge copies
//!   host input into owned scratch (`channels × max_frames`,
//!   allocated at `prepare`) and hands the plugin the scratch. An
//!   unconnected input channel delivers silence.
//! - **Output wiring** — `HostOutput.channel_mut` yields a real
//!   `&mut [f32]`, so `channelBuffers32` points directly at the host
//!   channels (the task's explicitly permitted alias). A channel the
//!   host did not wire points at owned scrap and is dropped by
//!   definition.
//! - **Buses** — exactly one audio input bus and one audio output bus
//!   (the v1 defined boundary), `kSample32` only, `kRealtime`.
//! - **Events** — `EventKind::ParamValue` (already normalized)
//!   becomes a `(sample_offset, value)` point on the matching
//!   param's queue; `EventKind::Midi` translates through
//!   [`crate::midi::outgoing_event`] into the preallocated
//!   `IEventList` handed as `ProcessData.inputEvents` (Issue #253 —
//!   note on/off/poly-pressure → VST3 note events, CC/channel
//!   pressure/pitch bend/program change → `kLegacyMIDICCOutEvent`,
//!   `group != 0` and other defined skips counted in `midi_stats`).
//!   Foreign ids, out-of-block offsets and events past
//!   `MAX_EVENTS_PER_BLOCK` are dropped by definition.
//! - **`processContext`** — mapped from the neutral `TransportInfo`
//!   snapshot (`kPlaying`, `projectTimeSamples`, PPQ musical fields)
//!   or null when the host supplies none. `continousTimeSamples` is
//!   left unset: `position()` is the transport playhead, not
//!   engine-continuous time, so the `kContTimeValid` flag is never
//!   raised and the field stays zero.
//!
//! ## Library lifetime (unload ordering)
//!
//! `LibraryInner` (shared via `Arc`) owns the dlopen handle, the
//! module's `IPluginFactory` and the optional exit hook. Factories and
//! instances clone the `Arc`, so the module stays mapped until the
//! last derived COM object is gone: `Vst3Plugin`'s field order drops
//! every `ComPtr` (each `release`s through the mapped vtables) before
//! the `Arc`, and `LibraryInner::drop` releases the factory, runs the
//! platform exit hook, then unmaps — in that order.
//!
//! ## Defined boundaries (v1)
//!
//! - Load/scan/instantiate/lifecycle failures converge to
//!   `Err(Vst3HostError)`/`Err(HostError)`/`Err(PrepareError)` — never
//!   a panic.
//! - `save_state`/`restore_state` drive the standard state verbs
//!   through a bridge-owned `IBStream` (`BridgeStream`): save calls
//!   `IComponent::getState` (+ `IEditController::getState` for
//!   distributed plugins) and frames the two payloads as
//!   `[u32 LE comp_len][comp][u32 LE ctrl_len][ctrl]`; restore runs
//!   the VST3-documented sequence `component.setState` →
//!   `component.getState` → `controller.setComponentState` →
//!   `controller.setState`. A plugin answering `kNotImplemented`
//!   maps to `Err(HostError::Unsupported)` (honest capability
//!   decline); other failures and corrupt adapter frames map to
//!   `Err(HostError::PluginFailed)`. Blobs shorter than the 8-byte
//!   frame header cannot be this adapter's serialization, so they
//!   are foreign state delegated to the plugin unchanged — the
//!   plugin owns its state format and its decline still surfaces as
//!   `Unsupported`. Single-component plugins skip the controller
//!   calls (`ctrl_len = 0`). Restore is non-atomic: an error after a
//!   successful earlier verb may leave the component and/or
//!   controller changed. The adapter does not infer rollback or retry
//!   automatically, since the plugin defines payload semantics. A
//!   corrupt adapter frame is rejected before any plugin state verb;
//!   a payload rejected by the plugin's later verb is not such a
//!   boundary rejection. These are non-RT verbs — the stream's
//!   `Vec`/`RefCell` state exists only inside the call.
//! - `open_gui`/`close_gui` are implemented for Windows
//!   (`kPlatformTypeHWND`): `createView("editor")` →
//!   `isPlatformTypeSupported` → `setFrame(BridgePlugFrame)` →
//!   `attached(parent)`. Other platforms keep the honest
//!   `Err(HostError::Unsupported)` (design
//!   `f0fccbd03243:docs/designs/issue-389-vst3-l0-editor-attach.md` D4).
//! - `create_sendable` keeps its `None` default — `Vst3Plugin` holds
//!   raw channel pointers (`!Send`), so no `Send` instance can be
//!   honestly produced.
//! - A block larger than the negotiated `max_frames`, or `process`
//!   outside the started state, answers `ProcessStatus::Error`.
//! - `IComponent::activateBus`/`IAudioProcessor::setBusArrangements`
//!   are never called — the bridge drives the plugin's *default-active*
//!   bus layout only; a plugin requiring non-default bus state is
//!   outside the v1 boundary. The public bus table is the faithful
//!   default topology projection, not a multi-bus processing
//!   capability claim: the RT path below still accepts exactly one
//!   input bus and one output bus. ABI bus names are dynamic and do
//!   not satisfy `BusDescriptor.name`'s `'static` ownership contract,
//!   so v1 projects every name as the empty string (a documented
//!   limitation, not a lossless metadata projection). A VST3 bus has
//!   no "can be activated" flag distinct from presence in the table;
//!   `enabled` is therefore `true` for every projected bus and
//!   `kDefaultActive` is not misread as a capability bit.
//! - `ProcessData.outputParameterChanges`/`outputEvents` carry the
//!   plugin→host process direction (Issue #253): `prepare` builds a
//!   writable mirror of the declared-param queue set
//!   (`addParameterData` serves declared ids only and answers null
//!   for any other) and a preallocated output `IEventList`. After a
//!   `kResultOk` `process`, `collect_output_reports` turns queue
//!   points into `EventKind::ParamValue` reports and event-list
//!   entries (through `midi::incoming_event`) into `EventKind::Midi`
//!   reports, frame-sorted inside the `pending_reports` capacity
//!   reserved at `prepare` (`MAX_EVENTS_PER_BLOCK`); reports
//!   accumulate across blocks until `drain_output_reports` empties
//!   them. Non-finite values, out-of-block offsets, untranslatable
//!   entries and a full buffer are defined skips counted in
//!   `report_stats`; a declined `process` collects nothing. These
//!   sample-accurate reports stay on the `Event` surface — the
//!   handler's main-thread notices ride `drain_param_notices`
//!   instead. `inputEvents` carries the translated canonical MIDI
//!   stream (Issue #253); its defined skips are counted in
//!   `Vst3Plugin::midi_stats`.
//! - Plugin-reported enumeration counts (`countClasses`,
//!   `getParameterCount`, `BusInfo.channelCount`) are clamped to
//!   `MAX_SCAN_*` caps before they
//!   can size an allocation or a scan loop, and `prepare` rejects a
//!   negotiated `max_frames` above the wire protocol's
//!   `WIRE_MAX_FRAMES` ceiling — scratch is sized from the negotiated
//!   bound.

// The generated bindings declare enum constants as `DefaultEnumType`
// (`c_int` on Windows, `c_uint` elsewhere) while struct fields use
// `int32`/`uint32`; the `as` casts below are required on one platform
// and a no-op on the other — suppress `unnecessary_cast` for this
// file, the same resolution as `factory.rs`/`component.rs`.
#![allow(clippy::unnecessary_cast)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::fmt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use libloading::Library;
use ruviform_audio_core::{ChannelLayout, SpeakerMask};
use ruviform_media_core::{Rounding, TimeBase, TransportStatus};
use ruviform_plugin_core::wire::{WIRE_MAX_FRAMES, WIRE_MAX_STATE_BYTES};
use ruviform_plugin_core::{
    ActivationFacts, AdapterLoadProvenance, BufferView, BufferViewMut, BusDescriptor,
    BusDirection as NeutralBusDirection, BusRole, DeclaredTail, DirtyNotice, DirtyNoticeQueue,
    ErasedAudioPlugin, ErasedControlPlugin, ErasedPlugin, Event, EventKind, EventList,
    GuiFocusTarget, GuiHandle, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind,
    GuiRequest, GuiRequestSink, GuiRequestVerdict, GuiSize, HostError, HostInput, HostOutput,
    LifecycleState, ParamEvent, ParamFlags, ParamId, ParamInfo, ParamInfoOwned, ParamNotice,
    ParamNoticeQueue, ParamQuantization, ParentLease, Plugin, PluginArtifactIdentity,
    PluginDescriptor, PluginFactory, PluginInstanceFaces, PluginProcessor, PrepareError,
    ProcessConfig, ProcessContext, ProcessResult, ProcessStatus, ProcessorLatency, RescanAspects,
    StateCaptureCapability, StateCaptureContext, StateCaptureResponse, StateCaptureScope, TailFact,
    TransportInfo, erase, resolve_workspace_fixture_artifact, sha256_hex,
};
use vst3::Steinberg::IBStream_::IStreamSeekMode_::{kIBSeekCur, kIBSeekEnd, kIBSeekSet};
use vst3::Steinberg::KeyModifier_::{kAlternateKey, kCommandKey, kControlKey, kShiftKey};
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, BusDirection, BusDirections_, BusInfo, BusTypes_,
    Chord, Event as VstEvent, FrameRate, IAttributeList, IAttributeList_iid, IAttributeListTrait,
    IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler, IComponentHandler2,
    IComponentHandler2Trait, IComponentHandlerTrait, IComponentTrait, IConnectionPoint,
    IConnectionPointTrait, IEditController, IEditControllerTrait, IEventList, IHostApplication,
    IHostApplicationTrait, IMessage, IMessage_iid, IMessageTrait, IMidiMapping, IParamValueQueue,
    IParamValueQueueTrait, IParameterChanges, IParameterChangesTrait, MediaTypes_, ParamID,
    ParamValue, ParameterInfo, ParameterInfo_::ParameterFlags_,
    ProcessContext as VstProcessContext, ProcessContext_, ProcessData, ProcessModes_, ProcessSetup,
    RestartFlags_, SpeakerArr, SpeakerArrangement, String128, SymbolicSampleSizes_, TChar,
    ViewType, kSpeakerC, kSpeakerL, kSpeakerLfe, kSpeakerLs, kSpeakerR, kSpeakerRs, kSpeakerSl,
    kSpeakerSr,
};
use vst3::Steinberg::{
    FUnknown, FUnknown_iid, FUnknownVtbl, IBStream, IBStreamTrait, IPlugFrame, IPlugFrameTrait,
    IPlugView, IPlugViewTrait, IPluginBaseTrait, IPluginFactory, IPluginFactory2,
    IPluginFactory2Trait, IPluginFactory3, IPluginFactory3Trait, IPluginFactoryTrait, PClassInfo,
    PClassInfo2, PClassInfoW, TBool, TUID, ViewRect, char8, kInvalidArgument, kNotImplemented,
    kResultFalse, kResultOk, kResultTrue, tresult,
};
use vst3::com_scrape_types::{Guid, Inherits, SmartPtr};
use vst3::{Class, ComPtr, ComRef, ComWrapper, Interface};

use crate::block;
use crate::editor_ops::{
    IRvfEditorOps, IRvfEditorOpsTrait, POPUP_KIND_CHILD_WINDOW, POPUP_KIND_DIALOG,
};
use crate::midi::{self, BridgeEventList, MidiAssignmentTable, MidiBridgeStats};
use crate::sdk_enum_i32;
use crate::strings::copy_wstring;

/// Upper bound of param events forwarded per block — the same bound
/// as the plugin-side adapter's `MAX_BLOCK_EVENTS` scratch. Each
/// preallocated queue reserves this capacity once at `prepare`, so
/// `process` only clears and pushes inside it; excess events are
/// dropped by definition rather than growing on the RT path.
const MAX_EVENTS_PER_BLOCK: usize = 1_024;

/// The only `PClassInfo::category` value the scan adopts — VST3's
/// audio-module class. `"Component Controller Class"` entries are the
/// paired edit controllers, not standalone plugins, and are filtered
/// out.
const AUDIO_MODULE_CATEGORY: &str = "Audio Module Class";

/// Upper bound on plugin-reported scan counts — the same
/// `MAX_SCAN_*` convention as the CLAP host bridge: a hostile or
/// broken module may claim any `countClasses`/`getParameterCount`, so
/// the count is clamped before it can size a `Vec` reservation or a
/// scan loop. The ceilings sit far beyond any sane plugin.
const MAX_SCAN_CLASSES: i32 = 1_024;
/// See [`MAX_SCAN_CLASSES`].
const MAX_SCAN_PARAMS: i32 = 4_096;
/// See [`MAX_SCAN_CLASSES`] — a `BusInfo.channelCount` beyond this is
/// truncated; the channel count sizes the per-channel scratch.
const MAX_SCAN_CHANNELS: usize = 64;

/// Fallback channel count when a component cannot describe its audio
/// buses — the fixture's declared stereo pair.
const CHANNELS_PER_BUS: usize = 2;

/// Defensive iteration bound for faithful public bus enumeration. This
/// is deliberately separate from the `MAX_SCAN_*` clamps used to size
/// prepare scratch: a plugin exceeding it makes the whole public table
/// unavailable instead of publishing a truncated topology.
const MAX_ENUMERATED_AUDIO_BUSES: i32 = 1_024;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Why loading or driving a VST3 module through the bridge failed.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy — new variants may be added without breaking downstream
/// `match` arms.
///
/// **RT contract:** non-RT only — load/scan/instantiate errors.
#[non_exhaustive]
#[derive(Debug)]
pub enum Vst3HostError {
    /// `dlopen`/symbol resolution failed — carries the underlying
    /// `libloading` error verbatim for diagnostics.
    Library(libloading::Error),
    /// An exported module-entry hook (`InitDll`/`ModuleEntry`/
    /// `bundleEntry`) declined initialization.
    ModuleInit,
    /// A required module export is missing — a non-VST3 or broken
    /// binary. Carries the symbol name.
    MissingEntryPoint(&'static str),
    /// `GetPluginFactory` returned a null `IPluginFactory` pointer.
    NullFactory,
    /// A COM vtable call returned a non-`kResultOk` `tresult` —
    /// carries the raw result code.
    Com(tresult),
}

impl fmt::Display for Vst3HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Library(error) => write!(f, "VST3 library load failed: {error}"),
            Self::ModuleInit => f.write_str("module entry hook declined initialization"),
            Self::MissingEntryPoint(symbol) => {
                write!(f, "module does not export {symbol}")
            }
            Self::NullFactory => f.write_str("GetPluginFactory returned a null pointer"),
            Self::Com(result) => write!(f, "VST3 COM call failed: tresult {result}"),
        }
    }
}

impl std::error::Error for Vst3HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Library(error) => Some(error),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// Bounded intern-once helpers + string conversions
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

/// Reads a NUL-terminated `char8` field (VST3 class-info strings) —
/// lossy UTF-8, bounded at the buffer length.
fn c8_string(buf: &[char8]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..end].iter().map(|c| c.to_ne_bytes()[0]).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Reads a NUL-terminated `TChar` (UTF-16) field (`PClassInfoW`
/// name/vendor/version, `ParameterInfo` title/units) — lossy, bounded
/// at the buffer length.
fn wstring_to_string(buf: &[TChar]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// The descriptor `id` form: the raw `TUID` bytes (the `vst3::uid`
/// platform-order layout, *not* a textual GUID) as 16-byte lowercase
/// hexadecimal — 32 chars.
fn tuid_hex(tuid: &TUID) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for &byte in tuid {
        let byte = byte.to_ne_bytes()[0];
        out.push(char::from(HEX[(byte >> 4) as usize]));
        out.push(char::from(HEX[(byte & 0x0f) as usize]));
    }
    out
}

/// One scanned class, normalized out of the three `PClassInfo*`
/// spellings (`getClassInfoUnicode` > `getClassInfo2` > `getClassInfo`
/// — the first the factory answers wins).
struct ClassInfo {
    cid: TUID,
    category: String,
    name: String,
    vendor: String,
    version: String,
    /// Raw `subCategories` field — a `|`-separated list.
    sub_categories: String,
}

impl ClassInfo {
    fn from_w(info: &PClassInfoW) -> Self {
        Self {
            cid: info.cid,
            category: c8_string(&info.category),
            name: wstring_to_string(&info.name),
            vendor: wstring_to_string(&info.vendor),
            version: wstring_to_string(&info.version),
            sub_categories: c8_string(&info.subCategories),
        }
    }

    fn from_v2(info: &PClassInfo2) -> Self {
        Self {
            cid: info.cid,
            category: c8_string(&info.category),
            name: c8_string(&info.name),
            vendor: c8_string(&info.vendor),
            version: c8_string(&info.version),
            sub_categories: c8_string(&info.subCategories),
        }
    }

    /// The base `PClassInfo` carries no vendor/version/subcategories —
    /// honest empty strings.
    fn from_v1(info: &PClassInfo) -> Self {
        Self {
            cid: info.cid,
            category: c8_string(&info.category),
            name: c8_string(&info.name),
            vendor: String::new(),
            version: String::new(),
            sub_categories: String::new(),
        }
    }

    /// Maps the scanned class onto the neutral descriptor, interning
    /// every field once; `features` keep their declared `|` order.
    fn descriptor(&self) -> PluginDescriptor {
        let features: Vec<&'static str> = self
            .sub_categories
            .split('|')
            .filter(|feature| !feature.is_empty())
            .map(intern_str)
            .collect();
        PluginDescriptor {
            id: intern_str(&tuid_hex(&self.cid)),
            name: intern_str(&self.name),
            vendor: intern_str(&self.vendor),
            version: intern_str(&self.version),
            features: if features.is_empty() {
                &[]
            } else {
                features.leak()
            },
        }
    }
}

// ---------------------------------------------------------------------------
// COM host objects
// ---------------------------------------------------------------------------

/// Minimal `IAttributeList` — per-`AttrID` typed stores. The VST3
/// contract: `set*` stores (replaces), `get*` on a missing id answers
/// `kResultFalse`, null out-args answer `kInvalidArgument`.
#[derive(Default)]
struct BridgeAttributeList {
    ints: RefCell<HashMap<Vec<u8>, i64>>,
    floats: RefCell<HashMap<Vec<u8>, f64>>,
    strings: RefCell<HashMap<Vec<u8>, Vec<u16>>>,
    binaries: RefCell<HashMap<Vec<u8>, Box<[u8]>>>,
}

/// Reads an `AttrID` (`FIDString`) into owned bytes — the map key.
/// Null/empty ids are rejected by the callers' guard.
///
/// # Safety
/// `id` must point at a valid NUL-terminated `char8` string.
#[expect(unsafe_code)]
unsafe fn attr_key(id: *const c_char) -> Vec<u8> {
    // SAFETY: caller guarantees a valid NUL-terminated string.
    unsafe { std::ffi::CStr::from_ptr(id) }.to_bytes().to_vec()
}

impl Class for BridgeAttributeList {
    type Interfaces = (IAttributeList,);
}

#[expect(unsafe_code)]
impl IAttributeListTrait for BridgeAttributeList {
    unsafe fn setInt(&self, id: *const c_char, value: i64) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.ints
            .borrow_mut()
            .insert(unsafe { attr_key(id) }, value);
        kResultOk
    }

    unsafe fn getInt(&self, id: *const c_char, value: *mut i64) -> tresult {
        if id.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        match self.ints.borrow().get(&unsafe { attr_key(id) }) {
            Some(v) => {
                // SAFETY: `value` is a valid out-ptr, checked above.
                unsafe { *value = *v };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn setFloat(&self, id: *const c_char, value: f64) -> tresult {
        if id.is_null() {
            return kInvalidArgument;
        }
        self.floats
            .borrow_mut()
            .insert(unsafe { attr_key(id) }, value);
        kResultOk
    }

    unsafe fn getFloat(&self, id: *const c_char, value: *mut f64) -> tresult {
        if id.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        match self.floats.borrow().get(&unsafe { attr_key(id) }) {
            Some(v) => {
                // SAFETY: `value` is a valid out-ptr, checked above.
                unsafe { *value = *v };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn setString(&self, id: *const c_char, string: *const TChar) -> tresult {
        if id.is_null() || string.is_null() {
            return kInvalidArgument;
        }
        // `TChar` is UTF-16 on Windows — copy up to the NUL.
        let mut len = 0usize;
        // SAFETY: `string` is a valid NUL-terminated TChar buffer.
        while unsafe { *string.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` TChar elements are readable (checked above).
        let data = unsafe { std::slice::from_raw_parts(string, len) }.to_vec();
        self.strings
            .borrow_mut()
            .insert(unsafe { attr_key(id) }, data);
        kResultOk
    }

    unsafe fn getString(&self, id: *const c_char, string: *mut TChar, size_bytes: u32) -> tresult {
        // `sizeInBytes` must hold at least one `TChar` — the NUL
        // terminator write needs 2 bytes, so sub-`TChar` buffers are
        // rejected rather than truncated into (plugin-triggerable OOB).
        if id.is_null() || string.is_null() || (size_bytes as usize) < size_of::<TChar>() {
            return kInvalidArgument;
        }
        match self.strings.borrow().get(&unsafe { attr_key(id) }) {
            Some(data) => {
                // `sizeInBytes` counts bytes; `TChar` is 2 bytes.
                let capacity = (size_bytes as usize / 2).saturating_sub(1);
                let write_len = data.len().min(capacity);
                // SAFETY: `string` has room for `size_bytes` bytes per
                // the contract; we stay strictly inside it.
                unsafe {
                    ptr::copy_nonoverlapping(data.as_ptr(), string, write_len);
                    *string.add(write_len) = 0;
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn setBinary(&self, id: *const c_char, data: *const c_void, size_bytes: u32) -> tresult {
        if id.is_null() || (data.is_null() && size_bytes > 0) {
            return kInvalidArgument;
        }
        // `from_raw_parts` requires a valid non-null ptr even at len
        // 0 — handle the empty binary without dereferencing `data`.
        let bytes: Box<[u8]> = if size_bytes == 0 {
            Box::new([])
        } else {
            // SAFETY: `data..data+size_bytes` is readable per contract
            // (non-null checked above).
            unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size_bytes as usize) }
                .to_vec()
                .into_boxed_slice()
        };
        self.binaries
            .borrow_mut()
            .insert(unsafe { attr_key(id) }, bytes);
        kResultOk
    }

    unsafe fn getBinary(
        &self,
        id: *const c_char,
        data: *mut *const c_void,
        size_bytes: *mut u32,
    ) -> tresult {
        if id.is_null() || data.is_null() || size_bytes.is_null() {
            return kInvalidArgument;
        }
        match self.binaries.borrow().get(&unsafe { attr_key(id) }) {
            Some(bytes) => {
                // The returned pointer borrows our stored bytes — the
                // contract's own sharing rule (caller does not free).
                // SAFETY: out-ptrs checked above.
                unsafe {
                    *data = bytes.as_ptr().cast::<c_void>();
                    *size_bytes = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }
}

/// Minimal `IMessage` — the host-class plugins create through
/// `IHostApplication::createInstance` (e.g. to send the
/// `IConnectionPoint` notification). Attributes live in a real
/// `BridgeAttributeList` the message owns.
struct BridgeMessage {
    id: RefCell<Vec<u8>>,
    attributes: ComPtr<IAttributeList>,
}

impl BridgeMessage {
    fn new() -> Self {
        let attrs = ComWrapper::new(BridgeAttributeList::default());
        Self {
            id: RefCell::new(Vec::new()),
            attributes: attrs
                .to_com_ptr::<IAttributeList>()
                .expect("BridgeAttributeList exposes IAttributeList"),
        }
    }
}

impl Class for BridgeMessage {
    type Interfaces = (IMessage,);
}

#[expect(unsafe_code)]
impl IMessageTrait for BridgeMessage {
    unsafe fn getMessageID(&self) -> *const char8 {
        let id = self.id.borrow();
        if id.is_empty() {
            ptr::null()
        } else {
            id.as_ptr().cast()
        }
    }

    unsafe fn setMessageID(&self, id: *const char8) {
        *self.id.borrow_mut() = if id.is_null() {
            Vec::new()
        } else {
            // SAFETY: `id` is a valid NUL-terminated FIDString.
            let mut v = unsafe { std::ffi::CStr::from_ptr(id.cast()) }
                .to_bytes()
                .to_vec();
            v.push(0);
            v
        };
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        self.attributes.as_ptr()
    }
}

/// Minimal `IHostApplication` — supplies the `initialize` context;
/// `getName` reports the bridge identity. `createInstance` serves the
/// standard host classes the VST3 spec assigns to it (`IMessage`,
/// `IAttributeList`) — other CIDs answer `kNotImplemented` honestly.
struct BridgeHostApplication;

impl Class for BridgeHostApplication {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for BridgeHostApplication {
    #[expect(unsafe_code)]
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: `name` is a valid `String128` out-param (128 `TChar`s
        // per the VST3 contract), checked non-null.
        copy_wstring("Ruviform VST3 Host", unsafe { &mut *name });
        kResultOk
    }

    #[expect(unsafe_code)]
    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: `obj` is a valid out-ptr — null it so a declined
        // request never hands back garbage.
        unsafe { *obj = ptr::null_mut() };
        // The VST3 spec assigns these standard classes to the host's
        // `createInstance`: `IMessage` (used by `IConnectionPoint`
        // notify — its absence crashes connection-based plugins) and
        // `IAttributeList` (message attributes + presets).
        // SAFETY: `cid`/`iid` are valid 16-byte TUIDs.
        let (cid, requested) = unsafe { (*cid, *iid) };
        if cid == IMessage_iid {
            // Honour `iid` — a mismatched request must not hand back
            // a mistyped pointer.
            if requested != IMessage_iid && requested != FUnknown_iid {
                return kInvalidArgument;
            }
            return match ComWrapper::new(BridgeMessage::new()).to_com_ptr::<IMessage>() {
                Some(p) => {
                    // SAFETY: `obj` checked; `into_raw` hands the
                    // ownership to the caller per the COM out contract.
                    unsafe { *obj = p.into_raw().cast::<c_void>() };
                    kResultOk
                }
                None => kResultFalse,
            };
        }
        if cid == IAttributeList_iid {
            if requested != IAttributeList_iid && requested != FUnknown_iid {
                return kInvalidArgument;
            }
            return match ComWrapper::new(BridgeAttributeList::default())
                .to_com_ptr::<IAttributeList>()
            {
                Some(p) => {
                    // SAFETY: same ownership hand-off as above.
                    unsafe { *obj = p.into_raw().cast::<c_void>() };
                    kResultOk
                }
                None => kResultFalse,
            };
        }
        kNotImplemented
    }
}

/// Minimal `IPlugFrame` — the host frame handed to `setFrame` before
/// `attached`, per-instance so `resizeView` can reach the request
/// route the session installed (Issue #873). `resizeView` is the
/// plugin-initiated resize request: with a live route it delivers
/// [`GuiRequest::Resize`] through the shared sink and answers the
/// arbiter's verdict — `Accepted` runs the `onSize` roundtrip on the
/// calling thread before `kResultOk`; `Refused` and every unrouted
/// state keep the honest `kResultFalse` (container geometry stays
/// with the slot side, `NativeSurfaceSlot`/`set_geometry` —
/// `f0fccbd03243:docs/designs/issue-389-vst3-l0-editor-attach.md` D2, updated by
/// `f0fccbd03243:docs/designs/issue-873-plugin-gui-request.md`).
struct BridgePlugFrame {
    /// Shared cell mirroring the control face's request-sink slot —
    /// the session installs `Some` at open and detaches at close;
    /// `None` inside keeps `resizeView` at the defined refusal. An
    /// `Arc<Mutex>` because the plugin may call `resizeView` from a
    /// thread other than the control face's (the editor's own
    /// message pump), so the cell must be genuinely thread-safe —
    /// the same reason the notice queues moved off `Rc<RefCell>`
    /// (rf#1316).
    request_sink: Arc<Mutex<Option<Box<GuiRequestSink>>>>,
}

impl Class for BridgePlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for BridgePlugFrame {
    /// `resizeView` → request sink → verdict → `onSize` roundtrip.
    /// The plugin proposed the size itself, so `canResize`/
    /// `checkSizeConstraint` are not re-run — the container-side
    /// correction, if any, is the arbiter's `granted`.
    #[expect(unsafe_code)]
    #[expect(clippy::cast_possible_truncation)]
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        if view.is_null() || new_size.is_null() {
            return kInvalidArgument;
        }
        // `try_lock` — a re-entrant request (e.g. a plugin calling
        // `resizeView` from inside `onSize`, or a second thread
        // mid-request) gets the defined refusal, never a `Mutex`
        // deadlock across the ABI.
        let Ok(mut slot) = self.request_sink.try_lock() else {
            return kResultFalse;
        };
        let Some(sink) = slot.as_mut() else {
            return kResultFalse;
        };
        // SAFETY: `new_size` checked non-null; `ViewRect` is a POD the
        // plugin owns for the call.
        let rect = unsafe { *new_size };
        let verdict = sink(GuiRequest::Resize {
            size: GuiSize {
                width: f64::from(rect.right - rect.left),
                height: f64::from(rect.bottom - rect.top),
            },
        });
        // Release the borrow before re-entering the plugin through
        // `onSize` — it may legitimately issue a nested request.
        drop(slot);
        let GuiRequestVerdict::Accepted { granted } = verdict else {
            return kResultFalse;
        };
        let applied = granted.unwrap_or(GuiSize {
            width: f64::from(rect.right - rect.left),
            height: f64::from(rect.bottom - rect.top),
        });
        let mut applied_rect = ViewRect {
            left: 0,
            top: 0,
            right: applied.width.round() as i32,
            bottom: applied.height.round() as i32,
        };
        // SAFETY: `view` checked non-null — `ComRef` borrows the
        // plugin's `IPlugView` without addref for the call's
        // duration; `IPlugView` calls run on the caller's UI thread
        // per the open_gui thread contract. `onSize` carries the
        // final (possibly corrected) size — the plugin's honest
        // answer is returned verbatim.
        let Some(view_ref) = (unsafe { ComRef::<IPlugView>::from_raw(view) }) else {
            return kResultFalse;
        };
        unsafe { view_ref.onSize(&raw mut applied_rect) }
    }
}

/// `IComponentHandler` + `IComponentHandler2` — the plugin→host
/// notification surface. Every call lands on a neutral pull surface
/// the owning `Vst3Plugin` drains: the dirty domain (Issue #891 —
/// `performEdit`, `setDirty` and
/// `restartComponent(kParamValuesChanged)` into the
/// [`DirtyNoticeQueue`] behind `drain_dirty_notices`) and the
/// param-report domain (Issue #912 — `performEdit`,
/// `beginEdit`/`endEdit` and every `restartComponent` into the
/// [`ParamNoticeQueue`] behind `drain_param_notices`). A call that
/// belongs to both domains enqueues on both — re-save judgement and
/// param observation are separate consumers, never deduplicated
/// against each other.
///
/// The answers stay honest independently of delivery:
/// `beginEdit`/`endEdit` answer `kResultOk` (a refused edge could
/// wedge a plugin that gates its UI on the ack), and
/// `restartComponent` refuses what the bridge cannot perform even
/// though the request itself is delivered.
struct BridgeComponentHandler {
    facts: Arc<ActivationFacts>,
    /// The control face's pending dirty-notification queue — shared
    /// with it through an `Arc<Mutex>` because the plugin may call
    /// `performEdit`/`setDirty`/`restartComponent` from its audio
    /// thread during `process`, not only the control face's thread
    /// (rf#1316 — the single-threaded `Rc<RefCell>` contract the old
    /// combined instance relied on no longer holds).
    dirty_notices: Arc<Mutex<DirtyNoticeQueue>>,
    /// The control face's pending param-report queue — shared under
    /// the same cross-thread contract.
    param_notices: Arc<Mutex<ParamNoticeQueue>>,
}

impl BridgeComponentHandler {
    /// A handler enqueueing into the owning control face's
    /// `dirty_notices`/`param_notices` cells.
    fn new(
        dirty_notices: Arc<Mutex<DirtyNoticeQueue>>,
        param_notices: Arc<Mutex<ParamNoticeQueue>>,
        facts: Arc<ActivationFacts>,
    ) -> Self {
        Self {
            facts,
            dirty_notices,
            param_notices,
        }
    }

    /// Best-effort enqueue — a `try_lock` conflict means a re-entrant
    /// call while the queue is mid-drain on this thread, or a second
    /// thread mid-enqueue; the defined drop keeps the answer honest
    /// rather than deadlocking across the ABI.
    fn enqueue_dirty(&self, notice: DirtyNotice) {
        if let Ok(mut queue) = self.dirty_notices.try_lock() {
            queue.enqueue(notice);
        }
    }

    /// Best-effort enqueue on the param-report queue — the same
    /// re-entrancy/contention rule as [`Self::enqueue_dirty`].
    fn enqueue_param(&self, notice: ParamNotice) {
        if let Ok(mut queue) = self.param_notices.try_lock() {
            queue.enqueue(notice);
        }
    }
}

impl Class for BridgeComponentHandler {
    type Interfaces = (IComponentHandler, IComponentHandler2);
}

impl IComponentHandlerTrait for BridgeComponentHandler {
    /// `beginEdit(id)` → [`ParamNotice::GestureBegin`] with
    /// `frame_offset: None` — the call arrives on the main thread,
    /// outside any block, so there is no sample offset to report.
    #[expect(unsafe_code)]
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        self.enqueue_param(ParamNotice::GestureBegin {
            param_id: ParamId(id),
            frame_offset: None,
        });
        kResultOk
    }

    /// `performEdit(id, value_normalized)` → `ParamEdited` on the
    /// dirty queue and [`ParamNotice::ValueChanged`] on the
    /// param-report queue — the plugin reports a parameter edit
    /// outside host-driven writes. `ParamValue::new` (plugin-core —
    /// the vst3 `ParamValue` alias above is the `f64` typedef)
    /// clamps finite input into `[0,1]`; a non-finite report cannot
    /// carry a value, so it reports none and degrades to the bare
    /// [`DirtyNotice::StateDirty`] flag — still an honest "state
    /// diverged", never a silent drop.
    #[expect(unsafe_code)]
    unsafe fn performEdit(&self, id: ParamID, value_normalized: ParamValue) -> tresult {
        let param_id = ParamId(id);
        if let Ok(value) = ruviform_plugin_core::ParamValue::new(value_normalized) {
            self.enqueue_dirty(DirtyNotice::ParamEdited { param_id, value });
            self.enqueue_param(ParamNotice::ValueChanged { param_id, value });
        } else {
            self.enqueue_dirty(DirtyNotice::StateDirty);
        }
        kResultOk
    }

    /// `endEdit(id)` → [`ParamNotice::GestureEnd`] with
    /// `frame_offset: None`, for the same main-thread reason as
    /// `beginEdit`.
    #[expect(unsafe_code)]
    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        self.enqueue_param(ParamNotice::GestureEnd {
            param_id: ParamId(id),
            frame_offset: None,
        });
        kResultOk
    }

    /// Every call delivers [`ParamNotice::RescanRequested`] with the
    /// flags mapped through [`rescan_aspects`] — the consumer learns
    /// what the plugin asked for even when the bridge cannot do it.
    /// The answer is separate and stays honest: `kParamValuesChanged`
    /// is the one restart bit the bridge serves — parameter values
    /// changed → the state diverged → latch
    /// [`DirtyNotice::StateDirty`] and answer `kResultOk`. Any other
    /// flag (`kReloadComponent`, `kIoChanged`, latency, titles, …)
    /// requests a reload or resend the bridge never performs —
    /// `kNotImplemented` stays the honest refusal (`kResultOk` there
    /// would promise a resend that never lands).
    #[expect(unsafe_code)]
    unsafe fn restartComponent(&self, flags: i32) -> tresult {
        // Program changes may arrive through kParamValuesChanged alone.
        // Preserve invalidation even if another bit requires refusal or
        // either bounded notice queue drops this callback.
        if flags & (RestartFlags_::kParamValuesChanged | RestartFlags_::kReloadComponent) != 0 {
            self.facts.invalidate_tail();
        }
        if flags & RestartFlags_::kLatencyChanged != 0 {
            self.facts.invalidate_latency();
        }

        self.enqueue_param(ParamNotice::RescanRequested {
            aspects: rescan_aspects(flags),
        });
        if flags & !RestartFlags_::kParamValuesChanged != 0 {
            return kNotImplemented;
        }
        if flags & RestartFlags_::kParamValuesChanged != 0 {
            self.enqueue_dirty(DirtyNotice::StateDirty);
        }
        kResultOk
    }
}

fn vst_tail(raw: Option<u32>) -> TailFact {
    TailFact::from_samples(raw, std::num::NonZeroU32::MAX)
}

/// The VST3 `RestartFlags` bits with a neutral [`RescanAspects`]
/// image. The remaining defined bits (`kIoTitlesChanged`,
/// `kNoteExpressionChanged`, `kParamIDMappingChanged`,
/// `kPrefetchableSupportChanged`, `kRoutingInfoChanged`) and any
/// unknown bit have none — [`rescan_aspects`] folds them into
/// [`RescanAspects::OTHER`].
const RESTART_ASPECTS: [(i32, RescanAspects); 7] = [
    (RestartFlags_::kParamValuesChanged, RescanAspects::VALUES),
    (
        RestartFlags_::kParamTitlesChanged,
        RescanAspects::from_bits_retain(RescanAspects::INFO.bits() | RescanAspects::ALL.bits()),
    ),
    (RestartFlags_::kReloadComponent, RescanAspects::RELOAD),
    (RestartFlags_::kIoChanged, RescanAspects::IO),
    (RestartFlags_::kLatencyChanged, RescanAspects::LATENCY),
    (
        RestartFlags_::kMidiCCAssignmentChanged,
        RescanAspects::MIDI_CC,
    ),
    (RestartFlags_::kKeyswitchChanged, RescanAspects::KEYSWITCH),
];

/// Maps a `restartComponent` flag set onto [`RescanAspects`] through
/// [`RESTART_ASPECTS`]; any set bit outside the table raises
/// [`RescanAspects::OTHER`] — the lossy terminal keeps *that*
/// something else was requested, not which bit.
fn rescan_aspects(flags: i32) -> RescanAspects {
    let mut bits = 0;
    let mut unmapped = flags;
    for (flag, aspect) in RESTART_ASPECTS {
        if flags & flag != 0 {
            bits |= aspect.bits();
            unmapped &= !flag;
        }
    }
    if unmapped != 0 {
        bits |= RescanAspects::OTHER.bits();
    }
    RescanAspects::from_bits_retain(bits)
}

impl IComponentHandler2Trait for BridgeComponentHandler {
    /// `setDirty(bool)` → the flag edge itself — `true` latches
    /// [`DirtyNotice::StateDirty`], `false` latches
    /// [`DirtyNotice::StateClean`] (the plugin declares it re-synced
    /// with the saved state; the queue's last-declaration-wins latch
    /// delivers the final state).
    #[expect(unsafe_code)]
    unsafe fn setDirty(&self, state: TBool) -> tresult {
        self.enqueue_dirty(if state != 0 {
            DirtyNotice::StateDirty
        } else {
            DirtyNotice::StateClean
        });
        kResultOk
    }

    /// `requestOpenEditor` — GUI policy is host-driven through
    /// `open_gui`, never plugin-spontaneous in this bridge; the
    /// honest refusal.
    #[expect(unsafe_code)]
    unsafe fn requestOpenEditor(&self, _name: vst3::Steinberg::FIDString) -> tresult {
        kNotImplemented
    }

    /// `startGroupEdit`/`finishGroupEdit` — gesture-group transport
    /// is outside the dirty-notification slice (no group-edit
    /// vocabulary exists to carry it); the honest refusal.
    #[expect(unsafe_code)]
    unsafe fn startGroupEdit(&self) -> tresult {
        kNotImplemented
    }

    /// See [`Self::startGroupEdit`].
    #[expect(unsafe_code)]
    unsafe fn finishGroupEdit(&self) -> tresult {
        kNotImplemented
    }
}

/// Mutable state behind [`BridgeStream`]'s `&self` trait methods —
/// one `RefCell` so `read`/`write`/`seek` never hold split borrows.
struct BridgeStreamState {
    data: Vec<u8>,
    /// Absolute position — `u64` because `tell`/`seek` speak `int64`;
    /// positions are always non-negative (negative targets are
    /// refused before they land here) and may exceed `data.len()`
    /// (file-like: reads hit EOF, writes zero-fill the gap).
    pos: u64,
}

/// Bridge-owned `IBStream` — the byte pipe the standard state verbs
/// (`IComponent::setState`/`getState`,
/// `IEditController::setComponentState`/`setState`/`getState`) read
/// and write through. One instance exists only inside a
/// `save_state`/`restore_state` call — a non-RT verb, so the `Vec`
/// growth, `RefCell` borrows and allocation are confined to the
/// call and never touch the `process` path. The borrow is released
/// before each trait method returns, so a re-entrant FFI call meets
/// `try_borrow`'s defined `kResultFalse`, never a panic across the
/// ABI.
///
/// Writes are bounded by [`WIRE_MAX_STATE_BYTES`] — the same ceiling
/// the wire protocol enforces on the neutral blob. A plugin seeking
/// far forward then writing cannot force an unbounded allocation:
/// the stream answers a defined short write / `kResultFalse`
/// instead (design `f0fccbd03243:docs/designs/issue-630-adapter-state-bridge.md`).
struct BridgeStream {
    state: RefCell<BridgeStreamState>,
}

impl BridgeStream {
    /// An empty stream — the `getState` write target.
    fn new() -> Self {
        Self {
            state: RefCell::new(BridgeStreamState {
                data: Vec::new(),
                pos: 0,
            }),
        }
    }

    /// A stream pre-filled with `bytes` at position 0 — the
    /// `setState`/`setComponentState` read source.
    fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            state: RefCell::new(BridgeStreamState {
                data: bytes,
                pos: 0,
            }),
        }
    }

    /// Drains the accumulated bytes — the stream is single-use
    /// inside a state call, so taking (not cloning) is the honest
    /// read-out once the plugin call has returned.
    fn take_bytes(&self) -> Vec<u8> {
        std::mem::take(&mut self.state.borrow_mut().data)
    }
}

impl Default for BridgeStream {
    fn default() -> Self {
        Self::new()
    }
}

impl Class for BridgeStream {
    type Interfaces = (IBStream,);
}

#[expect(unsafe_code)]
impl IBStreamTrait for BridgeStream {
    unsafe fn read(
        &self,
        buffer: *mut c_void,
        num_bytes: i32,
        num_bytes_read: *mut i32,
    ) -> tresult {
        if num_bytes < 0 || (buffer.is_null() && num_bytes > 0) {
            return kInvalidArgument;
        }
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        let start = usize::try_from(state.pos).unwrap_or(usize::MAX);
        // EOF is honest: fewer bytes than requested is reported
        // through `num_bytes_read`, never fabricated.
        let count = state
            .data
            .len()
            .saturating_sub(start)
            .min(usize::try_from(num_bytes).unwrap_or(0));
        if count > 0 {
            // SAFETY: `buffer` is a valid `num_bytes`-byte destination
            // per the IBStream contract (non-null checked for
            // `num_bytes > 0`); `count <= num_bytes` and the source
            // slice is inside `state.data`.
            unsafe {
                ptr::copy_nonoverlapping(
                    state.data[start..start + count].as_ptr(),
                    buffer.cast::<u8>(),
                    count,
                );
            }
        }
        state.pos = state
            .pos
            .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        if !num_bytes_read.is_null() {
            // SAFETY: `num_bytes_read` is the contract's out-ptr —
            // `count <= i32::MAX` because `num_bytes` is an `i32`.
            unsafe { *num_bytes_read = i32::try_from(count).unwrap_or(i32::MAX) };
        }
        kResultOk
    }

    unsafe fn write(
        &self,
        buffer: *mut c_void,
        num_bytes: i32,
        num_bytes_written: *mut i32,
    ) -> tresult {
        if num_bytes < 0 || (buffer.is_null() && num_bytes > 0) {
            return kInvalidArgument;
        }
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        let start = usize::try_from(state.pos).unwrap_or(usize::MAX);
        // Bounded growth: a seek far past the end cannot size an
        // unbounded `Vec` — the write is capped at the wire ceiling
        // and the short count is reported honestly.
        let ceiling = usize::try_from(WIRE_MAX_STATE_BYTES).unwrap_or(usize::MAX);
        let room = ceiling.saturating_sub(start);
        let count = room.min(usize::try_from(num_bytes).unwrap_or(0));
        if count > 0 {
            let end = start.saturating_add(count);
            // Zero-fill any seek gap, then extend for the payload —
            // file-like semantics for a forward-seeking plugin.
            state.data.resize(end, 0);
            // SAFETY: `buffer` points at `num_bytes` readable bytes
            // per the IBStream contract (non-null checked); the
            // destination was just sized to hold `count` bytes.
            unsafe {
                ptr::copy_nonoverlapping(
                    buffer.cast::<u8>(),
                    state.data[start..end].as_mut_ptr(),
                    count,
                );
            }
            state.pos = state
                .pos
                .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        }
        if !num_bytes_written.is_null() {
            // SAFETY: contract out-ptr; `count <= i32::MAX`.
            unsafe { *num_bytes_written = i32::try_from(count).unwrap_or(i32::MAX) };
        }
        if count < usize::try_from(num_bytes).unwrap_or(0) {
            // Stream-full short write — defined refusal, the caller
            // sees the honest partial count.
            return kResultFalse;
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: i64, mode: i32, result: *mut i64) -> tresult {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        let base = if mode == sdk_enum_i32(kIBSeekSet) {
            0
        } else if mode == sdk_enum_i32(kIBSeekCur) {
            i64::try_from(state.pos).unwrap_or(i64::MAX)
        } else if mode == sdk_enum_i32(kIBSeekEnd) {
            i64::try_from(state.data.len()).unwrap_or(i64::MAX)
        } else {
            return kInvalidArgument;
        };
        let Some(target) = base.checked_add(pos) else {
            return kResultFalse;
        };
        if target < 0 {
            return kResultFalse;
        }
        state.pos = u64::try_from(target).unwrap_or(u64::MAX);
        if !result.is_null() {
            // SAFETY: `result` is the contract's out-ptr.
            unsafe { *result = target };
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut i64) -> tresult {
        let Ok(state) = self.state.try_borrow() else {
            return kResultFalse;
        };
        if !pos.is_null() {
            // SAFETY: `pos` is the contract's out-ptr.
            unsafe { *pos = i64::try_from(state.pos).unwrap_or(i64::MAX) };
        }
        kResultOk
    }
}

/// One parameter's point list — a bridge-owned `IParamValueQueue`
/// handed to the plugin. `writable` selects the direction: the
/// `inputParameterChanges` set is host-filled and plugin-read
/// (`addPoint` declines), the `outputParameterChanges` set is
/// plugin-filled and host-read. The point `Vec` is allocated at
/// `prepare` with `MAX_EVENTS_PER_BLOCK` capacity; `process` only
/// `clear()`s and `push()`es/`addPoint()`s inside it.
///
/// The `RefCell` exists because the COM trait methods take `&self`;
/// the queue is *call-scoped*: the bridge fills input queues (or
/// collects output queues) inside `process`, the plugin touches them
/// inside the same `process` call, and the single-threaded child
/// contract (the L1 runner drives one process thread) means a borrow
/// can only conflict with a re-entrant FFI call — answered by
/// `try_borrow`'s defined `kResultFalse`, never a cross-thread race
/// or a `RefCell` panic across the ABI.
struct BridgeParamQueue {
    id: u32,
    writable: bool,
    points: RefCell<Vec<(i32, f64)>>,
    refused: Cell<u64>,
}

impl Class for BridgeParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for BridgeParamQueue {
    #[expect(unsafe_code)]
    unsafe fn getParameterId(&self) -> ParamID {
        self.id
    }

    #[expect(unsafe_code)]
    unsafe fn getPointCount(&self) -> i32 {
        self.points
            .try_borrow()
            .map_or(0, |points| i32::try_from(points.len()).unwrap_or(i32::MAX))
    }

    #[expect(unsafe_code)]
    unsafe fn getPoint(&self, index: i32, sample_offset: *mut i32, value: *mut f64) -> tresult {
        if sample_offset.is_null() || value.is_null() {
            return kResultFalse;
        }
        let Ok(points) = self.points.try_borrow() else {
            return kResultFalse;
        };
        let Some(&(offset, point)) = points.get(usize::try_from(index).unwrap_or(usize::MAX))
        else {
            return kResultFalse;
        };
        // SAFETY: out-params checked non-null above.
        unsafe {
            *sample_offset = offset;
            *value = point;
        }
        kResultTrue
    }

    /// Appends a point — writable (output) queues only; read-only
    /// (input) queues keep declining with `kNotImplemented`. A full
    /// queue, a re-entrant borrow or a null `index` is the defined
    /// `kResultFalse`; the point index written to `*index` is the
    /// appended position.
    #[expect(unsafe_code)]
    unsafe fn addPoint(&self, sample_offset: i32, value: f64, index: *mut i32) -> tresult {
        if !self.writable {
            return kResultFalse;
        }
        if index.is_null() {
            self.refused.set(self.refused.get().saturating_add(1));
            return kResultFalse;
        }
        let Ok(mut points) = self.points.try_borrow_mut() else {
            self.refused.set(self.refused.get().saturating_add(1));
            return kResultFalse;
        };
        if points.len() >= MAX_EVENTS_PER_BLOCK {
            self.refused.set(self.refused.get().saturating_add(1));
            return kResultFalse;
        }
        points.push((sample_offset, value));
        // SAFETY: `index` is non-null per the check above.
        unsafe {
            *index = i32::try_from(points.len() - 1).unwrap_or(i32::MAX);
        }
        kResultTrue
    }
}

/// The `IParameterChanges` supplied to `process` — a fixed queue set
/// built at `prepare`; the `ComPtr`s keep the wrapped
/// [`BridgeParamQueue`] objects alive for the instance's life.
/// `writable` marks the `outputParameterChanges` direction: the
/// plugin calls `addParameterData` to fetch-or-decline a queue. Each
/// entry pairs the queue's `ParamID` with its `ComPtr` — the id is
/// bridge-side metadata the COM pointer cannot answer cheaply.
struct BridgeParameterChanges {
    queues: Vec<(u32, ComPtr<IParamValueQueue>)>,
    writable: bool,
}

impl Class for BridgeParameterChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for BridgeParameterChanges {
    #[expect(unsafe_code)]
    unsafe fn getParameterCount(&self) -> i32 {
        i32::try_from(self.queues.len()).unwrap_or(i32::MAX)
    }

    #[expect(unsafe_code)]
    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        self.queues
            .get(usize::try_from(index).unwrap_or(usize::MAX))
            .map_or(ptr::null_mut(), |(_, queue)| queue.as_ptr())
    }

    /// Writable sets resolve `ParamID` → the matching preallocated
    /// queue (the plugin's output-parameter lookup); read-only sets
    /// keep declining — the host never adds points to its own input
    /// queues. An unknown id, a null `id`/`index` or a saturated
    /// queue set is the defined null return.
    #[expect(unsafe_code)]
    unsafe fn addParameterData(
        &self,
        id: *const ParamID,
        index: *mut i32,
    ) -> *mut IParamValueQueue {
        if !self.writable || id.is_null() || index.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: `id` is a valid `ParamID` in-param per the check.
        let id = unsafe { *id };
        let Some(position) = self.queues.iter().position(|(queue_id, _)| *queue_id == id) else {
            return ptr::null_mut();
        };
        let Some((_, queue)) = self.queues.get(position) else {
            return ptr::null_mut();
        };
        // SAFETY: `index` is a valid out-param per the check.
        unsafe {
            *index = i32::try_from(position).unwrap_or(i32::MAX);
        }
        queue.as_ptr()
    }
}

// ---------------------------------------------------------------------------
// Library / descriptor scan
// ---------------------------------------------------------------------------

/// The shared dlopen handle — the `IPluginFactory` COM object, the
/// optional exit hook and the `libloading::Library`, dropped in that
/// order. `Arc`-shared by the library/factories/instances so the
/// module cannot unmap while a derived COM pointer lives (the OFX
/// `OfxLibrary::share` precedent).
struct LibraryInner {
    /// The module's `IPluginFactory` — `Option` so `Drop` can release
    /// it explicitly before the exit hook/unmap.
    factory: Option<ComPtr<IPluginFactory>>,
    /// Optional platform module-exit hook (`ExitDll`/`ModuleExit`/
    /// `bundleExit`) — run while the module is still mapped.
    exit_hook: Option<unsafe extern "system" fn() -> bool>,
    /// The dlopen handle — never read, only dropped: its `Drop` unmaps
    /// the module and therefore must run last, after the factory
    /// release and exit hook above.
    _lib: Library,
}

impl Drop for LibraryInner {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        // Release the factory while the module code is still mapped —
        // `release` reaches the module's vtable.
        drop(self.factory.take());
        if let Some(exit) = self.exit_hook {
            // SAFETY: `exit` was resolved from this module's exports;
            // `self.lib` is still mapped (it drops after this body).
            unsafe {
                let _ = exit();
            }
        }
    }
}

/// RAII guard for the load path between `module_entry` and
/// `LibraryInner`: owns the mapped `Library` plus the resolved exit
/// hook so a post-entry failure (missing `GetPluginFactory`, null
/// factory, failed class/param scan) still runs the module's exit
/// hook *before* the unmap — the entry/exit pairing the platform
/// module contract requires. `disarm` transfers both into
/// `LibraryInner`, which carries the same obligation from then on.
struct LoadGuard {
    /// `Option` so `disarm` can move the handle out — a `Drop` type
    /// cannot move fields out of itself.
    lib: Option<Library>,
    /// Resolved eagerly by [`LoadGuard::armed`] — pure symbol lookup,
    /// no module code runs.
    exit_hook: Option<unsafe extern "system" fn() -> bool>,
}

impl LoadGuard {
    /// Wraps `lib` once `module_entry` has succeeded — from here every
    /// early `?`-return is covered by the paired exit hook.
    fn armed(lib: Library) -> Self {
        let exit_hook = module_exit(&lib);
        Self {
            lib: Some(lib),
            exit_hook,
        }
    }

    /// The mapped module, for symbol resolution.
    fn lib(&self) -> &Library {
        self.lib
            .as_ref()
            .expect("LoadGuard holds the library until disarm")
    }

    /// Disarms the guard, yielding the owned parts for `LibraryInner`.
    fn disarm(mut self) -> (Library, Option<unsafe extern "system" fn() -> bool>) {
        (
            self.lib
                .take()
                .expect("LoadGuard holds the library until disarm"),
            self.exit_hook.take(),
        )
    }
}

impl Drop for LoadGuard {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        if let Some(exit) = self.exit_hook {
            // SAFETY: `exit` was resolved from this module's exports;
            // `self.lib` is still mapped (fields drop after this
            // body), so the hook runs before the unmap.
            unsafe {
                let _ = exit();
            }
        }
    }
}

/// A loaded VST3 module: the dlopen handle plus the load-time class
/// scan (interned once — see the module docs).
///
/// `descriptors()`/`factories()` are the public surface for the L1
/// runner; instances (`create()` → [`Plugin`]) keep the module mapped
/// through the shared `Arc`.
pub struct Vst3Library {
    inner: Arc<LibraryInner>,
    /// Cached, interned-once descriptors — `descriptors()` returns
    /// this slice verbatim.
    descriptors: Vec<PluginDescriptor>,
    /// Index-aligned instantiation CID for each descriptor.
    cids: Vec<TUID>,
    /// Index-aligned interned param table per descriptor — enumerated
    /// once at load ([`enumerate_params`]) so `factories()` neither
    /// re-instantiates a throwaway component/controller pair nor
    /// leaks a fresh table per call.
    params_tables: Vec<&'static [ParamInfo]>,
    /// Lowercase SHA-256 of the file bytes at the path this library was
    /// loaded from, measured after a successful load. `None` means the
    /// measurement was unavailable; it is not a registration declaration.
    artifact_sha256: Option<String>,
}

impl Vst3Library {
    /// Loads a VST3 module (`dlopen`/`LoadLibrary`), runs the optional
    /// platform entry hook, resolves `GetPluginFactory` and performs
    /// the class + param-table scan. Once the entry hook has run,
    /// `LoadGuard` pairs every failure return with the module's exit
    /// hook before the unmap.
    ///
    /// **RT contract:** non-RT only — dlopen, module init, factory
    /// scan.
    ///
    /// # Errors
    ///
    /// [`Vst3HostError::Library`] when the file cannot be loaded or a
    /// symbol is missing; [`Vst3HostError::ModuleInit`] when an
    /// exported entry hook declines; [`Vst3HostError::MissingEntryPoint`]
    /// when `GetPluginFactory` is absent;
    /// [`Vst3HostError::NullFactory`] when it returns null;
    /// [`Vst3HostError::Com`] when a scan-time COM call fails.
    #[expect(unsafe_code)]
    pub fn load(path: impl AsRef<Path>) -> Result<Self, Vst3HostError> {
        // SAFETY: `Library::new` maps an external shared object into
        // this process — loading arbitrary plugin code is the caller's
        // contract (the same boundary as the OFX adapter's
        // `load_library`).
        let lib = unsafe { Library::new(path.as_ref()) }.map_err(Vst3HostError::Library)?;
        module_entry(&lib)?;
        // `module_entry` succeeded — from here every early return must
        // run the paired exit hook before the module unmaps.
        // `LoadGuard` owns that contract until `disarm` hands both to
        // `LibraryInner`.
        let guard = LoadGuard::armed(lib);
        // SAFETY: `get` only resolves the symbol; the call below is
        // the module's declared entry point and returns an owned
        // `IPluginFactory` pointer (or null) whose ownership transfers
        // to the caller.
        let get_factory = unsafe {
            guard
                .lib()
                .get::<unsafe extern "system" fn() -> *mut IPluginFactory>(b"GetPluginFactory\0")
        }
        .map_err(|_| Vst3HostError::MissingEntryPoint("GetPluginFactory"))?;
        // SAFETY: see above — the returned pointer is owned or null.
        let factory =
            unsafe { ComPtr::from_raw(get_factory()) }.ok_or(Vst3HostError::NullFactory)?;
        let (descriptors, cids) = scan_classes(&factory)?;
        // Param tables are enumerated here, once per load, so
        // `factories()` only ever reads the cache.
        let params_tables = cids
            .iter()
            .map(|cid| enumerate_params(&factory, cid))
            .collect();
        let (lib, exit_hook) = guard.disarm();
        let inner = Arc::new(LibraryInner {
            factory: Some(factory),
            exit_hook,
            _lib: lib,
        });
        let artifact_sha256 = std::fs::read(path.as_ref())
            .ok()
            .map(|bytes| sha256_hex(&bytes));
        Ok(Self {
            inner,
            descriptors,
            cids,
            params_tables,
            artifact_sha256,
        })
    }

    /// The descriptors scanned at load time — only `"Audio Module
    /// Class"` entries, in declaration order — the cached, interned
    /// slice (identical on every call; no re-scan or per-call leak
    /// growth).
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
    pub fn factories(&self) -> Vec<Vst3PluginFactory> {
        self.descriptors
            .iter()
            .zip(self.cids.iter())
            .zip(self.params_tables.iter())
            .map(|((&descriptor, &cid), &params)| Vst3PluginFactory {
                descriptor,
                params,
                cid,
                library: Arc::clone(&self.inner),
                artifact_sha256: self.artifact_sha256.clone(),
            })
            .collect()
    }
}

/// The platform module-entry hook, when exported — `InitDll`
/// (Windows), `ModuleEntry` (Linux), `bundleEntry` (macOS). Absent
/// hooks are a defined no-op; a hook declining initialization fails
/// the load.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
fn module_entry(lib: &Library) -> Result<(), Vst3HostError> {
    // SAFETY: `get` resolves the symbol without running module code.
    let Ok(init) = (unsafe { lib.get::<unsafe extern "system" fn() -> bool>(b"InitDll\0") }) else {
        return Ok(());
    };
    // SAFETY: `InitDll` is the module's declared Windows entry hook.
    if unsafe { init() } {
        Ok(())
    } else {
        Err(Vst3HostError::ModuleInit)
    }
}

/// See the Windows `module_entry` — Linux's `ModuleEntry` takes the
/// module image pointer, which the fixture ignores; `null` is the
/// honest minimum (no bundle resources to hand over).
#[cfg(target_os = "linux")]
#[expect(unsafe_code)]
fn module_entry(lib: &Library) -> Result<(), Vst3HostError> {
    // SAFETY: `get` resolves the symbol without running module code.
    let Ok(entry) =
        (unsafe { lib.get::<unsafe extern "system" fn(*mut c_void) -> bool>(b"ModuleEntry\0") })
    else {
        return Ok(());
    };
    // SAFETY: `ModuleEntry` is the module's declared Linux entry hook.
    if unsafe { entry(ptr::null_mut()) } {
        Ok(())
    } else {
        Err(Vst3HostError::ModuleInit)
    }
}

/// See the Windows `module_entry` — macOS's `bundleEntry` takes the
/// bundle reference; `null` for the same reason as Linux's module
/// pointer.
#[cfg(target_os = "macos")]
#[expect(unsafe_code)]
fn module_entry(lib: &Library) -> Result<(), Vst3HostError> {
    // SAFETY: `get` resolves the symbol without running module code.
    let Ok(entry) =
        (unsafe { lib.get::<unsafe extern "system" fn(*mut c_void) -> bool>(b"bundleEntry\0") })
    else {
        return Ok(());
    };
    // SAFETY: `bundleEntry` is the module's declared macOS entry hook.
    if unsafe { entry(ptr::null_mut()) } {
        Ok(())
    } else {
        Err(Vst3HostError::ModuleInit)
    }
}

/// Other platforms export no module hooks in the VST3 spec's
/// per-platform matrix — a defined no-op.
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn module_entry(_lib: &Library) -> Result<(), Vst3HostError> {
    Ok(())
}

/// The platform module-exit hook, when exported — stored for
/// `LibraryInner::drop`. Absent → `None`.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
fn module_exit(lib: &Library) -> Option<unsafe extern "system" fn() -> bool> {
    // SAFETY: `get` resolves the symbol without running module code.
    unsafe { lib.get::<unsafe extern "system" fn() -> bool>(b"ExitDll\0") }
        .ok()
        .map(|symbol| *symbol)
}

/// See the Windows `module_exit` — Linux's `ModuleExit` hook.
#[cfg(target_os = "linux")]
#[expect(unsafe_code)]
fn module_exit(lib: &Library) -> Option<unsafe extern "system" fn() -> bool> {
    // SAFETY: `get` resolves the symbol without running module code.
    unsafe { lib.get::<unsafe extern "system" fn() -> bool>(b"ModuleExit\0") }
        .ok()
        .map(|symbol| *symbol)
}

/// See the Windows `module_exit` — macOS's `bundleExit` hook.
#[cfg(target_os = "macos")]
#[expect(unsafe_code)]
fn module_exit(lib: &Library) -> Option<unsafe extern "system" fn() -> bool> {
    // SAFETY: `get` resolves the symbol without running module code.
    unsafe { lib.get::<unsafe extern "system" fn() -> bool>(b"bundleExit\0") }
        .ok()
        .map(|symbol| *symbol)
}

/// Other platforms export no module hooks — always `None`.
#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn module_exit(_lib: &Library) -> Option<unsafe extern "system" fn() -> bool> {
    None
}

/// The load-time class scan: `countClasses` × the best available
/// `getClassInfo*` (`getClassInfoUnicode` > `getClassInfo2` >
/// `getClassInfo`), filtered to `"Audio Module Class"`.
///
/// A non-`kResultOk` info call is a hard `Err(Com)` — a class that
/// cannot be described is a broken scan, not a skippable detail.
///
/// # Errors
///
/// [`Vst3HostError::Com`] on a failed `getClassInfo*` call.
#[expect(unsafe_code)]
fn scan_classes(
    factory: &ComPtr<IPluginFactory>,
) -> Result<(Vec<PluginDescriptor>, Vec<TUID>), Vst3HostError> {
    // `cast` is a `queryInterface` — `IPluginFactory3` subsumes
    // `IPluginFactory2`/`IPluginFactory` in the bindings' inheritance
    // chain.
    let factory3 = factory.cast::<IPluginFactory3>();
    let factory2 = factory.cast::<IPluginFactory2>();
    // SAFETY: `factory` is a live `IPluginFactory`; `countClasses` is
    // total.
    // `count` is plugin-reported — clamp before it can bound the scan
    // loop (and the per-class intern/instantiate cost).
    let count = unsafe { factory.countClasses() }.clamp(0, MAX_SCAN_CLASSES);
    let mut descriptors = Vec::new();
    let mut cids = Vec::new();
    for index in 0..count {
        let info = if let Some(factory3) = &factory3 {
            let mut info = PClassInfoW {
                cid: [0; 16],
                cardinality: 0,
                category: [0; 32],
                name: [0; 64],
                classFlags: 0,
                subCategories: [0; 128],
                vendor: [0; 64],
                version: [0; 64],
                sdkVersion: [0; 64],
            };
            // SAFETY: `info` is a valid `PClassInfoW` out-param.
            let result = unsafe { factory3.getClassInfoUnicode(index, &raw mut info) };
            if result != kResultOk {
                return Err(Vst3HostError::Com(result));
            }
            ClassInfo::from_w(&info)
        } else if let Some(factory2) = &factory2 {
            let mut info = PClassInfo2 {
                cid: [0; 16],
                cardinality: 0,
                category: [0; 32],
                name: [0; 64],
                classFlags: 0,
                subCategories: [0; 128],
                vendor: [0; 64],
                version: [0; 64],
                sdkVersion: [0; 64],
            };
            // SAFETY: `info` is a valid `PClassInfo2` out-param.
            let result = unsafe { factory2.getClassInfo2(index, &raw mut info) };
            if result != kResultOk {
                return Err(Vst3HostError::Com(result));
            }
            ClassInfo::from_v2(&info)
        } else {
            let mut info = PClassInfo {
                cid: [0; 16],
                cardinality: 0,
                category: [0; 32],
                name: [0; 64],
            };
            // SAFETY: `info` is a valid `PClassInfo` out-param.
            let result = unsafe { factory.getClassInfo(index, &raw mut info) };
            if result != kResultOk {
                return Err(Vst3HostError::Com(result));
            }
            ClassInfo::from_v1(&info)
        };
        if info.category != AUDIO_MODULE_CATEGORY {
            continue;
        }
        descriptors.push(info.descriptor());
        cids.push(info.cid);
    }
    Ok((descriptors, cids))
}

/// `createInstance` + `queryInterface` combined: instantiates `cid`
/// asking directly for interface `I`, wrapped as an owned `ComPtr`.
/// `None` on a non-`kResultOk` result or a null return.
#[expect(unsafe_code)]
fn create_instance<I: Interface>(
    factory: &ComPtr<IPluginFactory>,
    cid: &TUID,
) -> Option<ComPtr<I>> {
    let iid = I::IID;
    let mut obj: *mut c_void = ptr::null_mut();
    // SAFETY: `factory` is a live `IPluginFactory`; `cid`/`iid` point
    // to live 16-byte ids for the call; `obj` is a valid out-param.
    let result = unsafe { factory.createInstance(cid.as_ptr(), iid.as_ptr().cast(), &raw mut obj) };
    if result != kResultOk {
        return None;
    }
    // SAFETY: on `kResultOk` the contract transfers a valid `I`
    // interface pointer (or null → `None`) into `obj`.
    unsafe { ComPtr::from_raw(obj.cast::<I>()) }
}

/// Enumerates the class's params into an interned neutral
/// [`ParamInfo`] table.
///
/// Params discovery needs live objects (the distributed controller
/// owns the table), so a throwaway component + controller pair is
/// instantiated — bounded once per descriptor at [`Vst3Library::load`]
/// and released immediately (`controller.terminate` + `ComPtr` drops).
/// A class reporting its own CID is a single-component plugin: the
/// component *is* the controller, so `cast` resolves the interface on
/// the same object (`createInstance` would fabricate a disconnected
/// clone). A class that cannot instantiate gets an honest empty
/// table; the real failure surfaces at [`Plugin::init`] instead of
/// being fabricated here.
///
/// `min`/`max`/`default` are mapped through `normalizedParamToPlain`
/// so the plain domain is honest for any normalization law; `unit`
/// comes from `ParameterInfo.units`.
#[expect(unsafe_code)]
fn enumerate_params(
    factory: &ComPtr<IPluginFactory>,
    component_cid: &TUID,
) -> &'static [ParamInfo] {
    // SAFETY: `factory` is a live `IPluginFactory`; every returned
    // pointer is an owned COM reference wrapped in `ComPtr`, and all
    // out-params are valid for their calls.
    unsafe {
        let Some(component) = create_instance::<IComponent>(factory, component_cid) else {
            return &[];
        };
        let mut controller_cid: TUID = [0; 16];
        if component.getControllerClassId(&raw mut controller_cid) != kResultOk {
            return &[];
        }
        let Some(controller) = (if controller_cid == *component_cid {
            // Single-component plugin — the component reports its own
            // CID, so `IEditController` lives on the same object.
            component.cast::<IEditController>()
        } else {
            create_instance::<IEditController>(factory, &controller_cid)
        }) else {
            return &[];
        };
        // A minimal host context — the VST3 contract initializes the
        // controller before its param surface is driven. For a
        // single-component plugin this is the shared object's one
        // `initialize` (the component's own is never called here).
        let host = ComWrapper::new(BridgeHostApplication);
        let Some(context) = host.as_com_ref::<FUnknown>() else {
            return &[];
        };
        if controller.initialize(context.as_ptr()) != kResultOk {
            return &[];
        }
        // `count` is plugin-reported — clamp before it sizes the
        // reservation or the `getParameterInfo` scan loop.
        let count = controller.getParameterCount().clamp(0, MAX_SCAN_PARAMS);
        let mut infos = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
        for index in 0..count {
            let Some(info) = parameter_info(&controller, index) else {
                // Deliberate skip: a param the controller cannot
                // describe is unrepresentable — the honest answer is
                // the describable subset, not a fabricated entry or
                // a failed table.
                continue;
            };
            infos.push(ParamInfo {
                id: ParamId(info.id),
                name: intern_str(&wstring_to_string(&info.title)),
                unit: intern_str(&wstring_to_string(&info.units)),
                min_value: controller.normalizedParamToPlain(info.id, 0.0),
                max_value: controller.normalizedParamToPlain(info.id, 1.0),
                default_value: controller
                    .normalizedParamToPlain(info.id, info.defaultNormalizedValue),
                flags: map_param_flags(info.flags, info.stepCount),
            });
        }
        let _ = controller.terminate();
        infos.leak()
    }
}

#[expect(unsafe_code)]
fn parameter_info(controller: &ComPtr<IEditController>, index: i32) -> Option<ParameterInfo> {
    let mut info = ParameterInfo {
        id: 0,
        title: [0; 128],
        shortTitle: [0; 128],
        units: [0; 128],
        stepCount: 0,
        defaultNormalizedValue: 0.0,
        unitId: 0,
        flags: 0,
    };
    // SAFETY: the initialized controller is live and info is a writable out-param.
    (unsafe { controller.getParameterInfo(index, &raw mut info) } == kResultOk).then_some(info)
}

#[expect(unsafe_code)]
fn scan_parameter_rows(
    controller: &ComPtr<IEditController>,
) -> Result<Vec<ParamInfoOwned>, HostError> {
    // SAFETY: the initialized controller is live throughout this non-RT call.
    let count = unsafe { controller.getParameterCount() };
    if !(0..=MAX_SCAN_PARAMS).contains(&count) {
        return Err(HostError::PluginFailed);
    }
    let mut rows = Vec::new();
    for index in 0..count {
        let info = parameter_info(controller, index).ok_or(HostError::PluginFailed)?;
        if info.stepCount < 0 || !(0.0..=1.0).contains(&info.defaultNormalizedValue) {
            return Err(HostError::PluginFailed);
        }
        // SAFETY: the id comes from this controller and the input is normalized.
        let plain = |value| unsafe { controller.normalizedParamToPlain(info.id, value) };
        let row = ParamInfoOwned {
            id: ParamId(info.id),
            name: wstring_to_string(&info.title),
            unit: wstring_to_string(&info.units),
            min_value: plain(0.0),
            max_value: plain(1.0),
            default_value: plain(info.defaultNormalizedValue),
            flags: map_param_flags(info.flags, info.stepCount),
            quantization: map_param_quantization(info.flags, info.stepCount),
        };
        if !(row.min_value..=row.max_value).contains(&row.default_value) {
            return Err(HostError::PluginFailed);
        }
        rows.push(row);
    }
    ruviform_plugin_core::validate_parameter_table(&rows).map_err(|_| HostError::PluginFailed)?;
    Ok(rows)
}

/// `ParameterInfo.flags` + `stepCount` → neutral [`ParamFlags`].
/// VST3-only refinements (`kIsWrapAround`, `kIsProgramChange`) have no
/// neutral counterpart and are dropped — the v1 defined boundary.
fn map_param_flags(flags: i32, step_count: i32) -> ParamFlags {
    let mut mapped = ParamFlags::NONE;
    if flags & ParameterFlags_::kCanAutomate != 0 {
        mapped = mapped.union(ParamFlags::AUTOMATABLE);
    }
    if flags & ParameterFlags_::kIsReadOnly != 0 {
        mapped = mapped.union(ParamFlags::READONLY);
    }
    if flags & ParameterFlags_::kIsHidden != 0 {
        mapped = mapped.union(ParamFlags::HIDDEN);
    }
    if flags & ParameterFlags_::kIsBypass != 0 {
        mapped = mapped.union(ParamFlags::BYPASS);
    }
    if step_count > 0 || flags & ParameterFlags_::kIsList != 0 {
        mapped = mapped.union(ParamFlags::STEPPED);
    }
    mapped
}

/// `ParameterInfo.flags` + `stepCount` → reported
/// [`ParamQuantization`] (design D4, Issue #318).
///
/// VST3 `stepCount` counts *intervals*: a toggle reports `1` (two
/// values) and a range of `max - min` integer steps reports that
/// count, so the level count `ParamQuantization::Stepped` expects is
/// `stepCount + 1`. `kIsList` names an enumeration of choices and maps
/// to [`ParamQuantization::Enumerated`] — its legal-value payload is
/// not part of `ParameterInfo`, so the kind is reported without
/// values (materialize stays an honest defined skip). `stepCount == 0`
/// without `kIsList` is the ABI's explicit continuous answer;
/// `stepCount < 0` is a malformed report kept as `None` rather than
/// repaired (the owned-row path already rejects it as
/// [`HostError::PluginFailed`]).
fn map_param_quantization(flags: i32, step_count: i32) -> Option<ParamQuantization> {
    if flags & ParameterFlags_::kIsList != 0 {
        return Some(ParamQuantization::Enumerated);
    }
    if step_count > 0 {
        // `step_count` is a positive `i32`; the `u32` conversion and
        // the `+ 1` level count both stay in range (`i32::MAX + 1`
        // still fits `u32`), and `stepped` accepts every count >= 2.
        return ParamQuantization::stepped(
            u32::try_from(step_count)
                .unwrap_or(u32::MAX)
                .saturating_add(1),
        );
    }
    if step_count == 0 {
        return Some(ParamQuantization::Continuous);
    }
    None
}

// ---------------------------------------------------------------------------
// Adapter provenance
// ---------------------------------------------------------------------------

/// Standard-neutral ABI identity this adapter reports through load provenance.
pub const ADAPTER_ABI: &str = "vst3";

/// Adapter implementation revision reported through the rf#1071 provenance
/// query. rf#1071 defines this as this adapter crate's `CARGO_PKG_VERSION`,
/// not the caller's git checkout revision.
pub const ADAPTER_REVISION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// Factory
// ---------------------------------------------------------------------------

/// Bridge [`PluginFactory`] for one scanned class — carries the cached
/// descriptor and interned param table from load/factory time.
///
/// **RT contract:** non-RT only — registration and instantiation.
pub struct Vst3PluginFactory {
    descriptor: PluginDescriptor,
    params: &'static [ParamInfo],
    cid: TUID,
    /// Shared module handle — the instance created from this factory
    /// can never outlive its mapped code.
    library: Arc<LibraryInner>,
    /// Artifact digest measured by this adapter at load time.
    artifact_sha256: Option<String>,
}

impl PluginFactory for Vst3PluginFactory {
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
        erase(Vst3Plugin::dormant(
            self.descriptor,
            self.params,
            self.cid,
            Arc::clone(&self.library),
        ))
    }

    /// The out-of-process runner's two-face split — the control face
    /// (`Send`, UI/command thread) and the audio face (`!Send`, RT
    /// command thread) over one [`Vst3Shared`] cell set, so a wedged
    /// editor hook cannot starve `process_host` (rf#1316). Both faces
    /// come from the same [`dormant_faces`] construction `create`
    /// funnels through, so descriptor- and behavior-equivalence with
    /// [`PluginFactory::create`] holds by construction.
    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        let (control, audio) = dormant_faces(
            self.descriptor,
            self.params,
            self.cid,
            Arc::clone(&self.library),
        );
        Some(PluginInstanceFaces {
            control: Box::new(control),
            audio: Box::new(audio),
        })
    }

    // `create_sendable` keeps its `None` default — the plugin holds
    // raw channel pointers (`!Send`), so a `Send` erased plugin
    // cannot be honestly produced.
}

// ---------------------------------------------------------------------------
// Instance
// ---------------------------------------------------------------------------

/// The instance lifecycle — mirrors the fixture's `Initialized →
/// Activating → Activated → Processing` chain (`Activating` is the
/// `setActive(1)`-done/audio-handoff-pending window the two-domain
/// split exposes); `Drop` walks it back down (the ordering is pinned by
/// the component's strict transitions).
///
/// The discriminants double as the `Vst3Shared` `AtomicU8` payload:
/// the control and audio faces advance the same state machine from
/// different threads (rf#1316), so the phase cannot live on either
/// face's `&mut` — it is stored lock-free and read back through
/// [`Phase::from_u8`]. Declaration order still drives `Ord`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
enum Phase {
    /// `create()` — dormant; no COM objects yet.
    Dormant = 0,
    /// `init` — component+controller instantiated and `initialize`d.
    Initialized = 1,
    /// `prepare_control` accepted `setActive(1)` but `prepare_audio`
    /// has not yet taken the prepared resources — the component is *live and
    /// activated* even though the runner's lifecycle mirror still reads
    /// `Initialized`. `Drop` must still descend `setActive(0)` from
    /// here or an instance torn down mid-`Activate` leaks the active
    /// component (rf#1316 round 2).
    Activating = 2,
    /// `prepare` — owner setup, activation and audio handoff complete.
    Activated = 3,
    /// `start_processing` — `setProcessing(true)` accepted.
    Processing = 4,
}

impl Phase {
    /// The `AtomicU8` payload for this phase.
    fn to_u8(self) -> u8 {
        self as u8
    }

    /// Reads a stored phase back. Only `0..=4` is ever written; an
    /// out-of-range value (impossible through the faces) decodes to
    /// `Dormant` — the most restrictive phase, which refuses every
    /// verb rather than admitting a wrong-state `process`.
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Initialized,
            2 => Self::Activating,
            3 => Self::Activated,
            4 => Self::Processing,
            _ => Self::Dormant,
        }
    }
}

/// VST3 speaker bits that have a verified neutral speaker-position
/// meaning. Arrangements containing any other bit decline projection.
const ARRANGEMENT_POSITIONS: [(SpeakerArrangement, SpeakerMask); 8] = [
    (kSpeakerL, SpeakerMask::FRONT_LEFT),
    (kSpeakerR, SpeakerMask::FRONT_RIGHT),
    (kSpeakerC, SpeakerMask::FRONT_CENTER),
    (kSpeakerLfe, SpeakerMask::LOW_FREQUENCY),
    (kSpeakerLs, SpeakerMask::BACK_LEFT),
    (kSpeakerRs, SpeakerMask::BACK_RIGHT),
    (kSpeakerSl, SpeakerMask::SIDE_LEFT),
    (kSpeakerSr, SpeakerMask::SIDE_RIGHT),
];

/// Projects a VST3 speaker arrangement onto the neutral layout
/// vocabulary. Exact named arrangements map to their named neutral
/// layouts; other arrangements are admitted only when every speaker
/// bit has a verified neutral position. Ambisonic/count-only/
/// reserved-bit topologies return `None` rather than a guessed layout.
fn layout_from_speaker_arrangement(
    arrangement: SpeakerArrangement,
    channels: u32,
) -> Option<ChannelLayout> {
    if arrangement.count_ones() != channels {
        return None;
    }
    if arrangement == SpeakerArr::kMono {
        return Some(ChannelLayout::Mono);
    }
    if arrangement == SpeakerArr::kStereo {
        return Some(ChannelLayout::Stereo);
    }
    if arrangement == SpeakerArr::k40Music {
        return Some(ChannelLayout::Quad);
    }
    if arrangement == SpeakerArr::k51 {
        return Some(ChannelLayout::FivePointOne);
    }
    if arrangement == SpeakerArr::k71Music {
        return Some(ChannelLayout::SevenPointOne);
    }

    let mut remaining = arrangement;
    let mut mask = SpeakerMask::empty();
    for (speaker, position) in ARRANGEMENT_POSITIONS {
        if remaining & speaker != 0 {
            mask = mask.union(position);
            remaining &= !speaker;
        }
    }
    if remaining != 0 {
        return None;
    }
    ChannelLayout::custom(mask).ok()
}

/// Queries the component/processor's complete audio bus table while
/// the objects are live and initialized but still outside the RT path.
/// Input buses precede output buses, each in ascending ABI index order.
/// Every inconsistency — negative or excessive counts, failed queries,
/// direction/media/type mismatches, channel-count/arrangement mismatch,
/// unknown bus types, or an arrangement the neutral layout cannot
/// honestly carry — discards the partial table and returns `None`.
#[expect(unsafe_code)]
fn enumerate_bus_table(
    component: &ComPtr<IComponent>,
    processor: &ComPtr<IAudioProcessor>,
) -> Option<Vec<BusDescriptor>> {
    let mut buses = Vec::new();
    for (dir, direction) in [
        (
            sdk_enum_i32(BusDirections_::kInput),
            NeutralBusDirection::Input,
        ),
        (
            sdk_enum_i32(BusDirections_::kOutput),
            NeutralBusDirection::Output,
        ),
    ] {
        // SAFETY: `component`/`processor` are live objects; `info` and
        // `arrangement` are valid out-params for each call.
        unsafe {
            let count = component.getBusCount(sdk_enum_i32(MediaTypes_::kAudio), dir);
            if !(0..=MAX_ENUMERATED_AUDIO_BUSES).contains(&count) {
                return None;
            }
            for index in 0..count {
                let mut info = BusInfo {
                    mediaType: 0,
                    direction: 0,
                    channelCount: 0,
                    name: [0; 128],
                    busType: 0,
                    flags: 0,
                };
                if component.getBusInfo(
                    sdk_enum_i32(MediaTypes_::kAudio),
                    dir,
                    index,
                    &raw mut info,
                ) != kResultOk
                {
                    return None;
                }
                if info.mediaType != sdk_enum_i32(MediaTypes_::kAudio)
                    || info.direction != dir
                    || info.channelCount <= 0
                {
                    return None;
                }
                let Ok(channels) = u32::try_from(info.channelCount) else {
                    return None;
                };
                let mut arrangement: SpeakerArrangement = 0;
                if processor.getBusArrangement(dir, index, &raw mut arrangement) != kResultOk {
                    return None;
                }
                let layout = layout_from_speaker_arrangement(arrangement, channels)?;
                let role = if info.busType == sdk_enum_i32(BusTypes_::kMain) {
                    BusRole::Main
                } else if info.busType == sdk_enum_i32(BusTypes_::kAux) {
                    BusRole::Aux
                } else {
                    return None;
                };
                buses.push(BusDescriptor {
                    direction,
                    layout,
                    name: "",
                    role,
                    enabled: true,
                });
            }
        }
    }
    Some(buses)
}

/// Bridge [`Plugin`] over the dormant COM objects — `create()` only
/// wires identity; the `createInstance` + `initialize` chain runs in
/// `init` per the lifecycle table in the module docs.
/// The live COM objects `init` publishes — the only instance state
/// both faces reach. Held behind [`Vst3Shared::objects`] so `init`
/// (control face) writes them once and every later reader clones the
/// `ComPtr`s it needs (an `add_ref`, cheap and thread-safe) instead of
/// sharing a `&mut`. The audio face never touches this cell on the RT
/// path — it takes only the prepared handoff at `prepare_audio`.
struct Vst3Objects {
    /// Immutable preparation results, taken at most once by the audio face.
    prepared: Option<PreparedActivation>,
    /// `IComponent` — `None` until `init`.
    component: Option<ComPtr<IComponent>>,
    /// `IAudioProcessor` on the same object — `None` until `init`.
    processor: Option<ComPtr<IAudioProcessor>>,
    /// `IEditController` — `None` until `init`. May be a second
    /// interface on the component object (single-component plugin —
    /// see `single_component`).
    controller: Option<ComPtr<IEditController>>,
    /// The component reports its own CID from `getControllerClassId`
    /// — component and controller are one object: `controller` was
    /// `cast`, not `createInstance`d, `initialize` ran once, and
    /// teardown terminates the shared object once.
    single_component: bool,
    /// Bridge-owned host objects — kept alive for the instance's life
    /// (a plugin may retain the `initialize` context / handler).
    host_app: Option<ComPtr<IHostApplication>>,
    handler: Option<ComPtr<IComponentHandler>>,
    /// The component↔controller connection pair, when both objects
    /// expose `IConnectionPoint` (distributed plugins only). Held so
    /// teardown can `disconnect` before `terminate` — the VST3
    /// contract wants the link released while both objects are still
    /// live.
    component_cp: Option<ComPtr<IConnectionPoint>>,
    controller_cp: Option<ComPtr<IConnectionPoint>>,
    /// The controller's `IMidiMapping` interface — queried at `init`
    /// (non-RT) and kept so `prepare` can snapshot the assignment
    /// table. `None` when the plugin declares no mapping surface.
    midi_mapping: Option<ComPtr<IMidiMapping>>,
}

/// Owner-only negotiation yields this complete, configuration-bound handoff.
/// Only the processor interface crosses to the audio face.
struct PreparedActivation {
    config: ProcessConfig,
    processor: ComPtr<IAudioProcessor>,
    in_channels: usize,
    out_channels: usize,
    routing: Vec<ParamId>,
    midi_map: Option<MidiAssignmentTable>,
}

/// The cells both faces genuinely share — the cross-domain state the
/// rf#1316 split requires. Every field is `Send + Sync` so the `Arc`
/// crosses to the control face's UI thread: COM pointers are `Send +
/// Sync` (the vst3 interfaces are, and COM calls take `&self`), the
/// phase is a lock-free `AtomicU8` read every `process` block, and
/// the routing table is a `Mutex` locked only at the two non-RT
/// endpoints (`enumerate_parameters`, `prepare_control`).
struct Vst3Shared {
    facts: Arc<ActivationFacts>,
    /// Monotone within an activation. An observation can veto, never
    /// replace, the declaration sampled on the owner at Setup Done.
    tail_conflict: AtomicBool,
    /// Live COM objects published by `init` — cloned out per use.
    objects: Mutex<Vst3Objects>,
    /// The `Dormant → Initialized → Activated → Processing` state
    /// machine as a [`Phase`] discriminant.
    phase: AtomicU8,
    /// Param ids the controller's scan resolved — written by
    /// `enumerate_parameters` and frozen at owner negotiation for
    /// the audio half to size its per-param queues.
    routing_param_ids: Mutex<Vec<ParamId>>,
    /// Shared module ownership — declared last so the `Arc` releases
    /// after the COM pointers in `objects` (drop order keeps the
    /// module mapped through the final `release`).
    library: Arc<LibraryInner>,
}

impl Vst3Shared {
    /// A dormant shared cell set: identity-independent, phase
    /// `Dormant`, routing seeded from the declared params, module
    /// handle retained.
    fn new(params: &'static [ParamInfo], library: Arc<LibraryInner>) -> Self {
        Self {
            facts: Arc::default(),
            tail_conflict: AtomicBool::new(false),
            objects: Mutex::new(Vst3Objects {
                prepared: None,
                component: None,
                processor: None,
                controller: None,
                single_component: false,
                host_app: None,
                handler: None,
                component_cp: None,
                controller_cp: None,
                midi_mapping: None,
            }),
            phase: AtomicU8::new(Phase::Dormant.to_u8()),
            routing_param_ids: Mutex::new(params.iter().map(|info| info.id).collect()),
            library,
        }
    }

    /// The live-objects guard — poison-tolerant like the rest of the
    /// bridge's shared cells (a panicking holder must not wedge the
    /// surviving face).
    fn objects(&self) -> MutexGuard<'_, Vst3Objects> {
        self.objects
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The current lifecycle phase — a lock-free read safe on the RT
    /// path.
    fn phase(&self) -> Phase {
        Phase::from_u8(self.phase.load(Ordering::SeqCst))
    }

    /// Advances the lifecycle phase — written only at the serialized
    /// lifecycle transitions, never on the RT path.
    fn set_phase(&self, phase: Phase) {
        self.phase.store(phase.to_u8(), Ordering::SeqCst);
    }

    /// The resolved routing param ids — cloned out so callers never
    /// hold the guard across a COM call.
    fn routing_param_ids(&self) -> Vec<ParamId> {
        self.routing_param_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Replaces the resolved routing param ids after a controller
    /// scan (control face, non-RT).
    fn set_routing_param_ids(&self, ids: Vec<ParamId>) {
        *self
            .routing_param_ids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = ids;
    }
}

/// Builds the dormant control/audio face pair over one shared cell
/// set — the single construction path `create`/`create_faces` and
/// the test-facing [`Vst3Plugin::dormant`] all funnel through.
fn dormant_faces(
    descriptor: PluginDescriptor,
    params: &'static [ParamInfo],
    cid: TUID,
    library: Arc<LibraryInner>,
) -> (Vst3ControlPlugin, Vst3AudioPlugin) {
    let shared = Arc::new(Vst3Shared::new(params, library));
    let control = Vst3ControlPlugin {
        owner: None,
        shared: Arc::clone(&shared),
        descriptor,
        params,
        cid,
        bus_cache: None,
        view: None,
        plug_frame: None,
        gui_request_sink: Arc::new(Mutex::new(None)),
        gui_parent: None,
        gui_attached: false,
        gui_seq: 0,
        dirty_notices: Arc::new(Mutex::new(DirtyNoticeQueue::new())),
        param_notices: Arc::new(Mutex::new(ParamNoticeQueue::new())),
    };
    let audio = Vst3AudioPlugin {
        shared,
        setup_tail: None,
        processor: None,
        max_frames: 0,
        sample_rate: 0,
        in_channels: 0,
        out_channels: 0,
        input_scratch: Vec::new(),
        output_scrap: Vec::new(),
        input_ptrs: Vec::new(),
        output_ptrs: Vec::new(),
        event_queues: Vec::new(),
        param_changes: None,
        event_list: None,
        input_events: None,
        output_queues: Vec::new(),
        output_param_changes: None,
        output_event_list: None,
        output_events: None,
        midi_map: None,
        pending_reports: Vec::new(),
        report_event_scratch: Vec::new(),
        report_order_scratch: Vec::new(),
        report_stats: MidiBridgeStats::new(),
        output_refused: 0,
        midi_stats: MidiBridgeStats::new(),
    };
    (control, audio)
}

/// The control/editor face — every non-audio verb. `Send`: it lives
/// on the runner's UI thread (Windows) or command thread (elsewhere),
/// so every field is `Send`. The COM pointers reach it through
/// [`Vst3Shared::objects`]; the `Rc<RefCell>` notice/sink cells became
/// `Arc<Mutex>` because the plugin's handler/frame callbacks can run
/// on the plugin's own thread (rf#1316).
struct Vst3ControlPlugin {
    /// Bound when initialization succeeds, not when the factory is scanned.
    owner: Option<std::thread::ThreadId>,
    /// Cells shared with the audio face.
    shared: Arc<Vst3Shared>,
    descriptor: PluginDescriptor,
    params: &'static [ParamInfo],
    /// Instantiation CID for the audio-module class.
    cid: TUID,
    /// Faithful bus topology projected once at successful `init` —
    /// `None` when any part of the ABI query/projection is unavailable.
    bus_cache: Option<Vec<BusDescriptor>>,
    /// The open editor view (`IPlugView`) — `None` until `open_gui`.
    /// Must be `removed()` + released before `controller` can
    /// `terminate` (the VST3 view-lifetime rule enforced by
    /// [`Vst3ControlPlugin::close_view`] and `Drop`).
    view: Option<ComPtr<IPlugView>>,
    /// The bridge-owned `IPlugFrame` handed to `setFrame` — kept for
    /// the view's open lifetime and released with it.
    plug_frame: Option<ComPtr<IPlugFrame>>,
    /// The plugin→host GUI-request route the session installed —
    /// shared with `BridgePlugFrame` so `resizeView` reaches the
    /// arbiter (Issue #873). `None` keeps `resizeView` at the
    /// defined `kResultFalse` refusal.
    gui_request_sink: Arc<Mutex<Option<Box<GuiRequestSink>>>>,
    /// The redeemed parent lease the open view last attached to —
    /// `set_gui_parent`/`set_gui_visibility` re-`attach` after a
    /// `removed()` need it. The platform is always
    /// [`EDITOR_PLATFORM_TYPE`] (the only surface `open_gui`/
    /// `set_gui_parent` ever attach under), re-derived at each
    /// re-attach rather than stored — `FIDString` is a `*const c_char`
    /// and would make this `Send` face `!Send` (rf#1316).
    gui_parent: Option<ParentLease>,
    /// `true` while the open view is `attached` — `false` after a
    /// hide/`removed` that left the view open but detached, so
    /// `close_view` never double-`removed`s.
    gui_attached: bool,
    /// Mint counter for [`GuiHandle`] values — instance-local,
    /// monotonically increasing.
    gui_seq: u32,
    /// Pending plugin→host dirty notifications — shared with the
    /// instance's `BridgeComponentHandler`, whose
    /// `performEdit`/`setDirty`/`restartComponent` enqueue from the
    /// plugin's calls (Issue #891). `drain_dirty_notices` moves the
    /// notices out.
    dirty_notices: Arc<Mutex<DirtyNoticeQueue>>,
    /// Pending plugin→host param reports — shared with the same
    /// handler, whose `performEdit`/`beginEdit`/`endEdit`/
    /// `restartComponent` enqueue from the plugin's calls (Issue
    /// #912). `drain_param_notices` moves the notices out.
    param_notices: Arc<Mutex<ParamNoticeQueue>>,
}

/// The audio face — `process_host` plus the processor-side lifecycle
/// and the plugin→host report drain. Not `Send`: it owns the
/// `*mut f32` channel-pointer scratch and never leaves the runner's
/// command thread, so no cross-thread move is required and the raw
/// pointers keep their native affinity.
struct Vst3AudioPlugin {
    /// Non-RT copy of the setup value, never used to synthesize block results.
    setup_tail: Option<TailFact>,
    /// `IAudioProcessor` clone consumed at `prepare_audio` — the RT path
    /// uses this local `ComPtr`, never the shared `objects` cell, so
    /// `process` performs no lock and cannot be stalled by a control
    /// verb (rf#1316).
    processor: Option<ComPtr<IAudioProcessor>>,
    /// Negotiated max block + rate from `setupProcessing`.
    max_frames: usize,
    sample_rate: u32,
    /// Negotiated bus channel counts (`prepare`-time `getBusInfo`).
    in_channels: usize,
    out_channels: usize,
    /// Bridge-owned input bounce: `in_channels × max_frames` — VST3
    /// channel pointers are `*mut`, so immutable host input cannot
    /// alias; unconnected channels deliver silence.
    input_scratch: Vec<Vec<f32>>,
    /// Owned output scrap for channels the host did not wire.
    output_scrap: Vec<Vec<f32>>,
    /// Channel-pointer arrays handed to `AudioBusBuffers` —
    /// preallocated at `prepare`, repointed per block.
    input_ptrs: Vec<*mut f32>,
    output_ptrs: Vec<*mut f32>,
    /// One queue wrapper per declared param — the host fill side of
    /// `param_changes`; `process` only clears/pushes inside capacity.
    event_queues: Vec<ComWrapper<BridgeParamQueue>>,
    /// The `IParameterChanges` object handed to `process` — built once
    /// in `prepare`, holds the queue `ComPtr`s.
    param_changes: Option<ComPtr<IParameterChanges>>,
    /// The `IEventList` object handed to `process` as
    /// `ProcessData.inputEvents` — the wrapper the bridge fills per
    /// block from canonical `EventKind::Midi` events (Issue #253).
    event_list: Option<ComWrapper<BridgeEventList>>,
    /// The `IEventList` COM pointer kept for `ProcessData` — built
    /// once in `prepare` beside `event_list`.
    input_events: Option<ComPtr<IEventList>>,
    /// Writable queue set for `ProcessData.outputParameterChanges` —
    /// the plugin→host parameter-reporting direction (Issue #253).
    /// Collected into `pending_reports` after each `process`.
    output_queues: Vec<ComWrapper<BridgeParamQueue>>,
    /// The `IParameterChanges` object handed to `process` as
    /// `outputParameterChanges`.
    output_param_changes: Option<ComPtr<IParameterChanges>>,
    /// The `IEventList` wrapper handed to `process` as
    /// `outputEvents` — the plugin appends channel-voice MIDI here.
    output_event_list: Option<ComWrapper<BridgeEventList>>,
    /// The `IEventList` COM pointer kept for `ProcessData`.
    output_events: Option<ComPtr<IEventList>>,
    /// `IMidiMapping` snapshot captured at `prepare` — the RT path
    /// performs table lookups only, never plugin COM calls (the JUCE
    /// `StoredMidiMapping` precedent).
    midi_map: Option<MidiAssignmentTable>,
    /// Plugin→host reports collected from the output channels after
    /// each `process` — drained through
    /// [`ErasedAudioPlugin::drain_output_reports`]. Capacity reserved
    /// at `prepare`; pushes stay inside it (defined drop past it).
    pending_reports: Vec<Event>,
    /// Scratch the `outputEvents` entries are copied into before
    /// translation — ends the `BridgeEventList` borrow before
    /// `pending_reports` is pushed into. Reserved at `prepare`.
    report_event_scratch: Vec<VstEvent>,
    // Preallocated stable ordering scratch for the newly appended block only.
    report_order_scratch: Vec<(usize, Event)>,
    /// Collection-side defined-skip counters for the plugin→host
    /// direction — null channels, out-of-block offsets, unwritable
    /// queues and untranslatable events.
    report_stats: MidiBridgeStats,
    output_refused: u64,
    /// Cumulative MIDI translation counters — the observable side of
    /// the defined-skip policy (`crate::midi` module docs).
    midi_stats: MidiBridgeStats,
    /// Cells shared with the control face — declared **last** so the
    /// `Arc` releases after every field above: the plugin-DLL COM
    /// clones (`processor`, the `IParameterChanges`/`IEventList`
    /// pointers) must `Release` while `Vst3Shared.library` still keeps
    /// the module mapped, or their vtable calls land in unmapped code
    /// (rf#1316 teardown ordering).
    shared: Arc<Vst3Shared>,
}

/// The combined single-threaded view — the in-process (`create()`)
/// companion of the runner's two-face split. Delegates to the faces
/// in the same order [`FacesPlugin`](ruviform_plugin_core) uses;
/// kept concrete so unit tests can build it via [`Vst3Plugin::dormant`]
/// and reach the control face's view directly.
struct Vst3Plugin {
    control: Vst3ControlPlugin,
    audio: Vst3AudioPlugin,
}

impl Vst3Plugin {
    /// A dormant instance: identity wired, no COM objects yet (the
    /// `createInstance` + `initialize` chain belongs to `init`).
    fn dormant(
        descriptor: PluginDescriptor,
        params: &'static [ParamInfo],
        cid: TUID,
        library: Arc<LibraryInner>,
    ) -> Self {
        let (control, audio) = dormant_faces(descriptor, params, cid, library);
        Self { control, audio }
    }
}

impl Vst3ControlPlugin {
    /// Tears down the open editor view, if any: `removed()` then
    /// release the view and frame. The VST3 lifetime rule — a view
    /// must be `removed`ed and released before its controller can
    /// `terminate` — is enforced here so `Drop` can run it before
    /// the lifecycle descent. Idempotent: a second call is a no-op.
    #[expect(unsafe_code)]
    fn close_view(&mut self) {
        if let Some(view) = self.view.take() {
            // SAFETY: `view` is a live `IPlugView` created by
            // `open_gui`; `removed` is the required detach before
            // release and runs on the owning UI thread. `setFrame(0)`
            // clears the plugin's frame pointer defensively (some
            // plugins hold it without addref) before our release.
            // `gui_attached` gates the call — a hidden view was
            // already `removed()` by `set_gui_visibility`, and a
            // second `removed` is not part of the VST3 contract.
            if self.gui_attached {
                let result = unsafe { view.removed() };
                debug_assert_eq!(result, kResultOk, "view.removed() declined");
            }
            let _ = unsafe { view.setFrame(ptr::null_mut()) };
            drop(view);
        }
        self.gui_attached = false;
        self.gui_parent = None;
        // The request route dies with the view — a stale `resizeView`
        // must meet the defined refusal, not an arbiter for a dead
        // session. A shared `Mutex` guard from an in-flight request
        // is released before `close_view` can run, so a plain `lock`
        // cannot deadlock here.
        *self
            .gui_request_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        drop(self.plug_frame.take());
    }

    /// The `GuiFocusTarget::HostWindow` arm (Windows): keyboard focus
    /// moves back to the container HWND the session attached the view
    /// under — the stored `gui_parent` payload — and the plugin is
    /// told of the loss through `onFocus(false)`, which is what the
    /// fixture's `f:0` token records. `GetFocus()==container` is the
    /// oracle that proves the handoff actually happened; the
    /// `SetFocus` return value cannot witness it (a window that held
    /// no prior focus returns null on success too). Same UI-thread
    /// contract as `open_gui` — `SetFocus` only reaches windows the
    /// calling thread owns.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no parent lease is stored;
    /// [`HostError::PluginFailed`] when focus did not move to the
    /// container or the `onFocus` notification declined.
    #[cfg(target_os = "windows")]
    #[expect(unsafe_code)]
    fn focus_host_window(
        gui_parent: Option<ParentLease>,
        view: &ComPtr<IPlugView>,
    ) -> Result<(), HostError> {
        let Some(parent) = gui_parent else {
            return Err(HostError::Unsupported);
        };
        let hwnd = parent.payload() as *mut c_void;
        if !win32::set_focus(hwnd) {
            return Err(HostError::PluginFailed);
        }
        // SAFETY: `view` is a live `IPlugView` on the caller's UI
        // thread — the `open_gui` contract.
        if unsafe { view.onFocus(TBool::from(false)) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        Ok(())
    }

    /// Off-Windows the host-window focus handoff has no implemented
    /// OS surface — the defined refusal.
    #[cfg(not(target_os = "windows"))]
    fn focus_host_window(
        _gui_parent: Option<ParentLease>,
        _view: &ComPtr<IPlugView>,
    ) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }
}

/// Channel count of the first audio bus in `dir` — `None` when the
/// component cannot describe it (`getBusInfo` not honored).
#[expect(unsafe_code)]
fn bus_channel_count(component: &ComPtr<IComponent>, dir: BusDirection) -> Option<usize> {
    // SAFETY: `component` is a live `IComponent`; `info` is a
    // valid `BusInfo` out-param.
    unsafe {
        if component.getBusCount(sdk_enum_i32(MediaTypes_::kAudio), dir) < 1 {
            return None;
        }
        let mut info = BusInfo {
            mediaType: 0,
            direction: 0,
            channelCount: 0,
            name: [0; 128],
            busType: 0,
            flags: 0,
        };
        if component.getBusInfo(sdk_enum_i32(MediaTypes_::kAudio), dir, 0, &raw mut info)
            != kResultOk
        {
            return None;
        }
        // `channelCount` is plugin-reported — clamp before it
        // multiplies the per-channel scratch at `prepare`.
        usize::try_from(info.channelCount)
            .ok()
            .filter(|&n| n > 0)
            .map(|n| n.min(MAX_SCAN_CHANNELS))
    }
}

impl Vst3AudioPlugin {
    /// Builds the per-`prepare` channel objects `process` drives:
    /// read-only input param queues + `IParameterChanges`, their
    /// writable output mirrors for `outputParameterChanges`, the
    /// input/output `IEventList` shells, the `IMidiMapping` snapshot,
    /// and the report-collection buffers. All storage is preallocated
    /// — `process` only clears/fills inside capacity (the module
    /// docs' no-allocation RT contract). Non-RT: allocation is legal
    /// here.
    ///
    /// Both routing and MIDI assignments were captured by the control owner.
    fn prepare_channels(&mut self, routing: &[ParamId], midi_map: Option<MidiAssignmentTable>) {
        // One preallocated queue per declared param plus the
        // `IParameterChanges` shell — `process` only fills inside
        // capacity (the module docs' no-allocation RT contract).
        self.event_queues = routing
            .iter()
            .map(|id| {
                ComWrapper::new(BridgeParamQueue {
                    id: id.0,
                    writable: false,
                    points: RefCell::new(Vec::with_capacity(MAX_EVENTS_PER_BLOCK)),
                    refused: Cell::new(0),
                })
            })
            .collect();
        let queues: Vec<(u32, ComPtr<IParamValueQueue>)> = self
            .event_queues
            .iter()
            .filter_map(|queue| {
                queue
                    .to_com_ptr::<IParamValueQueue>()
                    .map(|ptr| (queue.id, ptr))
            })
            .collect();
        self.param_changes = ComWrapper::new(BridgeParameterChanges {
            queues,
            writable: false,
        })
        .to_com_ptr::<IParameterChanges>();
        // The writable mirror for `ProcessData.outputParameterChanges`
        // — same declared-param queue set, plugin-filled. Built once
        // here; `process` clears/collects inside capacity.
        self.output_queues = routing
            .iter()
            .map(|id| {
                ComWrapper::new(BridgeParamQueue {
                    id: id.0,
                    writable: true,
                    points: RefCell::new(Vec::with_capacity(MAX_EVENTS_PER_BLOCK)),
                    refused: Cell::new(0),
                })
            })
            .collect();
        let output_queues: Vec<(u32, ComPtr<IParamValueQueue>)> = self
            .output_queues
            .iter()
            .filter_map(|queue| {
                queue
                    .to_com_ptr::<IParamValueQueue>()
                    .map(|ptr| (queue.id, ptr))
            })
            .collect();
        self.output_param_changes = ComWrapper::new(BridgeParameterChanges {
            queues: output_queues,
            writable: true,
        })
        .to_com_ptr::<IParameterChanges>();
        // The `IEventList` shell for `ProcessData.inputEvents` —
        // capacity reserved once here; `process` only clears/pushes
        // inside it (the same no-allocation RT contract as the
        // param queues).
        let event_list = ComWrapper::new(BridgeEventList::with_capacity());
        self.input_events = event_list.to_com_ptr::<IEventList>();
        self.event_list = Some(event_list);
        // The writable mirror for `ProcessData.outputEvents` — the
        // plugin appends channel-voice MIDI here; `process` collects
        // it into `pending_reports` after the call.
        let output_event_list = ComWrapper::new(BridgeEventList::with_capacity());
        self.output_events = output_event_list.to_com_ptr::<IEventList>();
        self.output_event_list = Some(output_event_list);
        self.midi_map = midi_map;
        // Report collection buffers — reserved once; `process` pushes
        // inside capacity (defined drop past it).
        self.report_stats.skipped = self
            .report_stats
            .skipped
            .saturating_add(u64::try_from(self.pending_reports.len()).unwrap_or(u64::MAX));
        self.pending_reports.clear();
        self.pending_reports.reserve(MAX_EVENTS_PER_BLOCK);
        self.report_event_scratch.clear();
        self.report_event_scratch.reserve(block::MAX_BLOCK_EVENTS);
        self.report_order_scratch.clear();
        self.report_order_scratch.reserve(MAX_EVENTS_PER_BLOCK);
    }

    /// Copies `frames` from every wired host input channel into
    /// `input_scratch` (unwired channels deliver silence — inputs
    /// cannot alias the plugin's output buffers) and repoints the
    /// channel-pointer arrays: inputs at scratch, outputs at the
    /// host's buffers where wired and `output_scrap` where not.
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation.
    fn bounce_audio<I, O>(&mut self, inputs: &[I], outputs: &mut [O], frames: usize)
    where
        I: BufferView,
        O: BufferViewMut,
    {
        // Input bounce — copy `frames` from every wired host channel
        // into scratch; a channel the host did not wire delivers
        // silence (see the module docs for why inputs cannot alias).
        for (index, channel) in self.input_scratch.iter_mut().enumerate() {
            let buffer = &mut channel[..frames];
            match inputs.first().and_then(|bus| bus.channel(index)) {
                Some(source) if source.len() >= frames => {
                    buffer.copy_from_slice(&source[..frames]);
                }
                _ => buffer.fill(0.0),
            }
        }
        // Repoint the channel-pointer arrays — preallocated `Vec`s,
        // `iter_mut` keeps their length fixed (no realloc).
        for (ptr, channel) in self
            .input_ptrs
            .iter_mut()
            .zip(self.input_scratch.iter_mut())
        {
            *ptr = channel.as_mut_ptr();
        }
        for (index, ptr) in self.output_ptrs.iter_mut().enumerate() {
            *ptr = match outputs.get_mut(0).and_then(|bus| bus.channel_mut(index)) {
                Some(target) if target.len() >= frames => target.as_mut_ptr(),
                _ => self
                    .output_scrap
                    .get_mut(index)
                    .map_or(ptr::null_mut(), Vec::as_mut_ptr),
            };
        }
    }

    fn collect_output_refusals(&mut self) {
        for queue in &self.output_queues {
            self.output_refused = self.output_refused.saturating_add(queue.refused.replace(0));
        }
        if let Some(list) = &self.output_event_list {
            self.output_refused = self.output_refused.saturating_add(list.take_refused());
        }
    }

    /// Collects the plugin→host reports the just-finished `process`
    /// wrote into `outputParameterChanges`/`outputEvents` into
    /// `pending_reports` — param-queue points become
    /// [`EventKind::ParamValue`] reports, output event-list entries
    /// go back through [`midi::incoming_event`] into
    /// [`EventKind::Midi`] reports. Runs inside `process` (still the
    /// RT path): bounded iteration over preallocated storage, pushes
    /// inside reserved capacity — a full buffer or an untranslatable
    /// entry is a defined skip counted in `report_stats`, never an
    /// allocation. Reports accumulate across blocks until drained —
    /// the bounded `pending_reports` capacity is the back-pressure
    /// bound the neutral contract declares.
    fn collect_output_reports(&mut self, frames: usize) {
        self.collect_output_refusals();
        let block_start = self.pending_reports.len();
        self.report_event_scratch.clear();
        let frame_bound = u32::try_from(frames).unwrap_or(u32::MAX);
        // Parameter reports — every writable queue's points become
        // `ParamValue` events at their sample offsets.
        for queue in &self.output_queues {
            let Ok(points) = queue.points.try_borrow() else {
                self.report_stats.skipped = self.report_stats.skipped.saturating_add(1);
                continue;
            };
            for &(offset, value) in points.iter() {
                let frame = u32::try_from(offset).unwrap_or(u32::MAX);
                // `ParamValue::new` (plugin-core — the vst3 `ParamValue`
                // alias above is the `f64` typedef) clamps finite input
                // into `[0,1]` and rejects non-finite — a plugin
                // reporting NaN/inf or an out-of-block offset is a
                // defined skip, not a fabricated value.
                let Some(value) = ruviform_plugin_core::ParamValue::new(value).ok() else {
                    self.report_stats.skipped = self.report_stats.skipped.saturating_add(1);
                    continue;
                };
                if frame >= frame_bound {
                    self.report_stats.skipped = self.report_stats.skipped.saturating_add(1);
                    continue;
                }
                push_report(
                    &mut self.pending_reports,
                    &mut self.report_stats,
                    Event::new(
                        frame,
                        EventKind::ParamValue(ParamEvent {
                            param_id: ParamId(queue.id),
                            value,
                        }),
                    ),
                );
            }
        }
        // MIDI reports — copy the plugin's `outputEvents` entries into
        // scratch first so the `BridgeEventList` borrow ends before
        // the report pushes.
        if let Some(list) = self.output_event_list.as_ref()
            && !list.copy_events_into(&mut self.report_event_scratch)
        {
            self.report_stats.skipped = self.report_stats.skipped.saturating_add(1);
        }
        for raw in self.report_event_scratch.iter().take(MAX_EVENTS_PER_BLOCK) {
            match midi::incoming_event(raw, frames) {
                Some(event) => {
                    push_report(&mut self.pending_reports, &mut self.report_stats, event);
                }
                None => self.report_stats.skipped = self.report_stats.skipped.saturating_add(1),
            }
        }
        // Offsets are block-relative. Never move an earlier block
        // across this block, and retain the adapter's traversal order
        // for tied offsets (VST3's ABI splits the two event channels).
        order_report_block(
            &mut self.pending_reports[block_start..],
            &mut self.report_order_scratch,
        );
        // Next block starts clean — the output channels are per-call
        // objects; clearing here keeps a plugin that forgets to is
        // still correct.
        for queue in &self.output_queues {
            if let Ok(mut points) = queue.points.try_borrow_mut() {
                points.clear();
            }
        }
        if let Some(list) = self.output_event_list.as_ref() {
            list.clear();
        }
    }
}

impl Drop for Vst3ControlPlugin {
    /// Best-effort teardown while `library` (the last shared field)
    /// still keeps the module mapped:
    /// `setProcessing(false)` → `setActive(false)` → `terminate` on
    /// both objects. The fixture rejects `setActive(false)` while
    /// `Processing` and `terminate` while `Activated`, so the descent
    /// order is pinned.
    ///
    /// The COM pointers are cloned out of the shared cell once, then
    /// driven outside the `objects` lock — the audio face may still
    /// hold its own `processor` clone, but the cell's originals keep
    /// every object alive until this `terminate` has run and the last
    /// `Arc<Vst3Shared>` releases.
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        // The VST3 view-lifetime rule pins this first: a view must be
        // `removed`ed + released before its controller can
        // `terminate` — `close_gui` may already have done it, so the
        // helper is a defined no-op then.
        self.close_view();
        let phase = self.shared.phase();
        let (processor, component, controller, cps, single_component) = {
            let objects = self.shared.objects();
            (
                objects.processor.clone(),
                objects.component.clone(),
                objects.controller.clone(),
                (objects.component_cp.clone(), objects.controller_cp.clone()),
                objects.single_component,
            )
        };
        // SAFETY: each `Option` COM pointer is a live object kept alive
        // by the shared cell and this clone; calls are skipped (not
        // made) when absent.
        unsafe {
            // rf#1316 round 5: the descent is strictly ordered — each
            // step's success gates the next, because a declined call
            // leaves the component in a state where the following call
            // is itself illegal. A declined `setProcessing` leaves the
            // processor running, so `setActive(0)` would be the illegal
            // still-`Processing` transition; a declined `setActive`
            // leaves the component active, so `terminate` is illegal.
            // `descended` false therefore stops the descent at the first
            // declined step rather than merely skipping `terminate`.
            let mut descended = true;
            if phase == Phase::Processing
                && let Some(processor) = &processor
            {
                descended = processor.setProcessing(0) == kResultOk;
            }
            // `Activating` counts: `prepare_control` already ran
            // `setActive(1)`, so a face dropped before `prepare_audio`
            // (a mid-`Activate` teardown) still owes the component its
            // `setActive(0)` descent — skipping it would `terminate` a
            // live activated component (rf#1316 round 2).
            if descended
                && phase >= Phase::Activating
                && let Some(component) = &component
            {
                descended = component.setActive(0) == kResultOk;
            }
            if descended && phase >= Phase::Initialized {
                // Release the component↔controller link while both
                // objects are still live — the connection contract's
                // own teardown order (disconnect before terminate).
                if let (Some(c_cp), Some(e_cp)) = cps {
                    let _ = e_cp.disconnect(c_cp.as_ptr());
                    let _ = c_cp.disconnect(e_cp.as_ptr());
                }
                // A distributed controller is a separate object with
                // its own `terminate`; a single-component plugin
                // shares the component's — terminating the shared
                // object twice would decline the second call.
                if !single_component && let Some(controller) = &controller {
                    let result = controller.terminate();
                    debug_assert_eq!(result, kResultOk, "controller.terminate declined");
                }
                if let Some(component) = &component {
                    let result = component.terminate();
                    debug_assert_eq!(result, kResultOk, "component.terminate declined");
                }
            }
            if !descended {
                // A declined descent step left the component live —
                // still `Processing` or still `Active` — so its COM
                // objects must NOT be released: dropping the last
                // `Arc<Vst3Shared>` here would run `Vst3Objects`'s drop
                // and `Release` an active, unterminated component —
                // destruction while live, not a leak. Retain the shared
                // cell instead: forgetting one `Arc` clone keeps the
                // strong count above zero forever, so `Vst3Shared` (and
                // with it `objects`'s COM pointers and `library`'s module
                // mapping) is never dropped — a defined, intentional
                // leak the process simply carries (rf#1316 round 5).
                std::mem::forget(Arc::clone(&self.shared));
            }
        }
    }
}

/// The smallest honest frame count for the block — the declared block
/// size (`EventList`'s `block_frames`) clamped to the shortest wired
/// input/output channel slice (defensive; views promise equal
/// lengths). Callers negotiate `max_frames` at `prepare`.
fn block_frames<I: BufferView, O: BufferViewMut>(
    inputs: &[I],
    outputs: &[O],
    declared: usize,
) -> usize {
    let mut frames = declared;
    for bus in inputs {
        for index in 0..bus.channels() {
            if let Some(channel) = bus.channel(index) {
                frames = frames.min(channel.len());
            }
        }
    }
    for bus in outputs {
        for index in 0..bus.channels() {
            if let Some(channel) = bus.channel(index) {
                frames = frames.min(channel.len());
            }
        }
    }
    frames
}

/// Distributes the block's parameter-bound events onto the
/// preallocated queues — `clear()` every queue, then push
/// `(sample_offset, normalized_value)` points inside capacity.
/// Sources: `EventKind::ParamValue` events directly, and
/// `EventKind::Midi` events consumed by `IMidiMapping` routing
/// (`midi_map` + [`midi::routed_assignment`] — the same predicate
/// [`midi::fill_event_list`] uses for suppression, so a routed event
/// can never be delivered twice or lost between the two paths).
/// Foreign param ids (no queue exists), out-of-block offsets and
/// events past `MAX_EVENTS_PER_BLOCK` are dropped by definition —
/// never an allocation or a wrong-frame clamp. Returns the per-call
/// stats: `param_routed` counts MIDI events the mapping consumed;
/// `translated`/`skipped` count queue deliveries and drops.
fn fill_param_queues(
    queues: &[ComWrapper<BridgeParamQueue>],
    events: EventList<'_>,
    frames: usize,
    midi_map: Option<&MidiAssignmentTable>,
) -> MidiBridgeStats {
    let mut stats = MidiBridgeStats::new();
    for queue in queues {
        if let Ok(mut points) = queue.points.try_borrow_mut() {
            points.clear();
        }
    }
    let frame_bound = u32::try_from(frames).unwrap_or(u32::MAX);
    for event in events.iter().take(MAX_EVENTS_PER_BLOCK) {
        let (param_id, value) = match event.kind() {
            EventKind::ParamValue(param) => (param.param_id.0, param.value.get()),
            EventKind::Midi(midi_event) => match midi::routed_assignment(&midi_event, midi_map) {
                Some((id, value)) => {
                    stats.param_routed = stats.param_routed.saturating_add(1);
                    (id, value)
                }
                None => continue,
            },
            _ => continue,
        };
        if event.frame_offset() >= frame_bound {
            stats.skipped = stats.skipped.saturating_add(1);
            continue;
        }
        let offset = i32::try_from(event.frame_offset()).unwrap_or(i32::MAX);
        let Some(queue) = queues.iter().find(|queue| queue.id == param_id) else {
            stats.skipped = stats.skipped.saturating_add(1);
            continue;
        };
        let Ok(mut points) = queue.points.try_borrow_mut() else {
            stats.skipped = stats.skipped.saturating_add(1);
            continue;
        };
        if points.len() < MAX_EVENTS_PER_BLOCK {
            points.push((offset, value));
            stats.translated = stats.translated.saturating_add(1);
        } else {
            stats.skipped = stats.skipped.saturating_add(1);
        }
    }
    stats
}

/// Maps the optional neutral transport snapshot onto a VST3
/// `ProcessContext`: `Playing` → `kPlaying`; `position` →
/// `projectTimeSamples` in the negotiated sample base; the musical
/// snapshot → PPQ position/bar, tempo and time-signature fields with
/// their `*Valid` flags. `None` transport → `None` context (the
/// fixture tolerates a null context — the honest free-running
/// boundary).
///
/// `continousTimeSamples` stays zero and `kContTimeValid` unset:
/// `position()` is the transport playhead, not engine-continuous
/// time, so writing the field without its validity flag would be a
/// dead write spec-conforming readers must ignore anyway.
fn map_process_context(
    transport: Option<TransportInfo>,
    sample_rate: u32,
) -> Option<VstProcessContext> {
    let info = transport?;
    let mut context = VstProcessContext {
        state: 0,
        sampleRate: f64::from(sample_rate),
        projectTimeSamples: 0,
        systemTime: 0,
        continousTimeSamples: 0,
        projectTimeMusic: 0.0,
        barPositionMusic: 0.0,
        cycleStartMusic: 0.0,
        cycleEndMusic: 0.0,
        tempo: 0.0,
        timeSigNumerator: 0,
        timeSigDenominator: 0,
        chord: Chord {
            keyNote: 0,
            rootNote: 0,
            chordMask: 0,
        },
        smpteOffsetSubframes: 0,
        frameRate: FrameRate {
            framesPerSecond: 0,
            flags: 0,
        },
        samplesToNextClock: 0,
    };
    if info.status() == TransportStatus::Playing {
        context.state |= ProcessContext_::StatesAndFlags_::kPlaying as u32;
    }
    if let Ok(base) = TimeBase::sample_rate(sample_rate)
        && let Ok(position) = info.position().convert(base, Rounding::NearestEven)
    {
        context.projectTimeSamples = position.value();
    }
    if let Some(musical) = info.musical() {
        let ppqn = f64::from(musical.ppqn);
        // i64 → f64 is the defined tick → quarter-note mapping —
        // precision loss for positions beyond 2^53 ticks is accepted.
        #[expect(clippy::cast_precision_loss)]
        {
            let legacy_pos_beats = musical.position_ticks as f64 / ppqn;
            context.projectTimeMusic = info
                .exact_musical_position()
                .map_or(legacy_pos_beats, ruviform_media_core::BeatPosition::to_f64);
            context.barPositionMusic = musical.bar_start_tick as f64 / ppqn;
        }
        context.tempo = f64::from(musical.bpm_milli) / 1_000.0;
        context.state |= (ProcessContext_::StatesAndFlags_::kProjectTimeMusicValid
            | ProcessContext_::StatesAndFlags_::kTempoValid) as u32;
        if musical.sig_num != 0 && musical.sig_den != 0 {
            context.timeSigNumerator = i32::from(musical.sig_num);
            context.timeSigDenominator = i32::from(musical.sig_den);
            context.state |= (ProcessContext_::StatesAndFlags_::kTimeSigValid
                | ProcessContext_::StatesAndFlags_::kBarPositionValid)
                as u32;
        }
    }
    Some(context)
}

impl Vst3AudioPlugin {
    fn accumulate_input_stats(&mut self, stats: MidiBridgeStats) {
        self.midi_stats.translated = self.midi_stats.translated.saturating_add(stats.translated);
        self.midi_stats.skipped = self.midi_stats.skipped.saturating_add(stats.skipped);
        self.midi_stats.param_routed = self
            .midi_stats
            .param_routed
            .saturating_add(stats.param_routed);
    }

    /// `process` → `IAudioProcessor::process(ProcessData)` — see the
    /// module docs for the input bounce, direct output wiring, event
    /// queues and `processContext` mapping. Exactly one input bus and
    /// one output bus, `kSample32`, `kRealtime`.
    ///
    /// Runs entirely on this face's own state: the local `processor`
    /// clone taken at `prepare_audio`, the pre-sized scratch, and the
    /// lock-free `phase` read — no shared-cell lock, so a control verb
    /// on the UI thread cannot stall the RT path (rf#1316).
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation, no blocking.
    #[expect(unsafe_code)]
    fn process_buffers<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        let error = || ProcessResult::new(ProcessStatus::Error, ProcessResult::TAIL_NONE);
        if self.shared.phase() != Phase::Processing {
            // `process` outside Processing — a defined rejection, not
            // a fabricated transition.
            return error();
        }
        let frames = block_frames(
            inputs,
            outputs,
            usize::try_from(events.block_frames()).unwrap_or(usize::MAX),
        );
        if frames > self.max_frames || events.len() > MAX_EVENTS_PER_BLOCK {
            // A block beyond the negotiated maximum cannot be honestly
            // split in v1 — defined rejection, like the plugin-side
            // adapter's own oversized-block path.
            return error();
        }

        self.bounce_audio(inputs, outputs, frames);

        // Distribute parameter-bound events into the preallocated
        // queues — `ParamValue` events directly plus `Midi` events the
        // `IMidiMapping` snapshot routes to parameters.
        let param_stats =
            fill_param_queues(&self.event_queues, events, frames, self.midi_map.as_ref());
        self.accumulate_input_stats(param_stats);
        // Translate canonical MIDI events into the preallocated
        // `IEventList` — `ParamValue`/unknown kinds are not MIDI and
        // are not counted; mapping-routed events are suppressed here
        // (delivered via the queues above); defined skips accumulate
        // in `midi_stats`.
        if let Some(event_list) = self.event_list.as_ref() {
            let stats = midi::fill_event_list(
                event_list,
                events,
                transport.and_then(TransportInfo::musical),
                self.sample_rate,
                self.midi_map.as_ref(),
            );
            self.accumulate_input_stats(stats);
        }

        let mut process_context = map_process_context(transport, self.sample_rate);
        let mut in_bus = AudioBusBuffers {
            numChannels: i32::try_from(self.input_ptrs.len()).unwrap_or(i32::MAX),
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: self.input_ptrs.as_mut_ptr(),
            },
        };
        let mut out_bus = AudioBusBuffers {
            numChannels: i32::try_from(self.output_ptrs.len()).unwrap_or(i32::MAX),
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 {
                channelBuffers32: self.output_ptrs.as_mut_ptr(),
            },
        };
        let mut data = ProcessData {
            processMode: sdk_enum_i32(ProcessModes_::kRealtime),
            symbolicSampleSize: sdk_enum_i32(SymbolicSampleSizes_::kSample32),
            numSamples: i32::try_from(frames).unwrap_or(i32::MAX),
            numInputs: 1,
            numOutputs: 1,
            inputs: &raw mut in_bus,
            outputs: &raw mut out_bus,
            inputParameterChanges: self
                .param_changes
                .as_ref()
                .map_or(ptr::null_mut(), ComPtr::as_ptr),
            outputParameterChanges: self
                .output_param_changes
                .as_ref()
                .map_or(ptr::null_mut(), ComPtr::as_ptr),
            inputEvents: self
                .input_events
                .as_ref()
                .map_or(ptr::null_mut(), ComPtr::as_ptr),
            outputEvents: self
                .output_events
                .as_ref()
                .map_or(ptr::null_mut(), ComPtr::as_ptr),
            processContext: process_context
                .as_mut()
                .map_or(ptr::null_mut(), ptr::from_mut),
        };
        // SAFETY: every pointer in `data` is valid for the call — the
        // channel-pointer arrays and scratch live in `self`, the bus
        // structs, context, changes and event lists are owned by
        // `self` (or locals) alive across the call; `numChannels`/
        // `numSamples` match their arrays. The `processor` borrow is
        // taken last so the `&mut self` report collection below can
        // run once the call returns.
        let Some(processor) = self.processor.as_ref() else {
            return error();
        };
        let result = unsafe { processor.process(&raw mut data) };
        if result == kResultOk {
            // Plugin→host reports: collect what the plugin wrote into
            // `outputParameterChanges`/`outputEvents` while the
            // objects are still call-scoped — a declined `process`
            // leaves the channels in an undefined state, so nothing
            // is collected for it.
            self.collect_output_reports(frames);
            // SAFETY: live COM object; `getTailSamples` reports the
            // tail the just-completed `process` recorded. Re-borrowed
            // — the earlier `processor` loan ended with the `process`
            // call so the report collection could take `&mut self`.
            let tail = unsafe {
                self.processor
                    .as_ref()
                    .map_or(0, |processor| processor.getTailSamples())
            };
            // The legacy block report is not a setup-time proof. If it
            // contradicts the owner, latch Stale until a fresh activation,
            // even if the next block reports the original value again.
            // No new COM query, lock, retry loop or change to ProcessResult.
            if self
                .setup_tail
                .is_some_and(|fact| fact != vst_tail(Some(tail)))
            {
                self.shared.tail_conflict.store(true, Ordering::Release);
                self.setup_tail = None;
            }
            ProcessResult::new(ProcessStatus::Continue, tail)
        } else {
            error()
        }
    }
}

impl ErasedAudioPlugin for Vst3AudioPlugin {
    /// Non-RT: consume the owner's configuration once and size local scratch.
    /// A failed or abandoned transfer stays active for owner rollback or Drop.
    fn prepare_audio(
        &mut self,
        config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        if self.shared.phase() != Phase::Activating {
            return Err(PrepareError::ActivationFailed);
        }
        let prepared = self
            .shared
            .objects()
            .prepared
            .take()
            .ok_or(PrepareError::ActivationFailed)?;
        if prepared.config != *config {
            return Err(PrepareError::ActivationFailed);
        }
        let PreparedActivation {
            in_channels,
            out_channels,
            processor,
            routing,
            midi_map,
            ..
        } = prepared;
        self.max_frames =
            usize::try_from(config.max_frames()).map_err(|_| PrepareError::UnsupportedConfig)?;
        self.sample_rate = config.sample_rate().get();
        self.in_channels = in_channels;
        self.out_channels = out_channels;
        self.input_scratch = (0..in_channels)
            .map(|_| vec![0.0; self.max_frames])
            .collect();
        self.output_scrap = (0..out_channels)
            .map(|_| vec![0.0; self.max_frames])
            .collect();
        self.input_ptrs = vec![ptr::null_mut(); in_channels];
        self.output_ptrs = vec![ptr::null_mut(); out_channels];
        self.prepare_channels(&routing, midi_map);
        // Publish the local `processor` clone the RT path drives —
        // held for the `Activated`/`Processing` window and released
        // at `deactivate_audio`.
        self.processor = Some(processor);
        self.shared.set_phase(Phase::Activated);
        self.shared.tail_conflict.store(false, Ordering::Release);
        self.shared.facts.publish(*config);
        self.setup_tail = match self.shared.facts.tail() {
            DeclaredTail::Snapshot(snapshot) => Some(snapshot.fact),
            _ => None,
        };
        Ok(())
    }

    /// `process_host` → `IAudioProcessor::process(ProcessData)` — the
    /// RT entry the runner's command thread owns.
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation, no blocking.
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        self.process_buffers(inputs, outputs, events, transport, context)
    }

    /// `start_processing` → `setProcessing(true)` (`Activated` →
    /// `Processing`).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] when the instance is not activated
    /// or `setProcessing` declines.
    #[expect(unsafe_code)]
    fn start_processing(&mut self) -> Result<(), HostError> {
        if self.shared.phase() != Phase::Activated {
            return Err(HostError::PluginFailed);
        }
        let Some(processor) = self.processor.as_ref() else {
            return Err(HostError::PluginFailed);
        };
        // SAFETY: `processor` is a live `IAudioProcessor`.
        if unsafe { processor.setProcessing(1) } == kResultOk {
            self.shared.set_phase(Phase::Processing);
            Ok(())
        } else {
            Err(HostError::PluginFailed)
        }
    }

    /// `stop_processing` → `setProcessing(false)` (`Processing` →
    /// `Activated`).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] — advisory; the lifecycle has
    /// already left `Processing` or `setProcessing` declined.
    #[expect(unsafe_code)]
    fn stop_processing(&mut self) -> Result<(), HostError> {
        if self.shared.phase() != Phase::Processing {
            return Err(HostError::PluginFailed);
        }
        let Some(processor) = self.processor.as_ref() else {
            return Err(HostError::PluginFailed);
        };
        // SAFETY: `processor` is a live `IAudioProcessor`.
        if unsafe { processor.setProcessing(0) } == kResultOk {
            self.shared.set_phase(Phase::Activated);
            Ok(())
        } else {
            Err(HostError::PluginFailed)
        }
    }

    /// The audio half of `deactivate` — releases the RT scratch and
    /// the local `processor` clone. The control face's
    /// `deactivate_control` runs after this and performs the
    /// `IComponent::setActive(0)` + phase descent, matching the order
    /// [`FacesPlugin`](ruviform_plugin_core) `deactivate` uses.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] when the instance is not `Activated`.
    fn deactivate_audio(&mut self) -> Result<(), HostError> {
        self.shared.facts.clear();
        if self.shared.phase() != Phase::Activated {
            return Err(HostError::PluginFailed);
        }
        self.max_frames = 0;
        self.sample_rate = 0;
        self.in_channels = 0;
        self.out_channels = 0;
        self.input_scratch = Vec::new();
        self.output_scrap = Vec::new();
        self.input_ptrs = Vec::new();
        self.output_ptrs = Vec::new();
        self.param_changes = None;
        self.event_queues = Vec::new();
        self.input_events = None;
        self.event_list = None;
        self.collect_output_refusals();
        self.output_param_changes = None;
        self.output_queues = Vec::new();
        self.output_events = None;
        self.output_event_list = None;
        self.midi_map = None;
        self.report_event_scratch = Vec::new();
        self.report_order_scratch = Vec::new();
        self.processor = None;
        Ok(())
    }

    /// Moves the reports collected from the plugin's
    /// `outputParameterChanges`/`outputEvents` into `out` — the
    /// consumer-facing half of the plugin→host reporting path.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        out.append(&mut self.pending_reports);
    }

    fn event_loss_stats(&mut self) -> Option<ruviform_plugin_core::EventLossStats> {
        self.collect_output_refusals();
        Some(ruviform_plugin_core::EventLossStats {
            input_skipped: self.midi_stats.skipped,
            output_skipped: self.report_stats.skipped,
            output_refused: self.output_refused,
        })
    }
}

/// Stable frame order using preallocated scratch and a total key.
/// The explicit ordinal avoids allocations by a stable sort in the
/// audio callback. The caller reserves the declared report bound.
fn order_report_block(events: &mut [Event], scratch: &mut Vec<(usize, Event)>) {
    scratch.clear();
    scratch.extend(events.iter().copied().enumerate());
    scratch.sort_unstable_by_key(|(index, event)| (event.frame_offset(), *index));
    for (event, (_, ordered)) in events.iter_mut().zip(scratch.iter()) {
        *event = *ordered;
    }
}

/// Appends one collected report inside reserved capacity — a full
/// buffer is the defined drop counted in `stats.skipped`.
///
/// **RT contract:** RT-suitable — bounded push, no allocation.
fn push_report(reports: &mut Vec<Event>, stats: &mut MidiBridgeStats, event: Event) {
    if reports.len() < MAX_EVENTS_PER_BLOCK {
        reports.push(event);
        stats.translated = stats.translated.saturating_add(1);
    } else {
        stats.skipped = stats.skipped.saturating_add(1);
    }
}

// ---------------------------------------------------------------------------
// Fixture-private state-permission diagnostic seam (non-RT)
// ---------------------------------------------------------------------------

/// `IRvfStatePermission` — the host half of the fixture-private VST3
/// contract mirrored by `ruviform-plugin-test-vst3/src/state_permission.rs`.
/// IID `RVFSTATEPERM0001`; vtable is `FUnknown` then `contract_version`,
/// then `state_rejection`. Version 1 packs the diagnostic in one `u32`:
/// bits 16-31 generation, bits 0-15 code (`1` permission denial,
/// `2` generic state rejection). The adapter snapshots the value before
/// one serialized state verb and uses it only when the generation changed
/// during that verb. A bare `kResultFalse` is never classified as
/// permission denial without this explicit fresh signal.
#[repr(C)]
#[derive(Copy, Clone)]
struct IRvfStatePermission {
    vtbl: *const IRvfStatePermissionVtbl,
}

#[expect(unsafe_code)]
unsafe impl Send for IRvfStatePermission {}
#[expect(unsafe_code)]
unsafe impl Sync for IRvfStatePermission {}

#[expect(unsafe_code)]
impl vst3::com_scrape_types::Unknown for IRvfStatePermission {
    unsafe fn query_interface(this: *mut Self, iid: &Guid) -> Option<*mut c_void> {
        let ptr = this.cast::<FUnknown>();
        let mut obj = ptr::null_mut();
        // SAFETY: `ptr` is a live interface pointer whose vtbl prefix is
        // `FUnknownVtbl`; arguments are valid for the call.
        let result = unsafe {
            ((*(*ptr).vtbl).queryInterface)(ptr, iid.as_ptr().cast::<TUID>(), &raw mut obj)
        };
        if result == kResultOk { Some(obj) } else { None }
    }
    unsafe fn add_ref(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer.
        unsafe { ((*(*ptr).vtbl).addRef)(ptr) as usize }
    }
    unsafe fn release(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer.
        unsafe { ((*(*ptr).vtbl).release)(ptr) as usize }
    }
}

#[expect(unsafe_code)]
unsafe impl Interface for IRvfStatePermission {
    type Vtbl = IRvfStatePermissionVtbl;
    const IID: Guid = *b"RVFSTATEPERM0001";
    #[inline]
    fn inherits(iid: &Guid) -> bool {
        iid == &Self::IID || FUnknown::inherits(iid)
    }
}

#[expect(unsafe_code)]
unsafe impl Inherits<FUnknown> for IRvfStatePermission {}

#[repr(C)]
#[derive(Copy, Clone)]
struct IRvfStatePermissionVtbl {
    base: FUnknownVtbl,
    contract_version: unsafe extern "system" fn(
        this: *mut IRvfStatePermission,
        reserved0: u32,
        reserved1: u32,
    ) -> u32,
    state_rejection: unsafe extern "system" fn(
        this: *mut IRvfStatePermission,
        reserved0: u32,
        reserved1: u32,
    ) -> u32,
}

#[expect(unsafe_code)]
trait IRvfStatePermissionTrait {
    unsafe fn contract_version(&self, reserved0: u32, reserved1: u32) -> u32;
    unsafe fn state_rejection(&self, reserved0: u32, reserved1: u32) -> u32;
}

#[expect(unsafe_code)]
impl<P> IRvfStatePermissionTrait for P
where
    P: SmartPtr,
    P::Target: Inherits<IRvfStatePermission>,
{
    #[inline]
    unsafe fn contract_version(&self, reserved0: u32, reserved1: u32) -> u32 {
        let ptr = self.ptr().cast::<IRvfStatePermission>();
        // SAFETY: `ptr` is live and the slot is the contract vtable.
        unsafe { ((*(*ptr).vtbl).contract_version)(ptr, reserved0, reserved1) }
    }
    #[inline]
    unsafe fn state_rejection(&self, reserved0: u32, reserved1: u32) -> u32 {
        let ptr = self.ptr().cast::<IRvfStatePermission>();
        // SAFETY: `ptr` is live and the slot is the contract vtable.
        unsafe { ((*(*ptr).vtbl).state_rejection)(ptr, reserved0, reserved1) }
    }
}

/// Reads the packed diagnostic from a version-1 seam.
#[expect(unsafe_code)]
fn state_permission_snapshot(seam: &ComPtr<IRvfStatePermission>) -> Option<u32> {
    // SAFETY: `seam` is a live COM interface acquired by QI; reserved
    // arguments are the contract's required zero pair.
    (unsafe { seam.contract_version(0, 0) } == 1)
        // SAFETY: same live interface and zero-reserved contract.
        .then(|| unsafe { seam.state_rejection(0, 0) })
}

/// Maps one failed component state verb using only the explicit fresh
/// diagnostic. Missing, stale, malformed-version and generic (`2`)
/// diagnostics keep the ordinary `PluginFailed` mapping.
fn classify_state_failure(result: tresult, before: Option<u32>, after: Option<u32>) -> HostError {
    const STATE_REJECTION_PERMISSION_DENIED: u32 = 1;
    if let (Some(before), Some(after)) = (before, after)
        && after != before
        && (after & 0xFFFF) == STATE_REJECTION_PERMISSION_DENIED
    {
        return HostError::PermissionDenied;
    }
    state_result(result)
        .err()
        .unwrap_or(HostError::PluginFailed)
}

/// Maps a component state failure through the explicit fresh diagnostic
/// only. Missing/stale/generic diagnostics keep the ordinary mapping.
fn state_result_with_permission(
    result: tresult,
    before: Option<u32>,
    seam: Option<&ComPtr<IRvfStatePermission>>,
) -> Result<(), HostError> {
    if result == kResultOk || result == kNotImplemented {
        return state_result(result);
    }
    let after = seam.and_then(state_permission_snapshot);
    Err(classify_state_failure(result, before, after))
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
        let permission = (1_u32 << 16) | 1;
        let generic = (1_u32 << 16) | 2;
        assert_eq!(
            classify_state_failure(kResultFalse, Some(0), Some(permission)),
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
                classify_state_failure(kResultFalse, before, after),
                HostError::PluginFailed
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Standard state verbs (non-RT)
// ---------------------------------------------------------------------------

/// Maps a state-verb `tresult` onto the neutral error surface:
/// `kResultOk` succeeds, `kNotImplemented` is the honest capability
/// decline (`HostError::Unsupported` — the same answer the existing
/// L1 e2e pins for the stateless fixture), every other failure is a
/// plugin failure.
fn state_result(result: tresult) -> Result<(), HostError> {
    if result == kResultOk {
        Ok(())
    } else if result == kNotImplemented {
        Err(HostError::Unsupported)
    } else {
        Err(HostError::PluginFailed)
    }
}
// ---------------------------------------------------------------------------
// `IRvfStateCapture` host mirror — fixture-private coordinated capture seam
// ---------------------------------------------------------------------------

/// `IRvfStateCapture` — the host half of the fixture-private VST3
/// coordinated-capture contract implemented by
/// `ruviform-plugin-test-vst3/src/stateful.rs` (rf#1072). IID
/// `RVFSTATECAPT0001`; vtable is `FUnknown` then `contract_version`,
/// `begin_state_capture`, `capture_state_echo`.
///
/// Version 1 encoding: `generation`/`nonce`/`expires_at_ticks` are
/// `u64`, `scope`/`boundary`/`reserved` are `u32`. Scope discriminant
/// `0` is `InstanceState`; boundary discriminants are `Created = 0`,
/// `Initialized = 1`, `Activated = 2`, `Processing = 3`, `Failed = 4`,
/// `Destroyed = 5` — fixed ABI values, never Rust enum layout.
/// `expires_at_ticks` is an opaque issuer-local value the plugin echoes
/// but never interprets. The seam carries no state bytes: after a
/// successful exact echo the adapter reads bytes through the standard
/// state verbs, so capture bytes are byte-identical to `save_state`.
///
/// The adapter is a protocol pass-through only: it never mints,
/// reuses, or validates tokens — the host-side `StateCaptureIssuer`
/// owns that bookkeeping.
#[repr(C)]
#[derive(Copy, Clone)]
struct IRvfStateCapture {
    vtbl: *const IRvfStateCaptureVtbl,
}

#[expect(unsafe_code)]
unsafe impl Send for IRvfStateCapture {}
#[expect(unsafe_code)]
unsafe impl Sync for IRvfStateCapture {}

#[expect(unsafe_code)]
impl vst3::com_scrape_types::Unknown for IRvfStateCapture {
    unsafe fn query_interface(this: *mut Self, iid: &Guid) -> Option<*mut c_void> {
        let ptr = this.cast::<FUnknown>();
        let mut obj = ptr::null_mut();
        // SAFETY: `ptr` is a live interface pointer whose vtbl prefix is
        // `FUnknownVtbl`; arguments are valid for the call.
        let result = unsafe {
            ((*(*ptr).vtbl).queryInterface)(ptr, iid.as_ptr().cast::<TUID>(), &raw mut obj)
        };
        if result == kResultOk { Some(obj) } else { None }
    }
    unsafe fn add_ref(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer.
        unsafe { ((*(*ptr).vtbl).addRef)(ptr) as usize }
    }
    unsafe fn release(this: *mut Self) -> usize {
        let ptr = this.cast::<FUnknown>();
        // SAFETY: `ptr` is a live interface pointer.
        unsafe { ((*(*ptr).vtbl).release)(ptr) as usize }
    }
}

#[expect(unsafe_code)]
unsafe impl Interface for IRvfStateCapture {
    type Vtbl = IRvfStateCaptureVtbl;
    const IID: Guid = *b"RVFSTATECAPT0001";
    #[inline]
    fn inherits(iid: &Guid) -> bool {
        iid == &Self::IID || FUnknown::inherits(iid)
    }
}

#[expect(unsafe_code)]
unsafe impl Inherits<FUnknown> for IRvfStateCapture {}

#[repr(C)]
#[derive(Copy, Clone)]
struct IRvfStateCaptureVtbl {
    base: FUnknownVtbl,
    contract_version: unsafe extern "system" fn(
        this: *mut IRvfStateCapture,
        reserved0: u32,
        reserved1: u32,
    ) -> u32,
    begin_state_capture: unsafe extern "system" fn(
        this: *mut IRvfStateCapture,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> tresult,
    capture_state_echo: unsafe extern "system" fn(
        this: *mut IRvfStateCapture,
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
    ) -> tresult,
}

#[expect(unsafe_code)]
trait IRvfStateCaptureTrait {
    unsafe fn contract_version(&self, reserved0: u32, reserved1: u32) -> u32;
    unsafe fn begin_state_capture(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> tresult;
    #[expect(clippy::too_many_arguments)]
    unsafe fn capture_state_echo(
        &self,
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
    ) -> tresult;
}

#[expect(unsafe_code)]
impl<P> IRvfStateCaptureTrait for P
where
    P: SmartPtr,
    P::Target: Inherits<IRvfStateCapture>,
{
    #[inline]
    unsafe fn contract_version(&self, reserved0: u32, reserved1: u32) -> u32 {
        let ptr = self.ptr().cast::<IRvfStateCapture>();
        // SAFETY: `ptr` is live and the slot is the contract vtable.
        unsafe { ((*(*ptr).vtbl).contract_version)(ptr, reserved0, reserved1) }
    }
    #[inline]
    unsafe fn begin_state_capture(
        &self,
        generation: u64,
        nonce: u64,
        scope: u32,
        boundary: u32,
        expires_at_ticks: u64,
        reserved: u32,
    ) -> tresult {
        let ptr = self.ptr().cast::<IRvfStateCapture>();
        // SAFETY: `ptr` is live and the slot is the contract vtable.
        unsafe {
            ((*(*ptr).vtbl).begin_state_capture)(
                ptr,
                generation,
                nonce,
                scope,
                boundary,
                expires_at_ticks,
                reserved,
            )
        }
    }
    #[inline]
    unsafe fn capture_state_echo(
        &self,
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
    ) -> tresult {
        let ptr = self.ptr().cast::<IRvfStateCapture>();
        // SAFETY: `ptr` is live and the slot is the contract vtable;
        // the out pointers are valid for the call per the private ABI.
        unsafe {
            ((*(*ptr).vtbl).capture_state_echo)(
                ptr,
                generation,
                nonce,
                scope,
                boundary,
                expires_at_ticks,
                reserved,
                out_generation,
                out_nonce,
                out_scope,
                out_expires_at_ticks,
            )
        }
    }
}

/// v1 private-contract constants shared by both ABI mirrors.
const RVF_CAPTURE_CONTRACT_VERSION: u32 = 1;
const RVF_CAPTURE_SCOPE_INSTANCE_STATE_ABI: u32 = 0;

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

/// Acquires the capture seam of a live component — `Some` only when
/// the object exposes `IRvfStateCapture` and its version handshake
/// answers the contract version this adapter implements. Missing
/// interfaces, incomplete vtables and unsupported versions all answer
/// `None`: no promotion path exists.
#[expect(unsafe_code)]
fn capture_seam(component: &ComPtr<IComponent>) -> Option<ComPtr<IRvfStateCapture>> {
    let seam = component.cast::<IRvfStateCapture>()?;
    // SAFETY: `seam` is a live COM interface acquired by QI; reserved
    // arguments are the contract's required zero pair.
    (unsafe { seam.contract_version(0, 0) } == RVF_CAPTURE_CONTRACT_VERSION).then_some(seam)
}

/// Maps a capture-seam `tresult` to the honest error vocabulary.
/// `kInvalidArgument` means the fixture rejected the encoding itself —
/// `InvalidValue`, never a silent success.
fn capture_result(result: tresult) -> Result<(), HostError> {
    if result == kResultOk {
        Ok(())
    } else if result == kInvalidArgument {
        Err(HostError::InvalidValue)
    } else if result == kNotImplemented {
        Err(HostError::Unsupported)
    } else {
        Err(HostError::PluginFailed)
    }
}

/// Smallest blob [`frame_state`] can emit — the two `u32 LE`
/// length headers with both payloads empty. Anything shorter cannot
/// be this adapter's serialization and is foreign input.
const FRAME_HEADER_BYTES: usize = 8;

/// Frames the component/controller payloads into the neutral blob —
/// `[u32 LE comp_len][comp][u32 LE ctrl_len][ctrl]`. Each payload is
/// capped by [`WIRE_MAX_STATE_BYTES`] inside `BridgeStream`, so the
/// `u32` lengths cannot truncate.
pub(crate) fn frame_state(comp: &[u8], ctrl: &[u8]) -> Vec<u8> {
    let mut blob = Vec::with_capacity(8 + comp.len() + ctrl.len());
    blob.extend_from_slice(&u32::try_from(comp.len()).unwrap_or(u32::MAX).to_le_bytes());
    blob.extend_from_slice(comp);
    blob.extend_from_slice(&u32::try_from(ctrl.len()).unwrap_or(u32::MAX).to_le_bytes());
    blob.extend_from_slice(ctrl);
    blob
}

/// Parses the framed blob back into `(component, controller)`
/// payloads — `None` on any malformed shape (short header, length
/// mismatch, trailing bytes). Callers must only feed it blobs of at
/// least [`FRAME_HEADER_BYTES`]; shorter input is foreign state, not
/// a truncated frame.
pub(crate) fn unframe_state(blob: &[u8]) -> Option<(&[u8], &[u8])> {
    let comp_len = u32::from_le_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    let comp_end = 4usize.checked_add(comp_len)?;
    let comp = blob.get(4..comp_end)?;
    let ctrl_len_end = comp_end.checked_add(4)?;
    let ctrl_len = u32::from_le_bytes(blob.get(comp_end..ctrl_len_end)?.try_into().ok()?) as usize;
    let ctrl_end = ctrl_len_end.checked_add(ctrl_len)?;
    let ctrl = blob.get(ctrl_len_end..ctrl_end)?;
    (ctrl_end == blob.len()).then_some((comp, ctrl))
}

/// Runs the VST3 save sequence against the live COM objects:
/// `component.getState` into a fresh `BridgeStream`, then — only for
/// distributed plugins (`single_component == false`) —
/// `controller.getState` into a second stream. Returns the two raw
/// payloads; the caller frames them.
#[expect(unsafe_code)]
fn save_component_state(
    component: &ComPtr<IComponent>,
    controller: Option<&ComPtr<IEditController>>,
    single_component: bool,
) -> Result<(Vec<u8>, Vec<u8>), HostError> {
    let comp_stream = ComWrapper::new(BridgeStream::new());
    let Some(comp_ptr) = comp_stream.to_com_ptr::<IBStream>() else {
        return Err(HostError::PluginFailed);
    };
    let permission = component.cast::<IRvfStatePermission>();
    let before = permission.as_ref().and_then(state_permission_snapshot);
    // SAFETY: `component` is a live `IComponent` owned by the caller;
    // `comp_ptr` is a valid `IBStream` whose `ComWrapper` outlives
    // the call.
    state_result_with_permission(
        unsafe { component.getState(comp_ptr.as_ptr()) },
        before,
        permission.as_ref(),
    )?;
    let comp_bytes = comp_stream.take_bytes();

    if single_component {
        // The component *is* the controller — a second `getState`
        // would re-serialize the same object.
        return Ok((comp_bytes, Vec::new()));
    }
    let Some(controller) = controller else {
        return Err(HostError::PluginFailed);
    };
    let ctrl_stream = ComWrapper::new(BridgeStream::new());
    let Some(ctrl_ptr) = ctrl_stream.to_com_ptr::<IBStream>() else {
        return Err(HostError::PluginFailed);
    };
    // SAFETY: same contract as the component call above.
    state_result(unsafe { controller.getState(ctrl_ptr.as_ptr()) })?;
    Ok((comp_bytes, ctrl_stream.take_bytes()))
}

/// Runs the VST3 restore sequence in the spec's order:
/// `component.setState` → `component.getState` (re-serializes the
/// normalized component state the controller consumes) →
/// `controller.setComponentState` → `controller.setState`.
/// Single-component plugins stop after the component pair — the
/// controller calls have no separate object to drive.
///
/// The calls are not transactional. A later failure returns the
/// originating error without undoing an earlier successful hook.
/// Even the failing hook's side effects are plugin-defined.
///
/// Blobs of at least [`FRAME_HEADER_BYTES`] must parse as this
/// adapter's framing — a corrupt frame is `PluginFailed`. Shorter
/// blobs cannot be our serialization, so they are foreign state
/// delegated to the plugin as the raw component payload: the plugin
/// owns its state format and answers honestly (the stateless
/// fixture's `kNotImplemented` still maps to `Unsupported`, the
/// decline the L1 e2e pins).
#[expect(unsafe_code)]
fn restore_component_state(
    component: &ComPtr<IComponent>,
    controller: Option<&ComPtr<IEditController>>,
    single_component: bool,
    blob: &[u8],
) -> Result<(), HostError> {
    let (comp_bytes, ctrl_bytes) = if blob.len() < FRAME_HEADER_BYTES {
        (blob, &[][..])
    } else {
        let Some((comp, ctrl)) = unframe_state(blob) else {
            return Err(HostError::PluginFailed);
        };
        (comp, ctrl)
    };
    let comp_in = ComWrapper::new(BridgeStream::from_bytes(comp_bytes.to_vec()));
    let Some(comp_in_ptr) = comp_in.to_com_ptr::<IBStream>() else {
        return Err(HostError::PluginFailed);
    };
    let permission = component.cast::<IRvfStatePermission>();
    let before = permission.as_ref().and_then(state_permission_snapshot);
    // SAFETY: `component` is a live `IComponent`; `comp_in_ptr` is a
    // valid `IBStream` positioned at 0 holding `comp_bytes`.
    state_result_with_permission(
        unsafe { component.setState(comp_in_ptr.as_ptr()) },
        before,
        permission.as_ref(),
    )?;

    let norm = ComWrapper::new(BridgeStream::new());
    let Some(norm_ptr) = norm.to_com_ptr::<IBStream>() else {
        return Err(HostError::PluginFailed);
    };
    let before = permission.as_ref().and_then(state_permission_snapshot);
    // SAFETY: same contract — `norm_ptr` is the `getState` target.
    state_result_with_permission(
        unsafe { component.getState(norm_ptr.as_ptr()) },
        before,
        permission.as_ref(),
    )?;
    if single_component {
        return Ok(());
    }
    let Some(controller) = controller else {
        return Err(HostError::PluginFailed);
    };
    // Rewind the normalized stream — `getState` left the position at
    // the end and `setComponentState` reads from the start.
    // SAFETY: `norm_ptr` is a valid `IBStream`.
    state_result(unsafe { norm_ptr.seek(0, sdk_enum_i32(kIBSeekSet), ptr::null_mut()) })?;
    // SAFETY: `controller` is a live `IEditController`; `norm_ptr`
    // is a valid `IBStream` at position 0.
    state_result(unsafe { controller.setComponentState(norm_ptr.as_ptr()) })?;

    let ctrl_in = ComWrapper::new(BridgeStream::from_bytes(ctrl_bytes.to_vec()));
    let Some(ctrl_in_ptr) = ctrl_in.to_com_ptr::<IBStream>() else {
        return Err(HostError::PluginFailed);
    };
    // SAFETY: `controller` is live; `ctrl_in_ptr` holds `ctrl_bytes`
    // at position 0.
    state_result(unsafe { controller.setState(ctrl_in_ptr.as_ptr()) })
}

impl ErasedControlPlugin for Vst3ControlPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        self.descriptor
    }

    fn params(&self) -> &[ParamInfo] {
        self.params
    }

    /// `enumerate_parameters` → `scan_parameter_rows` on the live
    /// controller, then publishes the resolved routing ids into the
    /// shared cell the control owner snapshots before handoff (the
    /// [`Vst3Shared::routing_param_ids`] hand-off — non-RT both ends).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] before `init` or when the scan
    /// declines.
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        let controller = self.shared.objects().controller.clone();
        let controller = controller.as_ref().ok_or(HostError::PluginFailed)?;
        let rows = scan_parameter_rows(controller)?;
        self.shared
            .set_routing_param_ids(rows.iter().map(|row| row.id).collect());
        Ok(rows)
    }

    /// The cached faithful ABI bus projection captured at successful
    /// `init` — input buses then output buses, each in ABI index order.
    /// `None` before initialization and whenever any part of the ABI
    /// query/projection was inconsistent or unrepresentable.
    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.bus_cache.as_deref()
    }

    /// `init` → `createInstance`(component CID) → `IComponent` +
    /// `IAudioProcessor` → `getControllerClassId` →
    /// `createInstance`(controller CID) — or `cast` on the component
    /// itself when it reports its own CID (single-component plugin)
    /// → `initialize(context)` (once for a shared object) →
    /// `setComponentHandler`. `create()` never instantiates.
    ///
    /// The live COM objects are published into [`Vst3Shared::objects`]
    /// on success — the owner negotiates the audio handoff in
    /// `prepare_control`, and `Drop` reads them for
    /// the lifecycle descent. A failed `init` leaves the cell empty
    /// and the phase `Dormant`, exactly like the combined instance.
    ///
    /// **RT contract:** non-RT only — instantiates the COM objects.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] on a second `init` or when any step
    /// of the chain declines; partially-initialized objects are
    /// best-effort `terminate`d and released before returning.
    #[expect(unsafe_code)]
    fn init(&mut self) -> Result<(), HostError> {
        if self.shared.phase() != Phase::Dormant {
            return Err(HostError::PluginFailed);
        }
        let Some(factory) = self.shared.library.factory.as_ref() else {
            return Err(HostError::PluginFailed);
        };
        // SAFETY: `factory` is a live `IPluginFactory`; out-params are
        // valid; returned pointers become owned `ComPtr`s released on
        // scope exit — nothing leaks across an early return.
        unsafe {
            let Some(component) = create_instance::<IComponent>(factory, &self.cid) else {
                return Err(HostError::PluginFailed);
            };
            let Some(processor) = component.cast::<IAudioProcessor>() else {
                return Err(HostError::PluginFailed);
            };
            let mut controller_cid: TUID = [0; 16];
            if component.getControllerClassId(&raw mut controller_cid) != kResultOk {
                return Err(HostError::PluginFailed);
            }
            // A component reporting its own CID is a single-component
            // plugin — `IEditController` lives on the same object, so
            // `cast` resolves it. `createInstance` by the shared CID
            // would fabricate a disconnected controller clone.
            let single_component = controller_cid == self.cid;
            let Some(controller) = (if single_component {
                component.cast::<IEditController>()
            } else {
                create_instance::<IEditController>(factory, &controller_cid)
            }) else {
                return Err(HostError::PluginFailed);
            };
            let host_app = ComWrapper::new(BridgeHostApplication);
            let Some(context) = host_app.as_com_ref::<FUnknown>() else {
                return Err(HostError::PluginFailed);
            };
            if component.initialize(context.as_ptr()) != kResultOk {
                return Err(HostError::PluginFailed);
            }
            // A shared object is initialized once — a second
            // `initialize` on it may legitimately decline.
            if !single_component && controller.initialize(context.as_ptr()) != kResultOk {
                // The component reached `Initialized` — reverse it.
                let _ = component.terminate();
                return Err(HostError::PluginFailed);
            }
            let handler = ComWrapper::new(BridgeComponentHandler::new(
                Arc::clone(&self.dirty_notices),
                Arc::clone(&self.param_notices),
                Arc::clone(&self.shared.facts),
            ));
            let Some(handler_ptr) = handler.to_com_ptr::<IComponentHandler>() else {
                if !single_component {
                    let _ = controller.terminate();
                }
                let _ = component.terminate();
                return Err(HostError::PluginFailed);
            };
            if controller.setComponentHandler(handler_ptr.as_ptr()) != kResultOk {
                if !single_component {
                    let _ = controller.terminate();
                }
                let _ = component.terminate();
                return Err(HostError::PluginFailed);
            }
            // Distributed plugins: the spec makes the host connect the
            // component and controller `IConnectionPoint`s in both
            // directions — a controller that never sees its component
            // can legitimately refuse `createView`. Single-component
            // plugins expose no pair to connect.
            let mut component_cp = None;
            let mut controller_cp = None;
            if !single_component {
                let c_cp = component.cast::<IConnectionPoint>();
                let e_cp = controller.cast::<IConnectionPoint>();
                if let (Some(c), Some(e)) = (c_cp, e_cp) {
                    if c.connect(e.as_ptr()) != kResultOk || e.connect(c.as_ptr()) != kResultOk {
                        let _ = e.disconnect(c.as_ptr());
                        let _ = c.disconnect(e.as_ptr());
                        let _ = controller.terminate();
                        let _ = component.terminate();
                        return Err(HostError::PluginFailed);
                    }
                    component_cp = Some(c);
                    controller_cp = Some(e);
                }
            }
            // `IMidiMapping` lives on the edit controller (a
            // single-component plugin answers through the same
            // object). `None` is honest — the plugin declares no
            // CC→parameter routing and every MIDI event keeps the
            // ordinary event path.
            let midi_mapping = controller.cast::<IMidiMapping>();
            let bus_cache = enumerate_bus_table(&component, &processor);
            // Publish the live objects for negotiation and teardown. The host
            // context must outlive the plugin objects — the plugin may
            // retain it past `initialize`, so `host_app` publishes last
            // (its `ComPtr` keeps the bridge object alive).
            {
                let mut objects = self.shared.objects();
                objects.component = Some(component);
                objects.processor = Some(processor);
                objects.controller = Some(controller);
                objects.single_component = single_component;
                objects.handler = Some(handler_ptr);
                objects.component_cp = component_cp;
                objects.controller_cp = controller_cp;
                objects.midi_mapping = midi_mapping;
                objects.host_app = host_app.to_com_ptr::<IHostApplication>();
            }
            self.bus_cache = bus_cache;
            self.owner = Some(std::thread::current().id());
            self.shared.set_phase(Phase::Initialized);
            Ok(())
        }
    }

    /// Non-RT control owner: negotiate f32 setup while inactive, then
    /// activate and snapshot routing. No foreign method holds the object lock.
    #[expect(unsafe_code)]
    fn prepare_control(&mut self, config: &ProcessConfig) -> Result<(), PrepareError> {
        self.shared.facts.clear();
        if self.shared.phase() != Phase::Initialized
            || self.owner != Some(std::thread::current().id())
        {
            return Err(PrepareError::ActivationFailed);
        }
        if config.max_frames() > WIRE_MAX_FRAMES {
            return Err(PrepareError::UnsupportedConfig);
        }
        let (component, processor, mapping) = {
            let objects = self.shared.objects();
            (
                objects.component.clone(),
                objects.processor.clone(),
                objects.midi_mapping.clone(),
            )
        };
        let (Some(component), Some(processor)) = (component, processor) else {
            return Err(PrepareError::ActivationFailed);
        };
        let sample_size = sdk_enum_i32(SymbolicSampleSizes_::kSample32);
        let mut setup = ProcessSetup {
            processMode: sdk_enum_i32(ProcessModes_::kRealtime),
            symbolicSampleSize: sample_size,
            maxSamplesPerBlock: i32::try_from(config.max_frames())
                .map_err(|_| PrepareError::UnsupportedConfig)?,
            sampleRate: f64::from(config.sample_rate().get()),
        };
        // SAFETY: initialized interfaces stay live via the clones; setup is
        // writable for the duration of the call on the initialization owner.
        unsafe {
            if processor.canProcessSampleSize(sample_size) != kResultTrue {
                return Err(PrepareError::UnsupportedConfig);
            }
            if processor.setupProcessing(&raw mut setup) != kResultOk {
                return Err(PrepareError::ActivationFailed);
            }
            // UI thread + Setup Done: neither getter belongs in the audio handoff.
            self.shared.facts.stage(*config, || {
                (
                    Ok(ProcessorLatency::Reported(processor.getLatencySamples())),
                    vst_tail(Some(processor.getTailSamples())),
                )
            });
            if component.setActive(1) != kResultOk {
                self.shared.facts.clear();
                return Err(PrepareError::ActivationFailed);
            }
        }
        // From here even an interrupted handoff requires owner deactivation.
        self.shared.set_phase(Phase::Activating);
        let prepared = PreparedActivation {
            config: *config,
            processor,
            in_channels: bus_channel_count(&component, sdk_enum_i32(BusDirections_::kInput))
                .unwrap_or(CHANNELS_PER_BUS),
            out_channels: bus_channel_count(&component, sdk_enum_i32(BusDirections_::kOutput))
                .unwrap_or(CHANNELS_PER_BUS),
            midi_map: mapping.as_ref().map(MidiAssignmentTable::capture),
            routing: self.shared.routing_param_ids(),
        };
        self.shared.objects().prepared = Some(prepared);
        Ok(())
    }

    /// The control half of `deactivate` — `IComponent::setActive(0)`
    /// and the `Activated` or failed-handoff `Activating` descent. Runs after the audio
    /// face's `deactivate_audio` has released the processor and RT
    /// scratch (the [`FacesPlugin`](ruviform_plugin_core) order), so
    /// the component is no longer processing when it deactivates.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] when the instance is not `Activated`
    /// or `setActive` declines.
    #[expect(unsafe_code)]
    fn deactivate_control(&mut self) -> Result<(), HostError> {
        self.shared.facts.clear();
        if !matches!(self.shared.phase(), Phase::Activated | Phase::Activating)
            || self.owner != Some(std::thread::current().id())
        {
            return Err(HostError::PluginFailed);
        }
        // A cancelled handoff is never available again, even if setActive
        // declines. Drop retries descent but may not terminate a live object.
        let pending = self.shared.objects().prepared.take();
        drop(pending);
        let component = self.shared.objects().component.clone();
        let Some(component) = component else {
            return Err(HostError::PluginFailed);
        };
        // SAFETY: `component` is a live `IComponent`; the audio face has
        // already stopped processing and released its scratch.
        if unsafe { component.setActive(0) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        self.shared.set_phase(Phase::Initialized);
        Ok(())
    }

    /// `save_state` → `IComponent::getState` (+ `IEditController::
    /// getState` for distributed plugins) through bridge-owned
    /// `IBStream`s, framed as `[u32 LE comp_len][comp][u32 LE
    /// ctrl_len][ctrl]` (design
    /// `f0fccbd03243:docs/designs/issue-630-adapter-state-bridge.md`).
    ///
    /// **RT contract:** non-RT only — the stream `Vec`s allocate
    /// inside this call and never touch the `process` path.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] before `init` or on a plugin
    /// state failure; [`HostError::Unsupported`] when the plugin
    /// answers `kNotImplemented` — the honest capability decline.
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        if self.shared.phase() < Phase::Initialized {
            // Same bad-state convention as `open_gui` — the state
            // verbs are only legal on an initialized component.
            return Err(HostError::PluginFailed);
        }
        let (component, controller, single_component) = {
            let objects = self.shared.objects();
            (
                objects.component.clone(),
                objects.controller.clone(),
                objects.single_component,
            )
        };
        let Some(component) = component else {
            return Err(HostError::PluginFailed);
        };
        let (comp, ctrl) = save_component_state(&component, controller.as_ref(), single_component)?;
        Ok(frame_state(&comp, &ctrl))
    }

    /// `restore_state` → the VST3-documented sequence
    /// `component.setState` → `component.getState` →
    /// `controller.setComponentState` → `controller.setState`
    /// (single-component plugins run the component pair only).
    ///
    /// This sequence is not atomic. A controller failure may follow
    /// successful component mutation and controller mirroring; neither
    /// error nor success of an earlier hook implies rollback.
    ///
    /// **RT contract:** non-RT only — may allocate.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] before `init`, on a corrupt
    /// adapter frame, or on a plugin state failure;
    /// [`HostError::Unsupported`] on `kNotImplemented`. Blobs too
    /// short to be this adapter's framing are foreign state and are
    /// delegated to the plugin unchanged.
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.shared.facts.invalidate_generation();
        if self.shared.phase() < Phase::Initialized {
            return Err(HostError::PluginFailed);
        }
        let (component, controller, single_component) = {
            let objects = self.shared.objects();
            (
                objects.component.clone(),
                objects.controller.clone(),
                objects.single_component,
            )
        };
        let Some(component) = component else {
            return Err(HostError::PluginFailed);
        };
        restore_component_state(&component, controller.as_ref(), single_component, state)
    }

    /// `state_capture_capability` — `Declared` only when the live
    /// component object exposes the fixture-private `IRvfStateCapture`
    /// seam and its version handshake succeeds. Standard state verbs,
    /// other ruviform-private seams and uninitialized instances never
    /// promote to `Declared`.
    fn state_capture_capability(&self) -> StateCaptureCapability {
        if self.shared.phase() < Phase::Initialized {
            return StateCaptureCapability::unsupported();
        }
        let component = self.shared.objects().component.clone();
        let Some(component) = component else {
            return StateCaptureCapability::unsupported();
        };
        if capture_seam(&component).is_some() {
            StateCaptureCapability::declared()
        } else {
            StateCaptureCapability::unsupported()
        }
    }

    /// `begin_state_capture` — passes the host-minted context through
    /// to the fixture-private seam unchanged. The adapter never mints,
    /// reuses or validates tokens; acknowledgement failure surfaces as
    /// the seam's defined error mapping.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when the seam is absent or its
    /// version is unsupported; [`HostError::PluginFailed`] before
    /// `init` or on a seam failure; [`HostError::InvalidValue`] when
    /// the encoding itself cannot be represented.
    #[expect(unsafe_code)]
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError> {
        if self.shared.phase() < Phase::Initialized {
            return Err(HostError::PluginFailed);
        }
        let component = self.shared.objects().component.clone();
        let Some(component) = component else {
            return Err(HostError::PluginFailed);
        };
        let Some(seam) = capture_seam(&component) else {
            return Err(HostError::Unsupported);
        };
        let token = context.token();
        let (Some(scope), Some(boundary)) = (
            capture_scope_abi(token.scope()),
            capture_boundary_abi(context.boundary()),
        ) else {
            return Err(HostError::InvalidValue);
        };
        // SAFETY: `seam` is a live interface acquired by QI; reserved
        // is the contract's required zero.
        let result = unsafe {
            seam.begin_state_capture(
                token.generation(),
                token.nonce(),
                scope,
                boundary,
                token.expires_at_ticks(),
                0,
            )
        };
        capture_result(result)
    }

    /// `capture_state_with_agreement` — requests the exact echo through
    /// the seam, verifies it field-by-field, then reads the state bytes
    /// through the standard state verbs so capture bytes are
    /// byte-identical to `save_state`. An echo mismatch, seam failure
    /// or byte failure is never collapsed into success.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when the seam is absent;
    /// [`HostError::PluginFailed`] on echo mismatch, seam failure or
    /// byte-capture failure; [`HostError::InvalidValue`] when the
    /// encoding cannot be represented.
    #[expect(unsafe_code)]
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        if self.shared.phase() < Phase::Initialized {
            return Err(HostError::PluginFailed);
        }
        let token = context.token();
        let (Some(scope), Some(boundary)) = (
            capture_scope_abi(token.scope()),
            capture_boundary_abi(context.boundary()),
        ) else {
            return Err(HostError::InvalidValue);
        };
        {
            let component = self.shared.objects().component.clone();
            let Some(component) = component else {
                return Err(HostError::PluginFailed);
            };
            let Some(seam) = capture_seam(&component) else {
                return Err(HostError::Unsupported);
            };
            let mut echo_generation = 0_u64;
            let mut echo_nonce = 0_u64;
            let mut echo_scope = 0_u32;
            let mut echo_expires = 0_u64;
            // SAFETY: `seam` is a live interface acquired by QI; the out
            // pointers are live stack slots for the call's duration.
            let result = unsafe {
                seam.capture_state_echo(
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
            capture_result(result)?;
            if echo_generation != token.generation()
                || echo_nonce != token.nonce()
                || echo_scope != scope
                || echo_expires != token.expires_at_ticks()
            {
                return Err(HostError::PluginFailed);
            }
        }
        let bytes = self.save_state()?;
        Ok(StateCaptureResponse { bytes, token })
    }

    /// `open_gui` → `createView("editor")` →
    /// `isPlatformTypeSupported` → `setFrame(BridgePlugFrame)` →
    /// `attached(parent)` — Windows `HWND` only; other platforms and
    /// editor-less plugins answer `Unsupported` (design
    /// `f0fccbd03243:docs/designs/issue-389-vst3-l0-editor-attach.md` D1/D4/D6).
    ///
    /// **Thread contract:** non-RT — must run on the thread owning
    /// the parent HWND's message pump (the L0 caller's UI thread, or
    /// the runner's marshaled UI thread); the adapter owns no pump and
    /// spawns no thread.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] when the instance is not yet
    /// `Initialized`, a view is already open, or a view-creation call
    /// declines; [`HostError::Unsupported`] when no editor view
    /// exists or the platform type is unsupported.
    #[expect(unsafe_code)]
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        if self.shared.phase() < Phase::Initialized {
            // `createView` is only legal on an initialized
            // controller — the same bad-state convention as
            // `init`/`start_processing` misuse.
            return Err(HostError::PluginFailed);
        }
        if self.view.is_some() {
            // One live editor per instance — the session contract's
            // 1:1 rule; a second `open_gui` is a misuse, not a
            // capability answer.
            return Err(HostError::PluginFailed);
        }
        let Some(platform) = EDITOR_PLATFORM_TYPE else {
            return Err(HostError::Unsupported);
        };
        let controller = self.shared.objects().controller.clone();
        let Some(controller) = controller else {
            // `phase >= Initialized` implies `controller` — defensive
            // only (an empty `else` would hide a broken invariant).
            return Err(HostError::PluginFailed);
        };
        // SAFETY: `controller` is a live `IEditController` kept alive
        // by the shared cell and this clone; all calls run on the
        // caller's UI thread per the doc contract. `createView`
        // returns an owned interface pointer (or null) and COM objects
        // released on scope exit below leak nothing.
        let view = unsafe { ComPtr::from_raw(controller.createView(ViewType::kEditor)) };
        let Some(view) = view else {
            // `createView` null — the plugin ships no editor.
            return Err(HostError::Unsupported);
        };
        if unsafe { view.isPlatformTypeSupported(platform) } != kResultTrue {
            return Err(HostError::Unsupported);
        }
        let frame_wrapper = ComWrapper::new(BridgePlugFrame {
            request_sink: Arc::clone(&self.gui_request_sink),
        });
        let Some(frame) = frame_wrapper.to_com_ptr::<IPlugFrame>() else {
            return Err(HostError::PluginFailed);
        };
        // `parent.payload()` is the redeemed raw platform handle — re-widened
        // inside the OS adapter boundary only; `generation` is issuer
        // metadata the OS layer never interprets.
        let parent_ptr = parent.payload() as *mut c_void;
        if unsafe { view.setFrame(frame.as_ptr()) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        if unsafe { view.attached(parent_ptr, platform) } != kResultOk {
            let _ = unsafe { view.setFrame(ptr::null_mut()) };
            return Err(HostError::PluginFailed);
        }
        self.gui_seq = self.gui_seq.wrapping_add(1);
        self.plug_frame = Some(frame);
        self.gui_parent = Some(parent);
        self.gui_attached = true;
        self.view = Some(view);
        Ok(GuiHandle::new(self.gui_seq))
    }

    /// `close_gui` → `removed()` → release view + frame.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open — closing an
    /// unopened GUI is not a no-op success.
    fn close_gui(&mut self) -> Result<(), HostError> {
        if self.view.is_none() {
            return Err(HostError::Unsupported);
        }
        self.close_view();
        Ok(())
    }

    #[expect(unsafe_code)]
    fn can_resize_docked_gui(&mut self) -> bool {
        self.gui_attached
            && self.view.as_ref().is_some_and(|view| {
                // SAFETY: the retained view is attached on this control thread.
                unsafe { view.canResize() == kResultTrue }
            })
    }

    fn can_focus_docked_gui(&mut self) -> bool {
        // onFocus is part of IPlugView itself, independent of canResize.
        self.gui_attached && self.view.is_some()
    }

    fn can_toggle_docked_gui(&mut self) -> bool {
        self.gui_attached && self.view.is_some() && self.gui_parent.is_some()
    }

    /// `set_gui_size` → `canResize` gate → `checkSizeConstraint` →
    /// `onSize` — the plugin is asked whether it can resize, its
    /// constraint hook may adjust the rect, and `onSize` carries the
    /// final size. `GuiSize` logical units map 1:1 onto `ViewRect`
    /// pixels — the same documented unit deviation the attach path
    /// already carries (DPI scaling is a later concern).
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open or the plugin
    /// declines resize via `canResize`; [`HostError::PluginFailed`]
    /// when a view call declines.
    #[expect(unsafe_code)]
    #[expect(clippy::cast_possible_truncation)]
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        // SAFETY: `view` is a live `IPlugView`; all calls run on the
        // caller's UI thread per the open_gui thread contract.
        if unsafe { view.canResize() } != kResultTrue {
            return Err(HostError::Unsupported);
        }
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: size.width.round() as i32,
            bottom: size.height.round() as i32,
        };
        if unsafe { view.checkSizeConstraint(&raw mut rect) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        if unsafe { view.onSize(&raw mut rect) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        Ok(())
    }

    /// `set_gui_visibility` — `IPlugView` has no hide/show verb, so
    /// hide is `removed()` and show is `setFrame` + `attached`
    /// re-composition under the stored parent: the plugin's editor
    /// surface is genuinely detached/reattached (UI state held by the
    /// plugin's window is lost on hide — documented in the design).
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open or this
    /// platform has no implemented GUI API; [`HostError::PluginFailed`]
    /// when a view call declines.
    #[expect(unsafe_code)]
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        let Some(parent) = self.gui_parent else {
            return Err(HostError::PluginFailed);
        };
        if visible == self.gui_attached {
            return Ok(());
        }
        if !visible {
            // SAFETY: live `IPlugView` on the caller's UI thread.
            if unsafe { view.removed() } != kResultOk {
                return Err(HostError::PluginFailed);
            }
            self.gui_attached = false;
            return Ok(());
        }
        if let Some(frame) = self.plug_frame.as_ref()
            && unsafe { view.setFrame(frame.as_ptr()) } != kResultOk
        {
            return Err(HostError::PluginFailed);
        }
        // The re-attach platform is the same surface `open_gui` used —
        // re-derived, never stored (the `FIDString` is a raw pointer).
        let Some(platform) = EDITOR_PLATFORM_TYPE else {
            return Err(HostError::Unsupported);
        };
        let parent_ptr = parent.payload() as *mut c_void;
        // SAFETY: live `IPlugView` + live parent HWND on the caller's
        // UI thread — the same contract `open_gui` runs under.
        if unsafe { view.attached(parent_ptr, platform) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        self.gui_attached = true;
        Ok(())
    }

    /// `set_gui_parent` → `removed()` + `attached(new parent)` —
    /// re-parents the open view under a freshly redeemed lease. On an
    /// attach failure the old parent is re-attached best-effort so a
    /// declined re-parent never leaves the view detached.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open or this
    /// platform has no implemented GUI API; [`HostError::PluginFailed`]
    /// when a view call declines.
    #[expect(unsafe_code)]
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        let Some(platform) = EDITOR_PLATFORM_TYPE else {
            return Err(HostError::Unsupported);
        };
        let previous = self.gui_parent;
        if self.gui_attached && unsafe { view.removed() } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        self.gui_attached = false;
        let parent_ptr = parent.payload() as *mut c_void;
        // SAFETY: live `IPlugView` + redeemed parent HWND on the
        // caller's UI thread — the `open_gui` attach contract.
        if unsafe { view.attached(parent_ptr, platform) } != kResultOk {
            // Best-effort restore: a declined re-parent must not
            // strand the view detached under a dead lease.
            if let Some(old_parent) = previous {
                let _ = unsafe { view.attached(old_parent.payload() as *mut c_void, platform) };
            }
            return Err(HostError::PluginFailed);
        }
        self.gui_parent = Some(parent);
        self.gui_attached = true;
        Ok(())
    }

    /// `set_gui_focus` → `IPlugView::onFocus` — forwards the host's
    /// focus flag as the VST3 `TBool` state.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open;
    /// [`HostError::PluginFailed`] when the view declines.
    #[expect(unsafe_code)]
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        // SAFETY: live `IPlugView` on the caller's UI thread — the
        // same contract `open_gui` runs under.
        if unsafe { view.onFocus(TBool::from(focused)) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        Ok(())
    }

    /// `send_gui_key` → `IPlugView::onKeyDown`/`onKeyUp` — the
    /// boundary `GuiKeyEvent` maps onto the VST3 triple: `key` is the
    /// UTF-16 `char16`, `key_code` the VST3 virtual key code, and
    /// `modifiers` the `KeyModifier` bitmask.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open;
    /// [`HostError::InvalidValue`] when `key` does not fit one UTF-16
    /// code unit; [`HostError::PluginFailed`] when the view declines.
    #[expect(unsafe_code)]
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        // `char16` is one UTF-16 code unit — a supplementary-plane
        // `key` cannot be truncated into a surrogate pair the verb
        // does not carry.
        let key = u16::try_from(u32::from(event.key)).map_err(|_| HostError::InvalidValue)?;
        let modifiers = key_modifiers(event.modifiers);
        // SAFETY: live `IPlugView` on the caller's UI thread — the
        // same contract `open_gui` runs under.
        let result = unsafe {
            match event.direction {
                GuiKeyDirection::Down => view.onKeyDown(key, event.key_code, modifiers),
                GuiKeyDirection::Up => view.onKeyUp(key, event.key_code, modifiers),
                // `GuiKeyDirection` is `#[non_exhaustive]` — an
                // unknown direction has no defined VST3 verb.
                _ => return Err(HostError::InvalidValue),
            }
        };
        if result != kResultOk {
            return Err(HostError::PluginFailed);
        }
        Ok(())
    }

    /// `set_gui_focus_target` — the target-parameterized focus verb
    /// (Issue #630 F2). `Editor` is the same destination
    /// `set_gui_focus(true)` names (`onFocus(1)`); `EditorElement`
    /// rides the ruviform-private `IRvfEditorOps` seam — delivery
    /// semantics only, not an OS-focus claim; `HostWindow` moves OS
    /// focus back to the session container HWND stored at attach and
    /// notifies the view via `onFocus(false)` (Windows only — the
    /// same UI-thread contract `open_gui` runs under).
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open, the private
    /// seam is absent, `HostWindow` has no stored parent or runs
    /// off-Windows; [`HostError::PluginFailed`] when a view/seam call
    /// or the container `SetFocus` declines; [`HostError::InvalidValue`]
    /// for an unknown `#[non_exhaustive]` target.
    #[expect(unsafe_code)]
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        match target {
            GuiFocusTarget::Editor => {
                // SAFETY: live `IPlugView` on the caller's UI thread —
                // the same contract `open_gui` runs under.
                if unsafe { view.onFocus(TBool::from(true)) } != kResultOk {
                    return Err(HostError::PluginFailed);
                }
                Ok(())
            }
            GuiFocusTarget::EditorElement { element } => {
                let Some(ops) = view.cast::<IRvfEditorOps>() else {
                    return Err(HostError::Unsupported);
                };
                // SAFETY: `ops` is a live seam pointer QI'd from the
                // open view on the caller's UI thread.
                if unsafe { ops.apply_focus(element, TBool::from(true)) } != kResultOk {
                    return Err(HostError::PluginFailed);
                }
                Ok(())
            }
            GuiFocusTarget::HostWindow => Self::focus_host_window(self.gui_parent, view),
            // `GuiFocusTarget` is `#[non_exhaustive]` — an unknown
            // target has no defined VST3 destination.
            _ => Err(HostError::InvalidValue),
        }
    }

    /// `set_gui_popup` — plugin-owned popup drive through the same
    /// `IRvfEditorOps` seam (Issue #630 P1): `Dialog` reaches the
    /// fixture's `WS_POPUP` surface, `ChildWindow` its `WS_CHILD`
    /// auxiliary surface. Explicit-state and idempotent — the fixture
    /// records transitions only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when no view is open or the seam is
    /// absent; [`HostError::PluginFailed`] when the seam call
    /// declines; [`HostError::InvalidValue`] for an unknown
    /// `#[non_exhaustive]` kind.
    #[expect(unsafe_code)]
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        let Some(view) = self.view.as_ref() else {
            return Err(HostError::Unsupported);
        };
        let kind_code = match kind {
            GuiPopupKind::ChildWindow => POPUP_KIND_CHILD_WINDOW,
            GuiPopupKind::Dialog => POPUP_KIND_DIALOG,
            // `GuiPopupKind` is `#[non_exhaustive]` — an unknown kind
            // has no defined seam code point.
            _ => return Err(HostError::InvalidValue),
        };
        let Some(ops) = view.cast::<IRvfEditorOps>() else {
            return Err(HostError::Unsupported);
        };
        // SAFETY: `ops` is a live seam pointer QI'd from the open
        // view on the caller's UI thread.
        if unsafe { ops.popup(kind_code, TBool::from(open)) } != kResultOk {
            return Err(HostError::PluginFailed);
        }
        Ok(())
    }

    /// `set_gui_request_sink` — stores the session-installed route in
    /// the shared cell `BridgePlugFrame` reads on `resizeView`
    /// (Issue #873). `try_lock` is the defined guard against a
    /// re-entrant install while a request is in flight.
    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        if let Ok(mut slot) = self.gui_request_sink.try_lock() {
            *slot = sink;
        }
    }

    /// `drain_dirty_notices` — moves the shared queue's pending
    /// plugin→host dirty notifications into `out` (Issue #891). A
    /// `try_lock` conflict means a plugin handler call is in flight on
    /// the plugin's thread — the queued notices survive for the next
    /// pull, so the drain yields nothing rather than blocking.
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        if let Ok(mut queue) = self.dirty_notices.try_lock() {
            queue.drain(out);
        }
    }

    /// `drain_param_notices` — moves the shared queue's pending
    /// plugin→host param reports into `out` (Issue #912) under the
    /// same rule as `drain_dirty_notices`: a `try_lock` conflict
    /// leaves the notices queued for the next pull and yields
    /// nothing.
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        if let Ok(mut queue) = self.param_notices.try_lock() {
            queue.drain(out);
        }
    }
    fn processor_latency(&mut self) -> Result<ProcessorLatency, HostError> {
        self.shared.facts.latency()
    }

    fn declared_tail(&mut self) -> Result<DeclaredTail, HostError> {
        if self
            .owner
            .is_some_and(|owner| owner != std::thread::current().id())
        {
            return Err(HostError::PluginFailed);
        }
        let value = self.shared.facts.tail();
        if matches!(value, DeclaredTail::Snapshot(_))
            && self.shared.tail_conflict.load(Ordering::Acquire)
        {
            return Ok(DeclaredTail::Stale);
        }
        Ok(value)
    }

    #[expect(unsafe_code)]
    fn query_live_declared_tail(&mut self) -> Result<DeclaredTail, HostError> {
        let cached = self.declared_tail()?;
        let DeclaredTail::Snapshot(snapshot) = cached else {
            return Ok(cached);
        };
        if self.shared.phase() != Phase::Activated {
            return Ok(DeclaredTail::Unavailable);
        }
        let processor = self
            .shared
            .objects()
            .processor
            .clone()
            .ok_or(HostError::PluginFailed)?;
        // SAFETY: the owning control thread was checked by declared_tail;
        // the cloned interface remains live and processing is quiescent.
        let live = vst_tail(Some(unsafe { processor.getTailSamples() }));
        if live != snapshot.fact {
            self.shared.facts.invalidate_tail();
        }
        // Also reject changes/restart notices received while querying.
        self.declared_tail()
    }

    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.shared.facts.invalidate_tail();
        Ok(())
    }
}

impl PluginProcessor for Vst3Plugin {
    /// `prepare` → control setup then activation, followed by audio
    /// scratch sizing. Both faces run in the same order as
    /// [`FacesPlugin`](ruviform_plugin_core) delegates it. The
    /// in-process single thread calls them back-to-back, so the
    /// ordering guarantee is unchanged.
    ///
    /// **RT contract:** non-RT only — allocates.
    ///
    /// # Errors
    ///
    /// Propagates [`PrepareError`] from whichever half declines.
    fn prepare(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.control.prepare_control(config)?;
        let result = self.audio.prepare_audio(config, context);
        if result.is_err() {
            let _ = self.control.deactivate_control();
        }
        result
    }

    /// `process` → `IAudioProcessor::process(ProcessData)` on the audio
    /// face — see [`Vst3AudioPlugin::process_buffers`] for the input
    /// bounce, direct output wiring, event queues and `processContext`
    /// mapping. Exactly one input bus and one output bus,
    /// `kSample32`, `kRealtime`.
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation, no blocking.
    fn process<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        self.audio
            .process_buffers(inputs, outputs, events, transport, context)
    }

    /// Drains plugin→host reports queued by `process` calls — the
    /// audio face's `pending_reports`.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        self.audio.drain_output_reports(out);
    }

    fn event_loss_stats(&mut self) -> Option<ruviform_plugin_core::EventLossStats> {
        self.audio.event_loss_stats()
    }
}

impl Plugin for Vst3Plugin {
    fn descriptor(&self) -> PluginDescriptor {
        self.control.descriptor()
    }

    fn params(&self) -> &[ParamInfo] {
        self.control.params()
    }

    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        self.control.enumerate_parameters()
    }

    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.control.buses()
    }

    /// `process_host` — the RT entry the host invokes per block.
    /// Forwards straight to the audio face's `process_buffers`, no
    /// erased-view bridging allocation (the same direct path
    /// [`FacesPlugin`](ruviform_plugin_core) takes).
    ///
    /// **RT contract:** RT-suitable — bounded copies into pre-sized
    /// scratch, no allocation, no blocking.
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        self.audio
            .process_buffers(inputs, outputs, events, transport, context)
    }

    fn init(&mut self) -> Result<(), HostError> {
        self.control.init()
    }

    fn start_processing(&mut self) -> Result<(), HostError> {
        self.audio.start_processing()
    }

    fn stop_processing(&mut self) -> Result<(), HostError> {
        self.audio.stop_processing()
    }

    /// `deactivate` → audio `deactivate_audio` (processor + scratch
    /// release) then control `deactivate_control` (`setActive(0)` +
    /// phase descent) — the [`FacesPlugin`](ruviform_plugin_core)
    /// order, preserved on the single in-process thread.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// Propagates [`HostError`] from whichever half declines; on an
    /// audio-half failure the control half is skipped (the component
    /// stays `Activated`, matching the combined `deactivate`'s early
    /// return on a non-`Activated` phase).
    fn deactivate(&mut self) -> Result<(), HostError> {
        self.audio.deactivate_audio()?;
        self.control.deactivate_control()
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.control.save_state()
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.control.restore_state(state)
    }

    fn state_capture_capability(&self) -> StateCaptureCapability {
        self.control.state_capture_capability()
    }

    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError> {
        self.control.begin_state_capture(context)
    }

    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        self.control.capture_state_with_agreement(context)
    }

    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        self.control.open_gui(parent)
    }

    fn close_gui(&mut self) -> Result<(), HostError> {
        self.control.close_gui()
    }

    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        self.control.set_gui_size(size)
    }

    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        self.control.set_gui_visibility(visible)
    }

    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        self.control.set_gui_parent(parent)
    }

    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        self.control.set_gui_focus(focused)
    }

    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        self.control.send_gui_key(event)
    }

    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        self.control.set_gui_focus_target(target)
    }

    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        self.control.set_gui_popup(kind, open)
    }

    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        self.control.set_gui_request_sink(sink);
    }

    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        self.control.drain_gui_requests(out);
    }

    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        self.control.drain_dirty_notices(out);
    }

    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        self.control.drain_param_notices(out);
    }
    fn processor_latency(&mut self) -> Result<ProcessorLatency, HostError> {
        self.control.processor_latency()
    }
    fn declared_tail(&mut self) -> Result<DeclaredTail, HostError> {
        self.control.declared_tail()
    }
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.control.invalidate_tail()
    }
}

/// Maps the boundary [`GuiModifiers`] bitmask onto the VST3
/// `KeyModifier` bitmask (`int16`) — the two layouts do not share
/// bit positions, so the translation is per-flag, not a passthrough.
// `kShiftKey`..`kControlKey` are the binding's wider enum type
// (`KeyModifier = DefaultEnumType`) but the defined VST3 modifier
// bits are 1/2/4/8 — every value fits `int16`, which is exactly
// what `onKeyDown`/`onKeyUp` take.
#[expect(clippy::cast_possible_truncation)]
fn key_modifiers(modifiers: GuiModifiers) -> i16 {
    let mut bits: i16 = 0;
    if modifiers.contains(GuiModifiers::SHIFT) {
        bits |= kShiftKey as i16;
    }
    if modifiers.contains(GuiModifiers::ALTERNATE) {
        bits |= kAlternateKey as i16;
    }
    if modifiers.contains(GuiModifiers::COMMAND) {
        bits |= kCommandKey as i16;
    }
    if modifiers.contains(GuiModifiers::CONTROL) {
        bits |= kControlKey as i16;
    }
    bits
}

// ---------------------------------------------------------------------------
// Editor view platform type
// ---------------------------------------------------------------------------

/// The VST3 platform type string for this OS — `Some` only on
/// Windows (`kPlatformTypeHWND`); other platforms hold `None` so
/// `open_gui` answers the honest `Unsupported` instead of claiming an
/// unverified `NSView`/`X11EmbedWindowID` attach (design
/// `f0fccbd03243:docs/designs/issue-389-vst3-l0-editor-attach.md` D4).
#[cfg(target_os = "windows")]
const EDITOR_PLATFORM_TYPE: Option<vst3::Steinberg::FIDString> =
    Some(vst3::Steinberg::kPlatformTypeHWND);

/// Non-Windows attach is not implemented — see the Windows arm.
#[cfg(not(target_os = "windows"))]
const EDITOR_PLATFORM_TYPE: Option<vst3::Steinberg::FIDString> = None;

// ---------------------------------------------------------------------------
// Win32 focus FFI (GuiFocusTarget::HostWindow)
// ---------------------------------------------------------------------------

/// The two user32 verbs the `HostWindow` focus handoff needs —
/// declared bare because this crate carries no `windows-sys` edge:
/// the adapter's entire Win32 surface is this one handoff, so a
/// two-symbol `#[link]` block is the smallest honest footprint.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
mod win32 {
    use std::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        /// `SetFocus(hwnd)` — moves keyboard focus to `hwnd` inside
        /// the calling thread's input queue.
        fn SetFocus(hwnd: *mut c_void) -> *mut c_void;
        /// `GetFocus()` — the calling thread's focused HWND or null.
        fn GetFocus() -> *mut c_void;
    }

    /// `SetFocus(hwnd)` verified through the `GetFocus()` oracle —
    /// `true` only when the calling thread's focus actually landed on
    /// `hwnd`. The `SetFocus` return is deliberately ignored: it is
    /// the previously focused HWND *or* null, which success also
    /// produces when nothing held focus before.
    pub(super) fn set_focus(hwnd: *mut c_void) -> bool {
        // SAFETY: `hwnd` is the container HWND the session attached
        // us under, on the UI thread that owns it — a dead or
        // foreign-thread handle makes `SetFocus` fail and the oracle
        // answers `false`, which the caller maps to `PluginFailed`.
        unsafe {
            SetFocus(hwnd);
            GetFocus() == hwnd
        }
    }
}

// ---------------------------------------------------------------------------
// Fixture resolution helper (shared with the Task-3 runner / Task-4 E2E)
// ---------------------------------------------------------------------------

/// The workspace-built VST3 fixture's dynamic-library file name:
/// `{DLL_PREFIX}ruviform_plugin_vst3{DLL_SUFFIX}` — the shared
/// convention the L1 runner and the contract tests resolve by.
#[must_use]
pub fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_vst3{}",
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
    use crate::component::GainComponent;
    use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
    use ruviform_media_core::{
        MediaTime, MidiChannel, MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue,
        MusicalTimeInfo, NoteKey,
    };
    // `ParamValue` here is the *neutral* normalized-value type — the
    // named import shadows the `vst3` `f64` alias brought in by
    // `use super::*`.
    use ruviform_plugin_core::{
        Event, EventKind, GuiRequestRefusal, HostInput, HostOutput, ParamEvent, ParamValue,
    };
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use vst3::ComRef;
    use vst3::Steinberg::Vst::{IMidiMappingTrait, RoutingInfo};

    /// rf#1316: the control face is the object the runner marshals to
    /// the UI thread — it must be `Send`. `create_faces` already
    /// enforces this by boxing it as `Box<dyn ErasedControlPlugin>`
    /// (`ErasedControlPlugin: Send`), but pin the concrete type so a
    /// future `!Send` field (`Rc`, a stored `FIDString`, …) fails
    /// compilation here rather than silently breaking the marshal.
    #[test]
    fn control_face_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Vst3ControlPlugin>();
    }

    const FRAMES: usize = 64;
    const FRAMES_U32: u32 = 64;

    /// The test spec's fixture resolution; a missing binary is a
    /// failure, never a silent skip.
    fn fixture_path() -> PathBuf {
        resolve_fixture_path(None).expect("fixture cdylib resolution succeeds")
    }

    fn load_fixture() -> Vst3Library {
        let path = fixture_path();
        Vst3Library::load(&path).expect("fixture dlopen succeeds")
    }

    /// The expected descriptor id — derived at test time from the raw
    /// `GainComponent::CID` bytes (the `uid()` platform-order layout),
    /// independently of the production `tuid_hex` so the hex mapping
    /// is verified, not restated.
    fn expected_id() -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for &byte in &GainComponent::CID {
            let byte = byte.to_ne_bytes()[0];
            out.push(char::from(HEX[(byte >> 4) as usize]));
            out.push(char::from(HEX[(byte & 0x0f) as usize]));
        }
        out
    }

    /// Stereo input pair `0.5 / -0.25` through the fixture and back.
    fn drive_block(
        plugin: &mut dyn ErasedPlugin,
        events: EventList<'_>,
        transport: Option<TransportInfo>,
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
                transport,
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
    fn descriptors_match_fixture_known_values() {
        let library = load_fixture();
        let descriptors = library.descriptors();
        // Exactly one descriptor — the controller class is filtered
        // out (the module declares 2 classes: `Gain` +
        // `Gain Controller`).
        assert_eq!(descriptors.len(), 1);
        let descriptor = descriptors[0];
        let expected = expected_id();
        // The `uid()` byte order is platform-dependent: Windows
        // reverses the first GUID fields; other platforms are
        // big-endian. The literal is a regression pin only — the real
        // check is the `GainComponent::CID` byte derivation.
        #[cfg(target_os = "windows")]
        assert_eq!(expected, "3d2c1b5a5f4e7b6a8c9d0e1f2a3b4c5d");
        #[cfg(not(target_os = "windows"))]
        assert_eq!(expected, "5a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d");
        assert_eq!(descriptor.id, expected);
        assert_eq!(descriptor.name, "Gain");
        assert_eq!(descriptor.vendor, "Ruviform");
        assert_eq!(descriptor.version, "0.0.0");
        // `subCategories` order is preserved.
        assert_eq!(descriptor.features, ["Fx"]);
    }

    #[test]
    fn controller_class_is_not_a_plugin() {
        // `"Component Controller Class"` entries pair with components
        // via `getControllerClassId` — they are never standalone
        // plugins. One class scanned, one factory produced.
        let library = load_fixture();
        assert_eq!(library.descriptors().len(), 1);
        assert_eq!(library.descriptors()[0].name, "Gain");
        assert_eq!(library.factories().len(), 1);
    }

    #[test]
    fn descriptors_are_cached_across_calls() {
        let library = load_fixture();
        let first = library.descriptors();
        let second = library.descriptors();
        // The intern-once cached slice — same pointer, same values, no
        // per-call scan or leak growth.
        assert!(ptr::eq(first.as_ptr(), second.as_ptr()));
        assert_eq!(first, second);
    }

    #[test]
    fn load_missing_path_returns_error() {
        let result = Vst3Library::load("definitely/not/a/plugin.vst3");
        assert!(matches!(result, Err(Vst3HostError::Library(_))));
    }

    #[test]
    fn load_non_vst3_binary_returns_error() {
        // The running test binary is a loadable image without
        // `GetPluginFactory` — a defined `Err`, never a panic.
        let exe = std::env::current_exe().expect("current_exe");
        assert!(matches!(
            Vst3Library::load(&exe),
            Err(Vst3HostError::MissingEntryPoint(_) | Vst3HostError::Library(_))
        ));
    }

    #[test]
    fn factory_reports_cached_descriptor_and_no_sendable() {
        let library = load_fixture();
        let factories = library.factories();
        assert_eq!(factories.len(), 1);
        let factory = &factories[0];
        assert_eq!(factory.descriptor(), library.descriptors()[0]);
        // COM objects hold raw pointers (`!Send`) — the opt-in stays
        // `None`.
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
        // `ParameterInfo.units` — the fixture declares `""`.
        assert_eq!(param.unit, "");
        assert_eq!(param.min_value, 0.0);
        assert_eq!(param.max_value, 1.0);
        assert_eq!(param.default_value, 1.0);
        // `kCanAutomate` → `AUTOMATABLE`.
        assert!(param.flags.contains(ParamFlags::AUTOMATABLE));

        // Post-init and activated — still the same cached table.
        let mut plugin = prepared_plugin();
        assert_eq!(plugin.params()[0], param);
        plugin.stop_processing().expect("stop_processing");
        assert_eq!(plugin.params()[0], param);
    }

    #[test]
    fn lifecycle_roundtrip_processes_passthrough_block() {
        let mut plugin = prepared_plugin();
        let (result, [left, right]) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32), None);
        assert_eq!(result.status, ProcessStatus::Continue);
        // Default gain 1.0 — input carried verbatim.
        assert_eq!(left, vec![0.5_f32; FRAMES]);
        assert_eq!(right, vec![-0.25_f32; FRAMES]);
        plugin.stop_processing().expect("stop_processing");
        // `drop` runs the symmetric teardown — stop (already stopped),
        // setActive(false), terminate on both objects, release.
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
        let (ok, [left, _]) = drive_block(&mut *plugin, list, None);
        assert_eq!(ok.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.125_f32; FRAMES]);
        points[limit - 1] = point(0.0);
        points.push(point(0.0));
        let list = EventList::new(&points, FRAMES_U32).unwrap();
        let (failed, _) = drive_block(&mut *plugin, list, None);
        assert_eq!(failed.status, ProcessStatus::Error);
        let (next, [left, _]) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32), None);
        assert_eq!(next.status, ProcessStatus::Continue);
        assert_eq!(
            left,
            vec![0.125_f32; FRAMES],
            "failed batch must not mutate gain"
        );
    }

    #[test]
    fn param_event_reaches_plugin_normalized() {
        let mut plugin = prepared_plugin();
        // The fixture's normalized/plain domains coincide (identity
        // mapping) — normalized 0.25 → gain 0.25.
        let events = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.25).unwrap(),
            }),
        )];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, right]) = drive_block(&mut *plugin, events, None);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.125_f32; FRAMES]);
        assert_eq!(right, vec![-0.0625_f32; FRAMES]);
    }

    /// Canonical `EventKind::Midi` events translate into
    /// `ProcessData.inputEvents` and the fixture's plugin-side
    /// `collect_incoming` drains them without rejecting the block —
    /// the gain fixture ignores MIDI, so audio stays a passthrough.
    /// Translation correctness itself is covered by `midi::tests`
    /// (both directions + the `IEventList` COM round trip).
    #[test]
    fn midi_events_reach_process_as_input_events() {
        let mut plugin = prepared_plugin();
        let note_on = MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(60).unwrap(),
                velocity: MidiValue::from_u7(100),
            },
        };
        let events = [Event::new(0, EventKind::Midi(note_on))];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, right]) = drive_block(&mut *plugin, events, None);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.5_f32; FRAMES]);
        assert_eq!(right, vec![-0.25_f32; FRAMES]);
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
        let (result, _) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32), None);
        assert_eq!(result.status, ProcessStatus::Error);
    }

    #[test]
    fn oversized_block_is_defined_error() {
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        // Negotiate 32 frames, then drive a 64-frame block.
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 32).unwrap();
        plugin
            .prepare(&config, &mut ProcessContext::new())
            .expect("prepare");
        plugin.start_processing().expect("start_processing");
        let (result, _) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32), None);
        assert_eq!(result.status, ProcessStatus::Error);
    }

    #[test]
    fn drop_mid_processing_completes_teardown() {
        // Dropping while `Processing` runs the pinned teardown:
        // `setProcessing(false)` first (the fixture rejects
        // `setActive(false)` while processing), then
        // `setActive(false)`/`terminate`. `Vst3Plugin::drop` asserts
        // each step's tresult via `debug_assert_eq!` — a wrong order
        // makes the fixture answer `kResultFalse`, which panics here
        // instead of passing silently.
        let mut plugin = prepared_plugin();
        let (result, _) = drive_block(&mut *plugin, EventList::empty(FRAMES_U32), None);
        assert_eq!(result.status, ProcessStatus::Continue);
        drop(plugin);
    }

    #[test]
    fn state_verbs_gate_and_fixture_declines() {
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        // Pre-init — the bad-state refusal, same convention as
        // `open_gui` (phase < Initialized → `PluginFailed`).
        assert_eq!(plugin.save_state(), Err(HostError::PluginFailed));
        assert_eq!(
            plugin.restore_state(&[1, 2, 3]),
            Err(HostError::PluginFailed)
        );
        plugin.init().expect("init");
        // The workspace fixture's state verbs are honest
        // `kNotImplemented` stubs → the defined capability decline
        // (`Unsupported`), never a fabricated success — the answer
        // the L1 e2e pins over the wire.
        assert_eq!(plugin.save_state(), Err(HostError::Unsupported));
        // `[1, 2, 3]` is shorter than the 8-byte frame header, so it
        // is foreign state delegated to the plugin — which declines
        // `kNotImplemented` → `Unsupported`.
        assert_eq!(
            plugin.restore_state(&[1, 2, 3]),
            Err(HostError::Unsupported)
        );
        // A blob long enough to be this adapter's framing but corrupt
        // (`comp_len` exceeds the payload) is rejected before any
        // plugin call → `PluginFailed`.
        let mut corrupt = Vec::new();
        corrupt.extend_from_slice(&100u32.to_le_bytes());
        corrupt.extend_from_slice(b"short");
        assert_eq!(plugin.restore_state(&corrupt), Err(HostError::PluginFailed));
    }

    #[test]
    fn open_gui_before_init_is_plugin_failed() {
        // `phase=Dormant` — `createView` is only legal on an
        // initialized controller, so the pre-init call is the
        // bad-state refusal (`PluginFailed`), not a capability answer
        // (test-spec VA-02).
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        assert_eq!(
            plugin.open_gui(ParentLease::new(0, 0)),
            Err(HostError::PluginFailed)
        );
        // close with nothing open is the honest refusal.
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
    }

    #[test]
    fn open_gui_null_view_is_unsupported() {
        // The workspace fixture's `createView` returns null (no
        // editor shipped) — the adapter maps that to the honest
        // `Unsupported`, not a fabricated success (VA-03).
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        assert_eq!(
            plugin.open_gui(ParentLease::new(0, 0)),
            Err(HostError::Unsupported)
        );
        // The failed open leaves no view: close is the same refusal.
        assert_eq!(plugin.close_gui(), Err(HostError::Unsupported));
        // `drop` now runs `close_view` first — a defined no-op here,
        // then the pinned descent (Initialized → terminate).
    }

    // -------------------------------------------------------------------
    // `IRvfEditorOps` seam verbs — fabricated views over a real library
    // -------------------------------------------------------------------

    /// A fabricated `IPlugView` that also answers the private
    /// `IRvfEditorOps` seam — records each delivery so the verb path
    /// through `Vst3Plugin` is provable headlessly. `decline` makes
    /// the seam verbs answer `kResultFalse` → the adapter's
    /// `PluginFailed` mapping.
    struct SeamView {
        events: RefCell<Vec<String>>,
        decline: Cell<bool>,
    }

    impl Class for SeamView {
        type Interfaces = (IPlugView, IRvfEditorOps);
    }

    macro_rules! view_stubs {
        () => {
            #[expect(unsafe_code)]
            unsafe fn isPlatformTypeSupported(&self, _type: vst3::Steinberg::FIDString) -> tresult {
                kResultTrue
            }
            #[expect(unsafe_code)]
            unsafe fn attached(
                &self,
                _parent: *mut c_void,
                _type: vst3::Steinberg::FIDString,
            ) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn removed(&self) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn onWheel(&self, _distance: f32) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn onKeyDown(&self, _key: u16, _key_code: i16, _mods: i16) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn onKeyUp(&self, _key: u16, _key_code: i16, _mods: i16) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn getSize(&self, _size: *mut ViewRect) -> tresult {
                kResultOk
            }
            #[expect(unsafe_code)]
            unsafe fn setFrame(&self, _frame: *mut IPlugFrame) -> tresult {
                kResultOk
            }
        };
    }

    impl IPlugViewTrait for SeamView {
        view_stubs!();
        #[expect(unsafe_code)]
        unsafe fn canResize(&self) -> tresult {
            if self.decline.get() {
                kResultFalse
            } else {
                kResultTrue
            }
        }
        #[expect(unsafe_code)]
        unsafe fn checkSizeConstraint(&self, rect: *mut ViewRect) -> tresult {
            // SAFETY: the adapter supplies a writable local ViewRect.
            unsafe { (*rect).right = (*rect).right.min(500) };
            kResultOk
        }
        #[expect(unsafe_code)]
        unsafe fn onSize(&self, rect: *mut ViewRect) -> tresult {
            // SAFETY: this is the live constrained rectangle from the adapter.
            let rect = unsafe { &*rect };
            self.events
                .borrow_mut()
                .push(format!("{}x{}", rect.right, rect.bottom));
            kResultOk
        }
        #[expect(unsafe_code)]
        unsafe fn onFocus(&self, state: TBool) -> tresult {
            self.events.borrow_mut().push(format!("f:{state}"));
            kResultOk
        }
    }

    impl IRvfEditorOpsTrait for SeamView {
        #[expect(unsafe_code)]
        unsafe fn apply_focus(&self, element: u32, focused: TBool) -> tresult {
            if self.decline.get() {
                return kResultFalse;
            }
            self.events
                .borrow_mut()
                .push(format!("fe:{element}:{focused}"));
            kResultOk
        }
        #[expect(unsafe_code)]
        unsafe fn popup(&self, kind: u32, open: TBool) -> tresult {
            if self.decline.get() {
                return kResultFalse;
            }
            self.events
                .borrow_mut()
                .push(format!("popup:{kind}:{open}"));
            kResultOk
        }
    }

    /// A fabricated `IPlugView` WITHOUT the seam — the honest
    /// no-capability answer the element/popup arms must map to
    /// `Unsupported`.
    struct PlainView {
        events: RefCell<Vec<String>>,
    }

    impl Class for PlainView {
        type Interfaces = (IPlugView,);
    }

    impl IPlugViewTrait for PlainView {
        view_stubs!();
        #[expect(unsafe_code)]
        unsafe fn onSize(&self, _new_size: *mut ViewRect) -> tresult {
            kResultOk
        }
        #[expect(unsafe_code)]
        unsafe fn canResize(&self) -> tresult {
            kResultTrue
        }
        #[expect(unsafe_code)]
        unsafe fn checkSizeConstraint(&self, _rect: *mut ViewRect) -> tresult {
            kResultOk
        }
        #[expect(unsafe_code)]
        unsafe fn onFocus(&self, state: TBool) -> tresult {
            self.events.borrow_mut().push(format!("f:{state}"));
            kResultOk
        }
    }

    /// A `Vst3Plugin` whose `view` is a fabricated `ComWrapper` view —
    /// bypasses `open_gui` (the workspace fixture's `createView`
    /// returns null) so the seam verb paths are exercisable
    /// headlessly. The returned `ComWrapper` keeps the class data
    /// alive for event inspection.
    fn plugin_with_view<C: Class>(wrapper: &ComWrapper<C>) -> Vst3Plugin {
        let library = load_fixture();
        let factories = library.factories();
        let factory = &factories[0];
        let mut plugin = Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        );
        plugin.control.view = wrapper.to_com_ptr::<IPlugView>();
        plugin
    }

    #[test]
    fn docked_resize_is_per_attachment_and_rechecked_before_negotiation() {
        let view = ComWrapper::new(SeamView {
            events: RefCell::default(),
            decline: Cell::new(false),
        });
        let other = ComWrapper::new(SeamView {
            events: RefCell::default(),
            decline: Cell::new(true),
        });
        let mut a = plugin_with_view(&view);
        let mut b = plugin_with_view(&other);
        assert!(!a.control.can_resize_docked_gui());
        assert!(!a.control.can_focus_docked_gui());
        assert!(!a.control.can_toggle_docked_gui());
        a.control.gui_attached = true;
        b.control.gui_attached = true;
        assert!(b.control.can_focus_docked_gui());
        assert!(a.control.can_resize_docked_gui());
        assert!(!b.control.can_resize_docked_gui());
        assert!(view.events.borrow().is_empty() && other.events.borrow().is_empty());
        let requested = GuiSize {
            width: 601.0,
            height: 347.0,
        };
        a.control.set_gui_size(requested).unwrap();
        view.decline.set(true);
        assert_eq!(
            a.control.set_gui_size(requested),
            Err(HostError::Unsupported)
        );
        assert_eq!(view.events.borrow().as_slice(), ["500x347"]);
    }

    /// `set_gui_focus_target(Editor)` reaches `onFocus(1)` — the same
    /// destination `set_gui_focus(true)` names.
    #[test]
    fn focus_target_editor_uses_on_focus() {
        let wrapper = ComWrapper::new(SeamView {
            events: RefCell::new(Vec::new()),
            decline: Cell::new(false),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(plugin.set_gui_focus_target(GuiFocusTarget::Editor), Ok(()));
        assert_eq!(wrapper.events.borrow().as_slice(), ["f:1"]);
    }

    /// `set_gui_focus_target(EditorElement)` QI'd the seam and
    /// delivered `apply_focus(element, 1)` — delivery semantics, not
    /// an OS-focus claim.
    #[test]
    fn focus_target_element_delivers_seam() {
        let wrapper = ComWrapper::new(SeamView {
            events: RefCell::new(Vec::new()),
            decline: Cell::new(false),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 7 }),
            Ok(())
        );
        assert_eq!(wrapper.events.borrow().as_slice(), ["fe:7:1"]);
    }

    /// `set_gui_popup` maps both `GuiPopupKind`s onto the seam's
    /// `popup(kind, open)` code points.
    #[test]
    fn popup_verbs_deliver_seam_kind_codes() {
        let wrapper = ComWrapper::new(SeamView {
            events: RefCell::new(Vec::new()),
            decline: Cell::new(false),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(plugin.set_gui_popup(GuiPopupKind::Dialog, true), Ok(()));
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::ChildWindow, true),
            Ok(())
        );
        assert_eq!(plugin.set_gui_popup(GuiPopupKind::Dialog, false), Ok(()));
        assert_eq!(
            wrapper.events.borrow().as_slice(),
            [
                format!("popup:{POPUP_KIND_DIALOG}:1"),
                format!("popup:{POPUP_KIND_CHILD_WINDOW}:1"),
                format!("popup:{POPUP_KIND_DIALOG}:0"),
            ]
        );
    }

    /// A view without the seam answers the defined `Unsupported` —
    /// `Editor` still works through plain `onFocus`, so the refusal
    /// is scoped to the seam verbs exactly.
    #[test]
    fn seamless_view_declines_element_and_popups() {
        let wrapper = ComWrapper::new(PlainView {
            events: RefCell::new(Vec::new()),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 1 }),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::Dialog, true),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::ChildWindow, true),
            Err(HostError::Unsupported)
        );
        // The non-seam arm is unaffected.
        assert_eq!(plugin.set_gui_focus_target(GuiFocusTarget::Editor), Ok(()));
        assert_eq!(wrapper.events.borrow().as_slice(), ["f:1"]);
    }

    /// A seam verb the plugin declines (`kResultFalse`) maps to
    /// `PluginFailed` — the plugin's refusal, never a fabricated
    /// success.
    #[test]
    fn declining_seam_is_plugin_failed() {
        let wrapper = ComWrapper::new(SeamView {
            events: RefCell::new(Vec::new()),
            decline: Cell::new(true),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 1 }),
            Err(HostError::PluginFailed)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::Dialog, true),
            Err(HostError::PluginFailed)
        );
    }

    /// No open view — every new verb answers `Unsupported`, the same
    /// gate `set_gui_focus`/`send_gui_key` carry.
    #[test]
    fn editor_verbs_without_view_are_unsupported() {
        let library = load_fixture();
        let factories = library.factories();
        let factory = &factories[0];
        let mut plugin = Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        );
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::Editor),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::EditorElement { element: 1 }),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::HostWindow),
            Err(HostError::Unsupported)
        );
        assert_eq!(
            plugin.set_gui_popup(GuiPopupKind::Dialog, true),
            Err(HostError::Unsupported)
        );
    }

    /// `HostWindow` without a stored parent lease is `Unsupported`
    /// on every OS; on Windows a dead lease payload fails the
    /// `GetFocus` oracle → `PluginFailed` (off-Windows the whole arm
    /// is `Unsupported` before any OS call).
    #[test]
    fn host_window_focus_requires_a_stored_parent() {
        let wrapper = ComWrapper::new(SeamView {
            events: RefCell::new(Vec::new()),
            decline: Cell::new(false),
        });
        let mut plugin = plugin_with_view(&wrapper);
        assert_eq!(
            plugin.set_gui_focus_target(GuiFocusTarget::HostWindow),
            Err(HostError::Unsupported)
        );

        #[cfg(target_os = "windows")]
        {
            // A stored lease whose payload is not a live HWND — the
            // `GetFocus` oracle answers `false` → `PluginFailed`, and
            // the plugin sees no `onFocus(false)` notification.
            plugin.control.gui_parent = Some(ParentLease::new(0, 0xDEAD));
            assert_eq!(
                plugin.set_gui_focus_target(GuiFocusTarget::HostWindow),
                Err(HostError::PluginFailed)
            );
            assert!(wrapper.events.borrow().is_empty());
        }
    }

    #[test]
    fn prepare_rejects_frames_above_wire_ceiling() {
        // `max_frames` sizes the per-instance scratch — above the wire
        // protocol's `WIRE_MAX_FRAMES` ceiling `prepare` answers a
        // defined `UnsupportedConfig` instead of allocating.
        let library = load_fixture();
        let factories = library.factories();
        let mut plugin = factories[0].create();
        plugin.init().expect("init");
        let config =
            ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, WIRE_MAX_FRAMES + 1).unwrap();
        assert_eq!(
            plugin.prepare(&config, &mut ProcessContext::new()),
            Err(PrepareError::UnsupportedConfig)
        );
    }

    #[test]
    fn transport_snapshot_maps_to_process_context() {
        // The `Some(transport)` arm of `map_process_context` — every
        // other test drives `None`, so the mapping is pinned
        // field-by-field here. A `MediaTime` already in the 48 kHz
        // base converts 1:1; PPQ fields are `ticks / 960`; the flag
        // set is asserted exactly (no `kContTimeValid`).
        let base = TimeBase::sample_rate(48_000).unwrap();
        let transport = TransportInfo::new(TransportStatus::Playing, MediaTime::new(96_000, base))
            .with_musical(MusicalTimeInfo {
                position_ticks: 1_920,
                bar_start_tick: 960,
                bpm_milli: 120_500,
                ppqn: 960,
                sig_num: 3,
                sig_den: 4,
            });
        let context =
            map_process_context(Some(transport), 48_000).expect("Some transport maps to a context");
        let expected = (ProcessContext_::StatesAndFlags_::kPlaying
            | ProcessContext_::StatesAndFlags_::kProjectTimeMusicValid
            | ProcessContext_::StatesAndFlags_::kTempoValid
            | ProcessContext_::StatesAndFlags_::kTimeSigValid
            | ProcessContext_::StatesAndFlags_::kBarPositionValid) as u32;
        assert_eq!(context.state, expected);
        assert!((context.sampleRate - 48_000.0).abs() < f64::EPSILON);
        assert_eq!(context.projectTimeSamples, 96_000);
        // `continousTimeSamples` stays zero — `position()` is the
        // playhead, not engine-continuous time, so `kContTimeValid`
        // is never raised (see `map_process_context`).
        assert_eq!(context.continousTimeSamples, 0);
        assert!((context.projectTimeMusic - 2.0).abs() < f64::EPSILON);
        assert!((context.barPositionMusic - 1.0).abs() < f64::EPSILON);
        assert!((context.tempo - 120.5).abs() < f64::EPSILON);
        assert_eq!(context.timeSigNumerator, 3);
        assert_eq!(context.timeSigDenominator, 4);
        assert!(map_process_context(None, 48_000).is_none());
    }

    #[test]
    fn process_with_transport_snapshot_is_defined() {
        // `Some(transport)` through `process` — the non-null
        // `processContext` path round-trips the fixture's own mapping
        // (`component.rs::transport`) without rejection; output stays
        // the defined gain-1.0 passthrough.
        let mut plugin = prepared_plugin();
        let base = TimeBase::sample_rate(48_000).unwrap();
        let transport = TransportInfo::new(TransportStatus::Playing, MediaTime::new(1_024, base));
        let (result, [left, right]) =
            drive_block(&mut *plugin, EventList::empty(FRAMES_U32), Some(transport));
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.5_f32; FRAMES]);
        assert_eq!(right, vec![-0.25_f32; FRAMES]);
    }

    /// Issue #253 (b): the fixture controller's `IMidiMapping` routes
    /// volume CC 7 through `inputParameterChanges` — the canonical
    /// `ControlChange` scales the block instead of reaching the
    /// plugin as an ordinary MIDI event.
    #[test]
    #[expect(clippy::cast_possible_truncation)]
    fn imidi_mapping_routes_volume_cc_to_gain_param() {
        let mut plugin = prepared_plugin();
        let cc = MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::ControlChange {
                controller: MidiController::new(7).unwrap(),
                value: MidiValue::from_u7(63),
            },
        };
        let events = [Event::new(0, EventKind::Midi(cc))];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, right]) = drive_block(&mut *plugin, events, None);
        assert_eq!(result.status, ProcessStatus::Continue);
        // `IMidiMapping` semantics: CC 7 → normalized `63/127`.
        let gain = (63.0_f64 / 127.0) as f32;
        assert_eq!(left, vec![0.5_f32 * gain; FRAMES]);
        assert_eq!(right, vec![-0.25_f32 * gain; FRAMES]);
        // The routed event produced the fixture's applied-value
        // report — proof it arrived as a parameter, not a MIDI event.
        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].frame_offset(), 0);
        let EventKind::ParamValue(param) = reports[0].kind() else {
            panic!("routed CC must surface as a ParamValue report");
        };
        assert_eq!(param.param_id, ParamId(0));
    }

    /// An unmapped controller keeps the ordinary MIDI path: the
    /// fixture ignores it (passthrough audio) and nothing reports.
    #[test]
    fn unmapped_cc_passes_through_without_param_routing() {
        let mut plugin = prepared_plugin();
        let cc = MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::ControlChange {
                controller: MidiController::new(20).unwrap(),
                value: MidiValue::from_u7(100),
            },
        };
        let events = [Event::new(0, EventKind::Midi(cc))];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, right]) = drive_block(&mut *plugin, events, None);
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(left, vec![0.5_f32; FRAMES]);
        assert_eq!(right, vec![-0.25_f32; FRAMES]);
        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports, Vec::<Event>::new());
    }

    #[test]
    fn reports_preserve_block_and_same_offset_order_across_drain() {
        let mut plugin = prepared_plugin();
        let make = |offset, key| {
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
        // The fixture echoes NoteOn; unrelated keys expose ordering
        // independently of the plugin's voice handling.
        let first = [make(3, 60), make(3, 61)];
        let second = [make(0, 60), make(0, 62)];
        for block in [&first[..], &second[..]] {
            let events = EventList::new(block, FRAMES_U32).unwrap();
            let (result, _) = drive_block(&mut *plugin, events, None);
            assert_eq!(result.status, ProcessStatus::Continue);
        }
        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports, [first, second].concat());
        reports.clear();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports, Vec::<Event>::new());
    }

    #[test]
    fn adapter_reports_loss_even_when_process_succeeds() {
        let mut plugin = prepared_plugin();
        let note = Event::new(
            0,
            EventKind::Midi(MidiEvent {
                group: MidiGroup::ZERO,
                channel: MidiChannel::new(0).unwrap(),
                kind: MidiKind::NoteOn {
                    key: NoteKey::new(60).unwrap(),
                    velocity: MidiValue::from_u7(127),
                },
            }),
        );
        let foreign = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(999),
                value: ParamValue::new(0.5).unwrap(),
            }),
        );
        let events = [note, foreign];
        let list = EventList::new(&events, FRAMES_U32).unwrap();
        assert_eq!(plugin.event_loss_stats().unwrap().input_skipped, 0);
        for _ in 0..=MAX_EVENTS_PER_BLOCK {
            let (result, _) = drive_block(&mut *plugin, list, None);
            assert_eq!(result.status, ProcessStatus::Continue);
        }
        let stats = plugin.event_loss_stats().unwrap();
        assert_eq!(stats.input_skipped, 1025);
        assert_eq!(stats.output_skipped, 1);
        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports.len(), MAX_EVENTS_PER_BLOCK);
        assert_eq!(plugin.event_loss_stats(), Some(stats));
    }

    #[test]
    fn bounded_sort_retains_every_equal_offset_ordinal() {
        let mut scratch = Vec::with_capacity(MAX_EVENTS_PER_BLOCK);
        let mut events: Vec<_> = (0..MAX_EVENTS_PER_BLOCK)
            .map(|index| {
                Event::new(
                    u32::try_from(index % 3).unwrap(),
                    EventKind::ParamValue(ParamEvent {
                        param_id: ParamId(u32::try_from(index).unwrap()),
                        value: ParamValue::new(0.5).unwrap(),
                    }),
                )
            })
            .collect();
        let mut expected = events.clone();
        expected.sort_by_key(|event| event.frame_offset());
        order_report_block(&mut events, &mut scratch);
        assert_eq!(events, expected);
        assert_eq!(scratch.capacity(), MAX_EVENTS_PER_BLOCK);
    }

    /// Issue #253 (c): the fixture's plugin→host reports round-trip —
    /// applied `ParamValue`s echo through `outputParameterChanges`,
    /// `NoteOn`s through `outputEvents`, and the host collects both
    /// into canonical `Event`s via `drain_output_reports`.
    #[test]
    fn plugin_output_reports_drain_as_canonical_events() {
        let mut plugin = prepared_plugin();
        let note_on = MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOn {
                key: NoteKey::new(60).unwrap(),
                velocity: MidiValue::from_u7(100),
            },
        };
        let events = [
            Event::new(
                0,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(0.5).unwrap(),
                }),
            ),
            Event::new(1, EventKind::Midi(note_on)),
        ];
        let events = EventList::new(&events, FRAMES_U32).unwrap();
        let (result, [left, _right]) = drive_block(&mut *plugin, events, None);
        assert_eq!(result.status, ProcessStatus::Continue);
        // The gain parameter applied — `0.5 * 0.5` / `-0.25 * 0.5`.
        assert_eq!(left, vec![0.25_f32; FRAMES]);

        let mut reports = Vec::new();
        plugin.drain_output_reports(&mut reports);
        assert_eq!(reports.len(), 2);
        // Sorted by frame offset: `ParamValue`@0 then `Midi`@1.
        assert_eq!(reports[0].frame_offset(), 0);
        let EventKind::ParamValue(param) = reports[0].kind() else {
            panic!("first report must be the ParamValue echo");
        };
        assert_eq!(param.param_id, ParamId(0));
        assert_eq!(param.value.get(), 0.5);
        assert_eq!(reports[1].frame_offset(), 1);
        let EventKind::Midi(midi) = reports[1].kind() else {
            panic!("second report must be the Midi echo");
        };
        assert!(matches!(midi.kind, MidiKind::NoteOn { .. }));
    }

    // -----------------------------------------------------------------
    // Stateful COM doubles — the in-process oracle for the state
    // bridge (design `issue-630-adapter-state-bridge`). These emulate
    // a *stateful* plugin's verbs; they are not the real-ABI oracle —
    // that arrives with the `test_stateful` fixture slice.
    // -----------------------------------------------------------------

    /// Ordered call log shared by the component/controller doubles —
    /// pins the VST3 state-verb sequence across both objects.
    type CallLog = Rc<RefCell<Vec<&'static str>>>;

    /// Drains an `IBStream` into a `Vec` — the plugin-side read half.
    #[expect(unsafe_code)]
    unsafe fn stream_read_all(state: *mut IBStream) -> Result<Vec<u8>, tresult> {
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else {
            return Err(kInvalidArgument);
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 256];
        loop {
            let mut got = 0i32;
            // SAFETY: `stream` is a valid `IBStream` for the call's
            // duration; `buf` is a live 256-byte destination.
            let result = unsafe {
                stream.read(
                    buf.as_mut_ptr().cast(),
                    i32::try_from(buf.len()).unwrap_or(i32::MAX),
                    &raw mut got,
                )
            };
            if result != kResultOk {
                return Err(result);
            }
            if got <= 0 {
                return Ok(out);
            }
            out.extend_from_slice(&buf[..usize::try_from(got).unwrap_or(0)]);
        }
    }

    /// Writes `bytes` into an `IBStream` — the plugin-side write half.
    #[expect(unsafe_code)]
    unsafe fn stream_write_all(state: *mut IBStream, bytes: &[u8]) -> tresult {
        let Some(stream) = (unsafe { ComRef::from_raw(state) }) else {
            return kInvalidArgument;
        };
        let mut written = 0i32;
        // SAFETY: `stream` is a valid `IBStream`; `bytes` is a live
        // readable slice of the reported length.
        unsafe {
            stream.write(
                bytes.as_ptr() as *mut c_void,
                i32::try_from(bytes.len()).unwrap_or(i32::MAX),
                &raw mut written,
            )
        }
    }

    /// Test-only stateful `IComponent` — `setState` drains the stream
    /// into `stored`, `getState` writes `stored` back, the way a real
    /// plugin's state verbs behave. `state_result` overrides both
    /// verbs' return before touching the stream. The two additional
    /// overrides distinguish readback failure and a mutating set hook
    /// that nevertheless returns an error.
    struct TestStatefulComponent {
        stored: RefCell<Vec<u8>>,
        state_result: Cell<tresult>,
        read_state_result: Cell<tresult>,
        after_set_state_result: Cell<tresult>,
        log: CallLog,
    }

    impl TestStatefulComponent {
        fn new(log: CallLog) -> Self {
            Self {
                stored: RefCell::new(Vec::new()),
                state_result: Cell::new(kResultOk),
                read_state_result: Cell::new(kResultOk),
                after_set_state_result: Cell::new(kResultOk),
                log,
            }
        }
    }

    impl Class for TestStatefulComponent {
        type Interfaces = (IComponent,);
    }

    impl IPluginBaseTrait for TestStatefulComponent {
        #[expect(unsafe_code)]
        unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }

    #[expect(unsafe_code)]
    impl IComponentTrait for TestStatefulComponent {
        unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
            if class_id.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: null-checked above; a CID distinct from any
            // component CID — the distributed-plugin shape.
            unsafe { class_id.write([0x5A; 16]) };
            kResultOk
        }

        unsafe fn setIoMode(&self, _mode: i32) -> tresult {
            kResultOk
        }

        unsafe fn getBusCount(&self, _media_type: i32, _dir: i32) -> i32 {
            0
        }

        unsafe fn getBusInfo(
            &self,
            _media_type: i32,
            _dir: i32,
            _index: i32,
            _bus: *mut BusInfo,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn getRoutingInfo(
            &self,
            _in_info: *mut RoutingInfo,
            _out_info: *mut RoutingInfo,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn activateBus(
            &self,
            _media_type: i32,
            _dir: i32,
            _index: i32,
            _state: u8,
        ) -> tresult {
            kResultOk
        }

        unsafe fn setActive(&self, _state: u8) -> tresult {
            kResultOk
        }

        unsafe fn setState(&self, state: *mut IBStream) -> tresult {
            self.log.borrow_mut().push("component.setState");
            let override_result = self.state_result.get();
            if override_result != kResultOk {
                return override_result;
            }
            match unsafe { stream_read_all(state) } {
                Ok(bytes) => {
                    *self.stored.borrow_mut() = bytes;
                    self.after_set_state_result.get()
                }
                Err(result) => result,
            }
        }

        unsafe fn getState(&self, state: *mut IBStream) -> tresult {
            self.log.borrow_mut().push("component.getState");
            let override_result = self.state_result.get();
            if override_result != kResultOk {
                return override_result;
            }
            let read_result = self.read_state_result.get();
            if read_result != kResultOk {
                return read_result;
            }
            unsafe { stream_write_all(state, &self.stored.borrow()) }
        }
    }

    /// Test-only stateful `IEditController` — mirrors the component
    /// double: `setComponentState` stores the normalized component
    /// payload separately from `controller_state` so tests can prove
    /// the hand-off content, and `log` records the call order.
    struct TestStatefulController {
        component_state: RefCell<Vec<u8>>,
        controller_state: RefCell<Vec<u8>>,
        state_result: Cell<tresult>,
        private_set_state_result: Cell<tresult>,
        log: CallLog,
    }

    impl TestStatefulController {
        fn new(log: CallLog) -> Self {
            Self {
                component_state: RefCell::new(Vec::new()),
                controller_state: RefCell::new(Vec::new()),
                state_result: Cell::new(kResultOk),
                private_set_state_result: Cell::new(kResultOk),
                log,
            }
        }
    }

    impl Class for TestStatefulController {
        type Interfaces = (IEditController,);
    }

    impl IPluginBaseTrait for TestStatefulController {
        #[expect(unsafe_code)]
        unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn terminate(&self) -> tresult {
            kResultOk
        }
    }

    #[expect(unsafe_code)]
    impl IEditControllerTrait for TestStatefulController {
        unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
            self.log.borrow_mut().push("controller.setComponentState");
            let override_result = self.state_result.get();
            if override_result != kResultOk {
                return override_result;
            }
            match unsafe { stream_read_all(state) } {
                Ok(bytes) => {
                    *self.component_state.borrow_mut() = bytes;
                    kResultOk
                }
                Err(result) => result,
            }
        }

        unsafe fn setState(&self, state: *mut IBStream) -> tresult {
            self.log.borrow_mut().push("controller.setState");
            let override_result = self.state_result.get();
            if override_result != kResultOk {
                return override_result;
            }
            let private_result = self.private_set_state_result.get();
            if private_result != kResultOk {
                return private_result;
            }
            match unsafe { stream_read_all(state) } {
                Ok(bytes) => {
                    *self.controller_state.borrow_mut() = bytes;
                    kResultOk
                }
                Err(result) => result,
            }
        }

        unsafe fn getState(&self, state: *mut IBStream) -> tresult {
            self.log.borrow_mut().push("controller.getState");
            let override_result = self.state_result.get();
            if override_result != kResultOk {
                return override_result;
            }
            unsafe { stream_write_all(state, &self.controller_state.borrow()) }
        }

        unsafe fn getParameterCount(&self) -> i32 {
            2
        }

        unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
            if index != 0 || info.is_null() {
                return kResultFalse;
            }
            // SAFETY: the caller supplied writable parameter storage.
            unsafe {
                *info = ParameterInfo {
                    id: 7,
                    title: [0; 128],
                    shortTitle: [0; 128],
                    units: [0; 128],
                    stepCount: 0,
                    defaultNormalizedValue: 0.5,
                    unitId: 0,
                    flags: 0,
                }
            };
            kResultOk
        }

        unsafe fn getParamStringByValue(
            &self,
            _id: ParamID,
            _value_normalized: f64,
            _string: *mut String128,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn getParamValueByString(
            &self,
            _id: ParamID,
            _string: *mut TChar,
            _value_normalized: *mut f64,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn normalizedParamToPlain(&self, _id: ParamID, value_normalized: f64) -> f64 {
            value_normalized
        }

        unsafe fn plainParamToNormalized(&self, _id: ParamID, plain_value: f64) -> f64 {
            plain_value
        }

        unsafe fn getParamNormalized(&self, _id: ParamID) -> f64 {
            0.0
        }

        unsafe fn setParamNormalized(&self, _id: ParamID, _value: f64) -> tresult {
            kResultOk
        }

        unsafe fn setComponentHandler(&self, _handler: *mut IComponentHandler) -> tresult {
            kResultOk
        }

        unsafe fn createView(&self, _name: *const char8) -> *mut IPlugView {
            ptr::null_mut()
        }
    }

    #[test]
    fn incomplete_controller_scan_rejects_the_describable_prefix() {
        let (_, _, _, controller, _) = stateful_pair();
        assert_eq!(parameter_info(&controller, 0).unwrap().id, 7);
        assert_eq!(
            scan_parameter_rows(&controller),
            Err(HostError::PluginFailed)
        );
    }

    /// `stepCount` counts intervals, so the reported level count is
    /// `stepCount + 1`; `kIsList` is an enumeration report; `0` is the
    /// ABI's explicit continuous answer and a negative count stays
    /// unreported rather than repaired.
    #[test]
    fn param_quantization_maps_reported_step_count_and_list() {
        assert_eq!(
            map_param_quantization(0, 0),
            Some(ParamQuantization::Continuous)
        );
        assert_eq!(map_param_quantization(0, 1), ParamQuantization::stepped(2));
        assert_eq!(
            map_param_quantization(0, 127),
            ParamQuantization::stepped(128)
        );
        assert_eq!(
            map_param_quantization(ParameterFlags_::kIsList, 0),
            Some(ParamQuantization::Enumerated)
        );
        // `kIsList` names the kind even when a step count rides along.
        assert_eq!(
            map_param_quantization(ParameterFlags_::kIsList, 3),
            Some(ParamQuantization::Enumerated)
        );
        assert_eq!(map_param_quantization(0, -1), None);
    }

    /// Builds the distributed-plugin pair: a stateful component and
    /// controller sharing one call log.
    fn stateful_pair() -> (
        ComWrapper<TestStatefulComponent>,
        ComPtr<IComponent>,
        ComWrapper<TestStatefulController>,
        ComPtr<IEditController>,
        CallLog,
    ) {
        let log: CallLog = Rc::new(RefCell::new(Vec::new()));
        let comp_wrapper = ComWrapper::new(TestStatefulComponent::new(log.clone()));
        let comp = comp_wrapper
            .to_com_ptr::<IComponent>()
            .expect("component exposes IComponent");
        let ctrl_wrapper = ComWrapper::new(TestStatefulController::new(log.clone()));
        let ctrl = ctrl_wrapper
            .to_com_ptr::<IEditController>()
            .expect("controller exposes IEditController");
        (comp_wrapper, comp, ctrl_wrapper, ctrl, log)
    }

    #[test]
    #[expect(unsafe_code)]
    fn bridge_stream_read_write_seek_tell_roundtrip() {
        let wrapper = ComWrapper::new(BridgeStream::new());
        let stream = wrapper
            .to_com_ptr::<IBStream>()
            .expect("stream exposes IBStream");
        let bytes = b"hello";
        // SAFETY: `stream` is a valid `IBStream` for the call's
        // duration; `bytes` is a live readable slice.
        unsafe {
            let mut written = 0i32;
            assert_eq!(
                stream.write(bytes.as_ptr() as *mut c_void, 5, &raw mut written),
                kResultOk
            );
            assert_eq!(written, 5);
            let mut pos = 0i64;
            assert_eq!(stream.tell(&raw mut pos), kResultOk);
            assert_eq!(pos, 5);
            // Rewind and read the payload back.
            let mut result = 0i64;
            assert_eq!(
                stream.seek(0, sdk_enum_i32(kIBSeekSet), &raw mut result),
                kResultOk
            );
            assert_eq!(result, 0);
            let mut buf = [0u8; 16];
            let mut got = 0i32;
            assert_eq!(
                stream.read(buf.as_mut_ptr().cast(), 16, &raw mut got),
                kResultOk
            );
            // Honest partial read — only the 5 written bytes exist.
            assert_eq!(got, 5);
            assert_eq!(&buf[..5], b"hello");
            // EOF: the next read reports 0 bytes, still `kResultOk`.
            let mut got = -1i32;
            assert_eq!(
                stream.read(buf.as_mut_ptr().cast(), 16, &raw mut got),
                kResultOk
            );
            assert_eq!(got, 0);
        }
        assert_eq!(wrapper.take_bytes(), b"hello");
    }

    #[test]
    #[expect(unsafe_code)]
    fn bridge_stream_rejects_invalid_arguments() {
        let wrapper = ComWrapper::new(BridgeStream::new());
        let stream = wrapper
            .to_com_ptr::<IBStream>()
            .expect("stream exposes IBStream");
        let mut buf = [0u8; 8];
        let mut out = 0i32;
        // SAFETY: all pointers are either valid or deliberately null
        // to exercise the defined refusals.
        unsafe {
            // Null buffer with a positive count.
            assert_eq!(
                stream.read(ptr::null_mut(), 4, &raw mut out),
                kInvalidArgument
            );
            // Negative byte count.
            assert_eq!(
                stream.read(buf.as_mut_ptr().cast(), -1, &raw mut out),
                kInvalidArgument
            );
            assert_eq!(
                stream.write(ptr::null_mut(), 4, &raw mut out),
                kInvalidArgument
            );
            assert_eq!(
                stream.write(buf.as_ptr() as *mut c_void, -1, &raw mut out),
                kInvalidArgument
            );
            // Unknown seek mode.
            assert_eq!(stream.seek(0, 99, ptr::null_mut()), kInvalidArgument);
            // Negative target position.
            assert_eq!(
                stream.seek(-1, sdk_enum_i32(kIBSeekSet), ptr::null_mut()),
                kResultFalse
            );
            // Overflowing target position — needs a nonzero base, so
            // write a byte first (`kIBSeekEnd` bases on `data.len()`).
            let mut written = 0i32;
            assert_eq!(
                stream.write(b"x".as_ptr() as *mut c_void, 1, &raw mut written),
                kResultOk
            );
            assert_eq!(
                stream.seek(i64::MAX, sdk_enum_i32(kIBSeekEnd), ptr::null_mut()),
                kResultFalse
            );
            // Null out-pointers are tolerated — `tell`/`seek` still
            // perform the operation.
            assert_eq!(stream.tell(ptr::null_mut()), kResultOk);
            assert_eq!(
                stream.seek(0, sdk_enum_i32(kIBSeekSet), ptr::null_mut()),
                kResultOk
            );
        }
    }

    #[test]
    #[expect(unsafe_code)]
    fn bridge_stream_sparse_write_and_bounded_reads() {
        let wrapper = ComWrapper::new(BridgeStream::new());
        let stream = wrapper
            .to_com_ptr::<IBStream>()
            .expect("stream exposes IBStream");
        // SAFETY: `stream` is a valid `IBStream` for the call's
        // duration; buffers are live for their reported lengths.
        unsafe {
            let mut written = 0i32;
            assert_eq!(
                stream.write(b"hi".as_ptr() as *mut c_void, 2, &raw mut written),
                kResultOk
            );
            // Forward seek past the end, then write — the gap is
            // zero-filled, never fabricated content.
            assert_eq!(
                stream.seek(4, sdk_enum_i32(kIBSeekSet), ptr::null_mut()),
                kResultOk
            );
            assert_eq!(
                stream.write(b"yo".as_ptr() as *mut c_void, 2, &raw mut written),
                kResultOk
            );
            assert_eq!(written, 2);
            // Bounded read: ask for 3 of the 6 bytes.
            assert_eq!(
                stream.seek(0, sdk_enum_i32(kIBSeekSet), ptr::null_mut()),
                kResultOk
            );
            let mut buf = [0xFFu8; 8];
            let mut got = 0i32;
            assert_eq!(
                stream.read(buf.as_mut_ptr().cast(), 3, &raw mut got),
                kResultOk
            );
            assert_eq!(got, 3);
            assert_eq!(&buf[..3], b"hi\0");
            // Seek beyond the end then read — honest zero-byte EOF.
            assert_eq!(
                stream.seek(99, sdk_enum_i32(kIBSeekSet), ptr::null_mut()),
                kResultOk
            );
            let mut got = -1i32;
            assert_eq!(
                stream.read(buf.as_mut_ptr().cast(), 8, &raw mut got),
                kResultOk
            );
            assert_eq!(got, 0);
        }
        assert_eq!(wrapper.take_bytes(), b"hi\0\0yo");
    }

    #[test]
    fn frame_state_roundtrip_and_malformed_rejected() {
        let blob = frame_state(b"component-payload", b"controller-payload");
        let (comp, ctrl) = unframe_state(&blob).expect("well-formed frame parses");
        assert_eq!(comp, b"component-payload");
        assert_eq!(ctrl, b"controller-payload");
        // Empty payloads still produce a parseable 8-byte frame.
        let empty = frame_state(b"", b"");
        let (comp, ctrl) = unframe_state(&empty).expect("empty frame parses");
        assert!(comp.is_empty() && ctrl.is_empty());
        // Corrupt shapes all decline.
        let mut trailing = blob.clone();
        trailing.push(0);
        assert!(unframe_state(&trailing).is_none());
        let mut oversized = Vec::new();
        oversized.extend_from_slice(&u32::MAX.to_le_bytes());
        oversized.extend_from_slice(b"x");
        assert!(unframe_state(&oversized).is_none());
        assert!(unframe_state(&blob[..blob.len() - 1]).is_none());
    }

    #[test]
    fn state_roundtrip_distributed_order_and_payloads() {
        let (comp_wrapper, comp, ctrl_wrapper, ctrl, log) = stateful_pair();
        *comp_wrapper.stored.borrow_mut() = b"component-state".to_vec();
        *ctrl_wrapper.controller_state.borrow_mut() = b"controller-state".to_vec();

        let (comp_bytes, ctrl_bytes) =
            save_component_state(&comp, Some(&ctrl), false).expect("save succeeds");
        assert_eq!(comp_bytes, b"component-state");
        assert_eq!(ctrl_bytes, b"controller-state");
        assert_eq!(*log.borrow(), ["component.getState", "controller.getState"]);

        // Dirty the live state, then restore the framed blob.
        *comp_wrapper.stored.borrow_mut() = b"dirty".to_vec();
        ctrl_wrapper.component_state.borrow_mut().clear();
        ctrl_wrapper.controller_state.borrow_mut().clear();
        log.borrow_mut().clear();

        let blob = frame_state(&comp_bytes, &ctrl_bytes);
        restore_component_state(&comp, Some(&ctrl), false, &blob).expect("restore succeeds");

        assert_eq!(*comp_wrapper.stored.borrow(), b"component-state");
        assert_eq!(*ctrl_wrapper.controller_state.borrow(), b"controller-state");
        // `setComponentState` receives the *re-serialized* component
        // state — the VST3 hand-off, not the raw input blob.
        assert_eq!(*ctrl_wrapper.component_state.borrow(), b"component-state");
        assert_eq!(
            *log.borrow(),
            [
                "component.setState",
                "component.getState",
                "controller.setComponentState",
                "controller.setState",
            ]
        );
    }

    #[test]
    fn state_restore_late_controller_failure_keeps_earlier_application() {
        #[derive(Clone, Copy, Debug)]
        enum FailurePoint {
            ComponentBeforeWrite,
            ComponentAfterWrite,
            ComponentReadback,
            ControllerFold,
            ControllerPrivate,
        }

        // The exact prefix of the ABI sequence is observed, rather than
        // inferring a failed or rolled-back state from the neutral error.
        let calls = [
            "component.setState",
            "component.getState",
            "controller.setComponentState",
            "controller.setState",
        ];
        for (point, call_count, component_changed, mirror_changed) in [
            (FailurePoint::ComponentBeforeWrite, 1, false, false),
            (FailurePoint::ComponentAfterWrite, 1, true, false),
            (FailurePoint::ComponentReadback, 2, true, false),
            (FailurePoint::ControllerFold, 3, true, false),
            (FailurePoint::ControllerPrivate, 4, true, true),
        ] {
            let (comp_wrapper, comp, ctrl_wrapper, ctrl, log) = stateful_pair();
            *comp_wrapper.stored.borrow_mut() = b"old-component".to_vec();
            *ctrl_wrapper.component_state.borrow_mut() = b"old-mirror".to_vec();
            *ctrl_wrapper.controller_state.borrow_mut() = b"old-private".to_vec();
            match point {
                FailurePoint::ComponentBeforeWrite => comp_wrapper.state_result.set(kResultFalse),
                FailurePoint::ComponentAfterWrite => {
                    comp_wrapper.after_set_state_result.set(kResultFalse);
                }
                FailurePoint::ComponentReadback => comp_wrapper.read_state_result.set(kResultFalse),
                FailurePoint::ControllerFold => ctrl_wrapper.state_result.set(kResultFalse),
                FailurePoint::ControllerPrivate => {
                    ctrl_wrapper.private_set_state_result.set(kResultFalse);
                }
            }

            let blob = frame_state(b"new-component", b"rejected-private");
            assert_eq!(
                restore_component_state(&comp, Some(&ctrl), false, &blob),
                Err(HostError::PluginFailed),
                "{point:?}"
            );
            let component: &[u8] = if component_changed {
                b"new-component"
            } else {
                b"old-component"
            };
            let mirror: &[u8] = if mirror_changed {
                b"new-component"
            } else {
                b"old-mirror"
            };
            assert_eq!(
                comp_wrapper.stored.borrow().as_slice(),
                component,
                "{point:?}"
            );
            assert_eq!(
                ctrl_wrapper.component_state.borrow().as_slice(),
                mirror,
                "{point:?}"
            );
            assert_eq!(
                *ctrl_wrapper.controller_state.borrow(),
                b"old-private",
                "{point:?}"
            );
            assert_eq!(log.borrow().as_slice(), &calls[..call_count], "{point:?}");
        }
    }

    #[test]
    fn state_roundtrip_single_component_skips_controller() {
        // `single_component == true` — the component *is* the
        // controller: no controller verbs run and the framed ctrl
        // payload is empty (a second `getState` would re-serialize
        // the same object).
        let (comp_wrapper, comp, _ctrl_wrapper, ctrl, log) = stateful_pair();
        *comp_wrapper.stored.borrow_mut() = b"solo-state".to_vec();

        let (comp_bytes, ctrl_bytes) =
            save_component_state(&comp, Some(&ctrl), true).expect("save succeeds");
        assert_eq!(comp_bytes, b"solo-state");
        assert_eq!(ctrl_bytes.len(), 0);
        assert_eq!(*log.borrow(), ["component.getState"]);

        log.borrow_mut().clear();
        let blob = frame_state(&comp_bytes, &ctrl_bytes);
        restore_component_state(&comp, Some(&ctrl), true, &blob).expect("restore succeeds");
        assert_eq!(*log.borrow(), ["component.setState", "component.getState"]);
        assert_eq!(*comp_wrapper.stored.borrow(), b"solo-state");
    }

    #[test]
    fn state_restore_rejects_corrupt_frame_before_plugin_calls() {
        let (_comp_wrapper, comp, _ctrl_wrapper, ctrl, log) = stateful_pair();
        // Trailing byte after a well-formed frame.
        let mut blob = frame_state(b"c", b"t");
        blob.push(0);
        assert_eq!(
            restore_component_state(&comp, Some(&ctrl), false, &blob),
            Err(HostError::PluginFailed)
        );
        // `comp_len` larger than the payload.
        let mut blob = Vec::new();
        blob.extend_from_slice(&100u32.to_le_bytes());
        blob.extend_from_slice(b"short");
        assert_eq!(
            restore_component_state(&comp, Some(&ctrl), false, &blob),
            Err(HostError::PluginFailed)
        );
        // No state verb ran — rejection happens at the boundary.
        assert!(log.borrow().is_empty());
    }

    #[test]
    fn state_restore_foreign_blob_delegates_to_plugin() {
        // Shorter than `FRAME_HEADER_BYTES` — cannot be this
        // adapter's serialization, so the raw blob becomes the
        // component payload and the plugin owns validation (the L1
        // e2e's `[0xAA, 0xBB]` case).
        let (comp_wrapper, comp, ctrl_wrapper, ctrl, log) = stateful_pair();
        let blob = [0xAA, 0xBB];
        restore_component_state(&comp, Some(&ctrl), false, &blob).expect("restore succeeds");
        assert_eq!(*comp_wrapper.stored.borrow(), blob.to_vec());
        // The normalized component state reaches `setComponentState`;
        // the empty ctrl payload reaches `setState`.
        assert_eq!(*ctrl_wrapper.component_state.borrow(), blob.to_vec());
        assert!(ctrl_wrapper.controller_state.borrow().is_empty());
        assert_eq!(
            *log.borrow(),
            [
                "component.setState",
                "component.getState",
                "controller.setComponentState",
                "controller.setState",
            ]
        );
    }

    #[test]
    fn state_knotimplemented_maps_to_unsupported() {
        let (comp_wrapper, comp, ctrl_wrapper, ctrl, _log) = stateful_pair();
        comp_wrapper.state_result.set(kNotImplemented);
        ctrl_wrapper.state_result.set(kNotImplemented);
        // Save declines at the first state verb.
        assert_eq!(
            save_component_state(&comp, Some(&ctrl), false),
            Err(HostError::Unsupported)
        );
        // Restore declines at `component.setState`.
        let blob = frame_state(b"x", b"y");
        assert_eq!(
            restore_component_state(&comp, Some(&ctrl), false, &blob),
            Err(HostError::Unsupported)
        );
        // Any other failure is a plugin failure, not a capability
        // answer.
        comp_wrapper.state_result.set(kResultFalse);
        assert_eq!(
            save_component_state(&comp, Some(&ctrl), false),
            Err(HostError::PluginFailed)
        );
    }

    // -----------------------------------------------------------------
    // `BridgePlugFrame` request-route tests (Issue #873) — the frame
    // is the unit under test; `TestPlugView` is the COM-double view
    // that receives the `onSize` roundtrip.
    // -----------------------------------------------------------------

    /// Test-only `IPlugView` — records each `onSize` delivery's
    /// `(width, height)`; every other verb is a defined stub. The
    /// `resizeView` verdict logic is the unit under test, not the
    /// view.
    struct TestPlugView {
        /// `(right-left, bottom-top)` per `onSize`, in call order.
        on_size_log: RefCell<Vec<(i32, i32)>>,
    }

    impl Class for TestPlugView {
        type Interfaces = (IPlugView,);
    }

    impl IPlugViewTrait for TestPlugView {
        #[expect(unsafe_code)]
        unsafe fn isPlatformTypeSupported(&self, _type: *const char8) -> tresult {
            kResultTrue
        }

        #[expect(unsafe_code)]
        unsafe fn attached(&self, _parent: *mut c_void, _type: *const char8) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn removed(&self) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn onWheel(&self, _distance: f32) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn onKeyDown(&self, _key: u16, _key_code: i16, _modifiers: i16) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn onKeyUp(&self, _key: u16, _key_code: i16, _modifiers: i16) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn getSize(&self, _size: *mut ViewRect) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn onSize(&self, new_size: *mut ViewRect) -> tresult {
            // SAFETY: the frame passes a live `ViewRect` it owns for
            // the call's duration.
            let rect = unsafe { *new_size };
            self.on_size_log
                .borrow_mut()
                .push((rect.right - rect.left, rect.bottom - rect.top));
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn onFocus(&self, _state: TBool) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn setFrame(&self, _frame: *mut IPlugFrame) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn canResize(&self) -> tresult {
            kResultTrue
        }

        #[expect(unsafe_code)]
        unsafe fn checkSizeConstraint(&self, _rect: *mut ViewRect) -> tresult {
            kResultOk
        }
    }

    /// The shared request-sink cell — `Vst3ControlPlugin`'s side in
    /// production, held directly by the test. `Arc<Mutex>` matches the
    /// face's cell (rf#1316) — the frame's `resizeView` may run on the
    /// plugin's thread.
    type SinkCell = Arc<Mutex<Option<Box<GuiRequestSink>>>>;

    /// A `BridgePlugFrame` COM pair plus a view double sharing the
    /// request-sink cell — the same shape `open_gui` wires.
    struct PlugFrameFixture {
        /// Keeps the frame's `ComWrapper` (vtable holder) alive.
        _frame_wrapper: ComWrapper<BridgePlugFrame>,
        frame: ComPtr<IPlugFrame>,
        /// Keeps the view's `ComWrapper` alive.
        view_wrapper: ComWrapper<TestPlugView>,
        view: ComPtr<IPlugView>,
        cell: SinkCell,
    }

    fn plug_frame_pair() -> PlugFrameFixture {
        let cell: SinkCell = Arc::new(Mutex::new(None));
        let frame_wrapper = ComWrapper::new(BridgePlugFrame {
            request_sink: Arc::clone(&cell),
        });
        let frame = frame_wrapper
            .to_com_ptr::<IPlugFrame>()
            .expect("frame exposes IPlugFrame");
        let view_wrapper = ComWrapper::new(TestPlugView {
            on_size_log: RefCell::new(Vec::new()),
        });
        let view = view_wrapper
            .to_com_ptr::<IPlugView>()
            .expect("view exposes IPlugView");
        PlugFrameFixture {
            _frame_wrapper: frame_wrapper,
            frame,
            view_wrapper,
            view,
            cell,
        }
    }

    /// A 640×480 `ViewRect` — the plugin's requested size.
    fn request_rect() -> ViewRect {
        ViewRect {
            left: 0,
            top: 0,
            right: 640,
            bottom: 480,
        }
    }

    #[test]
    #[expect(unsafe_code)]
    fn plug_frame_resize_accept_runs_onsize_roundtrip() {
        let fixture = plug_frame_pair();
        // Scripted route — accepts with the corrected 320×240.
        *fixture
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(|request| {
            assert_eq!(
                request,
                GuiRequest::Resize {
                    size: GuiSize {
                        width: 640.0,
                        height: 480.0,
                    }
                }
            );
            GuiRequestVerdict::Accepted {
                granted: Some(GuiSize {
                    width: 320.0,
                    height: 240.0,
                }),
            }
        }));
        let mut rect = request_rect();
        // SAFETY: `view`/`frame` are live COM objects for the call's
        // duration; `rect` is a live `ViewRect`.
        let result = unsafe {
            fixture
                .frame
                .resizeView(fixture.view.as_ptr(), &raw mut rect)
        };
        assert_eq!(result, kResultOk);
        // The `onSize` roundtrip delivered the granted size, not the
        // requested one.
        assert_eq!(*fixture.view_wrapper.on_size_log.borrow(), vec![(320, 240)]);
    }

    #[test]
    #[expect(unsafe_code)]
    fn plug_frame_resize_accept_verbatim_onsize() {
        let fixture = plug_frame_pair();
        // `granted: None` — the requested size applies verbatim.
        *fixture
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Box::new(|_| GuiRequestVerdict::Accepted { granted: None }));
        let mut rect = request_rect();
        // SAFETY: live COM objects + a live `ViewRect` for the call.
        let result = unsafe {
            fixture
                .frame
                .resizeView(fixture.view.as_ptr(), &raw mut rect)
        };
        assert_eq!(result, kResultOk);
        assert_eq!(*fixture.view_wrapper.on_size_log.borrow(), vec![(640, 480)]);
    }

    #[test]
    #[expect(unsafe_code)]
    fn plug_frame_resize_refusal_and_unrouted_stay_false() {
        let fixture = plug_frame_pair();
        // Unrouted — no sink installed: the defined refusal, no
        // `onSize` delivery.
        let mut rect = request_rect();
        // SAFETY: live COM objects + a live `ViewRect` for the call.
        assert_eq!(
            unsafe {
                fixture
                    .frame
                    .resizeView(fixture.view.as_ptr(), &raw mut rect)
            },
            kResultFalse
        );
        // Routed refusal — the arbiter declines: still `kResultFalse`,
        // still no `onSize`.
        *fixture
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(Box::new(|_| GuiRequestVerdict::Refused {
                reason: GuiRequestRefusal::Rejected,
            }));
        // SAFETY: live COM objects + a live `ViewRect` for the call.
        assert_eq!(
            unsafe {
                fixture
                    .frame
                    .resizeView(fixture.view.as_ptr(), &raw mut rect)
            },
            kResultFalse
        );
        // Re-entrant — the cell is borrowed elsewhere when the
        // request arrives: the defined refusal, never a `RefCell`
        // panic across the ABI.
        let guard = fixture
            .cell
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: live COM objects + a live `ViewRect` for the call.
        assert_eq!(
            unsafe {
                fixture
                    .frame
                    .resizeView(fixture.view.as_ptr(), &raw mut rect)
            },
            kResultFalse
        );
        drop(guard);
        assert_eq!(*fixture.view_wrapper.on_size_log.borrow(), Vec::new());
    }

    #[test]
    #[expect(unsafe_code)]
    fn plug_frame_resize_rejects_null_arguments() {
        let fixture = plug_frame_pair();
        let mut rect = request_rect();
        // SAFETY: null arguments exercise the defined argument
        // refusals; live pointers carry the valid call.
        unsafe {
            assert_eq!(
                fixture.frame.resizeView(ptr::null_mut(), &raw mut rect),
                kInvalidArgument
            );
            assert_eq!(
                fixture
                    .frame
                    .resizeView(fixture.view.as_ptr(), ptr::null_mut()),
                kInvalidArgument
            );
        }
    }

    /// `IComponentHandler`/`IComponentHandler2` dirty surfaces enqueue
    /// neutral notices (Issue #891): `performEdit` → `ParamEdited` +
    /// the latched flag edge, `setDirty(bool)` → the flag edge,
    /// `restartComponent(kParamValuesChanged)` → `StateDirty` while
    /// every other restart bit stays the honest refusal.
    #[test]
    #[expect(unsafe_code)]
    fn component_handler_dirty_surfaces_enqueue_notices() {
        let notices = Arc::new(Mutex::new(DirtyNoticeQueue::new()));
        let wrapper = ComWrapper::new(BridgeComponentHandler::new(
            Arc::clone(&notices),
            Arc::new(Mutex::new(ParamNoticeQueue::new())),
            Arc::default(),
        ));
        let handler = wrapper.to_com_ptr::<IComponentHandler>().unwrap();
        let handler2 = handler.cast::<IComponentHandler2>().unwrap();

        // `performEdit` — finite value rides the `ParamEdited`
        // payload; the same enqueue latches the flag edge after it.
        // SAFETY: `handler`/`handler2` are live for the call.
        assert_eq!(unsafe { handler.performEdit(7, 0.625) }, kResultOk);
        // `setDirty(false)` — the plugin declares re-synced state.
        assert_eq!(unsafe { handler2.setDirty(0) }, kResultOk);
        // `setDirty(true)` — dirty again.
        assert_eq!(unsafe { handler2.setDirty(1) }, kResultOk);
        // `kParamValuesChanged` alone → dirty + `kResultOk`.
        assert_eq!(
            unsafe { handler.restartComponent(RestartFlags_::kParamValuesChanged) },
            kResultOk
        );
        // Gesture edges are acknowledged and leave the dirty queue
        // untouched (they are param-report notices).
        assert_eq!(unsafe { handler.beginEdit(7) }, kResultOk);
        assert_eq!(unsafe { handler.endEdit(7) }, kResultOk);
        // Every other restart bit is the honest refusal.
        assert_eq!(
            unsafe { handler.restartComponent(RestartFlags_::kReloadComponent) },
            kNotImplemented
        );
        assert_eq!(
            unsafe {
                handler.restartComponent(
                    RestartFlags_::kParamValuesChanged | RestartFlags_::kLatencyChanged,
                )
            },
            kNotImplemented
        );
        // `IComponentHandler2` siblings the bridge does not serve —
        // honest refusals, never fabricated acks.
        assert_eq!(
            unsafe { handler2.requestOpenEditor(ptr::null()) },
            kNotImplemented
        );
        assert_eq!(unsafe { handler2.startGroupEdit() }, kNotImplemented);
        assert_eq!(unsafe { handler2.finishGroupEdit() }, kNotImplemented);

        let mut out = Vec::new();
        notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(&mut out);
        assert_eq!(
            out,
            vec![
                DirtyNotice::ParamEdited {
                    param_id: ParamId(7),
                    value: ParamValue::new(0.625).unwrap(),
                },
                DirtyNotice::StateDirty,
            ]
        );

        // Non-finite `performEdit` degrades to the bare flag — the
        // divergence is still reported, never silently dropped.
        assert_eq!(unsafe { handler.performEdit(7, f64::NAN) }, kResultOk);
        let mut out = Vec::new();
        notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(&mut out);
        assert_eq!(out, vec![DirtyNotice::StateDirty]);

        // `restartComponent` with unhandled bits enqueued nothing —
        // the refusal did not dirty the queue.
        let mut out = Vec::new();
        notices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(&mut out);
        assert_eq!(out, []);
    }

    /// The param-report surface (Issue #912) fans out from the same
    /// handler calls as the dirty surface: `performEdit` →
    /// `ValueChanged` beside `ParamEdited` (a non-finite value
    /// reports none and still dirties), `beginEdit`/`endEdit` →
    /// main-thread gesture edges (`frame_offset: None`), and every
    /// `restartComponent` → `RescanRequested` with the mapped
    /// aspects while the answer keeps its honest boundary.
    #[test]
    #[expect(unsafe_code)]
    #[expect(clippy::too_many_lines)]
    fn component_handler_param_surfaces_enqueue_notices() {
        use vst3::Steinberg::Vst::RestartFlags_::{
            kIoChanged, kKeyswitchChanged, kLatencyChanged, kMidiCCAssignmentChanged,
            kParamTitlesChanged, kParamValuesChanged, kReloadComponent, kRoutingInfoChanged,
        };

        let dirty = Arc::new(Mutex::new(DirtyNoticeQueue::new()));
        let params = Arc::new(Mutex::new(ParamNoticeQueue::new()));
        let wrapper = ComWrapper::new(BridgeComponentHandler::new(
            Arc::clone(&dirty),
            Arc::clone(&params),
            Arc::default(),
        ));
        let handler = wrapper.to_com_ptr::<IComponentHandler>().unwrap();
        let drain_dirty = || {
            let mut out = Vec::new();
            dirty
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .drain(&mut out);
            out
        };
        let drain_params = || {
            let mut out = Vec::new();
            params
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .drain(&mut out);
            out
        };
        let rescan = |set: &[RescanAspects]| ParamNotice::RescanRequested {
            aspects: RescanAspects::from_bits_retain(
                set.iter().fold(0, |bits, aspect| bits | aspect.bits()),
            ),
        };
        let value = ParamValue::new(0.625).unwrap();

        // One `performEdit` lands on both surfaces.
        // SAFETY: `handler` is live for every call below.
        assert_eq!(unsafe { handler.performEdit(7, 0.625) }, kResultOk);
        assert_eq!(
            drain_params(),
            vec![ParamNotice::ValueChanged {
                param_id: ParamId(7),
                value,
            }]
        );
        assert_eq!(
            drain_dirty(),
            vec![
                DirtyNotice::ParamEdited {
                    param_id: ParamId(7),
                    value,
                },
                DirtyNotice::StateDirty,
            ]
        );

        // A gesture around a non-finite edit: both edges arrive with
        // no offset; the NaN reports no value but still dirties.
        assert_eq!(unsafe { handler.beginEdit(7) }, kResultOk);
        assert_eq!(unsafe { handler.performEdit(7, f64::NAN) }, kResultOk);
        assert_eq!(unsafe { handler.endEdit(7) }, kResultOk);
        assert_eq!(
            drain_params(),
            vec![
                ParamNotice::GestureBegin {
                    param_id: ParamId(7),
                    frame_offset: None,
                },
                ParamNotice::GestureEnd {
                    param_id: ParamId(7),
                    frame_offset: None,
                },
            ]
        );
        assert_eq!(drain_dirty(), vec![DirtyNotice::StateDirty]);

        // Refused restarts are still delivered with their aspects
        // mapped — a defined bit with no neutral image and an
        // unknown bit both fold into `OTHER` — and none dirties.
        let refused = [
            (kReloadComponent, rescan(&[RescanAspects::RELOAD])),
            (
                kParamTitlesChanged,
                rescan(&[RescanAspects::INFO, RescanAspects::ALL]),
            ),
            (
                kParamValuesChanged | kLatencyChanged,
                rescan(&[RescanAspects::VALUES, RescanAspects::LATENCY]),
            ),
            (
                kParamTitlesChanged | kIoChanged | kMidiCCAssignmentChanged | kKeyswitchChanged,
                rescan(&[
                    RescanAspects::INFO,
                    RescanAspects::ALL,
                    RescanAspects::IO,
                    RescanAspects::MIDI_CC,
                    RescanAspects::KEYSWITCH,
                ]),
            ),
            (kRoutingInfoChanged, rescan(&[RescanAspects::OTHER])),
            (
                kParamValuesChanged | (1 << 20),
                rescan(&[RescanAspects::VALUES, RescanAspects::OTHER]),
            ),
        ];
        for (flags, _) in &refused {
            assert_eq!(unsafe { handler.restartComponent(*flags) }, kNotImplemented);
        }
        assert_eq!(drain_params(), refused.map(|(_, notice)| notice));
        assert_eq!(drain_dirty(), []);

        // Exactly `kParamValuesChanged` — delivered, served, dirtied.
        assert_eq!(
            unsafe { handler.restartComponent(kParamValuesChanged) },
            kResultOk
        );
        assert_eq!(drain_params(), vec![rescan(&[RescanAspects::VALUES])]);
        assert_eq!(drain_dirty(), vec![DirtyNotice::StateDirty]);
    }

    #[test]
    fn process_context_prefers_exact_musical_position() {
        let base = TimeBase::sample_rate(48_000).unwrap();
        let exact = ruviform_media_core::BeatPosition::new(7_603, 960).unwrap();
        let musical = MusicalTimeInfo {
            position_ticks: 3_802,
            bar_start_tick: 0,
            bpm_milli: 3_000_000,
            ppqn: 480,
            sig_num: 4,
            sig_den: 4,
        };
        let transport = TransportInfo::new(TransportStatus::Playing, MediaTime::new(7_603, base))
            .with_musical(musical)
            .with_exact_musical_position(exact);
        let context = map_process_context(Some(transport), 48_000).unwrap();
        assert_eq!(context.projectTimeMusic, 7_603.0 / 960.0);

        let legacy = TransportInfo::new(TransportStatus::Playing, MediaTime::new(7_603, base))
            .with_musical(musical);
        let context = map_process_context(Some(legacy), 48_000).unwrap();
        assert_eq!(context.projectTimeMusic, 3_802.0 / 480.0);
    }

    // -------------------------------------------------------------------
    // rf#1316 / #1374: strict control-owner setup and rollback.
    // -------------------------------------------------------------------

    /// Scripted COM component. Owner violations become errors rather than
    /// assertions inside foreign calls; the Rust test inspects the trace.
    struct TestLifecycleComponent {
        events: RefCell<Vec<String>>,
        owner: std::thread::ThreadId,
        active: Cell<bool>,
        can32: Cell<tresult>,
        activate: Cell<tresult>,
        setups: RefCell<Vec<(i32, u64)>>,
        violations: std::sync::atomic::AtomicUsize,
        probes: Cell<u32>,
        /// `setupProcessing`'s scripted return.
        setup_result: Cell<tresult>,
        /// `setActive(0)` calls observed so far.
        deactivate_calls: Cell<u32>,
        /// `setProcessing` calls observed so far.
        set_processing_calls: Cell<u32>,
        /// Decline the first `setActive(0)` — the rollback failure.
        fail_first_deactivate: bool,
        /// Decline *every* `setActive(0)` — the owner rollback
        /// and `Drop`'s retry both fail, so the descent can never reach
        /// `Initialized` and `terminate` must be skipped (rf#1316
        /// round 4 persistent-decline).
        decline_all_deactivate: bool,
        /// Decline every `setProcessing` — `Drop`'s descent stops at the
        /// processor step: still `Processing`, so `setActive(0)` is the
        /// illegal still-processing transition and must be skipped too
        /// (rf#1316 round 5).
        decline_set_processing: bool,
    }

    impl TestLifecycleComponent {
        fn on_owner(&self) -> bool {
            if std::thread::current().id() == self.owner {
                return true;
            }
            self.violations.fetch_add(1, Ordering::Relaxed);
            false
        }

        fn new(fail_first_deactivate: bool) -> Self {
            Self::with_deactivate_policy(fail_first_deactivate, false)
        }

        /// Every `setActive(0)` declines — the persistent-decline case.
        fn new_persistent_decline() -> Self {
            Self::with_deactivate_policy(false, true)
        }

        /// Every `setProcessing` declines — the still-processing
        /// persistent-decline case.
        fn new_set_processing_decline() -> Self {
            Self::with_policies(false, false, true)
        }

        fn with_deactivate_policy(
            fail_first_deactivate: bool,
            decline_all_deactivate: bool,
        ) -> Self {
            Self::with_policies(fail_first_deactivate, decline_all_deactivate, false)
        }

        fn with_policies(
            fail_first_deactivate: bool,
            decline_all_deactivate: bool,
            decline_set_processing: bool,
        ) -> Self {
            Self {
                events: RefCell::new(Vec::new()),
                owner: std::thread::current().id(),
                active: Cell::new(false),
                can32: Cell::new(kResultTrue),
                activate: Cell::new(kResultOk),
                setups: RefCell::new(Vec::new()),
                violations: std::sync::atomic::AtomicUsize::new(0),
                probes: Cell::new(0),
                setup_result: Cell::new(kResultOk),
                deactivate_calls: Cell::new(0),
                set_processing_calls: Cell::new(0),
                fail_first_deactivate,
                decline_all_deactivate,
                decline_set_processing,
            }
        }
    }

    impl Class for TestLifecycleComponent {
        type Interfaces = (IComponent, IAudioProcessor, IMidiMapping);
    }

    impl IMidiMappingTrait for TestLifecycleComponent {
        #[expect(unsafe_code)]
        unsafe fn getMidiControllerAssignment(
            &self,
            _bus: i32,
            _ch: i16,
            _cc: i16,
            _id: *mut u32,
        ) -> tresult {
            if self.on_owner() {
                self.probes.set(self.probes.get() + 1);
            }
            kResultFalse
        }
    }

    impl IPluginBaseTrait for TestLifecycleComponent {
        #[expect(unsafe_code)]
        unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
            kResultOk
        }

        #[expect(unsafe_code)]
        unsafe fn terminate(&self) -> tresult {
            self.events
                .borrow_mut()
                .push("component.terminate".to_owned());
            kResultOk
        }
    }

    #[expect(unsafe_code)]
    impl IComponentTrait for TestLifecycleComponent {
        unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
            if class_id.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: null-checked above; a CID distinct from any
            // component CID — the distributed-plugin shape.
            unsafe { class_id.write([0x5A; 16]) };
            kResultOk
        }

        unsafe fn setIoMode(&self, _mode: i32) -> tresult {
            kResultOk
        }

        unsafe fn getBusCount(&self, _media_type: i32, _dir: i32) -> i32 {
            i32::from(self.on_owner())
        }

        unsafe fn getBusInfo(
            &self,
            _media_type: i32,
            _dir: i32,
            _index: i32,
            _bus: *mut BusInfo,
        ) -> tresult {
            if self.on_owner() {
                self.probes.set(self.probes.get() + 1);
            }
            kResultFalse
        }

        unsafe fn getRoutingInfo(
            &self,
            _in_info: *mut RoutingInfo,
            _out_info: *mut RoutingInfo,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn activateBus(
            &self,
            _media_type: i32,
            _dir: i32,
            _index: i32,
            _state: u8,
        ) -> tresult {
            kResultOk
        }

        unsafe fn setActive(&self, state: u8) -> tresult {
            if !self.on_owner() {
                return kResultFalse;
            }
            if state == 0 {
                let call = self.deactivate_calls.get();
                self.deactivate_calls.set(call + 1);
                self.events
                    .borrow_mut()
                    .push("component.setActive:0".to_owned());
                // The scripted rollback failure: decline the first
                // `setActive(0)` so the owner cannot reset the
                // phase, then accept the `Drop` retry. `decline_all`
                // declines every call — the persistent-decline case
                // where `Drop`'s retry also fails.
                if self.decline_all_deactivate || (self.fail_first_deactivate && call == 0) {
                    return kResultFalse;
                }
            } else {
                self.events
                    .borrow_mut()
                    .push("component.setActive:1".to_owned());
                if self.active.get() || self.activate.get() != kResultOk {
                    return kResultFalse;
                }
            }
            self.active.set(state != 0);
            kResultOk
        }

        unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
            kResultOk
        }

        unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
            kResultOk
        }
    }

    #[expect(unsafe_code)]
    impl IAudioProcessorTrait for TestLifecycleComponent {
        unsafe fn setBusArrangements(
            &self,
            _inputs: *mut SpeakerArrangement,
            _num_ins: i32,
            _outputs: *mut SpeakerArrangement,
            _num_outs: i32,
        ) -> tresult {
            kResultOk
        }

        unsafe fn getBusArrangement(
            &self,
            _dir: BusDirection,
            _index: i32,
            _arr: *mut SpeakerArrangement,
        ) -> tresult {
            kResultFalse
        }

        unsafe fn canProcessSampleSize(&self, symbolic_sample_size: i32) -> tresult {
            if !self.on_owner()
                || self.active.get()
                || symbolic_sample_size != sdk_enum_i32(SymbolicSampleSizes_::kSample32)
            {
                return kResultFalse;
            }
            self.events.borrow_mut().push("processor.can32".to_owned());
            self.can32.get()
        }

        unsafe fn getLatencySamples(&self) -> u32 {
            if !self.on_owner() || self.active.get() {
                return 0;
            }
            self.events
                .borrow_mut()
                .push("processor.latency".to_owned());
            512
        }

        unsafe fn setupProcessing(&self, setup: *mut ProcessSetup) -> tresult {
            if !self.on_owner() || self.active.get() || setup.is_null() {
                return kResultFalse;
            }
            // SAFETY: non-null pointer supplied by our host for this call.
            let setup = unsafe { &*setup };
            if setup.processMode != sdk_enum_i32(ProcessModes_::kRealtime)
                || setup.symbolicSampleSize != sdk_enum_i32(SymbolicSampleSizes_::kSample32)
            {
                return kResultFalse;
            }
            self.setups
                .borrow_mut()
                .push((setup.maxSamplesPerBlock, setup.sampleRate.to_bits()));
            self.events
                .borrow_mut()
                .push("processor.setupProcessing".to_owned());
            self.setup_result.get()
        }

        unsafe fn setProcessing(&self, _state: u8) -> tresult {
            let calls = self.set_processing_calls.get();
            self.set_processing_calls.set(calls + 1);
            self.events
                .borrow_mut()
                .push("processor.setProcessing".to_owned());
            if self.decline_set_processing {
                return kResultFalse;
            }
            kResultOk
        }

        unsafe fn process(&self, _data: *mut ProcessData) -> tresult {
            kResultOk
        }

        unsafe fn getTailSamples(&self) -> u32 {
            if !self.on_owner() || self.active.get() {
                return 0;
            }
            self.events.borrow_mut().push("processor.tail".to_owned());
            96
        }
    }

    fn strict_plugin(factory: &Vst3PluginFactory) -> Vst3Plugin {
        Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        )
    }

    fn bind_strict(
        control: &mut Vst3ControlPlugin,
        component: &ComWrapper<TestLifecycleComponent>,
    ) {
        let mut objects = control.shared.objects();
        objects.component = component.to_com_ptr::<IComponent>();
        objects.processor = component.to_com_ptr::<IAudioProcessor>();
        objects.midi_mapping = component.to_com_ptr::<IMidiMapping>();
        objects.single_component = true;
        control.owner = Some(std::thread::current().id());
        control.shared.set_phase(Phase::Initialized);
    }

    fn setup_config(rate: u32, max: u32) -> ProcessConfig {
        ProcessConfig::new(SampleRate::new(rate).unwrap(), 1, max).unwrap()
    }

    #[test]
    fn program_changes_veto_the_setup_tail_even_on_a_refused_mixed_restart() {
        let library = load_fixture();
        let mut plugin = strict_plugin(&library.factories()[0]);
        let c = ComWrapper::new(TestLifecycleComponent::new(false));
        bind_strict(&mut plugin.control, &c);
        let handler = BridgeComponentHandler::new(
            Arc::clone(&plugin.control.dirty_notices),
            Arc::clone(&plugin.control.param_notices),
            Arc::clone(&plugin.control.shared.facts),
        );
        for (flags, result) in [
            (RestartFlags_::kParamValuesChanged, kResultOk),
            (RestartFlags_::kReloadComponent, kNotImplemented),
            (
                RestartFlags_::kParamValuesChanged | RestartFlags_::kParamTitlesChanged,
                kNotImplemented,
            ),
        ] {
            plugin
                .prepare(&setup_config(48_000, 64), &mut ProcessContext::new())
                .unwrap();
            assert!(matches!(
                plugin.declared_tail(),
                Ok(DeclaredTail::Snapshot(_))
            ));
            std::thread::scope(|scope| {
                let control = &mut plugin.control;
                let wrong = scope.spawn(move || control.declared_tail());
                assert_eq!(wrong.join().unwrap(), Err(HostError::PluginFailed));
            });
            // SAFETY: the handler is live on its owner for this call.
            #[expect(unsafe_code)]
            let actual = unsafe { handler.restartComponent(flags) };
            assert_eq!(actual, result);
            assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
            assert_eq!(
                plugin.processor_latency(),
                Ok(ProcessorLatency::Reported(512))
            );
            plugin.deactivate().unwrap();
        }
    }

    #[test]
    fn declaration_reads_are_owner_scoped_and_invalidate_before_notice_drain() {
        use std::num::NonZeroU32;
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
            .map(vst_tail),
            [
                TailFact::Unavailable,
                TailFact::Zero,
                finite(1),
                finite(0x7fff_fffe),
                finite(0x7fff_ffff),
                finite(0xffff_fffe),
                TailFact::Unbounded
            ]
        );
        let library = load_fixture();
        let mut plugin = strict_plugin(&library.factories()[0]);
        let c = ComWrapper::new(TestLifecycleComponent::new(false));
        bind_strict(&mut plugin.control, &c);
        let handler = BridgeComponentHandler::new(
            Arc::clone(&plugin.control.dirty_notices),
            Arc::clone(&plugin.control.param_notices),
            Arc::clone(&plugin.control.shared.facts),
        );
        for rate in [48000, 44100] {
            let config = setup_config(rate, 64);
            plugin.control.prepare_control(&config).unwrap();
            assert_eq!(plugin.processor_latency(), Ok(ProcessorLatency::NotReady));
            plugin
                .audio
                .prepare_audio(&config, &mut ProcessContext::new())
                .unwrap();
            assert_eq!(
                plugin.processor_latency(),
                Ok(ProcessorLatency::Reported(512))
            );
            let Ok(DeclaredTail::Snapshot(tail)) = plugin.declared_tail() else {
                panic!()
            };
            assert_eq!(tail.rate_hz.get(), rate);
            assert_eq!(tail.fact, finite(96));
            // SAFETY: this is the live component handler on its owner thread.
            #[expect(unsafe_code)]
            unsafe {
                handler.restartComponent(RestartFlags_::kLatencyChanged);
            }
            assert_eq!(plugin.processor_latency(), Ok(ProcessorLatency::Stale));
            let mut notices = Vec::new();
            plugin.drain_param_notices(&mut notices);
            assert_eq!(notices.len(), 1);
            assert_eq!(plugin.processor_latency(), Ok(ProcessorLatency::Stale));
            plugin.invalidate_tail().unwrap();
            assert_eq!(plugin.declared_tail(), Ok(DeclaredTail::Stale));
            plugin.audio.deactivate_audio().unwrap();
            plugin.control.deactivate_control().unwrap();
            assert_eq!(plugin.processor_latency(), Ok(ProcessorLatency::NotReady));
        }
        assert_eq!(
            c.events
                .borrow()
                .iter()
                .filter(|v| *v == "processor.latency")
                .count(),
            2
        );
    }

    #[test]
    fn owner_prepare_refusal_prefixes_and_retirement_matrix() {
        let library = load_fixture();
        let factory = &library.factories()[0];
        let mut totals = [0; 5];
        for bits in 0_u8..64 {
            let [can, setup, active, transfer, deactivate, retry] =
                [1, 2, 4, 8, 16, 32].map(|b| bits & b != 0);
            let mut plugin = strict_plugin(factory);
            let c = ComWrapper::new(TestLifecycleComponent::with_deactivate_policy(
                !deactivate,
                !deactivate && !retry,
            ));
            if !can {
                c.can32.set(kResultFalse);
            }
            if !setup {
                c.setup_result.set(kResultFalse);
            }
            if !active {
                c.activate.set(kResultFalse);
            }
            bind_strict(&mut plugin.control, &c);
            let cfg = setup_config(48000, 64);
            let mut trace = vec!["processor.can32"];
            let result = plugin.control.prepare_control(&cfg);
            if can {
                trace.push("processor.setupProcessing");
            }
            if can && setup {
                trace.extend([
                    "processor.latency",
                    "processor.tail",
                    "component.setActive:1",
                ]);
            }
            if !can {
                totals[0] += 1;
                assert!(matches!(result, Err(PrepareError::UnsupportedConfig)));
            } else if !setup || !active {
                totals[if setup { 2 } else { 1 }] += 1;
                assert!(matches!(result, Err(PrepareError::ActivationFailed)));
            } else {
                result.unwrap();
                totals[if transfer { 4 } else { 3 }] += 1;
                assert_eq!(plugin.control.shared.phase(), Phase::Activating);
                let supplied = if transfer {
                    cfg
                } else {
                    setup_config(48000, 128)
                };
                let prepared = plugin
                    .audio
                    .prepare_audio(&supplied, &mut ProcessContext::new());
                assert_eq!(prepared.is_ok(), transfer);
                assert!(
                    plugin
                        .audio
                        .prepare_audio(&cfg, &mut ProcessContext::new())
                        .is_err()
                );
                if transfer {
                    plugin.audio.deactivate_audio().unwrap();
                } else {
                    assert!(plugin.audio.start_processing().is_err());
                }
                trace.push("component.setActive:0");
                assert_eq!(plugin.control.deactivate_control().is_ok(), deactivate);
                if !deactivate {
                    trace.push("component.setActive:0");
                }
            }
            drop(plugin.audio);
            drop(plugin.control);
            if !(can && setup && active) || deactivate || retry {
                trace.push("component.terminate");
            }
            assert_eq!(&*c.events.borrow(), &trace, "bits {bits}");
            assert_eq!(c.violations.load(Ordering::Relaxed), 0);
        }
        assert_eq!(totals, [32, 16, 8, 4, 4]);
    }

    #[test]
    fn inactive_setup_repeats_and_an_abandoned_handoff_is_retired() {
        let library = load_fixture();
        let mut plugin = strict_plugin(&library.factories()[0]);
        let c = ComWrapper::new(TestLifecycleComponent::new(false));
        bind_strict(&mut plugin.control, &c);
        std::thread::scope(|scope| {
            let control = &mut plugin.control;
            let wrong = scope.spawn(move || control.prepare_control(&setup_config(48000, 64)));
            assert!(matches!(
                wrong.join().unwrap(),
                Err(PrepareError::ActivationFailed)
            ));
        });
        assert_eq!(c.violations.load(Ordering::Relaxed), 0);
        let too_many = setup_config(48000, 8193);
        assert!(matches!(
            plugin.prepare(&too_many, &mut ProcessContext::new()),
            Err(PrepareError::UnsupportedConfig)
        ));
        assert!(c.events.borrow().is_empty());
        let mut expected = Vec::new();
        for (rate, max) in [(48000, 64), (44100, 128), (48000, 8192), (44100, 128)] {
            let cfg = setup_config(rate, max);
            plugin.prepare(&cfg, &mut ProcessContext::new()).unwrap();
            assert_eq!(plugin.audio.sample_rate, rate);
            assert_eq!(plugin.audio.max_frames, usize::try_from(max).unwrap());
            plugin.start_processing().unwrap();
            plugin.stop_processing().unwrap(); // permitted without process
            plugin.deactivate().unwrap();
            expected.push((i32::try_from(max).unwrap(), f64::from(rate).to_bits()));
        }
        assert_eq!(*c.setups.borrow(), expected);
        plugin
            .control
            .prepare_control(&setup_config(48000, 64))
            .unwrap();
        assert!(plugin.audio.start_processing().is_err());
        drop(plugin.audio);
        drop(plugin.control);
        assert_eq!(c.deactivate_calls.get(), 5);
        assert!(!c.active.get());
        assert_eq!(c.events.borrow().last().unwrap(), "component.terminate");
    }

    #[test]
    fn split_audio_face_consumes_mapping_without_owner_calls() {
        let library = load_fixture();
        let Vst3Plugin {
            mut control,
            mut audio,
        } = strict_plugin(&library.factories()[0]);
        let configs = [(48_000, 64), (44_100, 128), (48_000, 8192), (44_100, 128)]
            .map(|(rate, max)| setup_config(rate, max));
        let (ready, receive) = std::sync::mpsc::sync_channel(0);
        let (done, finish) = std::sync::mpsc::sync_channel(0);
        std::thread::scope(move |scope| {
            scope.spawn(move || {
                let c = ComWrapper::new(TestLifecycleComponent::new(false));
                bind_strict(&mut control, &c);
                for cfg in configs {
                    control.prepare_control(&cfg).unwrap();
                    let probes = c.probes.get();
                    assert!(probes > 2, "both buses and MIDI map probed");
                    ready.send(()).unwrap();
                    finish.recv().unwrap();
                    assert_eq!(c.probes.get(), probes);
                    assert_eq!(c.violations.load(Ordering::Relaxed), 0);
                    control.deactivate_control().unwrap();
                }
                assert_eq!(c.deactivate_calls.get(), 4);
                assert_eq!(c.setups.borrow().len(), 4);
                drop(control);
                assert!(!c.active.get());
            });
            for cfg in configs {
                receive.recv().unwrap();
                audio
                    .prepare_audio(&cfg, &mut ProcessContext::new())
                    .unwrap();
                assert!(audio.midi_map.is_some());
                audio.start_processing().unwrap();
                audio.stop_processing().unwrap();
                audio.deactivate_audio().unwrap();
                done.send(()).unwrap();
            }
        });
    }

    /// rf#1316 round 3: when the active handoff fails *and* the
    /// `setActive(0)` rollback is declined, the phase must stay
    /// `Activating` so `Drop` retries the descent — never `terminate`
    /// a still-active component. Drives the real two-face sequence
    /// (`prepare_control` → handoff error → owner rollback → `Drop`) over a
    /// scripted component and asserts the `setActive` descent order.
    #[test]
    fn prepare_audio_rollback_failure_keeps_phase_for_drop_retry() {
        let library = load_fixture();
        let factories = library.factories();
        let factory = &factories[0];
        let mut plugin = Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        );

        // Inject the scripted component as both the `IComponent` and
        // `IAudioProcessor` faces reach — the single-component shape.
        let component_wrapper = ComWrapper::new(TestLifecycleComponent::new(true));
        let component = component_wrapper
            .to_com_ptr::<IComponent>()
            .expect("component exposes IComponent");
        let processor = component_wrapper
            .to_com_ptr::<IAudioProcessor>()
            .expect("component exposes IAudioProcessor");
        {
            let mut objects = plugin.control.shared.objects();
            objects.component = Some(component);
            objects.processor = Some(processor);
            objects.single_component = true;
        }
        // Post-`init` precondition: `prepare_control` requires
        // `Initialized`.
        plugin.control.owner = Some(std::thread::current().id());
        plugin.control.shared.set_phase(Phase::Initialized);

        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
        plugin
            .control
            .prepare_control(&config)
            .expect("prepare_control activates the component");
        assert_eq!(plugin.control.shared.phase(), Phase::Activating);

        // Deliberately consume the prepared slot with a stale config.
        // Neither failure nor a duplicate take may invoke control methods.
        let stale = ProcessConfig::new(SampleRate::new(44100).unwrap(), 1, 512).unwrap();
        for cfg in [stale, config] {
            assert!(matches!(
                plugin.audio.prepare_audio(&cfg, &mut ProcessContext::new()),
                Err(PrepareError::ActivationFailed)
            ));
            assert!(plugin.audio.start_processing().is_err());
        }
        assert!(plugin.control.deactivate_control().is_err());
        assert_eq!(
            plugin.control.shared.phase(),
            Phase::Activating,
            "a declined rollback must keep the phase so Drop retries setActive(0)"
        );

        // `Drop` on the control face must retry `setActive(0)` before
        // `terminate` — the second `setActive:0` is the retry the
        // unconditional `Initialized` reset would have skipped. The
        // `ComWrapper` keeps the class data alive for inspection after
        // the faces drop. Faces drop in production order — audio first
        // (`drop(entry.audio)`), then control (`retire_control_face`)
        // — matching the runner's teardown.
        drop(plugin.audio);
        drop(plugin.control);

        let events = component_wrapper.events.borrow().clone();
        assert_eq!(
            events,
            vec![
                "processor.can32",
                "processor.setupProcessing",
                "processor.latency",
                "processor.tail",
                "component.setActive:1",
                "component.setActive:0",
                "component.setActive:0",
                "component.terminate",
            ],
            "declined rollback must be retried by Drop before terminate"
        );
    }

    /// rf#1316 round 4: the persistent-decline case — `setActive(0)` is
    /// declined on *every* call, so the owner rollback fails and
    /// `Drop`'s retry fails too. The descent can never reach
    /// `Initialized`, so `Drop` must converge to a defined leak: it
    /// retries `setActive(0)` but skips `terminate` rather than
    /// illegally terminating a still-active component. Asserts the
    /// `setActive` descent ran twice and `terminate` was never called.
    #[test]
    fn drop_persistent_deactivate_decline_skips_terminate() {
        let library = load_fixture();
        let factories = library.factories();
        let factory = &factories[0];
        let mut plugin = Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        );

        let component_wrapper = ComWrapper::new(TestLifecycleComponent::new_persistent_decline());
        let component = component_wrapper
            .to_com_ptr::<IComponent>()
            .expect("component exposes IComponent");
        let processor = component_wrapper
            .to_com_ptr::<IAudioProcessor>()
            .expect("component exposes IAudioProcessor");
        {
            let mut objects = plugin.control.shared.objects();
            objects.component = Some(component);
            objects.processor = Some(processor);
            objects.single_component = true;
        }
        plugin.control.owner = Some(std::thread::current().id());
        plugin.control.shared.set_phase(Phase::Initialized);

        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
        plugin
            .control
            .prepare_control(&config)
            .expect("prepare_control activates the component");
        assert_eq!(plugin.control.shared.phase(), Phase::Activating);

        // Deliberately consume the prepared slot with a stale config.
        // Neither failure nor a duplicate take may invoke control methods.
        let stale = ProcessConfig::new(SampleRate::new(44100).unwrap(), 1, 512).unwrap();
        for cfg in [stale, config] {
            assert!(matches!(
                plugin.audio.prepare_audio(&cfg, &mut ProcessContext::new()),
                Err(PrepareError::ActivationFailed)
            ));
            assert!(plugin.audio.start_processing().is_err());
        }
        assert!(plugin.control.deactivate_control().is_err());
        assert_eq!(plugin.control.shared.phase(), Phase::Activating);

        // Faces drop in production order — audio first, then control —
        // and a probe `Arc` lets the test observe the shared cell's
        // final retention after both faces are gone.
        let shared_probe = Arc::clone(&plugin.control.shared);
        drop(plugin.audio);
        drop(plugin.control);

        let events = component_wrapper.events.borrow().clone();
        assert_eq!(
            events,
            vec![
                "processor.can32",
                "processor.setupProcessing",
                "processor.latency",
                "processor.tail",
                "component.setActive:1",
                "component.setActive:0",
                "component.setActive:0",
            ],
            "persistent decline must retry setActive(0) then leak — \
             terminate on a still-active component is illegal"
        );
        assert!(
            !events.iter().any(|event| event == "component.terminate"),
            "terminate must be skipped when the descent never reaches Initialized: {events:?}"
        );
        // The failed descent is a *real* retention, not just a skipped
        // `terminate`: `Drop` forgot one `Arc<Vst3Shared>` clone, so the
        // strong count stays at the probe plus that leaked reference —
        // the shared cell (and its live COM objects) is never released.
        assert_eq!(
            Arc::strong_count(&shared_probe),
            2,
            "the declined descent must retain Vst3Shared — one forgotten \
             Arc plus this probe — rather than release an active component"
        );
    }

    /// rf#1316 round 5: the still-`Processing` persistent-decline case —
    /// `setProcessing(0)` is declined, so the descent must stop there:
    /// `setActive(0)` while the processor is still running is the illegal
    /// transition the contract rejects, and `terminate` on a live
    /// component is illegal too. `Drop` skips both and retains the
    /// shared cell — a defined leak, never a release-while-live.
    #[test]
    fn drop_set_processing_decline_skips_active_and_terminates() {
        let library = load_fixture();
        let factories = library.factories();
        let factory = &factories[0];
        let plugin = Vst3Plugin::dormant(
            factory.descriptor,
            factory.params,
            factory.cid,
            Arc::clone(&factory.library),
        );

        let component_wrapper =
            ComWrapper::new(TestLifecycleComponent::new_set_processing_decline());
        let component = component_wrapper
            .to_com_ptr::<IComponent>()
            .expect("component exposes IComponent");
        let processor = component_wrapper
            .to_com_ptr::<IAudioProcessor>()
            .expect("component exposes IAudioProcessor");
        {
            let mut objects = plugin.control.shared.objects();
            objects.component = Some(component);
            objects.processor = Some(processor);
            objects.single_component = true;
        }
        // Armed processor: the descent's first step is `setProcessing(0)`.
        plugin.control.shared.set_phase(Phase::Processing);
        let shared_probe = Arc::clone(&plugin.control.shared);

        // Production teardown order — audio face first, then control.
        drop(plugin.audio);
        drop(plugin.control);

        let events = component_wrapper.events.borrow().clone();
        assert!(
            events
                .iter()
                .any(|event| event == "processor.setProcessing"),
            "the descent must attempt setProcessing(0): {events:?}"
        );
        assert!(
            !events.iter().any(|event| event == "component.setActive:0"),
            "setActive(0) while still Processing is illegal — it must be \
             skipped after a declined setProcessing: {events:?}"
        );
        assert!(
            !events.iter().any(|event| event == "component.terminate"),
            "terminate must be skipped on a still-processing component: {events:?}"
        );
        assert_eq!(
            Arc::strong_count(&shared_probe),
            2,
            "the declined descent must retain Vst3Shared — one forgotten \
             Arc plus this probe — rather than release a live component"
        );
    }
}
