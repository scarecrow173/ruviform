//! The host boundary vocabulary: [`HostCommand`] and [`HostReply`].
//!
//! The shared vocabulary the command surface names —
//! [`PluginHandle`], [`GuiHandle`], [`ParentLease`] and
//! [`HostError`] — is owned by `ruviform-plugin-core` (so the L1 wire
//! codec and the plugin runner can share it) and re-exported here
//! unchanged: `ruviform_plugin_host::PluginHandle` and friends keep
//! resolving on their existing paths.
//!
//! Everything here is plain data — no trait objects, no pointers — so
//! an out-of-process (L1) backend can serialize the same types onto a
//! wire later. Per the plugin-isolation design
//! (`f0fccbd03243:docs/designs/plugin-isolation.md`) `process` is deliberately **not**
//! a command: L0 calls [`PluginProcessor`] directly and L1 uses a
//! shared-memory path; the command surface carries non-RT operations
//! only.
//!
//! [`PluginProcessor`]: ruviform_plugin_core::PluginProcessor

use ruviform_plugin_core::{PluginDescriptor, ProcessConfig, StateCaptureMode, wire};

pub use ruviform_plugin_core::{
    FailureCause, GuiFocusTarget, GuiHandle, GuiKeyDirection, GuiKeyEvent, GuiModifiers,
    GuiPointerButton, GuiPointerEvent, GuiPointerKind, GuiPopupKind, GuiSize, HostError,
    ParameterEnumerationStatus, ParentLease, ParentSlotLease, PluginEditorSessionId, PluginHandle,
    PluginProvenance, StateCaptureContext, StateCaptureOutcome,
};

/// A non-RT host operation expressed as serializable plain data.
///
/// Lifecycle verbs map one-to-one onto [`LifecycleEvent`]s the host
/// feeds into the plugin-core state machine; see
/// `f0fccbd03243:docs/designs/plugin-host-l0.md` for the transition wiring.
///
/// **RT contract:** commands are **non-RT only** — the dispatch may
/// allocate and call non-RT plugin hooks.
///
/// [`LifecycleEvent`]: ruviform_plugin_core::LifecycleEvent
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum HostCommand {
    /// Enumerate the descriptors of every registered factory.
    Scan,
    /// Create an instance of the plugin whose
    /// [`PluginDescriptor::id`] equals `plugin_id`.
    Instantiate {
        /// Standard-neutral plugin identifier.
        plugin_id: String,
    },
    /// `Created → Initialized` — run the plugin's init hook.
    Initialize {
        /// Target instance.
        handle: PluginHandle,
    },
    /// `Initialized → Activated` — run `prepare` under `config`.
    Activate {
        /// Target instance.
        handle: PluginHandle,
        /// Processing configuration for activation.
        config: ProcessConfig,
    },
    /// `Activated → Processing` — begin the RT `process` stream.
    StartProcessing {
        /// Target instance.
        handle: PluginHandle,
    },
    /// `Processing → Activated` — stop the RT `process` stream.
    StopProcessing {
        /// Target instance.
        handle: PluginHandle,
    },
    /// `Activated → Initialized` — release activation resources.
    Deactivate {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Terminal transition; frees the instance slot.
    ///
    /// On L1, retirement attempts to close a registered editor and
    /// folds any runner-owned container even if the close hook returns
    /// an ordinary error. A wedged UI hook prevents graceful retirement;
    /// the synchronous command can consume the full configured
    /// `command_timeout` plus kill/reap time. `Ok` acknowledges local
    /// slot reclamation, not a successful plugin hook or remote teardown.
    /// A timed-out child is killed, including its bundled co-residents.
    Destroy {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Serialize the instance's state (plugin-defined byte stream).
    SaveState {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Restore a previously saved state byte stream.
    ///
    /// An error is not a promise that the instance was left unchanged.
    /// A distributed VST3 restore, for example, can fail after the
    /// component state has been applied. The generic host error does
    /// not identify which plugin hooks completed or guarantee rollback.
    /// A restore dispatched to the instance invalidates its pending
    /// state-capture agreement before executing the plugin hook, including
    /// when that hook declines. Do not reuse a pre-restore agreement.
    /// To reconcile a failure, obtain a new capture at a stable boundary
    /// or explicitly restore a known-good blob (recreate/reinitialize
    /// if recovery cannot be confirmed); never assume that host metadata
    /// still describes the live instance.
    RestoreState {
        /// Target instance.
        handle: PluginHandle,
        /// Bytes produced by an earlier `SaveState`.
        bytes: Vec<u8>,
    },
    /// Begin one host-mediated state-capture agreement.
    BeginStateCapture {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Capture state with host-constructed provenance.
    CaptureState {
        /// Target instance.
        handle: PluginHandle,
        /// Capture mode requested by the caller.
        mode: StateCaptureMode,
    },
    /// Open the plugin GUI under an opaque parent-window lease.
    /// For L1 standalone Floating the lease payload must be zero; a
    /// requested owner returns [`HostError::Unsupported`]. L0 is unchanged.
    OpenGui {
        /// Target instance.
        handle: PluginHandle,
        /// Generation-bound parent-window lease.
        parent: ParentLease,
        /// Requested initial logical size — `GuiSize { 0, 0 }`
        /// asks the surface for the plugin's preferred size.
        size: GuiSize,
    },
    /// Open the plugin GUI with an explicit attach mode.
    ///
    /// The legacy [`HostCommand::OpenGui`] keeps its L0 plain-docked and
    /// L1 floating mode selection; this additive variant carries the typed
    /// mode a caller negotiated. A nonzero Floating parent is unsupported.
    /// `Floating` requires the child's
    /// `WIRE_CAPABILITY_GUI_FLOATING`, `Docked` requires
    /// `WIRE_CAPABILITY_GUI_DOCKED`; neither mode silently substitutes the
    /// other.
    OpenGuiWithMode {
        /// Target instance.
        handle: PluginHandle,
        /// Requested attach mode.
        mode: wire::OpenGuiMode,
        /// Generation-bound parent-window lease.
        parent: ParentLease,
        /// Requested initial logical size — `GuiSize { 0, 0 }`
        /// asks the surface for the plugin's preferred size.
        size: GuiSize,
    },
    /// Close the plugin GUI.
    ///
    /// On the L1 runner, a returned `PluginFailed` from the close hook
    /// while the native owner is still live retains the surface registration, runner-owned container and
    /// instance lifecycle. The caller may retry close; the error is not
    /// an acknowledgement of teardown. This does not guarantee that
    /// arbitrary plugin-internal state is unchanged. Native-owner loss
    /// is instead [`HostError::WindowLost`]; a post-mint deadline is
    /// [`HostError::CommandTimeout`] and converges the child to failure.
    /// See [`Self::Destroy`] for terminal retirement.
    CloseGui {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Resize the plugin GUI to `size`.
    ///
    /// L1-reachable since wire v6 (`SetGuiSize`, tag 24): an
    /// `OutOfProcess` slot forwards it through the negotiated GUI
    /// mechanism gate — either `GUI_FLOATING` or `GUI_DOCKED`
    /// satisfies the post-open verb family; a child advertising
    /// neither answers the defined `HostError::Unsupported` before
    /// the wire.
    SetGuiSize {
        /// Target instance.
        handle: PluginHandle,
        /// Requested logical size.
        size: GuiSize,
    },
    /// Show (`visible = true`) or hide the plugin GUI.
    ///
    /// L1-reachable since wire v6 (`SetGuiVisibility`, tag 25) —
    /// same negotiated gate as [`HostCommand::SetGuiSize`].
    SetGuiVisibility {
        /// Target instance.
        handle: PluginHandle,
        /// `true` shows the GUI, `false` hides it.
        visible: bool,
    },
    /// Re-parent the plugin GUI under a new generation-bound parent
    /// lease (dock move / re-dock).
    ///
    /// L0-only: no `wire::Command` encoding exists — Issue #115
    /// owns the docked/reparent verb scope — so composite dispatch
    /// answers the defined `HostError::Unsupported` for
    /// `OutOfProcess` slots instead of reaching `to_wire`.
    SetGuiParent {
        /// Target instance.
        handle: PluginHandle,
        /// Redeemed parent lease for the new parent surface.
        parent: ParentLease,
    },
    /// Give (`focused = true`) or remove keyboard focus from the
    /// plugin GUI.
    ///
    /// L1-reachable since wire v6 (`SetGuiFocus`, tag 26) — same
    /// negotiated gate as [`HostCommand::SetGuiSize`].
    SetGuiFocus {
        /// Target instance.
        handle: PluginHandle,
        /// `true` gives the GUI keyboard focus, `false` removes it.
        focused: bool,
    },
    /// Deliver one key event (press or release) to the plugin GUI.
    ///
    /// L1-reachable since wire v6 (`SendGuiKey`, tag 27) — same
    /// negotiated gate as [`HostCommand::SetGuiSize`].
    SendGuiKey {
        /// Target instance.
        handle: PluginHandle,
        /// The key event to deliver.
        event: GuiKeyEvent,
    },
    /// Deliver one pointer event (move, button, double-click, or
    /// wheel) to the plugin GUI (wire v17, rf#1242 Phase 3).
    ///
    /// L1-reachable since wire v17 (`SendGuiPointer`, tag 37) —
    /// same negotiated gate as [`HostCommand::SetGuiSize`]. Pointer
    /// delivery is HWND-message-level: the child runner synthesizes
    /// the platform's pointer messages into the plugin GUI surface's
    /// descendant windows — there is no plugin-API pointer hook, so
    /// the L0 in-process surface answers the defined
    /// `Err(HostError::Unsupported)`.
    SendGuiPointer {
        /// Target instance.
        handle: PluginHandle,
        /// The pointer event to deliver.
        event: GuiPointerEvent,
    },
    /// Direct keyboard focus to a [`GuiFocusTarget`] — the plugin
    /// editor surface itself, a plugin-internal element, or the
    /// session's top-level container (Issue #630).
    ///
    /// L1-reachable since wire v8 (`SetGuiFocusTarget`, tag 29) —
    /// same negotiated gate as [`HostCommand::SetGuiSize`].
    SetGuiFocusTarget {
        /// Target instance.
        handle: PluginHandle,
        /// The focus target.
        target: GuiFocusTarget,
    },
    /// Open (`open = true`) or close a plugin-owned popup of `kind`
    /// (Issue #630).
    ///
    /// L1-reachable since wire v8 (`SetGuiPopup`, tag 30) — same
    /// negotiated gate as [`HostCommand::SetGuiSize`].
    SetGuiPopup {
        /// Target instance.
        handle: PluginHandle,
        /// The popup kind.
        kind: GuiPopupKind,
        /// `true` opens the popup, `false` closes it.
        open: bool,
    },
    /// Query host-instance provenance (rf#1071) — non-RT control only.
    QueryProvenance {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Query the instance registry's last published parameter
    /// snapshot/status (rf#1090). This command never calls the plugin's
    /// enumeration hook; it returns immutable host-owned registry state.
    GetParameterSnapshot {
        /// Target instance.
        handle: PluginHandle,
    },
    /// Explicitly re-enumerate the instance's complete post-attach
    /// parameter table (rf#1090). The host-side control plane calls the
    /// plugin's non-RT enumeration hook, validates the complete table,
    /// publishes it atomically on success, and returns the resulting status.
    /// Failed, partial, or invalid scans publish nothing.
    ReenumerateParameters {
        /// Target instance.
        handle: PluginHandle,
    },
}

/// The reply payload of a successful [`HostCommand`].
///
/// **RT contract:** replies are **non-RT only**.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum HostReply {
    /// The command completed with no payload.
    Ok,
    /// `Scan` result: descriptors in registration order.
    Scanned(Vec<PluginDescriptor>),
    /// `Instantiate` result: the new instance handle.
    Instantiated {
        /// Handle of the created instance.
        handle: PluginHandle,
    },
    /// `SaveState` result: plugin-defined state bytes.
    State {
        /// Serialized state.
        bytes: Vec<u8>,
    },
    /// `BeginStateCapture` result: host-minted agreement context.
    StateCaptureAgreement {
        /// Minted and plugin-acknowledged context.
        context: StateCaptureContext,
    },
    /// `CaptureState` result: bytes plus host-constructed provenance.
    CapturedState {
        /// Capture outcome.
        outcome: StateCaptureOutcome,
    },
    /// `GetParameterSnapshot`/`ReenumerateParameters` result: last
    /// published immutable snapshot/status.
    ParameterSnapshot {
        /// Registry-held parameter enumeration status.
        status: ParameterEnumerationStatus,
    },
    /// `OpenGui` result: token for the opened surface plus the
    /// surface's reported capability bits.
    Opened {
        /// Handle of the opened GUI surface.
        gui: GuiHandle,
        /// GUI capability bits in `EditorCapabilities` field-
        /// declaration order (`dock` = bit 0 … `focus` = bit 9 —
        /// the wire v6 `Opened.capabilities` layout). For an
        /// out-of-process surface this is the child's verbatim
        /// report; an in-process surface reports the bits its
        /// accepted open proved (`dock` | `close`).
        capabilities: u32,
    },
    /// `QueryProvenance` result.
    Provenance {
        /// Host-instance provenance dimensions.
        provenance: Box<PluginProvenance>,
    },
}
