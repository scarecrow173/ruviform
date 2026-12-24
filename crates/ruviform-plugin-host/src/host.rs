//! [`InProcessHost`] — the L0 backend: factory registry, instance
//! slots, command dispatch and the direct-call RT `process` path.
//!
//! Issue #113 splits each instance's storage into [`InstanceSlot`]:
//! the original `Plain` form (plugin owned outright) and the
//! `Shared` form for factories that opt in via
//! [`PluginFactory::create_sendable`]. A `Shared` slot keeps the
//! plugin and its processing context in a shared cell an RT
//! endpoint may `try_lock`, plus a lock-free lifecycle mirror and
//! epoch-guarded attach bookkeeping — every non-RT verb still
//! reaches the plugin through the pinned three-tier lock protocol
//! (`f0fccbd03243:docs/designs/engine-plugin-host-integration.md`).

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, TryLockError};

use ruviform_plugin_core::wire::{WIRE_MAX_CHANNELS, WIRE_MAX_FRAMES};
use ruviform_plugin_core::{
    BusDescriptor, DirtyNotice, Event, EventList, GuiFocusTarget, GuiKeyEvent, GuiPopupKind,
    GuiRequest, GuiRequestSink, GuiSize, Lifecycle, LifecycleError, LifecycleEvent, LifecycleState,
    OwnedPluginDescriptor, ParamInfoOwned, ParamNotice, ParameterGenerationTracker,
    ParameterInvalidationReason, ParameterScanResult, PluginHostMode, PluginInstanceIdentity,
    PluginProvenance, PrepareError, ProcessConfig, ProcessContext, ProcessResult, ProvenanceField,
    RescanAspects, StateCaptureAgreementCapability, StateCaptureContext, StateCaptureIssuer,
    StateCaptureMode, StateCaptureOutcome, StateCaptureProvenance, TransportInfo,
    stable_state_capture_boundary,
};

use crate::endpoint::{EndpointBounds, EndpointInner, L0Endpoint, PluginEndpoint};
use crate::l1::data::{mirror_decode, mirror_encode};
use crate::{
    ErasedPlugin, GuiHandle, HostCommand, HostError, HostInput, HostOutput, HostReply,
    PluginFactory, PluginHandle,
};

static HOST_RUN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// How one live instance's plugin/context storage is held — chosen
/// at `Instantiate` by the factory's `create_sendable` capability.
enum InstanceSlot {
    /// Direct form: the plugin is owned outright — `plugin_mut` can
    /// lend it, `process` calls it with no synchronization. Not
    /// endpoint-capable.
    Plain {
        /// The boxed plugin instance.
        plugin: Box<dyn ErasedPlugin>,
        /// Opaque per-instance context forwarded to
        /// `PluginProcessor`.
        context: ProcessContext,
    },
    /// Shared form — the plugin lives in [`SharedSlot`]'s
    /// mutex-guarded cell so a detached RT endpoint can reach it
    /// through `try_lock`. Every host verb runs the three-tier lock
    /// protocol; `plugin_mut` returns `None` (a `&mut` cannot be
    /// lent out of a `Mutex`).
    Shared(SharedSlot),
}

/// The `Shared` slot's endpoint-facing shared cell plus host-side
/// attach bookkeeping. (Named `SharedSlot`, not `Shared`, to avoid
/// colliding with `l1::Shared` — the L1 proxy state.)
struct SharedSlot {
    /// The mutex-guarded core the host and the endpoint share —
    /// host verbs take `core.lock()` (non-RT), the endpoint only
    /// ever `try_lock`s it. Any plugin panic unwinding through a
    /// held guard poisons the cell — a verb-CS hook *or* the
    /// host-side `process` Shared arm, which deliberately has no
    /// `catch_unwind` (the endpoint leg does). A poisoned lock is a
    /// `Failed` observation.
    core: Arc<Mutex<SendCore>>,
    /// The lock-free lifecycle mirror (same shape as the L1
    /// `rt_state` snapshot): stored `Release` inside the `core`
    /// critical section after every transition commit, read
    /// `Acquire` lock-free — `try_lock` observers only ever see
    /// fully committed state. The endpoint is the mirror's second
    /// writer via monotonic `fetch_max(Failed)`.
    mirror: Arc<AtomicU8>,
    /// Endpoint attach epoch — `0` free, `n` epoch `n` attached.
    /// CAS-guarded both ways so a stale endpoint `Drop` can never
    /// clear a newer attachment.
    attached: Arc<AtomicU64>,
    /// Host-side bookkeeping — the latest attach's bounds, consulted
    /// by the re-`Activate` bound gate. `attached != 0` is the
    /// authoritative liveness signal; this field is comparison data
    /// only.
    bound: Option<EndpointBounds>,
    /// Host-side epoch issuer — monotonic, starts at 1, bumped per
    /// claimed attach.
    next_epoch: u64,
}

/// The `Shared` slot's lock-protected contents — everything the RT
/// side reads under `try_lock` lives here. `Send` by construction.
pub(crate) struct SendCore {
    /// The `Send`-capable erased plugin (`create_sendable`).
    pub(crate) plugin: Box<dyn ErasedPlugin + Send>,
    /// Per-instance context — inside the shared cell so the
    /// endpoint can forward it to `process_host`.
    pub(crate) context: ProcessContext,
    /// The activated `ProcessConfig` — `Some` while the mirror is
    /// `Activated`/`Processing` (written on `Activate` commit,
    /// cleared on `Deactivate`/`Destroy`, always inside the `core`
    /// critical section — the `mirror ∈ {Activated, Processing}
    /// ⟹ activated.is_some()` invariant's home).
    pub(crate) activated: Option<ProcessConfig>,
}

/// One live instance slot: the slot storage plus the host-side
/// bookkeeping the command surface drives.
struct Instance {
    /// How the plugin/context are held — `Plain` or `Shared`.
    slot: InstanceSlot,
    /// The bookkeeping lifecycle — the legality/verb authority. For
    /// `Shared` slots it is also the `&mut`-entry-point half of the
    /// `Failed` observation union (the endpoint's
    /// `fetch_max(Failed)` can reach the mirror ahead of it — the
    /// convergence happens at the next `&mut` entry point).
    lifecycle: Lifecycle,
    /// Stamped into [`PluginHandle`]s; bumped on reuse so a stale
    /// handle is rejected instead of aliasing a new instance.
    generation: u16,
    /// Host-side capture-agreement issuer for this instance.
    capture_issuer: StateCaptureIssuer,
    /// Index of the factory that created this instance. Kept so the
    /// provenance query observes the creating factory rather than a
    /// registration-order lookup.
    factory_index: usize,
    /// Host-owned post-attach parameter snapshot registry for this
    /// instance. Generation, revision, display-only separation, lineage
    /// and publication failure atomicity all live in the core tracker;
    /// the host only orchestrates scans and handle lifetime.
    parameter_tracker: ParameterGenerationTracker,
}

impl Instance {
    fn new(slot: InstanceSlot, generation: u16, factory_index: usize) -> Self {
        Self {
            slot,
            lifecycle: Lifecycle::new(),
            generation,
            capture_issuer: StateCaptureIssuer::new(),
            factory_index,
            parameter_tracker: ParameterGenerationTracker::new(),
        }
    }
}

/// Converts the legacy static/pre-attach table into owned rows without
/// interning or leaking strings. This is only the documented static-only
/// fallback; it is never presented as evidence of a live ABI scan.
fn static_parameter_rows(plugin: &dyn ErasedPlugin) -> Vec<ParamInfoOwned> {
    plugin.params().iter().map(ParamInfoOwned::from).collect()
}

/// Runs one initial post-attach scan attempt. Failure deliberately only
/// leaves the tracker `Unknown`: `Initialize` owns the lifecycle hook,
/// while snapshot query/refresh owns scan success and retry. No scan
/// error or invalid table is ever partially published.
fn scan_initial_parameters(
    plugin: &mut dyn ErasedPlugin,
    tracker: &mut ParameterGenerationTracker,
) {
    let scan = match plugin.enumerate_parameters() {
        Ok(rows) => ParameterScanResult::Complete(rows),
        Err(HostError::Unsupported) => ParameterScanResult::Complete(static_parameter_rows(plugin)),
        Err(_) => ParameterScanResult::Failed,
    };
    let _ = tracker.apply_scan(scan);
}

/// Publishes one explicit complete scan, preserving `Unsupported` as a
/// static-only plugin answer and every other hook failure as the hook's
/// defined error. Publication rejection is fail-closed host/plugin data
/// failure; the tracker is the single owner of validation and atomicity.
fn scan_explicit_parameters(
    plugin: &mut dyn ErasedPlugin,
    tracker: &mut ParameterGenerationTracker,
) -> Result<(), HostError> {
    let rows = plugin.enumerate_parameters()?;
    tracker
        .apply_scan(ParameterScanResult::Complete(rows))
        .map_err(|_| HostError::PluginFailed)?;
    Ok(())
}

/// A rescan notice is structural only when its neutral aspect bits can
/// invalidate write-routing/capability metadata. `VALUES`, `INFO`, `TEXT`
/// and other display/value/latency-like notices stay display/refetch
/// signals; `ALL`, `RELOAD`, `IO`, `OTHER` and unknown retained bits are
/// conservative invalidators.
fn is_structural_rescan(notice: &ParamNotice) -> bool {
    let ParamNotice::RescanRequested { aspects } = notice else {
        return false;
    };
    let non_structural = RescanAspects::VALUES.bits()
        | RescanAspects::INFO.bits()
        | RescanAspects::TEXT.bits()
        | RescanAspects::LATENCY.bits()
        | RescanAspects::MIDI_CC.bits()
        | RescanAspects::KEYSWITCH.bits();
    aspects.bits() & !non_structural != 0
}

/// Applies newly drained notices to the instance-local tracker. Draining
/// itself does not scan; it only records conservative invalidation so a
/// later explicit refresh must publish before writes can trust a new
/// generation.
fn invalidate_for_param_notices(tracker: &mut ParameterGenerationTracker, drained: &[ParamNotice]) {
    if drained.iter().any(is_structural_rescan) {
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
    }
}

/// The `Shared` slot's only host-side mirror-write form: publish
/// the just-committed bookkeeping state. Called inside the `core`
/// critical section — `try_lock` observers can never see a
/// half-committed mirror (the endpoint's `fetch_max(Failed)` is the
/// sole out-of-CS writer, and it is monotonic).
fn set_state(slot: &SharedSlot, state: LifecycleState) {
    slot.mirror.store(mirror_encode(state), Ordering::Release);
}

/// The in-process surface has no capability query — an accepted
/// docked `open_gui` proves `dock` (bit 0) and the close verb
/// proves `close` (bit 7): `0x81` in the wire v6
/// `Opened.capabilities` layout.
const L0_OPENED_CAPABILITIES: u32 = 0x81;

/// The `Failed` convergence every `Shared` observation funnels
/// into: commit [`LifecycleEvent::Failed`] into the bookkeeping
/// lifecycle (idempotent — `Failed` re-reports skip the illegal
/// re-transition) and return the defined rejection. The mirror is
/// not written here: host-side mirror stores happen only inside
/// the `core` critical section (unreachable on a poisoned lock —
/// the exact case this converges), and the endpoint's
/// `fetch_max(Failed)` is the design's single out-of-CS writer.
fn converge_failed(lifecycle: &mut Lifecycle) -> HostError {
    if !lifecycle.state().is_failed() {
        // Legal from every live pre-terminal state.
        let _ = lifecycle.transition(LifecycleEvent::Failed);
    }
    HostError::Failed
}

/// The bus-enumeration result [`InProcessHost::buses`] and
/// [`crate::PluginHost::buses`] return — an honest "reported" vs
/// "unavailable" distinction.
///
/// `Reported` carries the plugin's declared [`BusDescriptor`]s in
/// the adapter's declared order. `Unavailable` means the layer or
/// plugin cannot enumerate buses authoritatively (an out-of-process
/// L1 instance has no wire verb for it yet) — callers must not infer
/// a bus layout from it.
///
/// **RT contract:** non-RT only — `Reported` owns a vec.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum BusReport {
    /// The plugin's declared bus table (possibly empty when the
    /// plugin declares none — an empty report is "declared none",
    /// distinct from `Unavailable`).
    Reported(Vec<BusDescriptor>),
    /// Bus enumeration is unavailable at this layer or the plugin is
    /// not authoritative for its host-visible topology.
    Unavailable,
}

/// Converts the neutral plugin contract's three-state bus answer into
/// the host surface's honest reported/unavailable split.
fn bus_report(plugin: &dyn ErasedPlugin) -> BusReport {
    match plugin.buses() {
        Some(table) => BusReport::Reported(table.to_vec()),
        None => BusReport::Unavailable,
    }
}

/// The plugin→host report drain result
/// [`InProcessHost::drain_output_reports`] and
/// [`crate::PluginHost::drain_output_reports`] return — an honest
/// "drained" vs "unavailable" distinction, the same shape
/// [`BusReport`] gives `buses`.
///
/// `Drained` means the instance's pending reports were appended to
/// the caller's buffer — possibly zero reports; callers measure the
/// drain by the `out` length delta. `Unavailable` means the layer
/// cannot surface plugin→host reports at all (an out-of-process L1
/// instance has no wire verb for them yet, and video slots have no
/// report surface) — callers must not infer report silence from it.
///
/// **RT contract:** non-RT only — returned by value.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum ReportDrain {
    /// The instance's pending reports were drained into `out`.
    Drained,
    /// Report draining is unavailable at this layer.
    Unavailable,
}

fn capture_provenance(lifecycle: LifecycleState) -> StateCaptureProvenance {
    if stable_state_capture_boundary(lifecycle) {
        StateCaptureProvenance::HostStableBoundary { lifecycle }
    } else {
        StateCaptureProvenance::Unverified { lifecycle }
    }
}

fn begin_capture_plain(
    plugin: &mut dyn ErasedPlugin,
    lifecycle: LifecycleState,
    issuer: &mut StateCaptureIssuer,
) -> Result<HostReply, HostError> {
    if plugin.state_capture_capability().agreement != StateCaptureAgreementCapability::Declared {
        return Err(HostError::Unsupported);
    }
    let context = issuer.begin(lifecycle)?;
    if let Err(error) = plugin.begin_state_capture(context) {
        issuer.invalidate();
        return Err(error);
    }
    Ok(HostReply::StateCaptureAgreement { context })
}

fn capture_state_plain(
    plugin: &mut dyn ErasedPlugin,
    lifecycle: LifecycleState,
    issuer: &mut StateCaptureIssuer,
    mode: StateCaptureMode,
) -> Result<HostReply, HostError> {
    let (bytes, provenance) = match mode {
        StateCaptureMode::AdHoc => {
            let bytes = plugin.save_state()?;
            (bytes, capture_provenance(lifecycle))
        }
        StateCaptureMode::Agreed { token } => {
            let context: StateCaptureContext = issuer.take_for_capture(token, lifecycle)?;
            if plugin.state_capture_capability().agreement
                != StateCaptureAgreementCapability::Declared
            {
                return Err(HostError::Unsupported);
            }
            let response = plugin.capture_state_with_agreement(context)?;
            if response.token != token {
                return Err(HostError::PluginFailed);
            }
            (
                response.bytes,
                StateCaptureProvenance::VerifiedAgreement { token, lifecycle },
            )
        }
        _ => return Err(HostError::Unsupported),
    };
    Ok(HostReply::CapturedState {
        outcome: StateCaptureOutcome { bytes, provenance },
    })
}

/// The L0 host: executes [`HostCommand`]s in-process against
/// registered factories and exposes the direct-call RT processing
/// path.
///
/// Per the plugin-isolation design (`f0fccbd03243:docs/designs/plugin-isolation.md`)
/// L0 is the default path: callers use the same command surface an L1
/// out-of-process backend will serve later, and `process` stays a
/// direct `&mut dyn PluginProcessor` call — no IPC, no blocking.
///
/// **RT contract:** command dispatch (`execute`, `register_factory`)
/// is **non-RT only**. [`InProcessHost::process`] and
/// [`InProcessHost::plugin_mut`] are the RT surface — allocation-free
/// and non-blocking by construction.
pub struct InProcessHost {
    factories: Vec<Box<dyn PluginFactory>>,
    /// `None` marks a destroyed slot available for reuse.
    instances: Vec<Option<Instance>>,
    /// Per-slot handle generation — survives `destroy`, so a reused
    /// slot's next handle bumps past every stale one instead of
    /// aliasing it.
    generations: Vec<u16>,
    /// Indices of reusable `None` slots.
    free_slots: Vec<u32>,
    /// Process-unique host-run discriminator used only to namespace
    /// the opaque host-local instance identity token.
    run_id: u64,
}

impl Default for InProcessHost {
    fn default() -> Self {
        Self::new()
    }
}

impl InProcessHost {
    /// An empty host with no registered factories.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn new() -> Self {
        Self {
            factories: Vec::new(),
            instances: Vec::new(),
            generations: Vec::new(),
            free_slots: Vec::new(),
            run_id: HOST_RUN_COUNTER.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Registers one plugin type for `Scan`/`Instantiate`.
    ///
    /// **RT contract:** non-RT only.
    pub fn register_factory(&mut self, factory: Box<dyn PluginFactory>) {
        self.factories.push(factory);
    }

    /// Executes one non-RT command against the registry and the
    /// instance it names.
    ///
    /// **RT contract:** non-RT only — may allocate and call non-RT
    /// plugin hooks.
    ///
    /// # Errors
    ///
    /// [`HostError`] — see each variant for the failure condition.
    pub fn execute(&mut self, command: HostCommand) -> Result<HostReply, HostError> {
        let invalidates_capture = match &command {
            HostCommand::Initialize { handle }
            | HostCommand::Activate { handle, .. }
            | HostCommand::StartProcessing { handle }
            | HostCommand::StopProcessing { handle }
            | HostCommand::Deactivate { handle }
            | HostCommand::Destroy { handle }
            | HostCommand::RestoreState { handle, .. } => Some(*handle),
            _ => None,
        };
        if let Some(handle) = invalidates_capture {
            self.invalidate_capture_agreement(handle);
        }
        match command {
            HostCommand::Scan => Ok(HostReply::Scanned(
                self.factories
                    .iter()
                    .map(|factory| factory.descriptor())
                    .collect(),
            )),
            HostCommand::Instantiate { plugin_id } => self.instantiate(&plugin_id),
            HostCommand::Initialize { handle } => self.initialize(handle),
            HostCommand::Activate { handle, config } => self.activate(handle, &config),
            HostCommand::StartProcessing { handle } => self.start_processing(handle),
            HostCommand::StopProcessing { handle } => self.stop_processing(handle),
            HostCommand::Deactivate { handle } => self.deactivate(handle),
            HostCommand::Destroy { handle } => self.destroy(handle),
            HostCommand::SaveState { handle } => self.save_state(handle),
            HostCommand::RestoreState { handle, bytes } => self.restore_state(handle, &bytes),
            HostCommand::BeginStateCapture { handle } => self.begin_state_capture(handle),
            HostCommand::CaptureState { handle, mode } => self.capture_state(handle, mode),
            HostCommand::QueryProvenance { handle } => self.query_provenance(handle),
            HostCommand::GetParameterSnapshot { handle } => self.get_parameter_snapshot(handle),
            HostCommand::ReenumerateParameters { handle } => self.reenumerate_parameters(handle),
            // `size` is advisory on the in-process surface — the
            // plugin's `open_gui` has no size vocabulary, so L0
            // opens at the plugin's preferred size.
            HostCommand::OpenGui { handle, parent, .. } => self.open_gui(handle, parent),
            HostCommand::OpenGuiWithMode {
                handle,
                mode,
                parent,
                ..
            } => match mode {
                // L0 has no host-owned floating mechanism. A docked explicit
                // open is the same plain in-process attach the legacy variant
                // already carries; anything else is refused rather than
                // silently reinterpreted.
                ruviform_plugin_core::wire::OpenGuiMode::Docked => self.open_gui(handle, parent),
                _ => Err(HostError::Unsupported),
            },
            HostCommand::CloseGui { handle } => self.close_gui(handle),
            HostCommand::SetGuiSize { handle, size } => self.set_gui_size(handle, size),
            HostCommand::SetGuiVisibility { handle, visible } => {
                self.set_gui_visibility(handle, visible)
            }
            HostCommand::SetGuiParent { handle, parent } => self.set_gui_parent(handle, parent),
            HostCommand::SetGuiFocus { handle, focused } => self.set_gui_focus(handle, focused),
            HostCommand::SendGuiKey { handle, event } => self.send_gui_key(handle, event),
            // Pointer delivery is HWND-message-level runner machinery
            // (wire v17) — the L0 in-process surface has no plugin-API
            // pointer hook and no container HWND to inject into, so
            // the defined refusal is `Unsupported`.
            HostCommand::SendGuiPointer { .. } => Err(HostError::Unsupported),
            HostCommand::SetGuiFocusTarget { handle, target } => {
                self.set_gui_focus_target(handle, target)
            }
            HostCommand::SetGuiPopup { handle, kind, open } => {
                self.set_gui_popup(handle, kind, open)
            }
        }
    }

    fn invalidate_capture_agreement(&mut self, handle: PluginHandle) {
        if let Some(instance) = self
            .instances
            .get_mut(handle.slot() as usize)
            .and_then(Option::as_mut)
            .filter(|instance| instance.generation == handle.generation())
        {
            instance.capture_issuer.invalidate();
        }
    }

    /// Direct access to an instance for the L0 RT path (e.g. bespoke
    /// [`ErasedPlugin::process_host`] dispatch).
    ///
    /// Returns `None` for an invalid handle, and always `None` for a
    /// `Shared` slot — a `&mut` cannot be lent out of the shared
    /// mutex (the same defined shape `PluginHost` gives L1 slots);
    /// callers must only invoke processing while [`lifecycle_state`]
    /// reports `Processing` — or use [`InProcessHost::process`],
    /// which checks it for them.
    ///
    /// **RT contract:** RT-suitable — no allocation, no blocking.
    ///
    /// [`lifecycle_state`]: InProcessHost::lifecycle_state
    pub fn plugin_mut(&mut self, handle: PluginHandle) -> Option<&mut dyn ErasedPlugin> {
        let instance = self
            .instances
            .get_mut(handle.slot() as usize)
            .and_then(Option::as_mut)
            .filter(|instance| instance.generation == handle.generation())?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => Some(&mut **plugin as &mut dyn ErasedPlugin),
            // `Mutex`-guarded — no `&mut` lend-out (L1-parity rule).
            InstanceSlot::Shared(_) => None,
        }
    }

    /// The instance's current lifecycle state, `None` for an invalid
    /// handle.
    ///
    /// For a `Shared` slot this reads the lock-free mirror only —
    /// never `core.lock()` — so it reports the `Failed` observation
    /// union (an endpoint's `fetch_max(Failed)` is visible before
    /// the bookkeeping lifecycle catches it up).
    ///
    /// **RT contract:** RT-suitable — no allocation, no blocking.
    #[must_use]
    pub fn lifecycle_state(&self, handle: PluginHandle) -> Option<LifecycleState> {
        let instance = self
            .instances
            .get(handle.slot() as usize)
            .and_then(Option::as_ref)
            .filter(|instance| instance.generation == handle.generation())?;
        Some(match &instance.slot {
            InstanceSlot::Plain { .. } => instance.lifecycle.state(),
            InstanceSlot::Shared(slot) => mirror_decode(slot.mirror.load(Ordering::Acquire)),
        })
    }

    /// The RT processing path: validates `Processing` state (feeding
    /// the lifecycle `Process` event) then calls the plugin's erased
    /// [`ErasedPlugin::process_host`] directly.
    ///
    /// This is the L0 branch of the isolation design — a plain
    /// in-process call, no IPC and no blocking. `inputs`/`outputs`
    /// carry one erased view per enabled bus; the caller builds the
    /// slices (stack array or reusable scratch — nothing here
    /// allocates). On a `Shared` slot the plugin call goes through
    /// `core.try_lock()` — never a blocking `lock` on the RT path —
    /// so a non-RT verb holding the cell is the defined busy bypass.
    ///
    /// Plugin panics are *not* caught here — unlike the endpoint's
    /// `process`, this direct-call path has no `catch_unwind`, so a
    /// panicking plugin propagates to the caller. RT callers that
    /// need panic isolation must use the endpoint path instead. On a
    /// `Shared` slot a propagated panic additionally unwinds through
    /// the held `core` guard and poisons the cell — the next
    /// observation converges to `Failed`. Deliberate asymmetry vs
    /// `Plain`: a panicking plugin must not be re-entered.
    ///
    /// **RT contract:** RT-suitable — the lifecycle transition is a
    /// `const` table lookup; nothing here allocates or blocks.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle;
    /// [`HostError::Lifecycle`] when the instance is not
    /// `Processing`; [`HostError::Failed`] on the `Failed`
    /// observation union; [`HostError::EndpointUnavailable`] while a
    /// `Shared` slot's cell is busy.
    pub fn process(
        &mut self,
        handle: PluginHandle,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
    ) -> Result<ProcessResult, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, context } => {
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Process)
                    .map_err(HostError::Lifecycle)?;
                Ok(plugin.process_host(inputs, outputs, events, transport, context))
            }
            InstanceSlot::Shared(slot) => {
                // `Failed` union — mirror first, then the in-lock
                // re-read below.
                if mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed() {
                    return Err(converge_failed(&mut instance.lifecycle));
                }
                // `try_lock` only — a held lock is a non-RT verb
                // mid-flight: temporary bypass, `outputs` unchanged.
                // Poisoned is a `Failed` observation.
                let mut core = match slot.core.try_lock() {
                    Ok(core) => core,
                    Err(TryLockError::WouldBlock) => {
                        return Err(HostError::EndpointUnavailable);
                    }
                    Err(TryLockError::Poisoned(_)) => {
                        return Err(converge_failed(&mut instance.lifecycle));
                    }
                };
                // In-lock mirror re-read — authoritative committed
                // state now that the CS is held.
                if mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed() {
                    return Err(converge_failed(&mut instance.lifecycle));
                }
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Process)
                    .map_err(HostError::Lifecycle)?;
                set_state(slot, instance.lifecycle.state());
                let core = &mut *core;
                Ok(core
                    .plugin
                    .process_host(inputs, outputs, events, transport, &mut core.context))
            }
        }
    }

    /// The attach-side lifecycle gate, shared by the public prelude
    /// ([`PluginHost::prepare_endpoint`](crate::PluginHost::prepare_endpoint)
    /// runs it for its own state step) and the inner
    /// [`InProcessHost::attach_endpoint`] — the design's rejection
    /// order puts state before every other check.
    ///
    /// `Failed` — the union observation (`Shared` reads the mirror,
    /// so an endpoint's `fetch_max(Failed)` is seen ahead of the
    /// bookkeeping lifecycle, **plus** the `core` poison flag,
    /// which covers a panicked plugin call that unwound before the
    /// mirror could move) — converges the bookkeeping lifecycle and
    /// reports `Err(HostError::Failed)`; anything below `Activated`
    /// (`Created`/`Initialized`/an anomalous terminal observation)
    /// is `Err(HostError::Lifecycle)`, the same shape a rejected
    /// `Process` event takes.
    ///
    /// **RT contract:** non-RT only — a bookkeeping transition may
    /// run; no locks are taken.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle;
    /// [`HostError::Failed`] on the `Failed` union; and
    /// [`HostError::Lifecycle`] below `Activated`.
    pub(crate) fn check_attachable_state(&mut self, handle: PluginHandle) -> Result<(), HostError> {
        let instance = self.instance_mut(handle)?;
        // For `Shared` the mirror is the observation union (the
        // endpoint may have converged it to `Failed` ahead of the
        // bookkeeping lifecycle); `Plain` reads the lifecycle
        // itself.
        let observed = match &instance.slot {
            // The union's poison half: a panicked plugin call that
            // unwound through a held `core` guard (a verb-CS hook
            // or the host-side `process` arm) leaves the mirror at
            // its last committed store, so `is_poisoned` is the
            // same `Failed` observation the inner `lock()` `Err`
            // arm and `destroy` make — a non-locking flag read, so
            // "no locks in the prelude" stays true.
            InstanceSlot::Shared(slot) if slot.core.is_poisoned() => LifecycleState::Failed,
            InstanceSlot::Shared(slot) => mirror_decode(slot.mirror.load(Ordering::Acquire)),
            InstanceSlot::Plain { .. } => instance.lifecycle.state(),
        };
        match observed {
            LifecycleState::Activated | LifecycleState::Processing => Ok(()),
            LifecycleState::Failed => Err(converge_failed(&mut instance.lifecycle)),
            state => Err(HostError::Lifecycle(LifecycleError::IllegalTransition {
                from: state,
                event: LifecycleEvent::Process,
            })),
        }
    }

    /// The attach-side occupancy gate — the public prelude's
    /// presence check for the L0 route
    /// ([`PluginHost::prepare_endpoint`](crate::PluginHost::prepare_endpoint)
    /// runs it before the uniform bounds check so an occupied or
    /// incapable slot reports `EndpointUnavailable` ahead of any
    /// bounds violation).
    ///
    /// Both `Err(HostError::EndpointUnavailable)` reasons live here:
    /// a `Plain` slot (a non-`Send` factory — never endpoint-
    /// capable) and a `Shared` slot whose epoch flag is already
    /// claimed (`attached != 0` — the single-endpoint rule). The
    /// read is one atomic load; the inner attach's epoch CAS stays
    /// the authoritative claim (this is a pre-check, not the attach
    /// itself).
    ///
    /// **RT contract:** non-RT only by call site — the body is a
    /// lock-free atomic read.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle;
    /// [`HostError::EndpointUnavailable`] for a `Plain` slot or a
    /// `Shared` slot with a live endpoint.
    pub(crate) fn check_endpoint_free(&self, handle: PluginHandle) -> Result<(), HostError> {
        let instance = self
            .instances
            .get(handle.slot() as usize)
            .and_then(Option::as_ref)
            .filter(|instance| instance.generation == handle.generation())
            .ok_or(HostError::InvalidHandle)?;
        match &instance.slot {
            InstanceSlot::Plain { .. } => Err(HostError::EndpointUnavailable),
            InstanceSlot::Shared(slot) => {
                if slot.attached.load(Ordering::Acquire) == 0 {
                    Ok(())
                } else {
                    Err(HostError::EndpointUnavailable)
                }
            }
        }
    }

    /// The L0 inner of `PluginHost::prepare_endpoint` — attaches one
    /// RT endpoint to a live `Shared` instance.
    ///
    /// Rejection order is pinned by the design: **(1)** state — the
    /// `Failed` observation union converges to `Err(Failed)`,
    /// anything below `Activated` is `Err(Lifecycle)`; **(2)** slot
    /// shape — a `Plain` slot is `Err(EndpointUnavailable)`;
    /// **(3)** the activated-layer bounds check (under `core.lock()`
    /// — `SendCore.activated` is its source): non-zero,
    /// `≤ WIRE_MAX_*` and `≥ activated.max_frames`, violations are
    /// `Err(Prepare(UnsupportedConfig))`; **(4)** the epoch CAS
    /// attach — non-zero `attached` is `Err(EndpointUnavailable)`;
    /// **(5)** `in_scratch` preallocation — `AudioBuffer::try_new`
    /// failure maps to `Err(Prepare(UnsupportedConfig))` and
    /// releases the epoch claim. A rejected attach consumes nothing.
    ///
    /// Order note: the inner sequence runs the bounds check *before*
    /// the occupancy CAS — deliberately the inverse of the public
    /// prelude order (state → presence/slot → bounds) that Task 4's
    /// `PluginHost::prepare_endpoint` must enforce, where an attach
    /// on an occupied slot reports `Err(EndpointUnavailable)` even
    /// when the bounds are also invalid. Inner-side, bounds-first
    /// means a bounds-rejected attach never touched `attached` —
    /// "a rejected attach consumes nothing" needs no release step.
    ///
    /// **RT contract:** non-RT only — allocates and takes
    /// `core.lock()` (the caller-side prepare step).
    ///
    /// # Errors
    ///
    /// [`HostError`] — per the pinned order above.
    pub(crate) fn attach_endpoint(
        &mut self,
        handle: PluginHandle,
        bounds: EndpointBounds,
    ) -> Result<PluginEndpoint, HostError> {
        // (1) state — the same gate the public prelude runs
        // (`PluginHost::prepare_endpoint` calls it for its own (1)
        // step; this repeat is the inner layer's defense-in-depth —
        // a state rejection always precedes every other check).
        self.check_attachable_state(handle)?;
        let instance = self.instance_mut(handle)?;
        // (2) slot shape — `Plain` instances are not endpoint-capable.
        let InstanceSlot::Shared(slot) = &mut instance.slot else {
            return Err(HostError::EndpointUnavailable);
        };
        // (3) activated-layer bounds — `SendCore.activated` is only
        // readable under `core.lock()`; like every verb critical
        // section, the lock re-checks the `Failed` union first.
        let activated = {
            let Ok(core) = slot.core.lock() else {
                return Err(converge_failed(&mut instance.lifecycle));
            };
            if mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed() {
                return Err(converge_failed(&mut instance.lifecycle));
            }
            let Some(activated) = core.activated else {
                // `Activated`/`Processing` implies
                // `activated.is_some()` — unreachable in-protocol; a
                // defined rejection, not a panic.
                debug_assert!(false, "activated lifecycle implies a stored ProcessConfig");
                return Err(HostError::Lifecycle(LifecycleError::IllegalTransition {
                    from: instance.lifecycle.state(),
                    event: LifecycleEvent::Process,
                }));
            };
            activated
        };
        if bounds.max_frames == 0
            || bounds.channels == 0
            || bounds.max_frames > WIRE_MAX_FRAMES
            || bounds.channels > WIRE_MAX_CHANNELS
            || bounds.max_frames < activated.max_frames()
        {
            return Err(HostError::Prepare(PrepareError::UnsupportedConfig));
        }
        // (4) epoch CAS — the single-endpoint rule.
        let epoch = slot.next_epoch;
        if slot
            .attached
            .compare_exchange(0, epoch, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(HostError::EndpointUnavailable);
        }
        // The counter may skip values — a post-claim rejection (the
        // `in_scratch` failure below) releases the claim but keeps
        // the bump. Epochs are opaque; the gap is harmless.
        slot.next_epoch += 1;
        // (5) bound-shaped `in_scratch` preallocation — any failure
        // releases the just-claimed epoch (a rejected attach consumes
        // nothing).
        let in_scratch = match crate::endpoint::in_scratch(bounds, activated.sample_rate()) {
            Ok(scratch) => scratch,
            Err(error) => {
                slot.attached.store(0, Ordering::Release);
                return Err(error);
            }
        };
        slot.bound = Some(bounds);
        Ok(PluginEndpoint::new(
            EndpointInner::L0(L0Endpoint {
                core: Arc::clone(&slot.core),
                mirror: Arc::clone(&slot.mirror),
                attached: Arc::clone(&slot.attached),
                epoch,
            }),
            bounds,
            in_scratch,
            // L0 is a direct call — no pipeline latency.
            0,
        ))
    }

    /// Runs one `Shared`-slot verb under the pinned three-tier lock
    /// protocol:
    ///
    /// 1. entry pre-check — `mirror == Failed` converges without
    ///    touching `core`;
    /// 2. `core.lock()` — `Err(PoisonError)` (any plugin panic
    ///    unwinding through a held guard poisons — a verb-CS hook or
    ///    the host-side `process` Shared arm) converges the same
    ///    way;
    /// 3. in-CS mirror re-read — `Failed` releases the guard and
    ///    converges without running `body` (no hook, no transition,
    ///    no `set_state`).
    ///
    /// `body` runs inside the critical section — legality check,
    /// transition commit, `set_state` mirror store and the plugin
    /// hook all under the one guard (state verbs run an empty
    /// transition part) — so `try_lock` observers only ever see
    /// fully committed state.
    ///
    /// Starvation note: the blocking `lock()` means every verb —
    /// `destroy`'s `into_inner` teardown excepted — queues behind an
    /// in-flight endpoint `process`; a wedged plugin starves verbs.
    /// Acceptable: a wedged plugin has already broken the stream.
    fn shared_verb<R>(
        slot: &SharedSlot,
        lifecycle: &mut Lifecycle,
        body: impl FnOnce(&mut Lifecycle, &SharedSlot, &mut SendCore) -> Result<R, HostError>,
    ) -> Result<R, HostError> {
        // (1) entry pre-check — converge without locking.
        if mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed() {
            return Err(converge_failed(lifecycle));
        }
        // (2) a poisoned lock is a `Failed` observation.
        let Ok(mut core) = slot.core.lock() else {
            return Err(converge_failed(lifecycle));
        };
        // (3) authoritative committed state, now the CS is held.
        if mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed() {
            return Err(converge_failed(lifecycle));
        }
        body(lifecycle, slot, &mut core)
    }

    fn instantiate(&mut self, plugin_id: &str) -> Result<HostReply, HostError> {
        let position = self
            .factories
            .iter()
            .position(|factory| factory.descriptor().id == plugin_id)
            .ok_or(HostError::UnknownPluginId)?;
        // Opt-in endpoint capability: a `Send`-capable instance goes
        // into a `Shared` slot; anything else keeps the direct
        // `Plain` form (`create()` unchanged — non-`Send` L0 use is
        // not regressed).
        let slot = match self.factories[position].create_sendable() {
            Some(plugin) => InstanceSlot::Shared(SharedSlot {
                core: Arc::new(Mutex::new(SendCore {
                    plugin,
                    context: ProcessContext::new(),
                    activated: None,
                })),
                mirror: Arc::new(AtomicU8::new(mirror_encode(LifecycleState::Created))),
                attached: Arc::new(AtomicU64::new(0)),
                bound: None,
                next_epoch: 1,
            }),
            None => InstanceSlot::Plain {
                plugin: self.factories[position].create(),
                context: ProcessContext::new(),
            },
        };
        if let Some(slot_index) = self.free_slots.pop() {
            let index = slot_index as usize;
            let generation = self.generations[index].wrapping_add(1);
            self.generations[index] = generation;
            self.instances[index] = Some(Instance::new(slot, generation, position));
            Ok(HostReply::Instantiated {
                handle: PluginHandle::new(slot_index, generation),
            })
        } else {
            let slot_index = u32::try_from(self.instances.len()).expect("instance slots fit u32");
            self.instances.push(Some(Instance::new(slot, 0, position)));
            self.generations.push(0);
            Ok(HostReply::Instantiated {
                handle: PluginHandle::new(slot_index, 0),
            })
        }
    }

    /// Answers the instance-scoped provenance query.
    ///
    /// The descriptor is plugin-authored scan metadata (`ScanVerified`),
    /// not independently authenticated plugin identity. Artifact/ABI/
    /// adapter revision are present only when the creating factory is an
    /// adapter implementation that measured its loaded artifact through
    /// [`PluginFactory::adapter_load_provenance`]. A statically linked
    /// factory therefore honestly reports those dimensions as
    /// `Unsupported` rather than inventing a binary identity. The opaque
    /// instance token namespaces host run, handle slot and generation; it
    /// distinguishes live/reused instances in this process but is not a
    /// cryptographic identity.
    fn query_provenance(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let factory_index = self.instance_mut(handle)?.factory_index;
        let factory = &self.factories[factory_index];
        let load = factory.adapter_load_provenance();
        let provenance = PluginProvenance {
            descriptor: ProvenanceField::scan_verified(OwnedPluginDescriptor::from(
                factory.descriptor(),
            )),
            artifact: load.as_ref().map_or(ProvenanceField::Unsupported, |load| {
                load.artifact
                    .clone()
                    .map_or(ProvenanceField::Unknown, ProvenanceField::host_observed)
            }),
            abi: load.as_ref().map_or(ProvenanceField::Unsupported, |load| {
                ProvenanceField::host_observed(load.abi.clone())
            }),
            host_mode: ProvenanceField::host_observed(PluginHostMode::InProcess),
            adapter_revision: load.as_ref().map_or(ProvenanceField::Unsupported, |load| {
                ProvenanceField::host_observed(load.adapter_revision.clone())
            }),
            instance: ProvenanceField::host_observed(PluginInstanceIdentity {
                token: format!(
                    "l0:{}:{}:{}:{}",
                    std::process::id(),
                    self.run_id,
                    handle.slot(),
                    handle.generation()
                ),
            }),
        };
        Ok(HostReply::Provenance {
            provenance: Box::new(provenance),
        })
    }

    /// Returns the registry-held immutable parameter snapshot/status. The
    /// plugin is deliberately not touched: query is an observation of the
    /// last successful publication, never a scan.
    fn get_parameter_snapshot(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        Ok(HostReply::ParameterSnapshot {
            status: instance.parameter_tracker.status().clone(),
        })
    }

    /// Runs explicit non-RT re-enumeration. Only a complete hook result is
    /// offered to the core tracker; an invalid table or tracker exhaustion
    /// rejects without mutating the prior publication.
    fn reenumerate_parameters(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                scan_explicit_parameters(plugin.as_mut(), &mut instance.parameter_tracker)?;
            }
            InstanceSlot::Shared(slot) => {
                let tracker = &mut instance.parameter_tracker;
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    scan_explicit_parameters(core.plugin.as_mut(), tracker)
                })?;
            }
        }
        Ok(HostReply::ParameterSnapshot {
            status: instance.parameter_tracker.status().clone(),
        })
    }

    fn initialize(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                // Validate before the hook: `InitFailed` is only
                // reachable from `Created`, so the success transition
                // commits last.
                instance
                    .lifecycle
                    .state()
                    .transition(LifecycleEvent::Initialize)
                    .map_err(HostError::Lifecycle)?;
                if let Err(error) = plugin.init() {
                    // Reported failure destination: the machine stays
                    // Created.
                    let _ = instance.lifecycle.transition(LifecycleEvent::InitFailed);
                    return Err(error);
                }
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Initialize)
                    .map_err(HostError::Lifecycle)?;
                scan_initial_parameters(plugin.as_mut(), &mut instance.parameter_tracker);
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                let tracker = &mut instance.parameter_tracker;
                Self::shared_verb(slot, &mut instance.lifecycle, |lifecycle, slot, core| {
                    // Same semantics as `Plain` — legality → hook →
                    // commit → store — all inside the one critical
                    // section.
                    lifecycle
                        .state()
                        .transition(LifecycleEvent::Initialize)
                        .map_err(HostError::Lifecycle)?;
                    if let Err(error) = core.plugin.init() {
                        let _ = lifecycle.transition(LifecycleEvent::InitFailed);
                        set_state(slot, lifecycle.state());
                        return Err(error);
                    }
                    lifecycle
                        .transition(LifecycleEvent::Initialize)
                        .map_err(HostError::Lifecycle)?;
                    set_state(slot, lifecycle.state());
                    scan_initial_parameters(core.plugin.as_mut(), tracker);
                    Ok(HostReply::Ok)
                })
            }
        }
    }

    fn activate(
        &mut self,
        handle: PluginHandle,
        config: &ProcessConfig,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, context } => {
                // Same shape: `ActivateFailed` is only reachable from
                // `Initialized`, so `Activate` commits after
                // `prepare`.
                instance
                    .lifecycle
                    .state()
                    .transition(LifecycleEvent::Activate)
                    .map_err(HostError::Lifecycle)?;
                if let Err(error) = plugin.prepare(config, context) {
                    // Reported failure destination: back to
                    // Initialized, retryable.
                    let _ = instance
                        .lifecycle
                        .transition(LifecycleEvent::ActivateFailed);
                    return Err(HostError::Prepare(error));
                }
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Activate)
                    .map_err(HostError::Lifecycle)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |lifecycle, slot, core| {
                    lifecycle
                        .state()
                        .transition(LifecycleEvent::Activate)
                        .map_err(HostError::Lifecycle)?;
                    // Re-`Activate` bound gate: while an endpoint is
                    // attached (`attached != 0` is authoritative; the
                    // `bound` field is the recorded bound) a new
                    // `max_frames` above the attach-time bound would
                    // break the scratch contract — reject before any
                    // commit or `activated` update.
                    if slot.attached.load(Ordering::Acquire) != 0
                        && slot
                            .bound
                            .is_some_and(|bound| config.max_frames() > bound.max_frames)
                    {
                        return Err(HostError::Prepare(PrepareError::UnsupportedConfig));
                    }
                    if let Err(error) = core.plugin.prepare(config, &mut core.context) {
                        let _ = lifecycle.transition(LifecycleEvent::ActivateFailed);
                        set_state(slot, lifecycle.state());
                        return Err(HostError::Prepare(error));
                    }
                    lifecycle
                        .transition(LifecycleEvent::Activate)
                        .map_err(HostError::Lifecycle)?;
                    // Publish the new activated config before the
                    // mirror — `mirror ∈ {Activated, Processing}
                    // ⟹ activated.is_some()`.
                    core.activated = Some(*config);
                    set_state(slot, lifecycle.state());
                    Ok(HostReply::Ok)
                })
            }
        }
    }

    fn start_processing(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                instance
                    .lifecycle
                    .transition(LifecycleEvent::StartProcessing)
                    .map_err(HostError::Lifecycle)?;
                if let Err(error) = plugin.start_processing() {
                    // Roll back: the plugin never started processing.
                    let _ = instance
                        .lifecycle
                        .transition(LifecycleEvent::StopProcessing);
                    return Err(error);
                }
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |lifecycle, slot, core| {
                    lifecycle
                        .transition(LifecycleEvent::StartProcessing)
                        .map_err(HostError::Lifecycle)?;
                    set_state(slot, lifecycle.state());
                    if let Err(error) = core.plugin.start_processing() {
                        let _ = lifecycle.transition(LifecycleEvent::StopProcessing);
                        set_state(slot, lifecycle.state());
                        return Err(error);
                    }
                    Ok(HostReply::Ok)
                })
            }
        }
    }

    fn stop_processing(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                instance
                    .lifecycle
                    .transition(LifecycleEvent::StopProcessing)
                    .map_err(HostError::Lifecycle)?;
                plugin.stop_processing()?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |lifecycle, slot, core| {
                    lifecycle
                        .transition(LifecycleEvent::StopProcessing)
                        .map_err(HostError::Lifecycle)?;
                    set_state(slot, lifecycle.state());
                    core.plugin.stop_processing()?;
                    Ok(HostReply::Ok)
                })
            }
        }
    }

    fn deactivate(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                instance
                    .lifecycle
                    .state()
                    .transition(LifecycleEvent::Deactivate)
                    .map_err(HostError::Lifecycle)?;
                plugin.deactivate()?;
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Deactivate)
                    .map_err(HostError::Lifecycle)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |lifecycle, slot, core| {
                    lifecycle
                        .state()
                        .transition(LifecycleEvent::Deactivate)
                        .map_err(HostError::Lifecycle)?;
                    core.plugin.deactivate()?;
                    lifecycle
                        .transition(LifecycleEvent::Deactivate)
                        .map_err(HostError::Lifecycle)?;
                    // The activation is gone — keep
                    // `mirror ∈ {Activated, Processing}
                    // ⟹ activated.is_some()`.
                    core.activated = None;
                    set_state(slot, lifecycle.state());
                    Ok(HostReply::Ok)
                })
            }
        }
    }

    fn destroy(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let index = handle.slot() as usize;
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { .. } => {
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Destroy)
                    .map_err(HostError::Lifecycle)?;
            }
            InstanceSlot::Shared(slot) => {
                // Converge the bookkeeping lifecycle first — a
                // `Failed` observation (the mirror, or a poisoned
                // `core` left by any panicked plugin call that
                // unwound through a held guard — a verb hook or the
                // host-side `process` arm) makes `Destroy` reachable
                // through `Failed → Destroyed`.
                // `is_poisoned` is a non-locking flag read.
                if (mirror_decode(slot.mirror.load(Ordering::Acquire)).is_failed()
                    || slot.core.is_poisoned())
                    && !instance.lifecycle.state().is_failed()
                {
                    let _ = instance.lifecycle.transition(LifecycleEvent::Failed);
                }
                instance
                    .lifecycle
                    .transition(LifecycleEvent::Destroy)
                    .map_err(HostError::Lifecycle)?;
                // The single `into_inner` exception: teardown runs
                // even on a poisoned lock — no plugin hook is called
                // (the possibly-panicked plugin's `destroy` hook does
                // not exist on this surface; the core contents drop
                // with the slot).
                let mut core = slot
                    .core
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                core.activated = None;
                set_state(slot, instance.lifecycle.state());
            }
        }
        self.instances[index] = None;
        self.free_slots.push(handle.slot());
        Ok(HostReply::Ok)
    }

    fn begin_state_capture(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        let Instance {
            slot,
            lifecycle,
            capture_issuer,
            ..
        } = instance;
        match slot {
            InstanceSlot::Plain { plugin, .. } => {
                begin_capture_plain(plugin.as_mut(), lifecycle.state(), capture_issuer)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, lifecycle, |lifecycle, _slot, core| {
                    begin_capture_plain(core.plugin.as_mut(), lifecycle.state(), capture_issuer)
                })
            }
        }
    }

    fn capture_state(
        &mut self,
        handle: PluginHandle,
        mode: StateCaptureMode,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        let Instance {
            slot,
            lifecycle,
            capture_issuer,
            ..
        } = instance;
        match slot {
            InstanceSlot::Plain { plugin, .. } => {
                capture_state_plain(plugin.as_mut(), lifecycle.state(), capture_issuer, mode)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, lifecycle, |lifecycle, _slot, core| {
                    capture_state_plain(
                        core.plugin.as_mut(),
                        lifecycle.state(),
                        capture_issuer,
                        mode,
                    )
                })
            }
        }
    }

    fn save_state(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.save_state().map(|bytes| HostReply::State { bytes })
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin
                        .save_state()
                        .map(|bytes| HostReply::State { bytes })
                })
            }
        }
    }

    /// The instance's declared bus table — `Plain` slots read it
    /// directly; `Shared` slots take the verb lock so the report is a
    /// committed-state observation.
    ///
    /// **RT contract:** non-RT only — allocates the report vec; the
    /// `Shared` arm takes the `core` mutex.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when the instance has already converged
    /// (same gate every `Shared` verb runs).
    pub fn buses(&mut self, handle: PluginHandle) -> Result<BusReport, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => Ok(bus_report(plugin.as_ref())),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    Ok(bus_report(core.plugin.as_ref()))
                })
            }
        }
    }

    /// Drains the instance's plugin→host reports — the canonical
    /// [`Event`]s the plugin queued during `process` calls since the
    /// last drain — appending them to `out`.
    ///
    /// This is the host-side consumer surface of the neutral
    /// [`PluginProcessor::drain_output_reports`](ruviform_plugin_core::PluginProcessor::drain_output_reports)
    /// contract
    /// (`f0fccbd03243:docs/designs/issue-253-hostgraph-reports.md`): a pull-based,
    /// opt-in read. Nothing drains implicitly — a consumer that
    /// never calls this simply lets reports accumulate in the
    /// plugin's bounded pending buffer, where overflow is the
    /// producer's defined drop. `Plain` slots call the plugin
    /// directly (the same ungated shape `buses` takes); `Shared`
    /// slots run the pinned three-tier lock protocol, so the drain
    /// serializes against an attached endpoint's `try_lock` RT leg
    /// on the same `core` mutex and converges `Failed`/poisoned
    /// observations exactly like every other `Shared` verb.
    ///
    /// Reports keep their producer order and within-block frame
    /// offsets; when several blocks were processed between drains the
    /// stream carries no block-boundary marks — per-block attribution
    /// is the consumer's drain cadence, not the host's reinterpretation.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate
    /// (the caller owns and may reuse the buffer) and the `Shared`
    /// arm takes the `core` mutex. Never call from inside `process`.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when a `Shared` instance has already
    /// converged (same gate every `Shared` verb runs).
    pub fn drain_output_reports(
        &mut self,
        handle: PluginHandle,
        out: &mut Vec<Event>,
    ) -> Result<ReportDrain, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.drain_output_reports(out);
                Ok(ReportDrain::Drained)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.drain_output_reports(out);
                    Ok(ReportDrain::Drained)
                })
            }
        }
    }

    /// Observe the cumulative adapter-side event-loss counters.
    /// `None` means the plugin does not instrument this boundary.
    /// Non-RT only; a shared slot takes the same mutex as report drain.
    ///
    /// # Errors
    /// Returns an invalid-handle or failed-instance error.
    pub fn event_loss_stats(
        &mut self,
        handle: PluginHandle,
    ) -> Result<Option<ruviform_plugin_core::EventLossStats>, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => Ok(plugin.event_loss_stats()),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    Ok(core.plugin.event_loss_stats())
                })
            }
        }
    }

    /// Installs the instance's plugin→host GUI-request sink — the
    /// synchronous half of the neutral request channel (Issue #873)
    /// for formats whose request verbs need an inline verdict (VST3
    /// `IPlugFrame::resizeView`). `None` detaches the route.
    ///
    /// This is deliberately *not* a [`HostCommand`]: commands travel
    /// host→plugin while the sink arms the reverse direction; the
    /// session adapter ([`crate::editor_session`]) installs it at
    /// open time. `Plain` slots call the plugin directly; `Shared`
    /// slots run the pinned lock protocol exactly like every other
    /// `Shared` verb. A plugin that keeps the default
    /// [`Plugin::set_gui_request_sink`](ruviform_plugin_core::Plugin::set_gui_request_sink)
    /// drops the sink — its request
    /// surface stays at the format's defined refusal, never a
    /// claimed-but-dead route.
    ///
    /// **RT contract:** non-RT only — the `Shared` arm takes the
    /// `core` mutex. Never call from inside `process`.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when a `Shared` instance has already
    /// converged.
    pub fn set_gui_request_sink(
        &mut self,
        handle: PluginHandle,
        sink: Option<Box<GuiRequestSink>>,
    ) -> Result<(), HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_request_sink(sink);
                Ok(())
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.set_gui_request_sink(sink);
                    Ok(())
                })
            }
        }
    }

    /// Drains the instance's queued plugin→host GUI requests — the
    /// pull half of the neutral request channel (Issue #873) for
    /// async-ack formats that enqueue (CLAP `[thread-safe]`
    /// `request_*` verbs).
    ///
    /// Same delivery shape as [`Self::drain_output_reports`]: a
    /// pull-based read appending to `out`; nothing drains implicitly.
    /// Adjudication of each [`GuiRequest`] and the plugin-side reply
    /// compose at the session/driver layer. `Plain` slots call the
    /// plugin directly; `Shared` slots run the pinned lock protocol.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate
    /// and the `Shared` arm takes the `core` mutex. Never call from
    /// inside `process`.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when a `Shared` instance has already
    /// converged.
    pub fn drain_gui_requests(
        &mut self,
        handle: PluginHandle,
        out: &mut Vec<GuiRequest>,
    ) -> Result<(), HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.drain_gui_requests(out);
                Ok(())
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.drain_gui_requests(out);
                    Ok(())
                })
            }
        }
    }

    /// Drains the instance's pending plugin→host state-dirty
    /// notifications (Issue #891) — the pull surface the neutral
    /// [`DirtyNotice`] vocabulary drains through on L0.
    ///
    /// Same delivery shape as [`Self::drain_output_reports`]/`drain_gui_requests`:
    /// a pull-based read appending to `out`; nothing drains
    /// implicitly. `Plain` slots call the plugin directly; `Shared`
    /// slots run the pinned lock protocol. Lifecycle-ungated like the
    /// report drain — the pending queue is plugin state.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate
    /// and the `Shared` arm takes the `core` mutex. Never call from
    /// inside `process`.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when a `Shared` instance has already
    /// converged.
    pub fn drain_dirty_notices(
        &mut self,
        handle: PluginHandle,
        out: &mut Vec<DirtyNotice>,
    ) -> Result<ReportDrain, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.drain_dirty_notices(out);
                Ok(ReportDrain::Drained)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.drain_dirty_notices(out);
                    Ok(ReportDrain::Drained)
                })
            }
        }
    }

    /// Drains the instance's pending plugin→host param notifications
    /// (wire v9, Issue #912) — the pull surface the neutral
    /// [`ParamNotice`] vocabulary drains through on L0.
    ///
    /// Same delivery shape as [`Self::drain_dirty_notices`]: a
    /// pull-based read appending to `out`; nothing drains implicitly.
    /// `Plain` slots call the plugin directly; `Shared` slots run the
    /// pinned lock protocol. Lifecycle-ungated like the report drain
    /// — the pending queue is plugin state.
    ///
    /// **RT contract:** non-RT only — the `out` append may allocate
    /// and the `Shared` arm takes the `core` mutex. Never call from
    /// inside `process`.
    ///
    /// # Errors
    ///
    /// [`HostError::InvalidHandle`] for a stale/unknown handle and
    /// [`HostError::Failed`] when a `Shared` instance has already
    /// converged.
    pub fn drain_param_notices(
        &mut self,
        handle: PluginHandle,
        out: &mut Vec<ParamNotice>,
    ) -> Result<ReportDrain, HostError> {
        let instance = self.instance_mut(handle)?;
        let before = out.len();
        let result = match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.drain_param_notices(out);
                Ok(ReportDrain::Drained)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.drain_param_notices(out);
                    Ok(ReportDrain::Drained)
                })
            }
        };
        if result.is_ok() {
            invalidate_for_param_notices(&mut instance.parameter_tracker, &out[before..]);
        }
        result
    }
    /// Acquire an optional pending token once on the owner. Control thread only.
    ///
    /// # Errors
    /// Invalid handle, unavailable/busy control face, adapter error or unsupported remote route.
    pub fn service_token(
        &mut self,
        handle: PluginHandle,
    ) -> Result<Option<ruviform_plugin_core::ServiceToken>, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => plugin.service_token(),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_, _, core| {
                    core.plugin.service_token()
                })
            }
        }
    }

    /// Serve at most one non-empty request batch on the owner. No implicit restart or playback.
    ///
    /// # Errors
    /// Invalid handle, unavailable/busy control face, adapter error or unsupported remote route.
    pub fn service_control(
        &mut self,
        handle: PluginHandle,
    ) -> Result<Option<ruviform_plugin_core::ControlService>, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => plugin.service_control(),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_, _, core| {
                    core.plugin.service_control()
                })
            }
        }
    }

    /// Read the activation latency without pipeline buffering. Control thread only.
    ///
    /// # Errors
    /// Invalid handle, unavailable/busy control face, adapter error or unsupported remote route.
    pub fn processor_latency(
        &mut self,
        handle: PluginHandle,
    ) -> Result<ruviform_plugin_core::ProcessorLatency, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => plugin.processor_latency(),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_, _, core| {
                    core.plugin.processor_latency()
                })
            }
        }
    }

    /// Read the declared tail for this activation. Control thread only.
    ///
    /// # Errors
    /// Invalid handle, unavailable/busy control face, adapter error or unsupported remote route.
    pub fn declared_tail(
        &mut self,
        handle: PluginHandle,
    ) -> Result<ruviform_plugin_core::DeclaredTail, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => plugin.declared_tail(),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_, _, core| {
                    core.plugin.declared_tail()
                })
            }
        }
    }

    /// Invalidate a cached declaration. Control thread only.
    ///
    /// # Errors
    /// Invalid handle, unavailable/busy control face, adapter error or unsupported remote route.
    pub fn invalidate_tail(&mut self, handle: PluginHandle) -> Result<(), HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => plugin.invalidate_tail(),
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_, _, core| {
                    core.plugin.invalidate_tail()
                })
            }
        }
    }

    fn restore_state(
        &mut self,
        handle: PluginHandle,
        bytes: &[u8],
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.restore_state(bytes).map(|()| HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.restore_state(bytes).map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn open_gui(
        &mut self,
        handle: PluginHandle,
        parent: crate::ParentLease,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                let gui: GuiHandle = plugin.open_gui(parent)?;
                Ok(HostReply::Opened {
                    gui,
                    capabilities: L0_OPENED_CAPABILITIES,
                })
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.open_gui(parent).map(|gui| HostReply::Opened {
                        gui,
                        capabilities: L0_OPENED_CAPABILITIES,
                    })
                })
            }
        }
    }

    fn close_gui(&mut self, handle: PluginHandle) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.close_gui()?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.close_gui().map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_size(
        &mut self,
        handle: PluginHandle,
        size: GuiSize,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_size(size)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.set_gui_size(size).map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_visibility(
        &mut self,
        handle: PluginHandle,
        visible: bool,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_visibility(visible)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin
                        .set_gui_visibility(visible)
                        .map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_parent(
        &mut self,
        handle: PluginHandle,
        parent: crate::ParentLease,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_parent(parent)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.set_gui_parent(parent).map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_focus(
        &mut self,
        handle: PluginHandle,
        focused: bool,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_focus(focused)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.set_gui_focus(focused).map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn send_gui_key(
        &mut self,
        handle: PluginHandle,
        event: GuiKeyEvent,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.send_gui_key(event)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin.send_gui_key(event).map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_focus_target(
        &mut self,
        handle: PluginHandle,
        target: GuiFocusTarget,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_focus_target(target)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin
                        .set_gui_focus_target(target)
                        .map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn set_gui_popup(
        &mut self,
        handle: PluginHandle,
        kind: GuiPopupKind,
        open: bool,
    ) -> Result<HostReply, HostError> {
        let instance = self.instance_mut(handle)?;
        match &mut instance.slot {
            InstanceSlot::Plain { plugin, .. } => {
                plugin.set_gui_popup(kind, open)?;
                Ok(HostReply::Ok)
            }
            InstanceSlot::Shared(slot) => {
                Self::shared_verb(slot, &mut instance.lifecycle, |_lifecycle, _slot, core| {
                    core.plugin
                        .set_gui_popup(kind, open)
                        .map(|()| HostReply::Ok)
                })
            }
        }
    }

    fn instance_mut(&mut self, handle: PluginHandle) -> Result<&mut Instance, HostError> {
        self.instances
            .get_mut(handle.slot() as usize)
            .and_then(Option::as_mut)
            .filter(|instance| instance.generation == handle.generation())
            .ok_or(HostError::InvalidHandle)
    }
}

#[cfg(test)]
mod tests {
    //! `Shared`-slot / endpoint contract tests (`f0fccbd03243:docs/test-specs/
    //! plugin-endpoint-contract-tests.md`): `SendGain` rides the
    //! `create_sendable` dispatch into `Shared`; `PlainGain` is an
    //! `Rc`-marked `!Send` plugin that keeps the `Plain` slot honest.

    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    use ruviform_audio_core::{AudioBufferViewMut, SampleRate};
    use ruviform_media_core::{MidiChannel, MidiEvent, MidiGroup, MidiKind, NoteKey};
    use ruviform_plugin_core::{
        BufferView, BufferViewMut, EventKind, ParamEvent, ParamId, ParamInfo, ParamValue,
        ParameterEnumerationStatus, ParameterSnapshot, PluginDescriptor, PluginProcessor,
        ProcessStatus, ProvenanceAuthority, StateCaptureCapability, StateCaptureResponse,
        StateCaptureScope, StateCaptureToken,
    };
    use ruviform_rt::RtContext;

    use super::*;
    use crate::{ParentLease, Plugin, erase, erase_sendable};

    const SEND_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: "org.ruviform.test.send-gain",
        name: "Test Send Gain",
        vendor: "Ruviform",
        version: "0.1.0",
        features: &[],
    };

    const PLAIN_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: "org.ruviform.test.plain-gain",
        name: "Test Plain Gain",
        vendor: "Ruviform",
        version: "0.1.0",
        features: &[],
    };

    const REPORT_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: "org.ruviform.test.report-gain",
        name: "Test Report Gain",
        vendor: "Ruviform",
        version: "0.1.0",
        features: &[],
    };

    /// Same erased-view fixtures as `lib.rs`'s host tests — kept
    /// per-module (the duplication is intentional).
    struct SliceIn<'a>(&'a [&'a [f32]]);

    impl BufferView for SliceIn<'_> {
        fn channels(&self) -> usize {
            self.0.len()
        }
        fn frames(&self) -> usize {
            self.0.first().map_or(0, |c| c.len())
        }
        fn channel(&self, index: usize) -> Option<&[f32]> {
            self.0.get(index).copied()
        }
    }

    struct SliceOut<'a>(&'a mut [&'a mut [f32]]);

    impl BufferView for SliceOut<'_> {
        fn channels(&self) -> usize {
            self.0.len()
        }
        fn frames(&self) -> usize {
            self.0.first().map_or(0, |c| c.len())
        }
        fn channel(&self, index: usize) -> Option<&[f32]> {
            self.0.get(index).map(|c| &c[..])
        }
    }

    impl BufferViewMut for SliceOut<'_> {
        fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
            self.0.get_mut(index).map(|c| &mut c[..])
        }
    }

    /// The `Shared` fixture — a `Send` gain with injectable failure /
    /// panic points for the convergence paths. The orthogonal
    /// injection points stay as plain bools — a state machine would
    /// only obscure the fixture.
    #[expect(clippy::struct_excessive_bools)]
    struct SendGain {
        gain: f32,
        fail_prepare: bool,
        fail_start: bool,
        fail_deactivate_once: bool,
        panic_in_process: bool,
        panic_in_save: bool,
        wrong_capture_echo: bool,
    }

    impl PluginProcessor for SendGain {
        fn prepare(
            &mut self,
            _config: &ProcessConfig,
            _context: &mut ProcessContext,
        ) -> Result<(), PrepareError> {
            if self.fail_prepare {
                return Err(PrepareError::ActivationFailed);
            }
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
            assert!(!self.panic_in_process, "injected process panic");
            for (input, output) in inputs.iter().zip(outputs.iter_mut()) {
                for channel in 0..output.channels() {
                    if let (Some(src), Some(dst)) =
                        (input.channel(channel), output.channel_mut(channel))
                    {
                        for (s, d) in src.iter().zip(dst.iter_mut()) {
                            *d = *s * self.gain;
                        }
                    }
                }
            }
            ProcessResult::CONTINUE
        }
    }

    impl Plugin for SendGain {
        fn descriptor(&self) -> PluginDescriptor {
            SEND_DESCRIPTOR
        }
        fn params(&self) -> &[ParamInfo] {
            &[]
        }
        fn start_processing(&mut self) -> Result<(), HostError> {
            if self.fail_start {
                return Err(HostError::PluginFailed);
            }
            Ok(())
        }
        fn deactivate(&mut self) -> Result<(), HostError> {
            if core::mem::take(&mut self.fail_deactivate_once) {
                return Err(HostError::PluginFailed);
            }
            Ok(())
        }
        fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
            assert!(!self.panic_in_save, "injected save panic");
            Ok(self.gain.to_le_bytes().to_vec())
        }
        fn restore_state(&mut self, state: &[u8]) -> Result<(), HostError> {
            let bytes: [u8; 4] = state.try_into().map_err(|_| HostError::PluginFailed)?;
            self.gain = f32::from_le_bytes(bytes);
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
            let token = if self.wrong_capture_echo {
                StateCaptureToken::new(
                    context.token().generation(),
                    context.token().nonce() + 1,
                    context.token().scope(),
                    context.token().expires_at_ticks(),
                )
            } else {
                context.token()
            };
            Ok(StateCaptureResponse {
                bytes: self.gain.to_le_bytes().to_vec(),
                token,
            })
        }
        fn open_gui(&mut self, _parent: ParentLease) -> Result<GuiHandle, HostError> {
            Ok(GuiHandle::new(7))
        }
        fn close_gui(&mut self) -> Result<(), HostError> {
            Ok(())
        }
    }

    /// The `create_sendable`-capable factory — instances land in
    /// `Shared` slots. Carries the fixture's four injection points
    /// verbatim — see `SendGain`'s `expect` note.
    #[expect(clippy::struct_excessive_bools)]
    struct SendGainFactory {
        fail_prepare: bool,
        fail_start: bool,
        fail_deactivate_once: bool,
        panic_in_process: bool,
        panic_in_save: bool,
        wrong_capture_echo: bool,
    }

    impl SendGainFactory {
        fn new() -> Self {
            Self {
                fail_prepare: false,
                fail_start: false,
                fail_deactivate_once: false,
                panic_in_process: false,
                panic_in_save: false,
                wrong_capture_echo: false,
            }
        }
        fn make(&self) -> SendGain {
            SendGain {
                gain: 2.0,
                fail_prepare: self.fail_prepare,
                fail_start: self.fail_start,
                fail_deactivate_once: self.fail_deactivate_once,
                panic_in_process: self.panic_in_process,
                panic_in_save: self.panic_in_save,
                wrong_capture_echo: self.wrong_capture_echo,
            }
        }
    }

    impl PluginFactory for SendGainFactory {
        fn descriptor(&self) -> PluginDescriptor {
            SEND_DESCRIPTOR
        }
        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(self.make())
        }
        fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
            Some(erase_sendable(self.make()))
        }
    }

    /// The `!Send` fixture — the `Rc` marker keeps the instance
    /// honestly non-`Send`; the factory leaves `create_sendable` at
    /// its default `None`, so instances land in `Plain` slots.
    struct PlainGain {
        gain: f32,
        _pin: Rc<()>,
    }

    impl PluginProcessor for PlainGain {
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
            for (input, output) in inputs.iter().zip(outputs.iter_mut()) {
                for channel in 0..output.channels() {
                    if let (Some(src), Some(dst)) =
                        (input.channel(channel), output.channel_mut(channel))
                    {
                        for (s, d) in src.iter().zip(dst.iter_mut()) {
                            *d = *s * self.gain;
                        }
                    }
                }
            }
            ProcessResult::CONTINUE
        }
    }

    impl Plugin for PlainGain {
        fn descriptor(&self) -> PluginDescriptor {
            PLAIN_DESCRIPTOR
        }
        fn params(&self) -> &[ParamInfo] {
            &[]
        }
    }

    struct PlainGainFactory;

    impl PluginFactory for PlainGainFactory {
        fn descriptor(&self) -> PluginDescriptor {
            PLAIN_DESCRIPTOR
        }
        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(PlainGain {
                gain: 2.0,
                _pin: Rc::new(()),
            })
        }
    }

    const SNAPSHOT_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: "org.ruviform.test.snapshot-gain",
        name: "Test Snapshot Gain",
        vendor: "Ruviform",
        version: "0.1.0",
        features: &[],
    };

    const SNAPSHOT_STATIC_PARAMS: &[ParamInfo] = &[ParamInfo {
        id: ParamId(0),
        name: "Gain",
        unit: "",
        min_value: 0.0,
        max_value: 1.0,
        default_value: 0.5,
        flags: ruviform_plugin_core::ParamFlags::AUTOMATABLE,
    }];

    fn snapshot_row(id: u32, name: &str, max_value: f64) -> ParamInfoOwned {
        ParamInfoOwned {
            id: ParamId(id),
            name: name.to_owned(),
            unit: String::new(),
            min_value: 0.0,
            max_value,
            default_value: 0.0,
            flags: ruviform_plugin_core::ParamFlags::AUTOMATABLE,
            quantization: None,
        }
    }

    /// Scriptable post-attach enumeration fixture. `dynamic = false`
    /// models the static-only `Unsupported` hook answer; `dynamic = true`
    /// returns complete rows shared with the test so display-only and
    /// capability-relevant changes are deterministic.
    struct SnapshotGain {
        rows: Arc<Mutex<Vec<ParamInfoOwned>>>,
        notices: Arc<Mutex<Vec<ParamNotice>>>,
        scan_calls: Arc<AtomicUsize>,
        fail_scan: Arc<AtomicBool>,
        dynamic: bool,
    }

    impl PluginProcessor for SnapshotGain {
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

    impl Plugin for SnapshotGain {
        fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
            out.append(&mut self.notices.lock().expect("snapshot notices"));
        }

        fn descriptor(&self) -> PluginDescriptor {
            SNAPSHOT_DESCRIPTOR
        }

        fn params(&self) -> &[ParamInfo] {
            SNAPSHOT_STATIC_PARAMS
        }

        fn enumerate_parameters(&mut self) -> Result<Vec<ParamInfoOwned>, HostError> {
            self.scan_calls.fetch_add(1, Ordering::Relaxed);
            if !self.dynamic {
                return Err(HostError::Unsupported);
            }
            if self.fail_scan.load(Ordering::Relaxed) {
                return Err(HostError::PluginFailed);
            }
            Ok(self.rows.lock().expect("snapshot rows").clone())
        }
    }

    struct SnapshotGainFactory {
        rows: Arc<Mutex<Vec<ParamInfoOwned>>>,
        notices: Arc<Mutex<Vec<ParamNotice>>>,
        scan_calls: Arc<AtomicUsize>,
        fail_scan: Arc<AtomicBool>,
        dynamic: bool,
    }

    impl PluginFactory for SnapshotGainFactory {
        fn descriptor(&self) -> PluginDescriptor {
            SNAPSHOT_DESCRIPTOR
        }

        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(SnapshotGain {
                rows: Arc::clone(&self.rows),
                notices: Arc::clone(&self.notices),
                scan_calls: Arc::clone(&self.scan_calls),
                fail_scan: Arc::clone(&self.fail_scan),
                dynamic: self.dynamic,
            })
        }
    }

    struct SnapshotControls {
        rows: Arc<Mutex<Vec<ParamInfoOwned>>>,
        notices: Arc<Mutex<Vec<ParamNotice>>>,
        scan_calls: Arc<AtomicUsize>,
        fail_scan: Arc<AtomicBool>,
    }

    fn snapshot_host(dynamic: bool) -> (InProcessHost, PluginHandle, SnapshotControls) {
        let rows = Arc::new(Mutex::new(vec![snapshot_row(0, "Gain", 1.0)]));
        let notices = Arc::new(Mutex::new(Vec::new()));
        let scan_calls = Arc::new(AtomicUsize::new(0));
        let fail_scan = Arc::new(AtomicBool::new(false));
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SnapshotGainFactory {
            rows: Arc::clone(&rows),
            notices: Arc::clone(&notices),
            scan_calls: Arc::clone(&scan_calls),
            fail_scan: Arc::clone(&fail_scan),
            dynamic,
        }));
        let HostReply::Instantiated { handle } = host
            .execute(HostCommand::Instantiate {
                plugin_id: SNAPSHOT_DESCRIPTOR.id.to_owned(),
            })
            .expect("instantiate snapshot fixture")
        else {
            panic!("Instantiate must answer Instantiated");
        };
        host.execute(HostCommand::Initialize { handle })
            .expect("initialize snapshot fixture");
        let controls = SnapshotControls {
            rows,
            notices,
            scan_calls,
            fail_scan,
        };
        (host, handle, controls)
    }

    fn query_status(host: &mut InProcessHost, handle: PluginHandle) -> ParameterEnumerationStatus {
        let HostReply::ParameterSnapshot { status } = host
            .execute(HostCommand::GetParameterSnapshot { handle })
            .expect("snapshot query")
        else {
            panic!("snapshot query must answer ParameterSnapshot");
        };
        status
    }

    fn current_snapshot(status: &ParameterEnumerationStatus) -> ParameterSnapshot {
        match status {
            ParameterEnumerationStatus::Current(snapshot) => snapshot.clone(),
            other => panic!("expected current snapshot, got {other:?}"),
        }
    }

    /// The pending-report bound the fixture declares — a real
    /// adapter's producer-side capacity. `process` drops (does not
    /// count) past it; the fixture stays silent on overflow
    /// accounting, which is producer-defined.
    const REPORT_CAPACITY: usize = 8;

    /// The report pair one `process` block queues — one
    /// `ParamValue` plus one `Midi` `NoteOn`, offsets and payloads
    /// derived from the block counter so tests can rebuild the
    /// expected stream with the same function.
    fn report_pair(block: u32) -> [Event; 2] {
        [
            Event::new(
                block % 8,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(f64::from(block % 4 + 1) / 4.0).unwrap(),
                }),
            ),
            Event::new(
                4 + block % 4,
                EventKind::Midi(MidiEvent {
                    group: MidiGroup::ZERO,
                    channel: MidiChannel::new(0).unwrap(),
                    kind: MidiKind::NoteOn {
                        key: NoteKey::new(60).unwrap(),
                        velocity: block,
                    },
                }),
            ),
        ]
    }

    /// The report-producing fixture — a `Send` gain that queues
    /// canonical [`Event`] reports into a bounded pending buffer
    /// during `process`, the producer shape a real adapter's
    /// `outputParameterChanges`/`outputEvents` mirror implements.
    /// `ReportGainFactory`'s `sendable` flag picks the `Shared` or
    /// `Plain` slot so both drain arms run identical producer code.
    /// `param_notices` is seeded with [`param_edit`] so the param
    /// drain has observable traffic on both arms too.
    struct ReportGain {
        gain: f32,
        blocks: u32,
        pending: Vec<Event>,
        param_notices: Vec<ParamNotice>,
        panic_in_process: bool,
    }

    impl PluginProcessor for ReportGain {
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
            assert!(!self.panic_in_process, "injected process panic");
            for (input, output) in inputs.iter().zip(outputs.iter_mut()) {
                for channel in 0..output.channels() {
                    if let (Some(src), Some(dst)) =
                        (input.channel(channel), output.channel_mut(channel))
                    {
                        for (s, d) in src.iter().zip(dst.iter_mut()) {
                            *d = *s * self.gain;
                        }
                    }
                }
            }
            if self.pending.len() + 2 <= REPORT_CAPACITY {
                self.pending.extend_from_slice(&report_pair(self.blocks));
            }
            self.blocks += 1;
            ProcessResult::CONTINUE
        }

        /// The fixture's drain — move the whole pending buffer into
        /// the caller's `out`, the same append contract real adapters
        /// implement over their bounded queues.
        fn drain_output_reports(&mut self, out: &mut Vec<Event>) {
            out.append(&mut self.pending);
        }
    }

    impl Plugin for ReportGain {
        fn descriptor(&self) -> PluginDescriptor {
            REPORT_DESCRIPTOR
        }
        fn params(&self) -> &[ParamInfo] {
            &[]
        }
        fn buses(&self) -> Option<&[BusDescriptor]> {
            Some(&[])
        }
        fn drain_param_notices(&mut self, out: &mut Vec<ParamNotice>) {
            out.append(&mut self.param_notices);
        }
    }

    /// The report fixture's seeded param payload, in occurrence order.
    fn param_edit() -> Vec<ParamNotice> {
        vec![
            ParamNotice::ValueChanged {
                param_id: ParamId(3),
                value: ParamValue::new(0.5).unwrap(),
            },
            ParamNotice::FlushRequested,
        ]
    }

    /// The report fixture's factory — `sendable` picks the slot
    /// kind: `true` offers `create_sendable` (→ `Shared`), `false`
    /// leaves it at the default `None` (→ `Plain`).
    struct ReportGainFactory {
        sendable: bool,
        panic_in_process: bool,
    }

    impl PluginFactory for ReportGainFactory {
        fn descriptor(&self) -> PluginDescriptor {
            REPORT_DESCRIPTOR
        }
        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(ReportGain {
                gain: 2.0,
                blocks: 0,
                pending: Vec::with_capacity(REPORT_CAPACITY),
                param_notices: param_edit(),
                panic_in_process: self.panic_in_process,
            })
        }
        fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
            self.sendable.then(|| {
                erase_sendable(ReportGain {
                    gain: 2.0,
                    blocks: 0,
                    pending: Vec::with_capacity(REPORT_CAPACITY),
                    param_notices: param_edit(),
                    panic_in_process: self.panic_in_process,
                })
            })
        }
    }

    fn report_host(sendable: bool) -> InProcessHost {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(ReportGainFactory {
            sendable,
            panic_in_process: false,
        }));
        host
    }

    fn send_host() -> InProcessHost {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory::new()));
        host
    }

    fn instantiate(host: &mut InProcessHost, plugin_id: &str) -> PluginHandle {
        match host
            .execute(HostCommand::Instantiate {
                plugin_id: plugin_id.to_owned(),
            })
            .unwrap()
        {
            HostReply::Instantiated { handle } => handle,
            _ => panic!("unexpected reply"),
        }
    }

    fn config(min_frames: u32, max_frames: u32) -> ProcessConfig {
        ProcessConfig::new(SampleRate::new(48_000).unwrap(), min_frames, max_frames).unwrap()
    }

    fn bounds(max_frames: u32, channels: u32) -> EndpointBounds {
        EndpointBounds {
            max_frames,
            channels,
        }
    }

    fn drive_to_activated(host: &mut InProcessHost, handle: PluginHandle) {
        host.execute(HostCommand::Initialize { handle }).unwrap();
        host.execute(HostCommand::Activate {
            handle,
            config: config(1, 512),
        })
        .unwrap();
    }

    fn drive_to_processing(host: &mut InProcessHost, handle: PluginHandle) {
        drive_to_activated(host, handle);
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
    }

    fn shared_slot(host: &InProcessHost, handle: PluginHandle) -> &SharedSlot {
        let instance = host.instances[handle.slot() as usize]
            .as_ref()
            .expect("live instance");
        match &instance.slot {
            InstanceSlot::Shared(slot) => slot,
            InstanceSlot::Plain { .. } => panic!("expected a Shared slot"),
        }
    }

    /// Runs one `PluginEndpoint::process` block over plain slices —
    /// the view plumbing (`SliceIn`/`SliceOut` → `HostInput`/
    /// `HostOutput`) is built inside the call scope so callers keep
    /// their data free between calls. `frames` follows the same
    /// in-bus-first rule `block_dims` applies.
    fn run_endpoint<'a>(
        endpoint: &mut PluginEndpoint,
        inputs_data: &[&[f32]],
        outputs_data: &'a mut [&'a mut [f32]],
    ) -> Result<ProcessResult, HostError> {
        let frames = inputs_data
            .first()
            .map_or_else(|| outputs_data.first().map_or(0, |o| o.len()), |i| i.len());
        let input_view = SliceIn(inputs_data);
        let inputs = [HostInput(&input_view)];
        let mut out_view = SliceOut(outputs_data);
        let mut outputs = [HostOutput(&mut out_view)];
        endpoint.process(
            &inputs,
            &mut outputs,
            EventList::empty(u32::try_from(frames).unwrap()),
            None,
        )
    }

    /// The same plumbing for `InProcessHost::process`.
    fn run_host<'a>(
        host: &mut InProcessHost,
        handle: PluginHandle,
        inputs_data: &[&[f32]],
        outputs_data: &'a mut [&'a mut [f32]],
    ) -> Result<ProcessResult, HostError> {
        let frames = inputs_data
            .first()
            .map_or_else(|| outputs_data.first().map_or(0, |o| o.len()), |i| i.len());
        let input_view = SliceIn(inputs_data);
        let inputs = [HostInput(&input_view)];
        let mut out_view = SliceOut(outputs_data);
        let mut outputs = [HostOutput(&mut out_view)];
        host.process(
            handle,
            &inputs,
            &mut outputs,
            EventList::empty(u32::try_from(frames).unwrap()),
            None,
        )
    }

    #[test]
    fn static_only_plugin_gets_generation_one_and_refresh_is_unsupported() {
        let (mut host, handle, controls) = snapshot_host(false);
        let status = query_status(&mut host, handle);
        let snapshot = current_snapshot(&status);
        assert_eq!(snapshot.generation().get(), 1);
        assert_eq!(snapshot.enumeration_revision(), 1);
        assert_eq!(snapshot.params().len(), 1);
        assert_eq!(snapshot.params()[0].name, "Gain");
        assert_eq!(controls.scan_calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            host.execute(HostCommand::ReenumerateParameters { handle }),
            Err(HostError::Unsupported)
        );
        let after = current_snapshot(&query_status(&mut host, handle));
        assert_eq!(after.generation().get(), 1);
        assert_eq!(after.enumeration_revision(), 1);
    }

    #[test]
    fn query_does_not_scan_and_display_only_refresh_keeps_generation() {
        let (mut host, handle, controls) = snapshot_host(true);
        assert_eq!(controls.scan_calls.load(Ordering::Relaxed), 1);
        let initial = current_snapshot(&query_status(&mut host, handle));
        assert_eq!(initial.generation().get(), 1);
        assert_eq!(initial.enumeration_revision(), 1);
        let _ = query_status(&mut host, handle);
        let _ = query_status(&mut host, handle);
        assert_eq!(
            controls.scan_calls.load(Ordering::Relaxed),
            1,
            "snapshot query must not call the enumeration hook"
        );

        controls.rows.lock().expect("rows")[0].name = "Display name".to_owned();
        let reply = host
            .execute(HostCommand::ReenumerateParameters { handle })
            .expect("display-only refresh publishes");
        let HostReply::ParameterSnapshot { status } = reply else {
            panic!("refresh must answer ParameterSnapshot");
        };
        let snapshot = current_snapshot(&status);
        assert_eq!(snapshot.generation().get(), 1);
        assert_eq!(snapshot.enumeration_revision(), 2);
        assert_eq!(snapshot.params()[0].name, "Display name");
    }

    #[test]
    fn capability_relevant_refresh_advances_generation_and_failure_does_not_publish() {
        let (mut host, handle, controls) = snapshot_host(true);
        controls.rows.lock().expect("rows")[0].max_value = 2.0;
        let reply = host
            .execute(HostCommand::ReenumerateParameters { handle })
            .expect("capability refresh publishes");
        let HostReply::ParameterSnapshot { status } = reply else {
            panic!("refresh must answer ParameterSnapshot");
        };
        let changed = current_snapshot(&status);
        assert_eq!(changed.generation().get(), 2);
        assert_eq!(changed.enumeration_revision(), 2);

        controls.fail_scan.store(true, Ordering::Relaxed);
        assert_eq!(
            host.execute(HostCommand::ReenumerateParameters { handle }),
            Err(HostError::PluginFailed)
        );
        let after_failure = current_snapshot(&query_status(&mut host, handle));
        assert_eq!(after_failure.generation().get(), 2);
        assert_eq!(after_failure.enumeration_revision(), 2);

        controls.fail_scan.store(false, Ordering::Relaxed);
        *controls.rows.lock().expect("rows") =
            vec![snapshot_row(0, "A", 1.0), snapshot_row(0, "B", 1.0)];
        assert_eq!(
            host.execute(HostCommand::ReenumerateParameters { handle }),
            Err(HostError::PluginFailed),
            "an invalid duplicate-id scan must be a defined publication failure"
        );
        let after_invalid = current_snapshot(&query_status(&mut host, handle));
        assert_eq!(after_invalid.generation().get(), 2);
        assert_eq!(after_invalid.enumeration_revision(), 2);
    }

    #[test]
    fn structural_notice_invalidates_and_identical_republishing_advances_generation() {
        let (mut host, handle, controls) = snapshot_host(true);
        controls
            .notices
            .lock()
            .expect("notices")
            .push(ParamNotice::RescanRequested {
                aspects: RescanAspects::ALL,
            });
        let mut drained = Vec::new();
        host.drain_param_notices(handle, &mut drained)
            .expect("drain notices");
        match query_status(&mut host, handle) {
            ParameterEnumerationStatus::Invalidated {
                last_generation,
                reason,
            } => {
                assert_eq!(last_generation.get(), 1);
                assert_eq!(reason, ParameterInvalidationReason::StructuralChange);
            }
            other => panic!("expected invalidated status, got {other:?}"),
        }

        let reply = host
            .execute(HostCommand::ReenumerateParameters { handle })
            .expect("structural refresh publishes");
        let HostReply::ParameterSnapshot { status } = reply else {
            panic!("refresh must answer ParameterSnapshot");
        };
        let republished = current_snapshot(&status);
        assert_eq!(republished.generation().get(), 2);
        assert_eq!(republished.enumeration_revision(), 2);
    }

    #[test]
    fn snapshot_registries_are_instance_local_and_destroyed_handles_fail() {
        let (mut host, first, first_controls) = snapshot_host(true);
        let HostReply::Instantiated { handle: second } = host
            .execute(HostCommand::Instantiate {
                plugin_id: SNAPSHOT_DESCRIPTOR.id.to_owned(),
            })
            .expect("instantiate second")
        else {
            panic!("Instantiate must answer Instantiated");
        };
        host.execute(HostCommand::Initialize { handle: second })
            .expect("initialize second");
        first_controls.rows.lock().expect("rows")[0].max_value = 2.0;
        host.execute(HostCommand::ReenumerateParameters { handle: first })
            .expect("first refresh");
        assert_eq!(
            current_snapshot(&query_status(&mut host, first))
                .generation()
                .get(),
            2
        );
        let second_snapshot = current_snapshot(&query_status(&mut host, second));
        assert_eq!(second_snapshot.generation().get(), 1);
        assert_eq!(second_snapshot.params()[0].max_value, 1.0);

        host.execute(HostCommand::Destroy { handle: first })
            .expect("destroy first");
        assert_eq!(
            host.execute(HostCommand::GetParameterSnapshot { handle: first }),
            Err(HostError::InvalidHandle)
        );
        assert_eq!(
            host.execute(HostCommand::ReenumerateParameters { handle: first }),
            Err(HostError::InvalidHandle)
        );
    }

    fn expect_send<T: Send>() {}

    /// Compile-time `Send` witnesses for the shared cell — the
    /// endpoint can only capture `Send` handles into it (endpoint-
    /// side types are witnessed in `endpoint.rs`'s test module).
    #[test]
    fn shared_cell_types_are_send() {
        expect_send::<SendCore>();
        expect_send::<SharedSlot>();
    }

    #[test]
    fn l0_capture_agreement_positive_and_single_use_negative() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let context = match host.execute(HostCommand::BeginStateCapture { handle }) {
            Ok(HostReply::StateCaptureAgreement { context }) => context,
            other => panic!("unexpected begin reply: {other:?}"),
        };
        let outcome = match host.execute(HostCommand::CaptureState {
            handle,
            mode: StateCaptureMode::Agreed {
                token: context.token(),
            },
        }) {
            Ok(HostReply::CapturedState { outcome }) => outcome,
            other => panic!("unexpected capture reply: {other:?}"),
        };
        assert_eq!(outcome.bytes, 2.0_f32.to_le_bytes());
        assert_eq!(
            outcome.provenance,
            StateCaptureProvenance::VerifiedAgreement {
                token: context.token(),
                lifecycle: LifecycleState::Created,
            }
        );
        assert_eq!(
            host.execute(HostCommand::CaptureState {
                handle,
                mode: StateCaptureMode::Agreed {
                    token: context.token(),
                },
            }),
            Err(HostError::InvalidValue),
            "reusing the consumed token must fail closed"
        );
    }

    #[test]
    fn l0_capture_wrong_echo_is_plugin_failed_without_delivering_bytes() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            wrong_capture_echo: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let context = match host.execute(HostCommand::BeginStateCapture { handle }) {
            Ok(HostReply::StateCaptureAgreement { context }) => context,
            other => panic!("unexpected begin reply: {other:?}"),
        };
        let result = host.execute(HostCommand::CaptureState {
            handle,
            mode: StateCaptureMode::Agreed {
                token: context.token(),
            },
        });
        assert_eq!(result, Err(HostError::PluginFailed));
        assert!(
            !matches!(result, Ok(HostReply::CapturedState { .. })),
            "a mismatched echo must never deliver captured bytes"
        );
        assert_eq!(
            host.execute(HostCommand::CaptureState {
                handle,
                mode: StateCaptureMode::Agreed {
                    token: context.token(),
                },
            }),
            Err(HostError::InvalidValue),
            "the failed echo check still consumes the single-use token"
        );
    }

    #[test]
    fn l0_capture_agreement_rejects_mismatch_restore_invalidation_and_processing() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let context = match host.execute(HostCommand::BeginStateCapture { handle }) {
            Ok(HostReply::StateCaptureAgreement { context }) => context,
            other => panic!("unexpected begin reply: {other:?}"),
        };
        let foreign = StateCaptureToken::new(
            context.token().generation(),
            context.token().nonce() + 1,
            StateCaptureScope::InstanceState,
            context.token().expires_at_ticks(),
        );
        assert_eq!(
            host.execute(HostCommand::CaptureState {
                handle,
                mode: StateCaptureMode::Agreed { token: foreign },
            }),
            Err(HostError::InvalidValue)
        );

        let context = match host.execute(HostCommand::BeginStateCapture { handle }) {
            Ok(HostReply::StateCaptureAgreement { context }) => context,
            other => panic!("unexpected begin reply: {other:?}"),
        };
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: 3.0_f32.to_le_bytes().to_vec(),
        })
        .unwrap();
        assert_eq!(
            host.execute(HostCommand::CaptureState {
                handle,
                mode: StateCaptureMode::Agreed {
                    token: context.token(),
                },
            }),
            Err(HostError::InvalidValue),
            "restore must invalidate the minted generation"
        );

        drive_to_processing(&mut host, handle);
        assert_eq!(
            host.execute(HostCommand::BeginStateCapture { handle }),
            Err(HostError::InvalidValue),
            "processing is not a stable capture boundary"
        );
    }

    #[test]
    fn l0_capture_adhoc_reports_boundary_without_promoting_and_default_plugin_is_unsupported() {
        let mut host = send_host();
        host.register_factory(Box::new(PlainGainFactory));
        let shared = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let outcome = match host.execute(HostCommand::CaptureState {
            handle: shared,
            mode: StateCaptureMode::AdHoc,
        }) {
            Ok(HostReply::CapturedState { outcome }) => outcome,
            other => panic!("unexpected ad-hoc reply: {other:?}"),
        };
        assert!(matches!(
            outcome.provenance,
            StateCaptureProvenance::HostStableBoundary {
                lifecycle: LifecycleState::Created
            }
        ));

        drive_to_processing(&mut host, shared);
        let processing = match host.execute(HostCommand::CaptureState {
            handle: shared,
            mode: StateCaptureMode::AdHoc,
        }) {
            Ok(HostReply::CapturedState { outcome }) => outcome,
            other => panic!("unexpected processing ad-hoc reply: {other:?}"),
        };
        assert_eq!(processing.bytes, 2.0_f32.to_le_bytes());
        assert_eq!(
            processing.provenance,
            StateCaptureProvenance::Unverified {
                lifecycle: LifecycleState::Processing,
            },
            "processing ad-hoc capture must stay unverified rather than coordinated"
        );

        let plain = instantiate(&mut host, PLAIN_DESCRIPTOR.id);
        assert_eq!(
            host.execute(HostCommand::BeginStateCapture { handle: plain }),
            Err(HostError::Unsupported),
            "byte-only/default plugins must not become coordinated implicitly"
        );
    }

    #[test]
    fn instantiate_selects_slot_by_create_sendable() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory::new()));
        host.register_factory(Box::new(PlainGainFactory));
        let shared = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let plain = instantiate(&mut host, PLAIN_DESCRIPTOR.id);
        assert!(matches!(
            host.instances[plain.slot() as usize].as_ref().unwrap().slot,
            InstanceSlot::Plain { .. }
        ));
        let slot = shared_slot(&host, shared);
        assert_eq!(
            mirror_decode(slot.mirror.load(Ordering::Acquire)),
            LifecycleState::Created
        );
        assert_eq!(slot.attached.load(Ordering::Acquire), 0);
        assert!(slot.bound.is_none());
        assert_eq!(host.lifecycle_state(shared), Some(LifecycleState::Created));
    }

    /// `create_sendable() == None` keeps the direct L0 path:
    /// `plugin_mut` lends `&mut`, `process` calls straight through —
    /// and the slot is not endpoint-capable.
    #[test]
    fn plain_slot_keeps_direct_path() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(PlainGainFactory));
        let handle = instantiate(&mut host, PLAIN_DESCRIPTOR.id);
        assert!(host.plugin_mut(handle).is_some());
        drive_to_processing(&mut host, handle);

        let input = [0.5f32; 4];
        let mut out = [0.0f32; 4];
        run_host(&mut host, handle, &[&input[..]], &mut [&mut out[..]]).unwrap();
        assert_eq!(out, [1.0f32; 4]);
        // `Plain` is not endpoint-capable — `EndpointUnavailable` even
        // at `Processing`.
        assert_eq!(
            host.attach_endpoint(handle, bounds(512, 2)).err(),
            Some(HostError::EndpointUnavailable)
        );
    }

    #[test]
    fn provenance_query_is_instance_scoped_and_honest_for_static_l0_plugins() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(PlainGainFactory));
        let first = instantiate(&mut host, PLAIN_DESCRIPTOR.id);
        let second = instantiate(&mut host, PLAIN_DESCRIPTOR.id);

        let query = |host: &mut InProcessHost, handle| match host
            .execute(HostCommand::QueryProvenance { handle })
        {
            Ok(HostReply::Provenance { provenance }) => provenance,
            other => panic!("unexpected provenance reply: {other:?}"),
        };
        let first_provenance = query(&mut host, first);
        let second_provenance = query(&mut host, second);

        assert!(
            first_provenance
                .descriptor
                .value()
                .is_some_and(|descriptor| descriptor.matches(&PLAIN_DESCRIPTOR))
        );
        assert!(matches!(
            first_provenance.descriptor,
            ProvenanceField::Value {
                authority: ProvenanceAuthority::ScanVerified,
                ..
            }
        ));
        // A statically linked plugin has no adapter-loaded external
        // artifact. The query must say so instead of inventing a hash.
        assert!(matches!(
            first_provenance.artifact,
            ProvenanceField::Unsupported
        ));
        assert!(matches!(first_provenance.abi, ProvenanceField::Unsupported));
        assert!(matches!(
            first_provenance.adapter_revision,
            ProvenanceField::Unsupported
        ));
        assert!(matches!(
            first_provenance.host_mode,
            ProvenanceField::Value {
                value: PluginHostMode::InProcess,
                authority: ProvenanceAuthority::HostObserved
            }
        ));
        let first_token = &first_provenance
            .instance
            .value()
            .expect("L0 query binds the instance")
            .token;
        let second_token = &second_provenance
            .instance
            .value()
            .expect("L0 query binds the second instance")
            .token;
        assert!(first_token.starts_with("l0:"));
        assert_ne!(first_token, second_token);
    }

    /// The shared-cell rule from the spec: a `&mut dyn ErasedPlugin`
    /// cannot be lent out of the mutex — `plugin_mut` is `None` (the
    /// same defined shape `PluginHost` gives L1 slots).
    #[test]
    fn shared_plugin_mut_is_none() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        assert!(host.plugin_mut(handle).is_none());
    }

    /// Spec「verb 到達（graph-attached）」: every non-RT verb reaches
    /// the plugin while an endpoint holds the epoch.
    #[test]
    fn shared_verbs_reach_plugin_while_attached() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_activated(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        assert_eq!(endpoint.bounds(), bounds(512, 2));
        assert_eq!(endpoint.latency_frames(), 0);

        match host.execute(HostCommand::SaveState { handle }).unwrap() {
            HostReply::State { bytes } => assert_eq!(bytes, 2.0f32.to_le_bytes()),
            _ => panic!("unexpected reply"),
        }
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: 4.0f32.to_le_bytes().to_vec(),
        })
        .unwrap();
        match host.execute(HostCommand::SaveState { handle }).unwrap() {
            HostReply::State { bytes } => assert_eq!(bytes, 4.0f32.to_le_bytes()),
            _ => panic!("unexpected reply"),
        }
        match host
            .execute(HostCommand::OpenGui {
                handle,
                parent: ParentLease::new(0, 0),
                size: GuiSize {
                    width: 0.0,
                    height: 0.0,
                },
            })
            .unwrap()
        {
            HostReply::Opened { gui, capabilities } => {
                assert_eq!(gui, GuiHandle::new(7));
                // The L0 surface reports the bits its accepted
                // docked open proved — `dock` | `close`.
                assert_eq!(capabilities, 0x81);
            }
            _ => panic!("unexpected reply"),
        }
        assert_eq!(
            host.execute(HostCommand::CloseGui { handle }),
            Ok(HostReply::Ok)
        );
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        // The endpoint still processes while verb traffic flows —
        // the restored gain (4.0) is applied.
        let in_l = [0.5f32; 4];
        let in_r = [0.25f32; 4];
        let mut out_l = [0.0f32; 4];
        let mut out_r = [0.0f32; 4];
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        assert_eq!(out_l, [2.0f32; 4]);
        assert_eq!(out_r, [1.0f32; 4]);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        drop(endpoint);
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Ok(HostReply::Ok)
        );
    }

    #[test]
    fn shared_deactivate_commits_only_after_the_hook_succeeds() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            fail_deactivate_once: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        assert!(matches!(
            host.execute(HostCommand::Deactivate { handle }),
            Err(HostError::Lifecycle(_))
        ));
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        assert_eq!(
            host.execute(HostCommand::Deactivate { handle }),
            Err(HostError::PluginFailed)
        );
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Activated)
        );
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Initialized)
        );

        host.execute(HostCommand::Activate {
            handle,
            config: config(1, 2),
        })
        .unwrap();
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        let input = [0.25_f32; 2];
        let mut left = [0.0; 2];
        let mut right = [0.0; 2];
        run_endpoint(
            &mut endpoint,
            &[&input, &input],
            &mut [&mut left, &mut right],
        )
        .unwrap();
        assert_eq!([left, right], [[0.5; 2]; 2]);
    }

    /// `prepare` failure: `ActivateFailed` reports back to
    /// `Initialized` — bookkeeping and mirror agree, retryable.
    #[test]
    fn shared_prepare_failure_keeps_initialized() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            fail_prepare: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        host.execute(HostCommand::Initialize { handle }).unwrap();
        assert_eq!(
            host.execute(HostCommand::Activate {
                handle,
                config: config(1, 512),
            }),
            Err(HostError::Prepare(PrepareError::ActivationFailed))
        );
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Initialized)
        );
        assert_eq!(
            mirror_decode(shared_slot(&host, handle).mirror.load(Ordering::Acquire)),
            LifecycleState::Initialized
        );
    }

    /// `start_processing` hook failure: `StartProcessing` commits
    /// first, the hook error rolls back to `Activated` — mirror
    /// follows the same path.
    #[test]
    fn shared_start_failure_rolls_back_to_activated() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            fail_start: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_activated(&mut host, handle);
        assert_eq!(
            host.execute(HostCommand::StartProcessing { handle }),
            Err(HostError::PluginFailed)
        );
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Activated)
        );
        assert_eq!(
            mirror_decode(shared_slot(&host, handle).mirror.load(Ordering::Acquire)),
            LifecycleState::Activated
        );
    }

    /// Spec 拒否順序: **(1)** state errors → **(2)** slot shape →
    /// **(3)** activated-layer bounds → **(4)** epoch CAS →
    /// **(5)** scratch alloc. A rejected attach consumes nothing.
    #[test]
    fn attach_rejects_in_pinned_order() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory::new()));
        host.register_factory(Box::new(PlainGainFactory));
        let shared = instantiate(&mut host, SEND_DESCRIPTOR.id);
        let plain = instantiate(&mut host, PLAIN_DESCRIPTOR.id);

        // (1) state errors first — even on a `Plain` slot (state is
        // checked before shape).
        assert_eq!(
            host.attach_endpoint(PluginHandle::new(9, 0), bounds(512, 2))
                .err(),
            Some(HostError::InvalidHandle)
        );
        assert!(matches!(
            host.attach_endpoint(plain, bounds(512, 2)),
            Err(HostError::Lifecycle(_))
        ));
        assert!(matches!(
            host.attach_endpoint(shared, bounds(512, 2)),
            Err(HostError::Lifecycle(_))
        ));
        // State wins over shape AND bounds — a `Created` slot with
        // invalid bounds still reports `Err(Lifecycle)`.
        assert!(matches!(
            host.attach_endpoint(shared, bounds(0, 0)),
            Err(HostError::Lifecycle(_))
        ));
        host.execute(HostCommand::Initialize { handle: shared })
            .unwrap();
        assert!(matches!(
            host.attach_endpoint(shared, bounds(512, 2)),
            Err(HostError::Lifecycle(_))
        ));

        // (2) slot shape — `Plain` at `Activated` gets past the state
        // check and fails here.
        host.execute(HostCommand::Initialize { handle: plain })
            .unwrap();
        host.execute(HostCommand::Activate {
            handle: plain,
            config: config(1, 512),
        })
        .unwrap();
        assert_eq!(
            host.attach_endpoint(plain, bounds(512, 2)).err(),
            Some(HostError::EndpointUnavailable)
        );

        // (3) activated-layer bounds — every violation is
        // `Err(Prepare(UnsupportedConfig))` and claims nothing.
        host.execute(HostCommand::Activate {
            handle: shared,
            config: config(1, 512),
        })
        .unwrap();
        for bad in [
            bounds(0, 2),
            bounds(512, 0),
            bounds(WIRE_MAX_FRAMES + 1, 2),
            bounds(512, WIRE_MAX_CHANNELS + 1),
            // below the activated `max_frames`
            bounds(256, 2),
        ] {
            assert_eq!(
                host.attach_endpoint(shared, bad).err(),
                Some(HostError::Prepare(PrepareError::UnsupportedConfig)),
                "bounds {bad:?}"
            );
            assert_eq!(
                shared_slot(&host, shared).attached.load(Ordering::Acquire),
                0,
                "rejected attach claimed the epoch: {bad:?}"
            );
        }

        // (4) success, then the single-endpoint CAS.
        let endpoint = host.attach_endpoint(shared, bounds(512, 2)).unwrap();
        assert_eq!(
            host.attach_endpoint(shared, bounds(512, 2)).err(),
            Some(HostError::EndpointUnavailable)
        );
        // The instance stays attachable after the epoch is returned.
        drop(endpoint);
        assert_eq!(
            shared_slot(&host, shared).attached.load(Ordering::Acquire),
            0
        );
        host.attach_endpoint(shared, bounds(512, 2)).unwrap();
    }

    /// Epoch bookkeeping: epochs start at 1 and bump per claimed
    /// attach; `Drop` returns only its own epoch — a stale endpoint
    /// cannot clear a newer attachment.
    #[test]
    fn attach_epoch_drop_and_stale_endpoint() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_activated(&mut host, handle);

        let first = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        let attached = Arc::clone(&shared_slot(&host, handle).attached);
        assert_eq!(attached.load(Ordering::Acquire), 1);
        drop(first);
        assert_eq!(attached.load(Ordering::Acquire), 0);

        let second = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        assert_eq!(attached.load(Ordering::Acquire), 2);
        // A stale endpoint carrying epoch 1 — its `Drop` must not
        // clear the live epoch-2 attachment.
        let stale = {
            let slot = shared_slot(&host, handle);
            L0Endpoint {
                core: Arc::clone(&slot.core),
                mirror: Arc::clone(&slot.mirror),
                attached: Arc::clone(&slot.attached),
                epoch: 1,
            }
        };
        drop(stale);
        assert_eq!(attached.load(Ordering::Acquire), 2);
        assert_eq!(
            host.attach_endpoint(handle, bounds(512, 2)).err(),
            Some(HostError::EndpointUnavailable)
        );
        drop(second);
        assert_eq!(attached.load(Ordering::Acquire), 0);
        let _third = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        assert_eq!(attached.load(Ordering::Acquire), 3);
    }

    /// The L0 endpoint `process` path: gain applied on a valid
    /// block; out-of-contract blocks are `Err(Prepare)` with
    /// `outputs` unchanged; non-`Processing` is `Err(Lifecycle)`.
    #[test]
    fn endpoint_process_applies_gain_and_gates_blocks() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        // Attach at `Processing` — the second attachable state.
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        // Happy path: 4-frame stereo block, gain 2.0.
        let in_l = [0.5f32; 4];
        let in_r = [0.25f32; 4];
        let mut out_l = [0.0f32; 4];
        let mut out_r = [0.0f32; 4];
        let result = run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        assert_eq!(result.status, ProcessStatus::Continue);
        assert_eq!(out_l, [1.0f32; 4]);
        assert_eq!(out_r, [0.5f32; 4]);

        // frames > activated `max_frames` → `Err(Prepare)`, out
        // unchanged.
        let big_in_l = vec![0.5f32; 600];
        let big_in_r = vec![0.5f32; 600];
        let mut big_out_l = vec![9.0f32; 600];
        let mut big_out_r = vec![9.0f32; 600];
        assert_eq!(
            run_endpoint(
                &mut endpoint,
                &[big_in_l.as_slice(), big_in_r.as_slice()],
                &mut [big_out_l.as_mut_slice(), big_out_r.as_mut_slice()],
            )
            .err(),
            Some(HostError::Prepare(PrepareError::UnsupportedConfig))
        );
        assert_eq!(big_out_l, vec![9.0f32; 600]);

        // Channel mismatch vs the bound — mono out on a stereo bound.
        let mono_in = [0.5f32; 4];
        let mut mono_out = [9.0f32; 4];
        assert_eq!(
            run_endpoint(&mut endpoint, &[&mono_in[..]], &mut [&mut mono_out[..]]).err(),
            Some(HostError::Prepare(PrepareError::UnsupportedConfig))
        );
        assert_eq!(mono_out, [9.0f32; 4]);

        // Below `min_frames` — a zero-length block.
        let empty_in: &[f32] = &[];
        let mut empty_out = [9.0f32; 4];
        assert_eq!(
            run_endpoint(&mut endpoint, &[empty_in], &mut [&mut empty_out[..]]).err(),
            Some(HostError::Prepare(PrepareError::UnsupportedConfig))
        );

        // Non-`Processing` → `Err(Lifecycle)`, `outputs` unchanged.
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        let mut late_out = [9.0f32; 4];
        assert!(matches!(
            run_endpoint(
                &mut endpoint,
                &[&in_l[..], &in_r[..]],
                &mut [&mut late_out[..]]
            ),
            Err(HostError::Lifecycle(_))
        ));
        assert_eq!(late_out, [9.0f32; 4]);
    }

    /// Spec「endpoint panic 収束」: a plugin panic is caught, the
    /// mirror converges `Failed` via the endpoint's second-writer
    /// `fetch_max`, silence is written, `Ok(CONTINUE)` — every later
    /// observation short-circuits.
    #[test]
    fn endpoint_panic_converges_failed_silences_output() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            panic_in_process: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        let in_l = [0.5f32; 4];
        let in_r = [0.5f32; 4];
        let mut out_l = [9.0f32; 4];
        let mut out_r = [9.0f32; 4];

        let result = run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        );
        assert_eq!(
            result.unwrap().status,
            ProcessStatus::Continue,
            "panic converges to Ok(CONTINUE)"
        );
        assert_eq!(out_l, [0.0f32; 4]);
        assert_eq!(out_r, [0.0f32; 4]);
        // The endpoint's `fetch_max` converged the mirror — the
        // lock-free observation union reports `Failed` immediately.
        assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));

        // Every later call short-circuits on the mirror.
        let result = run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        );
        assert_eq!(result.unwrap().status, ProcessStatus::Continue);
        assert_eq!(out_l, [0.0f32; 4]);
        // Verbs and host process converge through the entry pre-check.
        assert_eq!(
            host.execute(HostCommand::SaveState { handle }),
            Err(HostError::Failed)
        );
        assert_eq!(
            run_host(
                &mut host,
                handle,
                &[&in_l[..], &in_r[..]],
                &mut [&mut out_l[..], &mut out_r[..]],
            ),
            Err(HostError::Failed)
        );
        // A further attach sees the converged `Failed` observation.
        assert_eq!(
            host.attach_endpoint(handle, bounds(512, 2)).err(),
            Some(HostError::Failed)
        );

        // `Destroy` reaches `Failed` instances — the endpoint's Arc
        // handles outlive the slot teardown.
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Ok(HostReply::Ok)
        );
        assert!(matches!(
            run_endpoint(
                &mut endpoint,
                &[&in_l[..], &in_r[..]],
                &mut [&mut out_l[..], &mut out_r[..]],
            ),
            Err(HostError::Lifecycle(_))
        ));
        drop(endpoint);
    }

    /// Spec「poisoned lock」: a verb-CS plugin-hook panic unwinds
    /// through the guard → poisoned. Later verbs converge via the
    /// `match lock()` `Err` arm; `destroy` is the only `into_inner`
    /// teardown — no destroy hook runs on a panicked plugin.
    #[test]
    fn poisoned_verb_converges_and_destroy_tears_down() {
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(SendGainFactory {
            panic_in_save: true,
            ..SendGainFactory::new()
        }));
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);

        // The hook panic unwinds through the CS → the mutex poisons.
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            host.execute(HostCommand::SaveState { handle })
        }));
        assert!(panicked.is_err());

        // Tier-2 convergence — `Err(Failed)` from the poisoned lock.
        assert_eq!(
            host.execute(HostCommand::SaveState { handle }),
            Err(HostError::Failed)
        );
        assert_eq!(
            host.execute(HostCommand::Initialize { handle }),
            Err(HostError::Failed)
        );
        // The mirror keeps the last committed store (`Processing`) —
        // only in-CS commits and the endpoint's `fetch_max` write it,
        // so a poisoned lock with no endpoint leaves the stale
        // observation until `Destroy` (design-defined).
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Processing)
        );
        // Host-side `process` converges the same way.
        let input = [0.5f32; 4];
        let mut out = [0.0f32; 4];
        assert_eq!(
            run_host(&mut host, handle, &[&input[..]], &mut [&mut out[..]]),
            Err(HostError::Failed)
        );

        // `destroy` converges bookkeeping `Processing → Failed` then
        // `Failed → Destroyed`, tearing down via `into_inner`.
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Ok(HostReply::Ok)
        );
        assert_eq!(host.lifecycle_state(handle), None);
    }

    /// Spec「verb 実行中の endpoint `process` は busy →
    /// `Err(EndpointUnavailable)` bypass」: a held `core` lock makes
    /// both `try_lock` paths return the defined bypass — `outputs`
    /// unchanged, no blocking.
    #[test]
    fn busy_cell_bypasses_endpoint_and_host_process() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        // Hold the shared cell — the Arc clone keeps the borrow off
        // `host`, so `&mut` calls below still work.
        let core = Arc::clone(&shared_slot(&host, handle).core);
        let guard = core.lock().unwrap();

        let in_l = [0.5f32; 4];
        let in_r = [0.5f32; 4];
        let mut out_l = [9.0f32; 4];
        let mut out_r = [9.0f32; 4];

        assert_eq!(
            run_endpoint(
                &mut endpoint,
                &[&in_l[..], &in_r[..]],
                &mut [&mut out_l[..], &mut out_r[..]],
            )
            .err(),
            Some(HostError::EndpointUnavailable)
        );
        assert_eq!(out_l, [9.0f32; 4]);
        assert_eq!(out_r, [9.0f32; 4]);
        assert_eq!(
            run_host(
                &mut host,
                handle,
                &[&in_l[..], &in_r[..]],
                &mut [&mut out_l[..], &mut out_r[..]],
            ),
            Err(HostError::EndpointUnavailable)
        );

        // The lock-free observation point still answers.
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Processing)
        );

        drop(guard);
        // After the cell frees the endpoint processes again.
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        assert_eq!(out_l, [1.0f32; 4]);
    }

    /// Spec「`&self` 照会は観測 union のみ」: `lifecycle_state`
    /// returns while another guard holds `core` — proof the query
    /// path never locks.
    #[test]
    fn lifecycle_state_reads_mirror_while_core_held() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let core = Arc::clone(&shared_slot(&host, handle).core);
        let _guard = core.lock().unwrap();
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Processing)
        );
    }

    /// Spec「再 Activate bound gate」: while the epoch lives, a new
    /// `max_frames` above the attach-time bound is rejected before
    /// any commit; a bound-fitting re-activation commits and updates
    /// `SendCore.activated`.
    #[test]
    fn reactivate_bound_gate() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_activated(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(1024, 2)).unwrap();

        host.execute(HostCommand::Deactivate { handle }).unwrap();
        assert_eq!(
            host.execute(HostCommand::Activate {
                handle,
                config: config(1, 2048),
            }),
            Err(HostError::Prepare(PrepareError::UnsupportedConfig)),
            "re-activate above the attach bound is rejected"
        );
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Initialized)
        );
        // Within the bound — commits and republishes `activated`.
        host.execute(HostCommand::Activate {
            handle,
            config: config(1, 1024),
        })
        .unwrap();
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        // 768 > the old 512 activated max — accepted under the new.
        let in_l = vec![0.5f32; 768];
        let in_r = vec![0.5f32; 768];
        let mut out_l = vec![0.0f32; 768];
        let mut out_r = vec![0.0f32; 768];
        run_endpoint(
            &mut endpoint,
            &[in_l.as_slice(), in_r.as_slice()],
            &mut [out_l.as_mut_slice(), out_r.as_mut_slice()],
        )
        .unwrap();
        assert_eq!(out_l[0], 1.0f32);

        // Detach frees the gate — a big re-activate is legal again.
        drop(endpoint);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Activate {
            handle,
            config: config(1, 4096),
        })
        .unwrap();
    }

    /// The endpoint outlives its instance: `Destroy` while attached
    /// tears the slot down, the endpoint's `Arc` handles keep the
    /// cell alive, and the stale mirror reports `Destroyed` —
    /// `Drop`'s CAS runs on the surviving `attached` flag.
    #[test]
    fn endpoint_outlives_instance_teardown() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Ok(HostReply::Ok)
        );

        let input = [0.5f32; 4];
        let mut out = [9.0f32; 4];
        assert!(matches!(
            run_endpoint(&mut endpoint, &[&input[..]], &mut [&mut out[..]]),
            Err(HostError::Lifecycle(_))
        ));
        drop(endpoint);
    }

    /// Issue #22/#113 lane: the L0 endpoint `process` path — mirror
    /// read, `try_lock`, `catch_unwind`, plugin call — must not
    /// allocate inside the measurement window.
    #[test]
    fn rt_endpoint_process_no_alloc() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        let in_l = [0.5f32; 8];
        let in_r = [0.5f32; 8];
        let mut out_l = [0.0f32; 8];
        let mut out_r = [0.0f32; 8];

        // Warm-up outside the window — the first `catch_unwind`
        // registers per-thread panic state.
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..64 {
                run_endpoint(
                    &mut endpoint,
                    &[&in_l[..], &in_r[..]],
                    &mut [&mut out_l[..], &mut out_r[..]],
                )
                .unwrap();
            }
        });
    }

    /// Spec「`rt_endpoint_busy_bypass`」: the held-lock bypass returns
    /// its defined `Err` without allocating.
    #[test]
    fn rt_endpoint_busy_bypass_no_alloc() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        let in_l = [0.5f32; 8];
        let in_r = [0.5f32; 8];
        let mut out_l = [0.0f32; 8];
        let mut out_r = [0.0f32; 8];

        let core = Arc::clone(&shared_slot(&host, handle).core);
        let _guard = core.lock().unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..8 {
                assert_eq!(
                    run_endpoint(
                        &mut endpoint,
                        &[&in_l[..], &in_r[..]],
                        &mut [&mut out_l[..], &mut out_r[..]],
                    )
                    .err(),
                    Some(HostError::EndpointUnavailable)
                );
            }
        });
    }

    /// One `PluginEndpoint::process_audio` block over a stereo
    /// slab — the graph-node `pull` shape: `out` carries the
    /// upstream block in and the result back.
    fn run_audio(
        endpoint: &mut PluginEndpoint,
        slab: &mut [f32],
        channels: usize,
        ctx: &RtContext,
    ) -> Result<ProcessResult, HostError> {
        let frames = slab.len() / channels;
        let mut out = AudioBufferViewMut::try_new(slab, channels, frames).unwrap();
        endpoint.process_audio(
            &mut out,
            EventList::empty(u32::try_from(frames).unwrap()),
            None,
            ctx,
        )
    }

    /// Issue #22 lane (`rt_endpoint_l0_process_no_alloc`): the
    /// `process_audio` shell on the L0 leg — bound clip, the
    /// `in_scratch` channel-major copy, mirror read, `try_lock`,
    /// `catch_unwind`, plugin call — must not allocate inside the
    /// measurement window.
    #[test]
    fn rt_endpoint_l0_process_no_alloc() {
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        let ctx = RtContext::mint();
        let mut slab = [0.5f32; 16]; // 2ch × 8 frames
        // Warm-up outside the window — the first `catch_unwind`
        // registers per-thread panic state, the staged-copy path
        // runs once.
        run_audio(&mut endpoint, &mut slab, 2, &ctx).unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..64 {
                // Transform semantics — the previous output would
                // feed back as input; refill a fixed block instead.
                slab.fill(0.5);
                run_audio(&mut endpoint, &mut slab, 2, &ctx).unwrap();
            }
        });
        // Gain ×2 through the staged copy — 0.5 in, 1.0 out.
        assert_eq!(slab, [1.0f32; 16]);
    }

    /// Spec「`rt_endpoint_busy_bypass`」(`process_audio` level): the
    /// held-lock bypass, the poisoned-cell `Failed` convergence and
    /// the non-`Processing` rejection all answer their defined
    /// output without allocating or hanging.
    #[test]
    fn rt_endpoint_busy_bypass() {
        let ctx = RtContext::mint();
        // -- busy: a held `core` lock → `Err(EndpointUnavailable)`,
        // `out` unchanged.
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        let mut slab = [9.0f32; 16];
        run_audio(&mut endpoint, &mut slab, 2, &ctx).unwrap();
        let core = Arc::clone(&shared_slot(&host, handle).core);
        let guard = core.lock().unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..8 {
                assert_eq!(
                    run_audio(&mut endpoint, &mut slab, 2, &ctx).err(),
                    Some(HostError::EndpointUnavailable)
                );
            }
        });
        drop(guard);
        // -- poisoned: a panic through a held guard poisons the
        // cell — `try_lock`'s `Poisoned` arm converges `Failed`
        // (defined `Ok(CONTINUE)` + silence), no `Err`.
        let poisoned = catch_unwind(AssertUnwindSafe(|| {
            let _held = core.lock().unwrap();
            panic!("poison the shared cell");
        }));
        assert!(poisoned.is_err());
        slab.fill(9.0);
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..8 {
                assert_eq!(
                    run_audio(&mut endpoint, &mut slab, 2, &ctx),
                    Ok(ProcessResult::CONTINUE)
                );
            }
        });
        assert_eq!(slab, [0.0f32; 16]);
        // -- non-`Processing`: an `Activated` mirror is the defined
        // `Err(Lifecycle)` — `out` unchanged.
        let mut host = send_host();
        let handle = instantiate(&mut host, SEND_DESCRIPTOR.id);
        drive_to_activated(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        slab.fill(9.0);
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..8 {
                assert!(matches!(
                    run_audio(&mut endpoint, &mut slab, 2, &ctx),
                    Err(HostError::Lifecycle(_))
                ));
            }
        });
        assert_eq!(slab, [9.0f32; 16]);
    }

    /// `Plain` arm: a plugin using the neutral contract's `None`
    /// default reports enumeration as unavailable, while an explicit
    /// `Some(&[])` implementation is the distinct declared-none table.
    #[test]
    fn buses_distinguish_unavailable_and_declared_empty_plain_slot() {
        let mut unavailable_host = InProcessHost::new();
        unavailable_host.register_factory(Box::new(PlainGainFactory));
        let unavailable = instantiate(&mut unavailable_host, PLAIN_DESCRIPTOR.id);
        assert_eq!(
            unavailable_host.buses(unavailable),
            Ok(BusReport::Unavailable)
        );

        let mut declared_empty_host = report_host(false);
        let declared_empty = instantiate(&mut declared_empty_host, REPORT_DESCRIPTOR.id);
        assert_eq!(
            declared_empty_host.buses(declared_empty),
            Ok(BusReport::Reported(Vec::new()))
        );
    }

    /// `Shared` arm: the same unavailable/declared-none distinction
    /// survives the pinned locked observation path.
    #[test]
    fn buses_distinguish_unavailable_and_declared_empty_shared_slot() {
        let mut unavailable_host = send_host();
        let unavailable = instantiate(&mut unavailable_host, SEND_DESCRIPTOR.id);
        assert_eq!(
            unavailable_host.buses(unavailable),
            Ok(BusReport::Unavailable)
        );

        let mut declared_empty_host = report_host(true);
        let declared_empty = instantiate(&mut declared_empty_host, REPORT_DESCRIPTOR.id);
        assert_eq!(
            declared_empty_host.buses(declared_empty),
            Ok(BusReport::Reported(Vec::new()))
        );
    }

    /// Issue #253 slice (b), `Plain` arm: reports queued by `process`
    /// reach the caller in producer order with offsets and payloads
    /// intact; a repeat drain appends nothing yet still reports
    /// `Drained`; pre-existing `out` contents survive (the caller
    /// measures a drain by the length delta).
    #[test]
    fn drain_output_reports_plain_slot() {
        let mut host = report_host(false);
        let handle = instantiate(&mut host, REPORT_DESCRIPTOR.id);

        // A pre-`process` drain is an honest empty `Drained` — the
        // verb is not lifecycle-gated (the same ungated shape
        // `buses` takes).
        let sentinel = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(9),
                value: ParamValue::ONE,
            }),
        );
        let mut out = vec![sentinel];
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Ok(ReportDrain::Drained)
        );
        assert_eq!(out, [sentinel]);

        drive_to_processing(&mut host, handle);
        let input = [0.5f32; 4];
        for _ in 0..3 {
            let mut block = [0.0f32; 4];
            run_host(&mut host, handle, &[&input[..]], &mut [&mut block[..]]).unwrap();
        }
        // DR-03 — a non-drain verb between processing and the pull
        // consumes nothing: the reports still arrive complete.
        assert!(matches!(host.buses(handle), Ok(BusReport::Reported(_))));
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Ok(ReportDrain::Drained)
        );
        // Sentinel preserved; three blocks × two reports in producer
        // order — offsets and payloads carried verbatim.
        let expected: Vec<Event> = (0..3u32).flat_map(report_pair).collect();
        assert_eq!(out.len(), 1 + expected.len());
        assert_eq!(out[0], sentinel);
        assert_eq!(&out[1..], expected.as_slice());

        // No new processing → `Drained` with nothing appended.
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Ok(ReportDrain::Drained)
        );
        assert_eq!(out.len(), 1 + expected.len());

        // Processing after a drain surfaces only the new reports.
        let mut block = [0.0f32; 4];
        run_host(&mut host, handle, &[&input[..]], &mut [&mut block[..]]).unwrap();
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Ok(ReportDrain::Drained)
        );
        let mut expected = expected;
        expected.extend_from_slice(&report_pair(3));
        assert_eq!(&out[1..], expected.as_slice());
    }

    /// Issue #253 slice (b), `Shared` arm — the graph-attached
    /// consumer shape: reports produced through the endpoint's
    /// `try_lock` RT leg drain through the host's blocking
    /// `shared_verb`, and reports produced host-side
    /// (`InProcessHost::process`'s `try_lock` arm) land in the same
    /// pending buffer in call order.
    #[test]
    fn drain_output_reports_shared_slot_while_endpoint_attached() {
        let mut host = report_host(true);
        let handle = instantiate(&mut host, REPORT_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();

        let in_l = [0.5f32; 4];
        let in_r = [0.25f32; 4];
        let mut out_l = [0.0f32; 4];
        let mut out_r = [0.0f32; 4];
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        // One host-side block on the same `Shared` cell — the two
        // legs feed one pending buffer.
        let input = [0.5f32; 4];
        let mut block = [0.0f32; 4];
        run_host(&mut host, handle, &[&input[..]], &mut [&mut block[..]]).unwrap();
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();

        let mut out = Vec::new();
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Ok(ReportDrain::Drained)
        );
        let expected: Vec<Event> = (0..3u32).flat_map(report_pair).collect();
        assert_eq!(out, expected);
    }

    /// Issue #912: both slot arms hand the plugin's pending param
    /// notices to the caller in occurrence order, lifecycle-ungated
    /// (drained straight from `Created`); pre-existing `out` contents
    /// survive and a repeat drain appends nothing yet still reports
    /// `Drained`.
    #[test]
    fn drain_param_notices_plain_and_shared_slots() {
        for sendable in [false, true] {
            let mut host = report_host(sendable);
            let handle = instantiate(&mut host, REPORT_DESCRIPTOR.id);
            let sentinel = ParamNotice::Dropped { count: 9 };
            let mut out = vec![sentinel.clone()];
            assert_eq!(
                host.drain_param_notices(handle, &mut out),
                Ok(ReportDrain::Drained)
            );
            let mut expected = vec![sentinel];
            expected.extend(param_edit());
            assert_eq!(out, expected, "sendable = {sendable}");
            assert_eq!(
                host.drain_param_notices(handle, &mut out),
                Ok(ReportDrain::Drained)
            );
            assert_eq!(out, expected, "sendable = {sendable}");
        }
    }

    /// Issue #253 slice (b), error surface: stale/unknown handles
    /// take `InvalidHandle` (the `instance_mut` gate every verb
    /// shares); a `Shared` instance that converged `Failed` answers
    /// `Err(Failed)` through `shared_verb`'s entry pre-check, before
    /// any plugin reach.
    #[test]
    fn drain_output_reports_error_surface() {
        // Stale handle — never instantiated.
        let mut host = report_host(true);
        let mut out = Vec::new();
        assert_eq!(
            host.drain_output_reports(PluginHandle::new(9, 0), &mut out),
            Err(HostError::InvalidHandle)
        );

        // Destroyed handle — the slot generation moved on.
        let handle = instantiate(&mut host, REPORT_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Err(HostError::InvalidHandle)
        );

        // Failed `Shared` instance — an endpoint-side plugin panic
        // converges the mirror; the drain short-circuits on the
        // entry pre-check like every other `Shared` verb.
        let mut host = InProcessHost::new();
        host.register_factory(Box::new(ReportGainFactory {
            sendable: true,
            panic_in_process: true,
        }));
        let handle = instantiate(&mut host, REPORT_DESCRIPTOR.id);
        drive_to_processing(&mut host, handle);
        let mut endpoint = host.attach_endpoint(handle, bounds(512, 2)).unwrap();
        let in_l = [0.5f32; 4];
        let in_r = [0.5f32; 4];
        let mut out_l = [0.0f32; 4];
        let mut out_r = [0.0f32; 4];
        run_endpoint(
            &mut endpoint,
            &[&in_l[..], &in_r[..]],
            &mut [&mut out_l[..], &mut out_r[..]],
        )
        .unwrap();
        assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));
        assert_eq!(
            host.drain_output_reports(handle, &mut out),
            Err(HostError::Failed)
        );
        assert_eq!(out, []);
    }
}
