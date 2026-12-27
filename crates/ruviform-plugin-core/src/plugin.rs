//! The plugin-side contracts a host drives: [`Plugin`] (one
//! instance), [`PluginFactory`] (one registered plugin type) and the
//! erased I/O views [`HostInput`]/[`HostOutput`] the dyn dispatch
//! uses.
//!
//! Standard adapters (`ruviform-plugin-clap` / `-vst3`) implement
//! these traits over their wrapped plugin objects and register a
//! factory with the host; this crate never names a plugin standard.
//! The contracts live in `ruviform-plugin-core` (not the host crate)
//! so that both the host and an out-of-process plugin runner can name
//! them without a host↔runner dependency.

use crate::boundary::{
    DirtyNotice, GuiFocusTarget, GuiHandle, GuiKeyEvent, GuiPopupKind, GuiRequest,
    GuiRequestVerdict, GuiSize, HostError, ParamNotice, ParentLease, StateCaptureCapability,
    StateCaptureContext, StateCaptureResponse,
};
use crate::{
    BufferView, BufferViewMut, BusDescriptor, Event, EventList, ParamInfo, ParamInfoOwned,
    PluginDescriptor, PluginProcessor, PrepareError, ProcessConfig, ProcessContext, ProcessResult,
    TransportInfo,
};

/// An erased input-bus view: one `&dyn BufferView` per bus, passed to
/// the plugin's [`Plugin::process_host`] so heterogeneous instances
/// stay behind `dyn Plugin` without per-call genericity.
///
/// **RT contract:** RT-suitable — `Copy` borrowed view; the caller
/// builds the `&[HostInput]` slice (stack array or reusable scratch).
pub struct HostInput<'a>(pub &'a dyn BufferView);

impl BufferView for HostInput<'_> {
    fn channels(&self) -> usize {
        self.0.channels()
    }
    fn frames(&self) -> usize {
        self.0.frames()
    }
    fn channel(&self, index: usize) -> Option<&[f32]> {
        self.0.channel(index)
    }
}

/// An erased output-bus view — the mutable counterpart of
/// [`HostInput`].
///
/// **RT contract:** RT-suitable — borrowed view; the caller builds
/// the `&mut [HostOutput]` slice (stack array or reusable scratch).
pub struct HostOutput<'a>(pub &'a mut dyn BufferViewMut);

impl BufferView for HostOutput<'_> {
    fn channels(&self) -> usize {
        self.0.channels()
    }
    fn frames(&self) -> usize {
        self.0.frames()
    }
    fn channel(&self, index: usize) -> Option<&[f32]> {
        self.0.channel(index)
    }
}

impl BufferViewMut for HostOutput<'_> {
    fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
        self.0.channel_mut(index)
    }
}

/// The delivery endpoint a host installs so a plugin's spontaneous
/// GUI requests reach adjudication — the synchronous half of the
/// plugin→host GUI request channel (Issue #873).
///
/// The sink is synchronous by contract: the caller blocks on the
/// [`GuiRequestVerdict`], so adapters only invoke it from threads
/// that may synchronously adjudicate (e.g. VST3 `resizeView` runs on
/// the plugin's UI thread). `Send` so a `Send`-capable plugin may
/// hold it across its `&mut` hooks; `FnMut` because the arbiter may
/// keep decision state.
///
/// **RT contract:** non-RT only — GUI-thread only.
pub type GuiRequestSink = dyn FnMut(GuiRequest) -> GuiRequestVerdict + Send;

/// One hosted plugin instance, driven through the host's command and
/// RT surfaces.
///
/// `Plugin` extends [`PluginProcessor`] — the standard-neutral RT
/// contract from `ruviform-plugin-core` — with the non-RT instance
/// hooks the host's command surface needs. Hooks that not every
/// plugin implements (`init`, processing notifications, state, GUI)
/// carry default implementations that decline or no-op, so a minimal
/// plugin only fills in `descriptor`, `params` and the processing
/// contract.
///
/// Because [`PluginProcessor::process`] is generic, `Plugin` itself is
/// not dyn-compatible; factories hand the host an [`ErasedPlugin`]
/// produced by [`erase()`], which wraps any `P: Plugin` and exposes a
/// dyn-safe surface (including [`Plugin::process_host`]).
///
/// # Thread ownership and Windows COM
///
/// In-process (L0), hooks are called synchronously on the invoking
/// host thread. Control and processing may therefore use different
/// caller-selected threads when the processor endpoint is detached.
/// Ruviform does not establish a COM apartment for those L0 callers;
/// an existing apartment belongs to the caller. This does not grant
/// any plugin access to thread-affine objects from another thread.
///
/// In the Windows out-of-process (L1) runner, the control face owns a
/// fixed UI thread with an initialized STA (STA or main STA).
/// Initialization, parameter enumeration, control prepare/deactivate,
/// state save/restore and editor open/close happen there. The audio
/// face owns the separate command/audio thread, where audio prepare,
/// start, process, stop and audio deactivate run. That thread has no
/// Ruviform-provided COM apartment; plugin-created threads and objects
/// must follow their own marshaling/apartment rules. Host caller
/// threads cannot select the child's thread or apartment. Other
/// platforms do not inherit Windows COM semantics.
///
/// Adapters supplying independently owned faces must honor
/// [`ErasedControlPlugin`], [`ErasedAudioPlugin`] and
/// [`PluginFactory::create_faces`]; the L0 hook matrix cannot be
/// assumed inside L1.
///
/// **RT contract:** [`Plugin::process_host`] is the RT entry point —
/// no allocation, no blocking. Every other method here is **non-RT
/// only**.
pub trait Plugin: PluginProcessor {
    /// The plugin's standard-neutral descriptor.
    ///
    /// **RT contract:** non-RT only.
    fn descriptor(&self) -> PluginDescriptor;

    /// The plugin's legacy static parameter table, in stable index order.
    ///
    /// This is the pre-attach/static discovery view. It carries no
    /// capability generation and is not the authoritative post-attach
    /// re-enumeration contract; hosts use [`Plugin::enumerate_parameters`]
    /// for a live instance scan and may use this table only as the
    /// documented static-only fallback. Changing this method's meaning or
    /// return type would break existing static plugins, so the post-attach
    /// contract is additive.
    ///
    /// **RT contract:** non-RT only.
    fn params(&self) -> &[ParamInfo];

    /// Enumerates the instance's complete current post-attach parameter
    /// table.
    ///
    /// This is a non-RT control-plane hook. The host may call it once
    /// after a successful `Initialize` transition to construct the
    /// instance-bound initial snapshot, and again when an explicit
    /// re-enumeration command arrives. It must never be called from an RT
    /// callback. A successful return must be the complete table — partial
    /// scan rows must not be reported as success.
    ///
    /// The default `Err(HostError::Unsupported)` means the plugin is
    /// static-only: it has no live post-attach scan mechanism, and the host
    /// may construct generation 1 from [`Plugin::params`] as the legacy
    /// static fallback. `Unsupported` is therefore not evidence of dynamic
    /// re-enumeration support. Other errors mean the scan failed and no
    /// snapshot may be published.
    ///
    /// Rows may carry a reported [`ParamQuantization`](crate::ParamQuantization)
    /// rule on [`ParamInfoOwned::quantization`] — the static [`ParamInfo`]
    /// table has no field for it, so plugins that know their
    /// quantization declare it here (or via the ABI adapters' scan).
    /// `None` is the honest "unreported" answer, never a guess.
    ///
    /// **RT contract:** non-RT only — may allocate and perform main-thread
    /// plugin/ABI enumeration, but must not be invoked from `process`.
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        Err(HostError::Unsupported)
    }

    /// The plugin's declared buses, in the order the plugin presents
    /// them to processing (input buses first, in the standard's port
    /// order, then output buses in the same convention — or whichever
    /// stable order the adapter declares; the bridge maps each
    /// declared bus onto a typed-graph port by index).
    ///
    /// `None` means bus enumeration is unavailable or the plugin is not
    /// authoritative for its host-visible topology. `Some(&[])` is the
    /// distinct "declared none" answer, and `Some` with a non-empty
    /// slice is the declared table. The default is `None`: callers that
    /// cannot enumerate buses report that capability as unavailable
    /// rather than inferring a single stereo bus.
    ///
    /// **RT contract:** non-RT only.
    fn buses(&self) -> Option<&[BusDescriptor]> {
        None
    }

    /// The dyn-safe processing entry point the host invokes per
    /// block. The default forwards the erased views into
    /// [`PluginProcessor::process`]; overriding is only useful for
    /// bespoke dispatch.
    ///
    /// **RT contract:** RT-suitable — the default performs a direct
    /// call with borrowed views, no allocation, no blocking.
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        self.process(inputs, outputs, events, transport, context)
    }

    /// `Initialize` hook — plugin-side setup before activation.
    ///
    /// **RT contract:** non-RT only — may allocate and block.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] (or a more specific variant) when
    /// initialization fails; the host reports `InitFailed` to the
    /// lifecycle and the instance stays `Created`.
    fn init(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    /// `StartProcessing` hook — notified after the instance enters
    /// `Processing`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] when the plugin cannot start; the
    /// host rolls the lifecycle back to `Activated`.
    fn start_processing(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    /// `StopProcessing` hook — notified when the instance leaves
    /// `Processing`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] — the lifecycle has already left
    /// `Processing` at that point; the error is advisory.
    fn stop_processing(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    /// Releases activation resources without destroying the instance.
    ///
    /// The host calls this only from `Activated`, after processing has
    /// stopped if it was started. On success the host commits `Initialized`
    /// and may prepare the same instance again.
    ///
    /// **RT contract:** non-RT control plane only.
    ///
    /// # Errors
    ///
    /// [`HostError::PluginFailed`] if the activation cannot be released.
    /// On error the host does not commit deactivation.
    fn deactivate(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    /// Serializes plugin state into an opaque byte stream
    /// (plugin-defined encoding).
    ///
    /// A host-provided serialization boundary must exclude concurrent
    /// process calls on the same instance. Non-RT alone is not such a
    /// boundary. The L1 runner serializes the complete byte exchange
    /// against that instance's blocks without a lifecycle restart;
    /// on Windows, overlapping submitted blocks receive an explicit
    /// fallback instead of waiting on the state hook. This does not
    /// elevate ad-hoc capture to a plugin-declared state agreement.
    ///
    /// **RT contract:** non-RT only — may allocate.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — a plugin without state
    /// support declines the command. [`HostError::PermissionDenied`]
    /// is reserved for a plugin-originated permission/capability-policy
    /// refusal and must not be used for host-side storage or OS
    /// permission failures.
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        Err(HostError::Unsupported)
    }

    /// Restores a byte stream produced by [`Plugin::save_state`].
    ///
    /// The same process-exclusion requirement as save applies to the
    /// whole restore, including adapter readback and controller fold.
    ///
    /// Restore is not a general transaction or rollback guarantee.
    /// An error may follow earlier successful state mutations (for
    /// example, a distributed VST3 component restored before its
    /// controller's private state was rejected). Unless the backend
    /// explicitly promises atomicity, callers must treat a failed
    /// restore as a potentially changed instance. Reconcile live state
    /// at a stable boundary or recreate/reinitialize the instance
    /// from a known-good blob; do not retain stale host metadata on
    /// the assumption that `Err` is a no-op.
    ///
    /// **RT contract:** non-RT only — may allocate.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default; [`HostError::PluginFailed`]
    /// when the bytes are rejected. [`HostError::PermissionDenied`] is
    /// the distinct plugin-originated permission/capability-policy
    /// refusal; generic byte rejection remains `PluginFailed`.
    fn restore_state(&mut self, _state: &[u8]) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Declares whether the coordinated capture agreement hooks are
    /// reachable at the queried layer and lifecycle. Byte-only
    /// `save_state` support never implies agreement. `Unsupported` is
    /// phase-dependent for adapters whose ABI object is created during
    /// `init`; it is not proof that the plugin will remain incapable
    /// after initialization.
    ///
    /// **RT contract:** non-RT only.
    fn state_capture_capability(&self) -> StateCaptureCapability {
        StateCaptureCapability::unsupported()
    }

    /// Acknowledges one host-minted capture agreement context. The
    /// default declines with [`HostError::Unsupported`], so plugins do
    /// not become coordinated implicitly. A successful acknowledgement
    /// is meaningful only for a lifecycle where the implementation can
    /// also capture the host-visible state bytes; pre-init participation
    /// without a state byte surface is not positive capture evidence.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] when unimplemented;
    /// [`HostError::PermissionDenied`] for the distinct plugin-originated
    /// permission/capability-policy refusal.
    fn begin_state_capture(&mut self, _context: StateCaptureContext) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Captures state under a previously acknowledged token.
    /// Implementations must echo `context.token()` exactly.
    ///
    /// **RT contract:** non-RT only — may allocate.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default; [`HostError::PluginFailed`]
    /// when capture fails. [`HostError::PermissionDenied`] remains the
    /// distinct plugin-originated permission/capability-policy refusal.
    fn capture_state_with_agreement(
        &mut self,
        _context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        Err(HostError::Unsupported)
    }

    /// Opens the plugin GUI under an opaque parent-window lease.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — GUI-less plugins
    /// decline the command.
    fn open_gui(&mut self, _parent: ParentLease) -> Result<GuiHandle, HostError> {
        Err(HostError::Unsupported)
    }

    /// Closes the GUI opened by [`Plugin::open_gui`].
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default.
    fn close_gui(&mut self) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Resizes the GUI opened by [`Plugin::open_gui`] to `size`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins whose editor
    /// cannot be resized decline the command.
    fn set_gui_size(&mut self, _size: GuiSize) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Shows (`visible = true`) or hides the GUI opened by
    /// [`Plugin::open_gui`].
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins without a
    /// hide/show surface decline the command.
    fn set_gui_visibility(&mut self, _visible: bool) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Re-parents the GUI opened by [`Plugin::open_gui`] under a new
    /// generation-bound parent lease (dock move / re-dock).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins that cannot
    /// re-parent their editor decline the command.
    fn set_gui_parent(&mut self, _parent: ParentLease) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Gives (`focused = true`) or removes keyboard focus from the
    /// GUI opened by [`Plugin::open_gui`] — the
    /// [`GuiFocusTarget::Editor`] shorthand of
    /// [`Plugin::set_gui_focus_target`].
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins whose editor
    /// has no focus surface decline the command.
    fn set_gui_focus(&mut self, _focused: bool) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Delivers one key event to the GUI opened by
    /// [`Plugin::open_gui`].
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins whose editor
    /// takes no key input decline the command;
    /// [`HostError::InvalidValue`] when the event cannot be
    /// represented in the adapter's event vocabulary.
    fn send_gui_key(&mut self, _event: GuiKeyEvent) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Directs keyboard focus at `target` — the parameterized form
    /// of [`Plugin::set_gui_focus`]: [`GuiFocusTarget::Editor`] is
    /// the same destination `set_gui_focus(true)` names, while
    /// [`GuiFocusTarget::EditorElement`] and
    /// [`GuiFocusTarget::HostWindow`] carry the targets the bool
    /// verb cannot (Issue #630).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins whose editor
    /// cannot take a focus target decline the command;
    /// [`HostError::InvalidValue`] when `target` cannot be
    /// represented in the adapter's vocabulary.
    fn set_gui_focus_target(&mut self, _target: GuiFocusTarget) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Opens (`open = true`) or closes a plugin-owned popup of
    /// `kind` while the GUI opened by [`Plugin::open_gui`] stays
    /// attached (Issue #630).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`HostError::Unsupported`] by default — plugins that own no
    /// popup surface of `kind` decline the command.
    fn set_gui_popup(&mut self, _kind: GuiPopupKind, _open: bool) -> Result<(), HostError> {
        Err(HostError::Unsupported)
    }

    /// Installs the plugin→host GUI-request sink — `None` detaches.
    /// The host (session adapter) installs it so synchronous-verdict
    /// request surfaces (VST3 `IPlugFrame::resizeView`) can deliver
    /// [`GuiRequest`]s and return the verdict inline.
    ///
    /// The default drops the sink: a plugin without a synchronous
    /// request channel keeps each request at its format's defined
    /// refusal (e.g. `kResultFalse`) rather than claiming a route
    /// that never lands.
    ///
    /// **RT contract:** non-RT only — GUI-thread only.
    fn set_gui_request_sink(&mut self, _sink: Option<Box<GuiRequestSink>>) {}

    /// Drains plugin→host GUI requests the plugin queued since the
    /// last drain — the pull counterpart of
    /// [`Plugin::set_gui_request_sink`] for formats whose request
    /// verbs are async-ack (CLAP `[thread-safe]` `request_*`). The
    /// caller adjudicates each [`GuiRequest`] and composes the
    /// plugin-side reply through the ordinary host→plugin verbs.
    ///
    /// The default drains nothing: a plugin without a queued channel
    /// produces no requests.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_gui_requests(&mut self, _out: &mut Vec<GuiRequest>) {}

    /// Drains the plugin's pending plugin→host state-dirty
    /// notifications (Issue #891) — the pull counterpart of the
    /// formats' spontaneous dirty signals (CLAP
    /// `clap_host_state` `mark_dirty`, VST3 `IComponentHandler::performEdit`
    /// / `IComponentHandler2::setDirty` / `restartComponent`), which
    /// the adapter captures into an instance-local bounded queue and
    /// this drain empties.
    ///
    /// Same since-last-drain, producer-ordered semantics as
    /// [`crate::PluginProcessor::drain_output_reports`], but the
    /// payload is the flag-style [`DirtyNotice`] vocabulary, not
    /// sample-accurate [`Event`]s — a dirty notification is
    /// lifecycle-adjacent (coalesced flag state + edit backlog), so
    /// it lives on [`Plugin`] rather than the RT `PluginProcessor`
    /// surface.
    ///
    /// The default drains nothing: a plugin without a dirty
    /// notification surface produces none.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_dirty_notices(&mut self, _out: &mut Vec<DirtyNotice>) {}

    /// Drains the plugin's pending plugin→host parameter-domain
    /// notifications (Issue #912) — the pull counterpart of the
    /// formats' parameter-observation signals (VST3
    /// `IComponentHandler` `performEdit`/`beginEdit`/`endEdit`/
    /// `restartComponent`, CLAP `clap_host_params`
    /// `rescan`/`clear`/`request_flush` and
    /// `clap_host_preset_load` `loaded`/`on_error`, CLAP
    /// `PARAM_GESTURE_*` output events), which the adapter captures
    /// into an instance-local bounded queue and this drain empties.
    ///
    /// Same since-last-drain, producer-ordered semantics as
    /// [`Self::drain_dirty_notices`], over the occurrence-ordered
    /// [`ParamNotice`] vocabulary rather than the coalescing
    /// flag-style [`DirtyNotice`] one — automation recording and
    /// live host-UI value reflection need the ordered stream.
    ///
    /// The default drains nothing: a plugin without a param
    /// notification surface produces none.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_param_notices(&mut self, _out: &mut Vec<ParamNotice>) {}
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        Ok(None)
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        Ok(None)
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        Ok(crate::ProcessorLatency::Unsupported)
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        Ok(crate::DeclaredTail::Unavailable)
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        Ok(())
    }
}

/// One registered plugin type: descriptor plus instance construction.
///
/// **RT contract:** non-RT only — registration and instantiation are
/// host-side setup operations.
pub trait PluginFactory {
    /// The descriptor a scan (e.g. the host's `Scan` command or the
    /// [`crate::wire::Command::Scan`] wire verb) reports and
    /// instantiate requests match `plugin_id` against.
    ///
    /// **RT contract:** non-RT only.
    fn descriptor(&self) -> PluginDescriptor;

    /// Adapter/loader provenance for the artifact this factory was built
    /// from, when the factory is an adapter implementation that measured it.
    ///
    /// The default is `None`: plugin self-description must not masquerade
    /// as adapter/host observation. Standard adapters override this hook
    /// only with facts they themselves established at load time.
    ///
    /// **RT contract:** non-RT only.
    fn adapter_load_provenance(&self) -> Option<crate::AdapterLoadProvenance> {
        None
    }

    /// Creates one fresh instance in `Created` state.
    ///
    /// **RT contract:** non-RT only — may allocate and block.
    fn create(&self) -> Box<dyn ErasedPlugin>;

    /// Opt-in `Send` capability: creates one fresh instance boxed as
    /// a `Send` erased plugin — the instance a host may hand to a
    /// cross-thread RT endpoint share (e.g. a graph node).
    ///
    /// The default returns `None`: factories that cannot produce a
    /// `Send` instance (e.g. the wrapped plugin object holds
    /// thread-affine state) leave the capability unimplemented, and
    /// their instances keep driving host-side surfaces only —
    /// endpoint-style consumers reject them with the defined
    /// [`HostError::EndpointUnavailable`].
    ///
    /// A factory returning `Some` MUST construct an instance of the
    /// same plugin [`PluginFactory::create`] would — descriptor- and
    /// behavior-equivalent; hosts may call it in place of `create()`
    /// when the instance may attach an RT endpoint.
    ///
    /// **RT contract:** non-RT only — may allocate and block.
    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        None
    }

    /// Opt-in two-domain split (rf#1316): creates one fresh instance
    /// as a [`PluginInstanceFaces`] pair — a [`ErasedControlPlugin`]
    /// face for the runner's UI/control thread and an
    /// [`ErasedAudioPlugin`] face for its command/audio thread — so a
    /// wedged editor hook can never starve `process_host`.
    ///
    /// The default returns `None`: factories that do not implement it
    /// keep serving only the single-threaded
    /// [`ErasedPlugin`]/[`PluginFactory::create`] surface. The
    /// out-of-process runner requires this capability; the in-process
    /// host keeps using [`PluginFactory::create`], which adapters
    /// implement over the same split internals.
    ///
    /// A factory returning `Some` MUST construct an instance of the
    /// same plugin [`PluginFactory::create`] would — descriptor- and
    /// behavior-equivalent; the two faces share the plugin's real
    /// state through genuinely thread-safe cells, never a `&mut` to
    /// the same object.
    ///
    /// **RT contract:** non-RT only — may allocate and block.
    fn create_faces(&self) -> Option<PluginInstanceFaces> {
        None
    }
}

/// The dyn-safe mirror of [`Plugin`]: the storage type
/// `Box<dyn ErasedPlugin>` the host holds per instance.
///
/// Adapters do not implement this trait directly — [`erase()`] wraps
/// any `P: Plugin` into it. Kept public because [`PluginFactory`]
/// signatures name it.
///
/// **RT contract:** [`ErasedPlugin::process_host`] is the RT entry
/// point; every other method is **non-RT only**.
pub trait ErasedPlugin {
    /// [`Plugin::descriptor`].
    fn descriptor(&self) -> PluginDescriptor;
    /// [`Plugin::params`].
    fn params(&self) -> &[ParamInfo];
    /// [`Plugin::enumerate_parameters`].
    ///
    /// **RT contract:** non-RT only.
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        Err(HostError::Unsupported)
    }
    /// [`Plugin::buses`].
    fn buses(&self) -> Option<&[BusDescriptor]>;
    /// [`PluginProcessor::prepare`] — the activation hook.
    fn prepare(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError>;
    /// [`Plugin::process_host`].
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult;
    /// [`Plugin::init`].
    fn init(&mut self) -> Result<(), HostError>;
    /// [`Plugin::start_processing`].
    fn start_processing(&mut self) -> Result<(), HostError>;
    /// [`Plugin::stop_processing`].
    fn stop_processing(&mut self) -> Result<(), HostError>;
    /// [`Plugin::deactivate`].
    fn deactivate(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    /// [`Plugin::save_state`].
    fn save_state(&mut self) -> Result<Vec<u8>, HostError>;
    /// [`Plugin::restore_state`].
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError>;
    /// [`Plugin::state_capture_capability`].
    fn state_capture_capability(&self) -> StateCaptureCapability;
    /// [`Plugin::begin_state_capture`].
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError>;
    /// [`Plugin::capture_state_with_agreement`].
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError>;
    /// [`Plugin::open_gui`].
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError>;
    /// [`Plugin::close_gui`].
    fn close_gui(&mut self) -> Result<(), HostError>;
    /// [`Plugin::set_gui_size`].
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError>;
    /// [`Plugin::set_gui_visibility`].
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError>;
    /// [`Plugin::set_gui_parent`].
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError>;
    /// [`Plugin::set_gui_focus`].
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError>;
    /// [`Plugin::send_gui_key`].
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError>;
    /// [`Plugin::set_gui_focus_target`].
    ///
    /// **RT contract:** non-RT only.
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        let _ = target;
        Err(HostError::Unsupported)
    }
    /// [`Plugin::set_gui_popup`].
    ///
    /// **RT contract:** non-RT only.
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        let _ = (kind, open);
        Err(HostError::Unsupported)
    }
    /// [`Plugin::set_gui_request_sink`].
    ///
    /// **RT contract:** non-RT only.
    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        let _ = sink;
    }
    /// [`Plugin::drain_gui_requests`].
    ///
    /// **RT contract:** non-RT only.
    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        let _ = out;
    }
    /// [`Plugin::drain_dirty_notices`].
    ///
    /// **RT contract:** non-RT only.
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        let _ = out;
    }
    /// [`Plugin::drain_param_notices`].
    ///
    /// **RT contract:** non-RT only.
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        let _ = out;
    }
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        Ok(None)
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        Ok(None)
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        Ok(crate::ProcessorLatency::Unsupported)
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        Ok(crate::DeclaredTail::Unavailable)
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        Ok(())
    }

    /// [`PluginProcessor::drain_output_reports`].
    ///
    /// **RT contract:** non-RT only.
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        let _ = out;
    }

    /// Non-RT adapter loss snapshot; absence means uninstrumented.
    fn event_loss_stats(&mut self) -> Option<crate::EventLossStats> {
        None
    }
}

/// The control/editor face of a split plugin instance — every
/// instance verb *except* the audio `process_host`/`prepare`
/// processor surface, the processor-side lifecycle transitions and
/// the audio report drain. This is the face the out-of-process
/// runner's UI/control thread owns (rf#1316): plugin code reachable
/// from it may block on editor hooks without ever touching the audio
/// plane.
///
/// `Send` is part of the contract, not an accident: the runner hands
/// the boxed face to its UI thread, so the concrete type must be
/// movable. The face is only ever dereferenced on that one thread —
/// adapters satisfy `Send` with an internal newtype whose SAFETY note
/// pins "UI-thread-only" access, which is what makes the cross-thread
/// move sound even though the wrapped plugin objects are thread-affine.
///
/// **RT contract:** every method is non-RT only.
pub trait ErasedControlPlugin: Send {
    /// Whether the currently attached docked editor can negotiate a resize.
    /// Read-only, non-RT query on the control owner after a successful open.
    /// Recheck at use; neither acceptance nor exact dimensions are guaranteed.
    fn can_resize_docked_gui(&mut self) -> bool {
        false
    }

    /// Whether this attachment has a focus notification hook. Delivery
    /// can still be refused and does not prove OS keyboard focus.
    fn can_focus_docked_gui(&mut self) -> bool {
        false
    }

    /// Whether this attachment supports both hiding and showing the editor.
    /// The adapter may recreate the native child when showing it again.
    fn can_toggle_docked_gui(&mut self) -> bool {
        false
    }

    /// [`Plugin::descriptor`].
    fn descriptor(&self) -> PluginDescriptor;
    /// [`Plugin::params`].
    fn params(&self) -> &[ParamInfo];
    /// [`Plugin::buses`].
    fn buses(&self) -> Option<&[BusDescriptor]>;
    /// [`Plugin::enumerate_parameters`].
    ///
    /// **RT contract:** non-RT only.
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        Err(HostError::Unsupported)
    }
    /// [`Plugin::init`].
    fn init(&mut self) -> Result<(), HostError>;
    /// The control half of [`PluginProcessor::prepare`] — runs the
    /// plugin-entry activation the audio face cannot reach (e.g. the
    /// VST3 `IComponent::setActive`, the CLAP `plugin.activate` that
    /// produces the audio processor). The runner calls this first;
    /// [`ErasedAudioPlugin::prepare_audio`] runs only after it
    /// succeeds.
    ///
    /// **RT contract:** non-RT only.
    fn prepare_control(&mut self, _config: &ProcessConfig) -> Result<(), PrepareError> {
        Ok(())
    }
    /// The control half of [`Plugin::deactivate`] — releases the
    /// plugin-entry activation after the audio face's
    /// [`ErasedAudioPlugin::deactivate_audio`] has run. Adapters whose
    /// entry point needs the audio processor handed back (CLAP
    /// `instance.deactivate(stopped)`) take it from the shared cell
    /// the audio face released.
    ///
    /// **RT contract:** non-RT only.
    fn deactivate_control(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    /// [`Plugin::save_state`].
    fn save_state(&mut self) -> Result<Vec<u8>, HostError>;
    /// [`Plugin::restore_state`].
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError>;
    /// [`Plugin::state_capture_capability`].
    fn state_capture_capability(&self) -> StateCaptureCapability;
    /// [`Plugin::begin_state_capture`].
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError>;
    /// [`Plugin::capture_state_with_agreement`].
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError>;
    /// [`Plugin::open_gui`].
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError>;
    /// [`Plugin::close_gui`].
    fn close_gui(&mut self) -> Result<(), HostError>;
    /// [`Plugin::set_gui_size`].
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError>;
    /// [`Plugin::set_gui_visibility`].
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError>;
    /// [`Plugin::set_gui_parent`].
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError>;
    /// [`Plugin::set_gui_focus`].
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError>;
    /// [`Plugin::send_gui_key`].
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError>;
    /// [`Plugin::set_gui_focus_target`].
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        let _ = target;
        Err(HostError::Unsupported)
    }
    /// [`Plugin::set_gui_popup`].
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        let _ = (kind, open);
        Err(HostError::Unsupported)
    }
    /// [`Plugin::set_gui_request_sink`].
    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        let _ = sink;
    }
    /// [`Plugin::drain_gui_requests`].
    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        let _ = out;
    }
    /// [`Plugin::drain_dirty_notices`].
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        let _ = out;
    }
    /// [`Plugin::drain_param_notices`].
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        let _ = out;
    }
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        Ok(None)
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        Ok(None)
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        Ok(crate::ProcessorLatency::Unsupported)
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        Ok(crate::DeclaredTail::Unavailable)
    }

    /// Re-query the live declared tail on the control owner while the same
    /// activation is quiescent. Unlike `declared_tail`, a usable snapshot
    /// must be corroborated by the ABI getter; a cached answer alone is not
    /// proof. The runner calls this only before Start or after Stop.
    fn query_live_declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        Ok(crate::DeclaredTail::Unavailable)
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        Ok(())
    }
}

/// The audio face of a split plugin instance — the `process_host` RT
/// entry plus the processor-side lifecycle and the audio report
/// drain. This is the face the out-of-process runner's command/audio
/// thread owns: it is the only object that ever runs `process`, so a
/// wedged control/editor hook on the UI thread can never starve it
/// (rf#1316).
///
/// Unlike [`ErasedControlPlugin`] this face is **not** `Send` — it
/// never leaves the command thread it was created on, so no
/// cross-thread move is required and the wrapped audio objects keep
/// their native thread affinity.
///
/// **RT contract:** [`ErasedAudioPlugin::process_host`] is the RT
/// entry point; every other method is **non-RT only**.
pub trait ErasedAudioPlugin {
    /// The processor half of [`PluginProcessor::prepare`] — arms the
    /// audio processor and sizes the RT scratch under `config`. Runs
    /// on the command thread after the control face's
    /// [`ErasedControlPlugin::prepare_control`] has succeeded, so the
    /// plugin entry point is already activated.
    ///
    /// **RT contract:** non-RT only — may allocate.
    fn prepare_audio(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError>;
    /// [`Plugin::process_host`].
    ///
    /// **RT contract:** RT-suitable — the default performs a direct
    /// call with borrowed views, no allocation, no blocking.
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult;
    /// Processor-side `StartProcessing` — transitions the audio
    /// processor into the processing state `process_host` requires.
    ///
    /// **RT contract:** non-RT only.
    fn start_processing(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    /// Processor-side `StopProcessing`.
    ///
    /// **RT contract:** non-RT only.
    fn stop_processing(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    /// The audio half of [`Plugin::deactivate`] — releases the
    /// processor and RT scratch after the control face's
    /// [`ErasedControlPlugin::deactivate_control`] has run. Any
    /// processor object the plugin entry point must take back is
    /// released into the adapter's shared cell for the control face
    /// to collect.
    ///
    /// **RT contract:** non-RT only.
    fn deactivate_audio(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    /// [`PluginProcessor::drain_output_reports`] — drains the
    /// plugin→host reports `process_host` queued since the last
    /// drain. Lives on the audio face so the drain never depends on
    /// the UI thread's health.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate.
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        let _ = out;
    }

    /// Non-RT adapter loss snapshot; absence means uninstrumented.
    fn event_loss_stats(&mut self) -> Option<crate::EventLossStats> {
        None
    }
}

/// One split plugin instance as the out-of-process runner holds it:
/// the [`ErasedControlPlugin`] face the UI thread owns and the
/// [`ErasedAudioPlugin`] face the command thread owns. The two faces
/// share only genuinely cross-domain cells (notice queues, the
/// processor hand-off, negotiated parameter tables) — never a `&mut`
/// to the same object — so a wedged editor hook cannot alias the
/// audio plane.
pub struct PluginInstanceFaces {
    /// The control/editor face — moved to the runner's UI thread.
    pub control: Box<dyn ErasedControlPlugin>,
    /// The audio face — stays on the runner's command thread.
    pub audio: Box<dyn ErasedAudioPlugin>,
}

/// Single-threaded [`Plugin`] view over a [`PluginInstanceFaces`] pair
/// — the in-process (`create()`) companion of the out-of-process
/// runner's two-thread split. Because the in-process host drives the
/// instance from one thread, the faces may be called sequentially
/// here with no concurrency; `prepare`/`deactivate` run the control
/// half then the audio half in the same order the runner's two-phase
/// commands do.
struct FacesPlugin {
    control: Box<dyn ErasedControlPlugin>,
    audio: Box<dyn ErasedAudioPlugin>,
}

impl PluginProcessor for FacesPlugin {
    fn prepare(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.control.prepare_control(config)?;
        self.audio.prepare_audio(config, context)
    }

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
        // Generic `process` is not the RT entry the host uses — it
        // calls `process_host` — so the erased-view bridging allocation
        // here is acceptable. Correctness is preserved either way.
        let ins: Vec<HostInput<'_>> = inputs
            .iter()
            .map(|view| HostInput(view as &dyn BufferView))
            .collect();
        let mut outs: Vec<HostOutput<'_>> = outputs
            .iter_mut()
            .map(|view| HostOutput(view as &mut dyn BufferViewMut))
            .collect();
        self.audio
            .process_host(&ins, &mut outs, events, transport, context)
    }

    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        self.audio.drain_output_reports(out);
    }

    fn event_loss_stats(&mut self) -> Option<crate::EventLossStats> {
        self.audio.event_loss_stats()
    }
}

impl Plugin for FacesPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        self.control.descriptor()
    }
    fn params(&self) -> &[ParamInfo] {
        self.control.params()
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.control.buses()
    }
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        self.control.enumerate_parameters()
    }
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        // The RT entry point — forwards straight to the audio face,
        // no erased-view bridging allocation.
        self.audio
            .process_host(inputs, outputs, events, transport, context)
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
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        self.control.service_token()
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        self.control.service_control()
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        self.control.processor_latency()
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        self.control.declared_tail()
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.control.invalidate_tail()
    }
}

/// Erases a [`PluginInstanceFaces`] pair into the single-threaded
/// [`ErasedPlugin`] an in-process host stores — the [`erase()`]
/// companion of [`PluginFactory::create_faces`]. The two faces keep
/// their own thread affinity internally; on the single in-process
/// thread they are simply called in sequence.
///
/// **RT contract:** non-RT only — allocates the box.
#[must_use]
pub fn erase_faces(faces: PluginInstanceFaces) -> Box<dyn ErasedPlugin> {
    erase(FacesPlugin {
        control: faces.control,
        audio: faces.audio,
    })
}

/// Type-erasing wrapper produced by [`erase()`].
struct Erased<P>(P);

impl<P: Plugin> ErasedPlugin for Erased<P> {
    fn prepare(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.0.prepare(config, context)
    }
    fn descriptor(&self) -> PluginDescriptor {
        self.0.descriptor()
    }
    fn params(&self) -> &[ParamInfo] {
        self.0.params()
    }
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        self.0.enumerate_parameters()
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.0.buses()
    }
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        self.0
            .process_host(inputs, outputs, events, transport, context)
    }
    fn init(&mut self) -> Result<(), HostError> {
        self.0.init()
    }
    fn start_processing(&mut self) -> Result<(), HostError> {
        self.0.start_processing()
    }
    fn stop_processing(&mut self) -> Result<(), HostError> {
        self.0.stop_processing()
    }
    fn deactivate(&mut self) -> Result<(), HostError> {
        self.0.deactivate()
    }
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.0.save_state()
    }
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.0.restore_state(state)
    }
    fn state_capture_capability(&self) -> StateCaptureCapability {
        self.0.state_capture_capability()
    }
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError> {
        self.0.begin_state_capture(context)
    }
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        self.0.capture_state_with_agreement(context)
    }
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        self.0.open_gui(parent)
    }
    fn close_gui(&mut self) -> Result<(), HostError> {
        self.0.close_gui()
    }
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        self.0.set_gui_size(size)
    }
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        self.0.set_gui_visibility(visible)
    }
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        self.0.set_gui_parent(parent)
    }
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        self.0.set_gui_focus(focused)
    }
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        self.0.send_gui_key(event)
    }
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        self.0.set_gui_focus_target(target)
    }
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        self.0.set_gui_popup(kind, open)
    }
    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        self.0.set_gui_request_sink(sink);
    }
    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        self.0.drain_gui_requests(out);
    }
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        self.0.drain_dirty_notices(out);
    }
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        self.0.drain_param_notices(out);
    }
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        self.0.service_token()
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        self.0.service_control()
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        self.0.processor_latency()
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        self.0.declared_tail()
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.0.invalidate_tail()
    }

    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        self.0.drain_output_reports(out);
    }

    fn event_loss_stats(&mut self) -> Option<crate::EventLossStats> {
        self.0.event_loss_stats()
    }
}

/// Erases a concrete [`Plugin`] into the boxed [`ErasedPlugin`] the
/// host stores — the one-line adapter-side companion of
/// [`PluginFactory::create`].
///
/// **RT contract:** non-RT only — allocates the box.
pub fn erase<P: Plugin + 'static>(plugin: P) -> Box<dyn ErasedPlugin> {
    Box::new(Erased(plugin))
}

/// Erases a concrete `Send` [`Plugin`] into a `Send`-capable boxed
/// [`ErasedPlugin`] — the [`erase()`] companion for factories that
/// implement [`PluginFactory::create_sendable`].
///
/// `Erased<P>` is `Send` whenever `P: Send`, so the capability stays
/// opt-in: no blanket `Send` bound lands on [`Plugin`] or
/// [`ErasedPlugin`].
///
/// **RT contract:** non-RT only — allocates the box.
pub fn erase_sendable<P: Plugin + Send + 'static>(plugin: P) -> Box<dyn ErasedPlugin + Send> {
    Box::new(Erased(plugin))
}

/// Adapts a `Send` [`ErasedPlugin`] into the [`ErasedControlPlugin`]
/// face — the [`PluginFactory::create_faces`] building block for
/// factories whose plugin object is `Send` and whose cross-domain
/// state already lives in shared cells. Every control/editor method
/// delegates to the wrapped plugin; the audio `process_host`/`prepare`
/// processor surface is *not* reachable through this face, which is
/// exactly the boundary the runner's UI thread needs.
///
/// `prepare_control`/`deactivate_control` keep their trait defaults
/// (`Ok`): [`ErasedPlugin::prepare`]/[`ErasedPlugin::deactivate`] are
/// combined hooks with no control-only half to forward, so the paired
/// [`AudioFaceFromErased`] face runs them whole on the command
/// thread. Factories that need a real control-side activation split
/// implement [`ErasedControlPlugin`] directly instead of using this
/// adapter.
///
/// The face is `Send` because the wrapped `ErasedPlugin + Send` is —
/// the runner may move the box to its UI thread.
pub struct ControlFaceFromSendErased(pub Box<dyn ErasedPlugin + Send>);

impl ErasedControlPlugin for ControlFaceFromSendErased {
    fn descriptor(&self) -> PluginDescriptor {
        self.0.descriptor()
    }
    fn params(&self) -> &[ParamInfo] {
        self.0.params()
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        self.0.buses()
    }
    fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
        self.0.enumerate_parameters()
    }
    fn init(&mut self) -> Result<(), HostError> {
        self.0.init()
    }
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.0.save_state()
    }
    fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.0.restore_state(state)
    }
    fn state_capture_capability(&self) -> StateCaptureCapability {
        self.0.state_capture_capability()
    }
    fn begin_state_capture(&mut self, context: StateCaptureContext) -> Result<(), HostError> {
        self.0.begin_state_capture(context)
    }
    fn capture_state_with_agreement(
        &mut self,
        context: StateCaptureContext,
    ) -> Result<StateCaptureResponse, HostError> {
        self.0.capture_state_with_agreement(context)
    }
    fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
        self.0.open_gui(parent)
    }
    fn close_gui(&mut self) -> Result<(), HostError> {
        self.0.close_gui()
    }
    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        self.0.set_gui_size(size)
    }
    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        self.0.set_gui_visibility(visible)
    }
    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        self.0.set_gui_parent(parent)
    }
    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        self.0.set_gui_focus(focused)
    }
    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        self.0.send_gui_key(event)
    }
    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        self.0.set_gui_focus_target(target)
    }
    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        self.0.set_gui_popup(kind, open)
    }
    fn set_gui_request_sink(&mut self, sink: Option<Box<GuiRequestSink>>) {
        self.0.set_gui_request_sink(sink);
    }
    fn drain_gui_requests(&mut self, out: &mut Vec<GuiRequest>) {
        self.0.drain_gui_requests(out);
    }
    fn drain_dirty_notices(&mut self, out: &mut Vec<DirtyNotice>) {
        self.0.drain_dirty_notices(out);
    }
    fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
        self.0.drain_param_notices(out);
    }
    /// Acquire an optional pending token once on the owner. Control thread only.
    fn service_token(&mut self) -> Result<Option<crate::ServiceToken>, HostError> {
        self.0.service_token()
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    fn service_control(&mut self) -> Result<Option<crate::ControlService>, HostError> {
        self.0.service_control()
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    fn processor_latency(&mut self) -> Result<crate::ProcessorLatency, HostError> {
        self.0.processor_latency()
    }

    /// Read the declared tail for this activation. Control thread only.
    fn declared_tail(&mut self) -> Result<crate::DeclaredTail, HostError> {
        self.0.declared_tail()
    }

    /// Invalidate a cached declaration. Control thread only.
    fn invalidate_tail(&mut self) -> Result<(), HostError> {
        self.0.invalidate_tail()
    }
}

/// Adapts an [`ErasedPlugin`] into the [`ErasedAudioPlugin`] face —
/// the [`PluginFactory::create_faces`] building block for the
/// command/audio side. Every audio method delegates to the wrapped
/// plugin: `prepare`→`prepare_audio`, `process_host` direct,
/// `start`/`stop`/`deactivate`→the processor lifecycle,
/// `drain_output_reports` direct. The face is *not* `Send` — it stays
/// on the runner's command thread like the wrapped plugin.
pub struct AudioFaceFromErased(pub Box<dyn ErasedPlugin>);

impl ErasedAudioPlugin for AudioFaceFromErased {
    fn prepare_audio(
        &mut self,
        config: &ProcessConfig,
        context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        self.0.prepare(config, context)
    }
    fn process_host(
        &mut self,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        context: &mut ProcessContext,
    ) -> ProcessResult {
        self.0
            .process_host(inputs, outputs, events, transport, context)
    }
    fn start_processing(&mut self) -> Result<(), HostError> {
        self.0.start_processing()
    }
    fn stop_processing(&mut self) -> Result<(), HostError> {
        self.0.stop_processing()
    }
    fn deactivate_audio(&mut self) -> Result<(), HostError> {
        self.0.deactivate()
    }
    fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
        self.0.drain_output_reports(out);
    }

    fn event_loss_stats(&mut self) -> Option<crate::EventLossStats> {
        self.0.event_loss_stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProcessStatus;
    use ruviform_audio_core::SampleRate;

    /// Compile-time `Send` witness for the erased box.
    fn expect_send<T: Send>(_: &T) {}

    const DESC: PluginDescriptor = PluginDescriptor {
        id: "org.example.send-gain",
        name: "SendGain",
        vendor: "Ruviform",
        version: "1.0.0",
        features: &["audio-effect"],
    };

    /// Minimal `Send` plugin — the endpoint-capability fixture.
    struct SendGain;

    impl PluginProcessor for SendGain {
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

    impl Plugin for SendGain {
        fn descriptor(&self) -> PluginDescriptor {
            DESC
        }
        fn params(&self) -> &[ParamInfo] {
            &[]
        }
    }

    /// Factory without the opt-in: `create_sendable` keeps its
    /// `None` default.
    struct PlainFactory;

    impl PluginFactory for PlainFactory {
        fn descriptor(&self) -> PluginDescriptor {
            DESC
        }
        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(SendGain)
        }
    }

    /// Factory that opts into the `Send` capability.
    struct SendFactory;

    impl PluginFactory for SendFactory {
        fn descriptor(&self) -> PluginDescriptor {
            DESC
        }
        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(SendGain)
        }
        fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
            Some(erase_sendable(SendGain))
        }
    }

    #[test]
    fn create_sendable_defaults_to_none() {
        // The capability is opt-in: a factory that does not implement
        // it reports `None`, never a silently non-`Send` box.
        assert!(PlainFactory.create_sendable().is_none());
    }

    #[test]
    fn create_sendable_returns_send_erased_plugin() {
        let plugin = SendFactory
            .create_sendable()
            .expect("send-capable factory yields an instance");
        expect_send(&plugin);
        assert_eq!(plugin.descriptor().id, DESC.id);
    }

    #[test]
    fn erase_sendable_boxes_a_send_erased_plugin() {
        let plugin: Box<dyn ErasedPlugin + Send> = erase_sendable(SendGain);
        expect_send(&plugin);
        assert_eq!(plugin.descriptor().id, DESC.id);
        // `erase()`'s non-`Send` contract is unchanged — the plain
        // `Box<dyn ErasedPlugin>` carries no `Send` bound.
        let plain: Box<dyn ErasedPlugin> = erase(SendGain);
        assert_eq!(plain.descriptor().id, DESC.id);
    }

    #[test]
    fn legacy_control_does_not_claim_docked_resize() {
        let mut control = ControlFaceFromSendErased(erase_sendable(SendGain));
        assert!(!control.can_resize_docked_gui());
        assert!(!control.can_focus_docked_gui());
        assert!(!control.can_toggle_docked_gui());
    }

    #[test]
    fn send_erased_plugin_drives_the_erased_surface() {
        let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap();
        let mut context = ProcessContext::new();
        let mut plugin = erase_sendable(SendGain);
        plugin.prepare(&config, &mut context).unwrap();
        let mut outputs: [HostOutput<'_>; 0] = [];
        let result =
            plugin.process_host(&[], &mut outputs, EventList::empty(512), None, &mut context);
        assert_eq!(result.status, ProcessStatus::Continue);
    }
}
