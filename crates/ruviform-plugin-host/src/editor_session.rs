//! Driver-neutral plugin editor session (`PluginEditorSession`).
//!
//! This module is the session half of the native-dock contract (Issue
//! #389): it models the lifecycle of one plugin's native editor as a
//! typed state machine plus the typed host port ([`EditorSessionOps`])
//! an L0/L1 adapter implements. It carries an opaque
//! [`ParentSlotLease`](ruviform_plugin_core::ParentSlotLease) — never an
//! OS handle, never a `ruviform-ui` slot type — so plugin-side and
//! UI-side code never depend on each other. The GUI driver resolves the
//! lease back into a real parent inside its OS adapter; that adapter is
//! the only place a raw OS handle is resolved — the redeem seam mints
//! the generation-bound [`ParentLease`] the plugin's `open_gui`
//! consumes.
//!
//! Current-reality note (audit `f0fccbd03243:docs/discovery/
//! issue-388-389-native-dock-current-state.md`): L1 GUI rides wire
//! v6/v15 — [`L1EditorOps`] drives the GUI verb family through the
//! composite [`crate::PluginHost`] under the child's negotiated
//! mechanism bits (`GUI_FLOATING` bit 0, `GUI_DOCKED` bit 4):
//! `OpenGui` is mode-specific while the post-open verbs accept
//! either bit, and an unadvertised instance gets the defined
//! `Err(EditorOpError::Unsupported)` before any wire traffic.
//! `Docked` is admitted only when the child advertises
//! `GUI_DOCKED` and the GUI adapter supplies its issuer-side lease
//! redeemer. The production Windows artifact runners advertise the
//! verified direct cross-process attach mechanism; unsupported
//! children and platforms still fail closed. `reattach` stays refused
//! outright (Issue #115 owns the docked/reparent scope); the
//! plugin→host request channel keeps
//! its refusal (no wire verbs exist). It never silently degrades
//! to L0. L0 dispatch
//! lives through [`InProcessEditorOps`], which drives the existing
//! [`crate::InProcessHost`] `OpenGui`/`CloseGui` command path; a plugin
//! whose `open_gui` is still the default `Unsupported` surfaces as
//! [`EditorOpError::Unsupported`], never a fake success.
//!
//! **RT contract:** non-RT only — every type and port here is
//! UI-thread only. No call allocates on or blocks an RT path.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use ruviform_plugin_core::wire;
use ruviform_plugin_core::{
    GuiFocusTarget, GuiKeyEvent, GuiPopupKind, GuiRequest, GuiRequestRefusal, GuiRequestSink,
    GuiRequestVerdict, GuiSize, HostError, LifecycleState, ParentLease, ParentSlotLease,
    PluginEditorSessionId, PluginHandle,
};

use crate::command::{HostCommand, HostReply};
use crate::composite::{HostNotification, PluginHost};
use crate::host::InProcessHost;

#[path = "l1/gui.rs"]
pub(crate) mod gui;

/// How a plugin editor is attached to the host presentation.
///
/// `Docked` is the real-Dock target (inside the GPUI main window's dock
/// layout); `Floating` is an explicitly separate floating presentation — a
/// defined fallback that is *not* counted as a Dock PASS. Ownership is
/// adapter-specific: the L1 Floating runner owns an independent top-level
/// in the child process rather than attaching it to the host window.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum AttachMode {
    /// Attached inside the host dock layout (the real-Dock target).
    Docked,
    /// Attached as an explicitly separate floating presentation (explicit
    /// fallback). The adapter owns the actual window topology.
    Floating,
}

/// A plugin editor's logical size (scale-independent units).
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct EditorSize {
    /// Width in logical units.
    pub width: f64,
    /// Height in logical units.
    pub height: f64,
}

/// Whether a capability is advertised as supported or explicitly
/// unsupported.
///
/// `Unsupported` is a defined refusal — an operation requested against
/// it must return an error, never fake a success that could be
/// miscounted as a real Dock PASS. `Default` is `Unsupported` so a
/// capability set starts honest and opts in explicitly.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Support {
    /// The adapter can perform this operation.
    Supported,
    /// Explicitly unsupported — a defined refusal, not a silent no-op.
    #[default]
    Unsupported,
}

impl Support {
    /// `true` when [`Support::Supported`].
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn supported(self) -> bool {
        matches!(self, Self::Supported)
    }
}

/// Capability flags a session adapter (L0/L1) reports.
///
/// An operation against a [`Support::Unsupported`] flag returns
/// [`EditorOpError::Unsupported`] — an explicit refusal, never a fake
/// success.
///
/// A flag is claimed only on evidence: a mechanism fact proven at
/// open (the L1 negotiated gate; the child's `Opened.capabilities`
/// report) or a verb's observed acceptance — per-plugin support can
/// be proven neither before open nor before the verb runs. The
/// wire-v8 editor verbs ([`GuiFocusTarget`]/[`GuiPopupKind`],
/// Issue #630) claim nothing new: `popup`/`input`/`focus` keep their
/// existing meanings and stay unclaimed until open/verb evidence.
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorCapabilities {
    /// Can attach the editor docked inside the host layout.
    pub dock: Support,
    /// Can attach the editor as a floating host-owned window.
    pub float: Support,
    /// Can negotiate a resize with the plugin.
    pub resize: Support,
    /// Can hide/show the editor (tab switching).
    pub hide_show: Support,
    /// Can re-parent the editor to another slot/window.
    pub reparent: Support,
    /// Supports IME inside the editor.
    pub ime: Support,
    /// Supports the plugin's own popup/menu windows.
    pub popup: Support,
    /// Can close/destroy the editor.
    pub close: Support,
    /// Can deliver key events (press/release) to the editor.
    pub input: Support,
    /// Can give/remove keyboard focus on the editor.
    pub focus: Support,
}

/// Why a session fell into [`EditorSessionState::Failed`] or emitted a
/// terminal [`EditorSessionEvent::Terminated`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum SessionFailCause {
    /// The owner abandoned an operation and the editor was retired.
    Cancelled,
    /// The adapter/plugin explicitly does not support the operation.
    Unsupported,
    /// The parent lease was rejected (stale, revoked, or unknown).
    LeaseInvalid,
    /// A request deadline elapsed.
    Timeout,
    /// The host/instance/process is gone (crash, destroy, child exit).
    HostLost,
    /// The graphics device/driver was lost (device removed, driver
    /// reset, compositor failure) — the editor's pixels may be gone
    /// while the DSP instance survives.
    GraphicsLost,
    /// The parent window/slot vanished under the session.
    WindowLost,
    /// A plugin hook declined.
    PluginFailed,
    /// An (L1) transport/IPC failure.
    Transport,
    /// Internal invariant failure.
    Internal,
}

/// Lifecycle state of one [`PluginEditorSession`].
///
/// `{request}` carries the in-flight request id so a completion can be
/// matched and stale callbacks rejected.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EditorSessionState {
    /// No editor — the initial and terminal state.
    Closed,
    /// An open/attach request is in flight.
    Creating {
        /// The in-flight request id.
        request: u64,
    },
    /// The editor is attached and visible.
    Attached {
        /// The active attach mode.
        mode: AttachMode,
    },
    /// The editor is attached but hidden (tab inactive).
    Hidden {
        /// The active attach mode.
        mode: AttachMode,
    },
    /// A detach (pre re-parent/move) request is in flight.
    Detaching {
        /// The in-flight request id.
        request: u64,
    },
    /// A close request is in flight.
    Closing {
        /// The in-flight request id.
        request: u64,
    },
    /// The session failed — recoverable via `recover` or closable.
    Failed {
        /// Why it failed.
        cause: SessionFailCause,
    },
    /// A recovery (re-open after failure) is in flight.
    Recovering {
        /// The in-flight request id.
        request: u64,
    },
}

/// Events emitted by [`PluginEditorSession`].
///
/// `Terminated` is the single terminal event — it fires exactly once
/// when a live session converges to `Closed` on instance destroy, host
/// crash, window loss or child exit. `Closed` is the normal end of a
/// graceful close.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EditorSessionEvent {
    /// The editor attached and is visible.
    Attached {
        /// The attach mode.
        mode: AttachMode,
    },
    /// The editor was hidden.
    Hidden,
    /// The editor was shown.
    Shown {
        /// The attach mode.
        mode: AttachMode,
    },
    /// The editor detached (pre re-parent/move).
    Detached,
    /// The editor re-attached under a new parent.
    Reattached {
        /// The attach mode.
        mode: AttachMode,
    },
    /// The session recovered from `Failed` back to `Attached`.
    Recovered {
        /// The attach mode.
        mode: AttachMode,
    },
    /// The editor attached via an explicit degrade to `mode` — the
    /// requested mode was refused and the session fell back (e.g. a
    /// floating window). A degrade is *not* a requested-mode attach
    /// and never counts as a Native Dock PASS; it is emitted instead
    /// of `Attached`/`Recovered`/`Reattached`.
    Degraded {
        /// The mode the session degraded to.
        mode: AttachMode,
    },
    /// The session failed.
    Failed {
        /// Why it failed.
        cause: SessionFailCause,
    },
    /// The editor closed gracefully — normal terminal event.
    Closed,
    /// A live session was lost (instance destroy, host crash, child
    /// exit, window/slot loss). Emitted exactly once when the UI driver
    /// observes the terminal condition; the session then is `Closed`.
    /// Ordinary L1 convenience methods attach an instance-lifecycle
    /// observer, checked by `tick` and `drain_events`. This does not
    /// consume or guarantee a separate child-exit notification.
    /// A bare asynchronous driver must deliver its own loss observations
    /// through `notify_terminated`.
    Terminated {
        /// Why it terminated.
        cause: SessionFailCause,
    },
}

/// Errors returned by the [`EditorSessionOps`] adapter layer.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EditorOpError {
    /// The adapter/plugin does not support this operation — the
    /// defined refusal for the current L1 path and for unimplemented
    /// `open_gui`.
    Unsupported,
    /// The parent lease was rejected (stale/revoked/unknown).
    LeaseRejected,
    /// The operation deadline elapsed.
    Timeout,
    /// The host/instance is gone.
    HostLost,
    /// The graphics device/driver was lost.
    GraphicsLost,
    /// The native parent window or editor container was lost.
    WindowLost,
    /// A plugin hook declined.
    Plugin,
    /// The session/editor is already closed.
    Closed,
    /// The operation is illegal for the current adapter state.
    InvalidState,
    /// Transport/IPC failure.
    Io,
    /// A caller-supplied value fell outside its defined domain.
    InvalidValue,
    /// An internal invariant or unmapped host error.
    Internal,
}

/// Errors returned by [`PluginEditorSession`]/[`PluginEditorSessions`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EditorSessionError {
    /// The transition is illegal from the current state (double-open,
    /// double-close, op on a closed session).
    InvalidState,
    /// A completion's request id does not match the in-flight request —
    /// a stale async callback is ignored, never converges wrongly.
    StaleRequest,
    /// The instance already has a live (non-`Closed`) session.
    SessionBusy,
    /// The session id names no live session.
    UnknownSession,
    /// A caller-supplied value fell outside its defined domain (e.g. a
    /// non-finite or negative size).
    InvalidValue,
    /// The adapter layer declined the operation; the session maps it
    /// into its state/event vocabulary.
    Ops(EditorOpError),
}

impl fmt::Display for EditorOpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Unsupported => "operation unsupported by adapter",
            Self::LeaseRejected => "parent lease rejected",
            Self::Timeout => "operation deadline elapsed",
            Self::HostLost => "host or instance is gone",
            Self::GraphicsLost => "graphics device or driver lost",
            Self::WindowLost => "native editor parent window or container was lost",
            Self::Plugin => "plugin hook declined",
            Self::Closed => "editor session is closed",
            Self::InvalidState => "operation illegal for adapter state",
            Self::Io => "transport or IPC failure",
            Self::InvalidValue => "caller-supplied value outside its domain",
            Self::Internal => "internal invariant or unmapped host error",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for EditorOpError {}

impl fmt::Display for EditorSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidState => f.write_str("transition illegal from current session state"),
            Self::StaleRequest => f.write_str("stale request id on completion"),
            Self::SessionBusy => f.write_str("instance already has a live editor session"),
            Self::UnknownSession => f.write_str("unknown editor session id"),
            Self::InvalidValue => f.write_str("caller-supplied value outside its domain"),
            Self::Ops(error) => write!(f, "editor adapter declined: {error}"),
        }
    }
}

impl std::error::Error for EditorSessionError {}

/// Monotonic clock port for editor-session request deadlines.
///
/// Values are only meaningful as differences — the epoch is the
/// implementation's own. This is a UI-thread (non-RT) port: deadline
/// evaluation happens when the driver calls
/// [`PluginEditorSession::tick`] or [`PluginEditorSessions::tick_all`],
/// never from an RT path.
///
/// **RT contract:** non-RT only — UI-thread only.
pub trait SessionClock {
    /// Current monotonic time in the clock's own domain.
    fn now(&self) -> Duration;
}

/// Default request deadline for in-flight editor-session requests.
///
/// Armed on every session unless
/// [`PluginEditorSession::set_deadline_policy`] replaces or clears it.
/// Enforcement still requires the driver to call
/// [`PluginEditorSession::tick`] / [`PluginEditorSessions::tick_all`] —
/// a session whose driver never ticks leaves requests unmonitored
/// (the pre-hardening behavior).
///
/// **RT contract:** non-RT only — UI-thread only.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// `SessionClock` over `std::time::Instant` — monotonic elapsed time
/// since construction.
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Debug)]
pub struct MonotonicSessionClock {
    start: Instant,
}

impl MonotonicSessionClock {
    /// Creates a clock reading `Duration::ZERO` at construction.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
        }
    }
}

impl Default for MonotonicSessionClock {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionClock for MonotonicSessionClock {
    fn now(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Bounded-timeout policy for in-flight editor-session requests.
///
/// Installed via [`PluginEditorSession::set_deadline_policy`]; while
/// installed, every request minted by `begin_*`/`complete_detach`
/// records an absolute deadline (`clock.now() + timeout`) that
/// [`PluginEditorSession::tick`] evaluates. A `timeout` of
/// [`Duration::ZERO`] expires the request on the next tick — a valid
/// fail-fast policy.
///
/// **RT contract:** non-RT only — UI-thread only.
pub struct SessionDeadlinePolicy {
    /// Maximum time an in-flight request may remain incomplete.
    pub timeout: Duration,
    /// Monotonic clock the deadline is evaluated against.
    pub clock: Box<dyn SessionClock>,
}

impl fmt::Debug for SessionDeadlinePolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionDeadlinePolicy")
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// How an open request concluded — a clean attach or an explicit
/// degrade to a fallback mode.
///
/// **RT contract:** non-RT only — UI-thread only.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum OpenOutcome {
    /// Attached in the requested mode — a clean attach.
    Attached(EditorCapabilities),
    /// The requested mode was refused ([`EditorOpError::Unsupported`])
    /// and the session explicitly degraded to `mode`. This is *not* a
    /// requested-mode attach and never counts as a Native Dock PASS —
    /// the session emits [`EditorSessionEvent::Degraded`] instead of
    /// `Attached`/`Recovered`.
    Degraded {
        /// The mode the session degraded to.
        mode: AttachMode,
        /// Capabilities reported by the fallback attach.
        capabilities: EditorCapabilities,
    },
}

/// Maps an adapter [`EditorOpError`] to the session-level
/// [`SessionFailCause`].
fn fail_cause(error: EditorOpError) -> SessionFailCause {
    match error {
        EditorOpError::Unsupported => SessionFailCause::Unsupported,
        EditorOpError::LeaseRejected => SessionFailCause::LeaseInvalid,
        EditorOpError::Timeout => SessionFailCause::Timeout,
        EditorOpError::HostLost => SessionFailCause::HostLost,
        EditorOpError::GraphicsLost => SessionFailCause::GraphicsLost,
        EditorOpError::WindowLost => SessionFailCause::WindowLost,
        EditorOpError::Plugin => SessionFailCause::PluginFailed,
        EditorOpError::Io => SessionFailCause::Transport,
        EditorOpError::Closed
        | EditorOpError::InvalidState
        | EditorOpError::InvalidValue
        | EditorOpError::Internal => SessionFailCause::Internal,
    }
}

/// The typed host port an L0/L1 adapter implements for editor sessions.
///
/// Each op takes the session id (for adapter bookkeeping) and returns a
/// [`Result`] — `Err` maps into the session's failure vocabulary. The
/// port never names an OS handle; the `lease` is the opaque
/// [`ParentSlotLease`] the adapter redeems internally.
///
/// **RT contract:** non-RT only — UI-thread only.
pub trait EditorSessionOps {
    /// Internal optional observation seam. On the non-RT UI path the
    /// standard L1 ops provide a reader of the exact instance's terminal
    /// lifecycle snapshot, independent of the host notification queue.
    /// Other adapters keep the explicit driver-notification contract.
    #[doc(hidden)]
    fn instance_lifecycle_reader(
        &self,
        _instance: PluginHandle,
    ) -> Option<Box<dyn Fn() -> LifecycleState>> {
        None
    }

    /// Reports what this adapter can do for `session`.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] on a bad session or backend failure.
    fn capabilities(
        &self,
        session: PluginEditorSessionId,
    ) -> Result<EditorCapabilities, EditorOpError>;

    /// Opens the editor under `lease` at `size` in `mode`, returning
    /// the resulting capabilities.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — e.g. `LeaseRejected`, `Unsupported`
    /// (unimplemented `open_gui` or the L1 path), `Timeout`, `HostLost`.
    fn open(
        &mut self,
        session: PluginEditorSessionId,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorOpError>;

    /// Closes the editor.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] on failure.
    fn close(&mut self, session: PluginEditorSessionId) -> Result<(), EditorOpError>;

    /// Requests a resize to `size`.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — a plugin that refuses a size returns
    /// `Unsupported`/`Plugin` (a defined rejection, not a crash).
    fn set_size(
        &mut self,
        session: PluginEditorSessionId,
        size: EditorSize,
    ) -> Result<(), EditorOpError>;

    /// Shows (`visible = true`) or hides the editor.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] on failure.
    fn set_visibility(
        &mut self,
        session: PluginEditorSessionId,
        visible: bool,
    ) -> Result<(), EditorOpError>;

    /// Re-parents the editor under a new `lease` (dock move / float /
    /// re-dock).
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — `LeaseRejected` if the new lease is
    /// invalid, `Unsupported` if the adapter cannot re-parent.
    fn reattach(
        &mut self,
        session: PluginEditorSessionId,
        lease: &ParentSlotLease,
    ) -> Result<(), EditorOpError>;

    /// Gives (`focused = true`) or removes keyboard focus on the
    /// editor.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — `Unsupported` when the adapter or
    /// plugin has no focus surface (a defined rejection, not a crash).
    fn set_focus(
        &mut self,
        session: PluginEditorSessionId,
        focused: bool,
    ) -> Result<(), EditorOpError>;

    /// Delivers one key event (press or release) to the editor.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — `Unsupported` when the adapter or
    /// plugin takes no key input, `InvalidValue` when the event cannot
    /// be represented in the adapter's key vocabulary.
    fn send_key(
        &mut self,
        session: PluginEditorSessionId,
        event: GuiKeyEvent,
    ) -> Result<(), EditorOpError>;

    /// Directs keyboard focus to `target` — the editor surface
    /// itself, a plugin-internal element, or the session's
    /// top-level container (Issue #630). [`GuiFocusTarget::Editor`]
    /// is the `set_focus(true)` reach; `HostWindow` hands focus
    /// back to the session's container — the ops layer only
    /// carries the target verbatim; realising it is the
    /// adapter/runner's job.
    ///
    /// The default answers `Err(EditorOpError::Unsupported)`: an
    /// adapter without the verb refuses by definition rather than
    /// faking a focus move — the same additive shape
    /// `drain_gui_requests` uses.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — `Unsupported` when the adapter
    /// or plugin has no focus-target surface (a defined
    /// rejection, not a crash).
    fn set_focus_target(
        &mut self,
        _session: PluginEditorSessionId,
        _target: GuiFocusTarget,
    ) -> Result<(), EditorOpError> {
        Err(EditorOpError::Unsupported)
    }

    /// Opens (`open = true`) or closes a plugin-owned popup of
    /// `kind` (Issue #630).
    ///
    /// The default answers `Err(EditorOpError::Unsupported)`:
    /// an adapter without the verb refuses by definition — no
    /// popup is reported open that was never realised.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] — `Unsupported` when the adapter
    /// or plugin owns no popup surface of `kind` (a defined
    /// rejection, not a crash).
    fn set_popup(
        &mut self,
        _session: PluginEditorSessionId,
        _kind: GuiPopupKind,
        _open: bool,
    ) -> Result<(), EditorOpError> {
        Err(EditorOpError::Unsupported)
    }

    /// Drains the instance's queued plugin→host GUI requests into
    /// `out` — the pull side of the request channel (Issue #873) for
    /// async-ack formats that enqueue instead of calling a
    /// synchronous sink (CLAP `[thread-safe]` `request_*` verbs).
    ///
    /// The default drains nothing and reports `Ok`: an adapter
    /// without a queued request path produces none.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] on a backend failure (e.g. `HostLost`
    /// — [`InProcessEditorOps`]) or `Unsupported` when the route does
    /// not exist at all ([`L1EditorOps`]).
    fn drain_gui_requests(
        &mut self,
        _session: PluginEditorSessionId,
        _out: &mut Vec<GuiRequest>,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }

    /// Routes one pending plugin→host GUI request to adjudication —
    /// the queued-channel counterpart of the synchronous request
    /// sink. An [`GuiRequestVerdict::Accepted`] verdict means the
    /// container-side effect is confirmed; the caller composes the
    /// plugin-side reply through the ordinary session verbs
    /// (`set_size`/`set_visibility`).
    ///
    /// The default answers `Ok(Refused{Unrouted})`: an adapter
    /// without a configured route never claims one.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] when the adjudication machinery
    /// itself fails (e.g. `Unsupported` on [`L1EditorOps`]) — arbiter
    /// verdicts travel as `Ok`, including refusals.
    fn adjudicate_gui_request(
        &mut self,
        _session: PluginEditorSessionId,
        request: GuiRequest,
    ) -> Result<GuiRequestVerdict, EditorOpError> {
        let _ = request;
        Ok(GuiRequestVerdict::Refused {
            reason: GuiRequestRefusal::Unrouted,
        })
    }

    /// Drains the instance's queued plugin→host requests and
    /// adjudicates each, appending `(request, verdict)` pairs to
    /// `out` in drain order — the full queued-channel delivery loop.
    ///
    /// # Errors
    /// Returns [`EditorOpError`] on a drain or adjudication-machinery
    /// failure; requests after the failed one stay in `out`-less
    /// limbo only when the drain already returned them — see
    /// [`EditorSessionOps::drain_gui_requests`].
    fn dispatch_gui_requests(
        &mut self,
        session: PluginEditorSessionId,
        out: &mut Vec<(GuiRequest, GuiRequestVerdict)>,
    ) -> Result<(), EditorOpError> {
        let mut pending = Vec::new();
        self.drain_gui_requests(session, &mut pending)?;
        for request in pending {
            let verdict = self.adjudicate_gui_request(session, request)?;
            out.push((request, verdict));
        }
        Ok(())
    }
}

/// Which terminal event an in-flight `Creating`/`Recovering` attach
/// emits on success — the session's pending-attach marker. The
/// variants are mutually exclusive by construction: a `Creating`
/// reached via `complete_detach` re-attaches, while
/// `open_or_degrade`/`begin_degrade` mark an explicit degrade.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum PendingAttach {
    /// Plain attach — `Attached`/`Recovered`.
    #[default]
    None,
    /// `Creating` reached via `complete_detach` — `Reattached`.
    Reattach,
    /// Explicit degrade — `Degraded`, never a requested-mode attach.
    Degrade,
}

/// One plugin editor session: a pure state machine over
/// [`EditorSessionOps`].
///
/// Owns its [`PluginEditorSessionId`], the instance
/// [`PluginHandle`] it belongs to, the in-flight request counter and a
/// drained event queue. Transitions happen through the synchronous
/// convenience methods (`open`/`close`/`set_size`/`set_visibility`/
/// `reattach`/`recover`), which mint a request, call the ops and
/// complete atomically, and through the `begin_*`/`complete_*` pair plus
/// the `notify_*` pushes an asynchronous driver uses — every completion
/// is matched by request id so a stale callback is rejected, never
/// converges to the wrong state.
///
/// **Terminal-event-once:** `notify_terminated` emits
/// [`EditorSessionEvent::Terminated`] exactly once and lands the session
/// in `Closed`; repeated notifies and late callbacks are ignored.
/// Standard L1 synchronous operations automatically bind the non-consuming
/// instance lifecycle reader. Existing UI timer ticks, event drains, and
/// later synchronous verbs reconcile a failed/destroyed instance without
/// a separate host notification pump. There is no background mutation or
/// timer on the UI state machine. Bare asynchronous begin/complete drivers
/// with no bound reader still supply their own termination notifications.
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Debug)]
pub struct PluginEditorSession {
    id: PluginEditorSessionId,
    instance: PluginHandle,
    state: EditorSessionState,
    /// Last minted request id (monotonic per session).
    request: u64,
    /// The mode an in-flight `Creating`/`Recovering` should land in.
    pending_mode: AttachMode,
    /// The terminal event an in-flight `Creating`/`Recovering` attach
    /// emits on success — [`PendingAttach::Reattach`] for a
    /// detach-for-reattach `Creating`, [`PendingAttach::Degrade`] for
    /// an explicit degrade (`open_or_degrade`/`begin_degrade`).
    pending_attach: PendingAttach,
    /// Whether an adapter-side editor may still exist: set by a
    /// successful attach, cleared on conclusion. A refused fresh open
    /// never produced an editor, so its `Failed` session closes without
    /// an adapter `close` — otherwise the session pins its instance.
    editor_live: bool,
    /// Whether the session reached `Closed` by an actual lifecycle
    /// path (graceful close or termination) — distinct from a session
    /// that was merely *born* `Closed` and has not opened yet. Only a
    /// concluded session frees its instance binding.
    concluded: bool,
    /// A termination (rather than a graceful close) frees the registry's
    /// binding even when this session observed it before the registry did.
    terminated: bool,
    /// Wall-clock deadline policy for in-flight requests — `None`
    /// leaves requests unbounded (the pre-hardening behavior).
    deadline_policy: Option<SessionDeadlinePolicy>,
    /// Absolute deadline of the current in-flight request in the
    /// policy clock's domain — meaningful only while
    /// `in_flight()`; re-armed by every `next_request`.
    deadline_at: Option<Duration>,
    events: Vec<EditorSessionEvent>,
    /// An observation of the exact host mint, not of the notification
    /// receiver or a reusable slot. Does not retain the child itself.
    instance_lifecycle: Option<InstanceLifecycleReader>,
}

struct InstanceLifecycleReader(Box<dyn Fn() -> LifecycleState>);

impl fmt::Debug for InstanceLifecycleReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceLifecycleReader")
            .finish_non_exhaustive()
    }
}

impl PluginEditorSession {
    /// Creates a `Closed` session bound to `id`/`instance`.
    ///
    /// `#[doc(hidden)]` public because minting is a registry-internal
    /// operation — sessions are created through
    /// [`PluginEditorSessions::begin_session`].
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[doc(hidden)]
    #[must_use]
    pub fn new(id: PluginEditorSessionId, instance: PluginHandle) -> Self {
        Self {
            id,
            instance,
            state: EditorSessionState::Closed,
            request: 0,
            pending_mode: AttachMode::Docked,
            pending_attach: PendingAttach::None,
            editor_live: false,
            concluded: false,
            terminated: false,
            deadline_policy: Some(SessionDeadlinePolicy {
                timeout: DEFAULT_REQUEST_TIMEOUT,
                clock: Box::new(MonotonicSessionClock::new()),
            }),
            deadline_at: None,
            events: Vec::new(),
            instance_lifecycle: None,
        }
    }

    /// The session id.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn id(&self) -> PluginEditorSessionId {
        self.id
    }

    /// The instance this session belongs to.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn instance(&self) -> PluginHandle {
        self.instance
    }

    /// The last state reconciled by the UI driver. The ordinary non-RT
    /// mutable observations (`tick`, `drain_events`, synchronous verbs)
    /// also check the automatically bound L1 lifecycle reader.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn state(&self) -> EditorSessionState {
        self.state
    }

    /// Whether the session converged to `Closed` through a real
    /// lifecycle path (graceful close or termination) — as opposed to
    /// still being a never-opened session. A concluded session frees
    /// its instance binding; a born-`Closed` one does not.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn concluded(&self) -> bool {
        self.concluded
    }

    /// Drains pending events, first reconciling any bound L1 instance
    /// loss. A consumer that polls events does not need a second manual
    /// host notification pump for the session to terminate.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn drain_events(&mut self) -> Vec<EditorSessionEvent> {
        self.observe_instance_lifecycle();
        std::mem::take(&mut self.events)
    }

    fn observe_instance_lifecycle(&mut self) -> bool {
        let lost = !self.concluded
            && self.instance_lifecycle.as_ref().is_some_and(|reader| {
                matches!(
                    (reader.0)(),
                    LifecycleState::Failed | LifecycleState::Destroyed
                )
            });
        if lost {
            self.notify_terminated(SessionFailCause::HostLost);
        }
        lost
    }

    fn before_ops<O: EditorSessionOps>(&mut self, ops: &O) -> Result<(), EditorSessionError> {
        if self.instance_lifecycle.is_none() && !self.concluded {
            self.instance_lifecycle = ops
                .instance_lifecycle_reader(self.instance)
                .map(InstanceLifecycleReader);
        }
        if self.observe_instance_lifecycle() {
            return Err(EditorSessionError::Ops(EditorOpError::HostLost));
        }
        Ok(())
    }

    fn next_request(&mut self) -> u64 {
        self.request = self.request.wrapping_add(1);
        // Every caller enters an in-flight state right after — arm
        // unconditionally (the pre-request state may not be
        // in-flight yet, e.g. `Closed → Creating`).
        self.deadline_at = self
            .deadline_policy
            .as_ref()
            .map(|policy| policy.clock.now().saturating_add(policy.timeout));
        self.request
    }

    /// Whether a request is in flight — the states a deadline covers.
    fn in_flight(&self) -> bool {
        matches!(
            self.state,
            EditorSessionState::Creating { .. }
                | EditorSessionState::Detaching { .. }
                | EditorSessionState::Closing { .. }
                | EditorSessionState::Recovering { .. }
        )
    }

    /// (Re)arms `deadline_at` for the current in-flight request from
    /// the installed policy — `None` clears it when no policy is
    /// installed or no request is in flight.
    fn arm_deadline(&mut self) {
        self.deadline_at = if self.in_flight() {
            self.deadline_policy
                .as_ref()
                .map(|policy| policy.clock.now().saturating_add(policy.timeout))
        } else {
            None
        };
    }

    fn push(&mut self, event: EditorSessionEvent) {
        self.events.push(event);
    }

    fn mark_failed(&mut self, cause: SessionFailCause) {
        self.pending_attach = PendingAttach::None;
        self.state = EditorSessionState::Failed { cause };
        self.push(EditorSessionEvent::Failed { cause });
    }

    // ---- request-initiating (low-level async API) ----

    /// `Closed → Creating{request}`; returns the minted request id.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Closed` (double-open
    /// / re-open of a live session is refused).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_open(&mut self, mode: AttachMode) -> Result<u64, EditorSessionError> {
        // A `concluded` session is `Closed` but dead — its lifecycle
        // already converged; reopening it would let the registry retire
        // a *live* session (two editors per instance).
        if self.concluded || !matches!(self.state, EditorSessionState::Closed) {
            return Err(EditorSessionError::InvalidState);
        }
        self.pending_mode = mode;
        let request = self.next_request();
        self.state = EditorSessionState::Creating { request };
        Ok(request)
    }

    /// `{Attached|Hidden} → Detaching{request}`; returns the request id.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_detach(&mut self) -> Result<u64, EditorSessionError> {
        match self.state {
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. } => {}
            _ => return Err(EditorSessionError::InvalidState),
        }
        let request = self.next_request();
        self.state = EditorSessionState::Detaching { request };
        Ok(request)
    }

    /// `{Attached|Hidden|Detaching|Failed} → Closing{request}`.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] on `Closed`/`Closing`/
    /// `Creating`/`Recovering` (double-close / close of a never-opened
    /// or mid-create session is refused at this level — a pending
    /// create/recover is abandoned either by completing it with an
    /// `Err` or by `notify_terminated`).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_close(&mut self) -> Result<u64, EditorSessionError> {
        match self.state {
            EditorSessionState::Attached { .. }
            | EditorSessionState::Hidden { .. }
            | EditorSessionState::Detaching { .. }
            | EditorSessionState::Failed { .. } => {}
            _ => return Err(EditorSessionError::InvalidState),
        }
        let request = self.next_request();
        self.state = EditorSessionState::Closing { request };
        Ok(request)
    }

    /// `Failed → Recovering{request}`; returns the request id.
    ///
    /// This low-level request does not invoke adapter verbs. An asynchronous
    /// driver must resolve any previous live editor before dispatching open.
    /// For synchronous drivers use [`Self::recover`].
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Failed`.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_recover(&mut self, mode: AttachMode) -> Result<u64, EditorSessionError> {
        if !matches!(self.state, EditorSessionState::Failed { .. }) {
            return Err(EditorSessionError::InvalidState);
        }
        self.pending_mode = mode;
        let request = self.next_request();
        self.state = EditorSessionState::Recovering { request };
        Ok(request)
    }

    /// `Failed → Recovering{request}` marked as an explicit degrade
    /// to `mode`; returns the request id.
    ///
    /// Same transition as [`Self::begin_recover`], but a successful
    /// [`Self::complete_attach`] lands `Attached{mode}` emitting
    /// [`EditorSessionEvent::Degraded`] instead of `Recovered` — the
    /// async counterpart of [`Self::open_or_degrade`] for drivers
    /// that drive `ops.open` themselves. Use when the preferred mode
    /// was refused and the session falls back (e.g. Docked →
    /// Floating); a degrade is never a Native Dock PASS.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Failed`.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_degrade(&mut self, mode: AttachMode) -> Result<u64, EditorSessionError> {
        let request = self.begin_recover(mode)?;
        self.pending_attach = PendingAttach::Degrade;
        Ok(request)
    }

    /// Completes an in-flight `Creating`/`Recovering` attach request.
    ///
    /// `Ok` lands the session `Attached{pending_mode}` (emitting
    /// `Attached` or `Recovered`); `Err` lands it `Failed`. The `request`
    /// must match the in-flight id.
    ///
    /// # Errors
    /// [`EditorSessionError::StaleRequest`] on a mismatched/missing
    /// in-flight request — the callback is ignored, state unchanged.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn complete_attach(
        &mut self,
        request: u64,
        result: Result<(), EditorOpError>,
    ) -> Result<(), EditorSessionError> {
        let mode = self.pending_mode;
        match (self.state, result) {
            (
                EditorSessionState::Creating { request: r }
                | EditorSessionState::Recovering { request: r },
                _,
            ) if r != request => Err(EditorSessionError::StaleRequest),
            (EditorSessionState::Creating { .. }, Ok(())) => {
                self.state = EditorSessionState::Attached { mode };
                self.editor_live = true;
                match self.pending_attach {
                    // An explicit degrade emits `Degraded` — never a
                    // requested-mode `Attached`.
                    PendingAttach::Degrade => {
                        self.pending_attach = PendingAttach::None;
                        self.push(EditorSessionEvent::Degraded { mode });
                    }
                    // A `Creating` reached through `complete_detach`
                    // is a re-attach — same event vocabulary as the
                    // sync path.
                    PendingAttach::Reattach => {
                        self.pending_attach = PendingAttach::None;
                        self.push(EditorSessionEvent::Reattached { mode });
                    }
                    PendingAttach::None => {
                        self.push(EditorSessionEvent::Attached { mode });
                    }
                }
                Ok(())
            }
            (EditorSessionState::Recovering { .. }, Ok(())) => {
                self.state = EditorSessionState::Attached { mode };
                self.editor_live = true;
                let degraded = self.pending_attach == PendingAttach::Degrade;
                self.pending_attach = PendingAttach::None;
                if degraded {
                    self.push(EditorSessionEvent::Degraded { mode });
                } else {
                    self.push(EditorSessionEvent::Recovered { mode });
                }
                Ok(())
            }
            (
                EditorSessionState::Creating { .. } | EditorSessionState::Recovering { .. },
                Err(error),
            ) => {
                self.mark_failed(fail_cause(error));
                Err(EditorSessionError::Ops(error))
            }
            _ => Err(EditorSessionError::StaleRequest),
        }
    }

    /// Completes an in-flight `Closing` request → `Closed`.
    ///
    /// # Errors
    /// [`EditorSessionError::StaleRequest`] on a mismatched request.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn complete_close(&mut self, request: u64) -> Result<(), EditorSessionError> {
        match self.state {
            EditorSessionState::Closing { request: r } if r == request => {
                self.state = EditorSessionState::Closed;
                self.editor_live = false;
                self.concluded = true;
                self.push(EditorSessionEvent::Closed);
                Ok(())
            }
            _ => Err(EditorSessionError::StaleRequest),
        }
    }

    /// Completes an in-flight `Detaching` request.
    ///
    /// `Ok` re-enters `Creating` with a fresh request (awaiting a
    /// re-attach `complete_attach`); `Err` lands `Failed`. Emits
    /// `Detached` on success.
    ///
    /// # Errors
    /// [`EditorSessionError::StaleRequest`] on a mismatched request.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn complete_detach(
        &mut self,
        request: u64,
        result: Result<(), EditorOpError>,
    ) -> Result<u64, EditorSessionError> {
        match (self.state, result) {
            (EditorSessionState::Detaching { request: r }, _) if r != request => {
                Err(EditorSessionError::StaleRequest)
            }
            (EditorSessionState::Detaching { .. }, Ok(())) => {
                self.push(EditorSessionEvent::Detached);
                self.pending_attach = PendingAttach::Reattach;
                let request = self.next_request();
                self.state = EditorSessionState::Creating { request };
                Ok(request)
            }
            (EditorSessionState::Detaching { .. }, Err(EditorOpError::WindowLost)) => {
                self.notify_terminated(SessionFailCause::WindowLost);
                Err(EditorSessionError::Ops(EditorOpError::WindowLost))
            }
            (EditorSessionState::Detaching { .. }, Err(error)) => {
                self.mark_failed(fail_cause(error));
                Err(EditorSessionError::Ops(error))
            }
            _ => Err(EditorSessionError::StaleRequest),
        }
    }

    // ---- driver/lifecycle notifications ----

    /// Converges a live session to `Closed`, emitting the single
    /// terminal [`EditorSessionEvent::Terminated`].
    ///
    /// Used on instance destroy, host crash, child exit and window/slot
    /// loss. Fires `Terminated` exactly once — a second notify or any
    /// late callback on an already-`Closed` session is ignored.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn notify_terminated(&mut self, cause: SessionFailCause) {
        self.instance_lifecycle = None;
        if self.concluded {
            return;
        }
        self.terminated = true;
        if matches!(self.state, EditorSessionState::Closed) {
            // Nothing live to terminate — a never-opened or already
            // converged session is poisoned so it can never be opened.
            self.concluded = true;
            return;
        }
        self.concluded = true;
        self.editor_live = false;
        self.state = EditorSessionState::Closed;
        self.push(EditorSessionEvent::Terminated { cause });
    }

    // ---- deadline monitoring (non-RT, driver-driven) ----

    /// Installs (or replaces) the wall-clock deadline policy for
    /// in-flight requests; `None` disarms — requests then stay in
    /// flight until their driver completes them.
    ///
    /// While a policy is installed, every request minted by
    /// `begin_*`/`complete_detach` records an absolute deadline in
    /// the policy clock's domain; [`Self::tick`] expires overdue
    /// requests as [`EditorOpError::Timeout`] → `Failed{Timeout}`.
    /// Re-installing while a request is in flight re-arms its
    /// deadline against the new clock/timeout.
    ///
    /// # Errors — none (infallible).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_deadline_policy(&mut self, policy: Option<SessionDeadlinePolicy>) {
        self.deadline_policy = policy;
        self.arm_deadline();
    }

    /// The armed deadline of the current in-flight request, in the
    /// policy clock's domain — `None` when no policy is installed or
    /// no request is in flight. A driver uses this to schedule its
    /// next [`Self::tick`].
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn request_deadline(&self) -> Option<Duration> {
        if self.in_flight() {
            self.deadline_at
        } else {
            None
        }
    }

    /// Evaluates the deadline policy once: an in-flight request past
    /// its deadline completes as [`EditorOpError::Timeout`] — the
    /// session lands `Failed{Timeout}` and emits `Failed{Timeout}`.
    /// Returns `true` when a request timed out.
    ///
    /// Call periodically from the GUI timer; a request that is never
    /// ticked stays in flight (monitoring is the driver's job). A
    /// bound L1 loss is reconciled first, with its terminal event rather
    /// than a timeout. A late `complete_*` after convergence is
    /// `StaleRequest`, so terminal events never duplicate.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn tick(&mut self) -> bool {
        if self.observe_instance_lifecycle() {
            return false;
        }
        let expired = self.deadline_policy.as_ref().is_some_and(|policy| {
            self.in_flight()
                && self
                    .deadline_at
                    .is_some_and(|deadline| policy.clock.now() >= deadline)
        });
        if !expired {
            return false;
        }
        match self.state {
            EditorSessionState::Creating { request }
            | EditorSessionState::Recovering { request } => {
                // `complete_attach` maps `Timeout` → `Failed{Timeout}`.
                let _ = self.complete_attach(request, Err(EditorOpError::Timeout));
            }
            EditorSessionState::Detaching { request } => {
                // `complete_detach` maps `Timeout` → `Failed{Timeout}`.
                let _ = self.complete_detach(request, Err(EditorOpError::Timeout));
            }
            EditorSessionState::Closing { .. } => {
                // `complete_close` carries no error channel — a
                // timed-out close fails the session instead;
                // `editor_live` stays set because the adapter may
                // still have closed it, so a later `close` can
                // converge via the adapter path.
                self.mark_failed(SessionFailCause::Timeout);
            }
            _ => {}
        }
        true
    }

    // ---- synchronous convenience (ops-driven) ----

    /// Full open: `begin_open` + `ops.open` + `complete_attach`.
    ///
    /// On success the session is `Attached{mode}`; on adapter refusal it
    /// is `Failed` and the [`EditorOpError`] is returned.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Closed`;
    /// [`EditorSessionError::Ops`] on an adapter refusal.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn open<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorSessionError> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 0.0
            || size.height < 0.0
        {
            return Err(EditorSessionError::InvalidValue);
        }
        let request = self.begin_open(mode)?;
        self.before_ops(ops)?;
        match ops.open(self.id, lease, size, mode) {
            Ok(capabilities) => {
                self.complete_attach(request, Ok(()))?;
                Ok(capabilities)
            }
            Err(error) => {
                let _ = self.complete_attach(request, Err(error));
                Err(EditorSessionError::Ops(error))
            }
        }
    }

    /// Full close: `begin_close` + `ops.close` + `complete_close`.
    ///
    /// On an ordinary plugin close-hook refusal (`Ops(Plugin)`), the
    /// session lands `Failed{PluginFailed}` and retains the fact that an
    /// editor may be live; it does not emit `Closed`. In the L1 runner
    /// the close did not retire the surface or change instance lifecycle.
    /// The caller may retry this method or use [`Self::recover`] to close
    /// the tracked editor before opening anew. `Failed` is not an
    /// attached session: ordinary session resize/input methods remain
    /// state-gated, even if the adapter could still service those verbs.
    ///
    /// A lost native owner (`WindowLost`) instead terminates the session.
    /// L1 command expiry maps to `HostLost` and converges the child to
    /// failure; retry/recovery is not a way to resurrect that instance.
    /// Deliver host failure notifications using [`pump_notifications`].
    ///
    /// A `Failed` session whose open was refused has no adapter editor,
    /// so it concludes without an adapter `close` call.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] on double-close / never-open;
    /// [`EditorSessionError::Ops`] on an adapter refusal.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn close<O: EditorSessionOps>(&mut self, ops: &mut O) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        let request = self.begin_close()?;
        if !self.editor_live {
            return self.complete_close(request);
        }
        match ops.close(self.id) {
            Ok(()) => self.complete_close(request),
            Err(EditorOpError::WindowLost) => {
                self.observe_live_window_result(Err(EditorOpError::WindowLost))
            }
            Err(error) => {
                self.mark_failed(fail_cause(error));
                Err(EditorSessionError::Ops(error))
            }
        }
    }

    /// Ordinary hook refusals leave the editor live. Positive evidence that
    /// its native owner/slot has been lost is different: converge once to a
    /// terminal session without publishing a synthetic Hidden/Closed event.
    fn observe_live_window_result(
        &mut self,
        result: Result<(), EditorOpError>,
    ) -> Result<(), EditorSessionError> {
        if result == Err(EditorOpError::WindowLost) {
            self.notify_terminated(SessionFailCause::WindowLost);
        }
        result.map_err(EditorSessionError::Ops)
    }

    /// Resizes the editor. A plugin rejection is non-fatal: the session
    /// stays `Attached`/`Hidden` and the error is returned.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal (e.g. plugin rejects the
    /// size) — ordinary refusals leave the session unchanged; observed window loss terminates it.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_size<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        size: EditorSize,
    ) -> Result<(), EditorSessionError> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 0.0
            || size.height < 0.0
        {
            return Err(EditorSessionError::InvalidValue);
        }
        self.before_ops(ops)?;
        if !matches!(
            self.state,
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
        ) {
            return Err(EditorSessionError::InvalidState);
        }
        let result = ops.set_size(self.id, size);
        self.observe_live_window_result(result)
    }

    /// Shows/hides the editor (`Attached ↔ Hidden`).
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal (ordinary refusals keep the session; window loss terminates it).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_visibility<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        visible: bool,
    ) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        let (EditorSessionState::Attached { mode } | EditorSessionState::Hidden { mode }) =
            self.state
        else {
            return Err(EditorSessionError::InvalidState);
        };
        let result = ops.set_visibility(self.id, visible);
        self.observe_live_window_result(result)?;
        self.apply_visibility(mode, visible);
        Ok(())
    }

    fn apply_visibility(&mut self, mode: AttachMode, visible: bool) {
        // A no-op transition emits no event — event consumers count
        // real state changes only.
        let unchanged = matches!(self.state, EditorSessionState::Attached { .. }) == visible;
        if unchanged {
            return;
        }
        if visible {
            self.state = EditorSessionState::Attached { mode };
            self.push(EditorSessionEvent::Shown { mode });
        } else {
            self.state = EditorSessionState::Hidden { mode };
            self.push(EditorSessionEvent::Hidden);
        }
    }

    /// Gives (`focused = true`) or removes keyboard focus on the
    /// editor. Focus is not session state — a plugin rejection is
    /// non-fatal and the session is left unchanged, like `set_size`.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_focus<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        focused: bool,
    ) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        if !matches!(
            self.state,
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
        ) {
            return Err(EditorSessionError::InvalidState);
        }
        let result = ops.set_focus(self.id, focused);
        self.observe_live_window_result(result)
    }

    /// Delivers one key event (press or release) to the editor —
    /// non-fatal like `set_focus`, no state transition.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn send_key<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        event: GuiKeyEvent,
    ) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        if !matches!(
            self.state,
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
        ) {
            return Err(EditorSessionError::InvalidState);
        }
        let result = ops.send_key(self.id, event);
        self.observe_live_window_result(result)
    }

    /// Directs keyboard focus to `target` — non-fatal like
    /// `set_focus`, no state transition (Issue #630).
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal (e.g.
    /// [`EditorOpError::Unsupported`] from an adapter without the
    /// verb).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_focus_target<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        target: GuiFocusTarget,
    ) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        if !matches!(
            self.state,
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
        ) {
            return Err(EditorSessionError::InvalidState);
        }
        let result = ops.set_focus_target(self.id, target);
        self.observe_live_window_result(result)
    }

    /// Opens (`open = true`) or closes a plugin-owned popup of
    /// `kind` — non-fatal like `set_focus`, no state transition
    /// (Issue #630).
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden;
    /// [`EditorSessionError::Ops`] on a refusal (e.g.
    /// [`EditorOpError::Unsupported`] from an adapter without the
    /// verb).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn set_popup<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        kind: GuiPopupKind,
        open: bool,
    ) -> Result<(), EditorSessionError> {
        self.before_ops(ops)?;
        if !matches!(
            self.state,
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
        ) {
            return Err(EditorSessionError::InvalidState);
        }
        let result = ops.set_popup(self.id, kind, open);
        self.observe_live_window_result(result)
    }

    /// Re-parents the editor under a new `lease` (dock move / float /
    /// re-dock).
    ///
    /// From `Attached`/`Hidden` it detaches then re-attaches; from an
    /// already-`Detaching` state it completes into the re-attach. On
    /// adapter refusal the session lands `Failed`.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless attached/hidden/
    /// detaching; [`EditorSessionError::Ops`] on a refusal (e.g.
    /// `LeaseRejected` on a stale new lease).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn reattach<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        lease: &ParentSlotLease,
    ) -> Result<(), EditorSessionError> {
        // The adapter performs one atomic reparent. A rejected lease can
        // leave the old editor live: never publish Detached before commit.
        self.before_ops(ops)?;
        let request = match self.state {
            EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. } => {
                self.begin_detach()?
            }
            EditorSessionState::Detaching { request } => request,
            _ => return Err(EditorSessionError::InvalidState),
        };
        let result = ops.reattach(self.id, lease);
        let completing = self.complete_detach(request, result)?;
        self.complete_attach(completing, Ok(()))
    }

    /// Recovers a `Failed` session: `begin_recover` + `ops.open` +
    /// `complete_attach`. If reparent or close failed while the previous
    /// adapter editor may still be live, close it first. A failed cleanup
    /// keeps the editor tracked and refuses the new open. Recovery from
    /// `Failed{PluginFailed}` after a close refusal therefore retries
    /// close, then opens a new editor with the requested lease/size/mode;
    /// it is not a change of state alone or a guarantee of retaining
    /// the editor's private UI state. A successful attach emits
    /// `Recovered`. An L1 child that timed out or terminated must be
    /// replaced, not recovered in place.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Failed`;
    /// [`EditorSessionError::Ops`] on a refusal (stays `Failed`).
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn recover<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorSessionError> {
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 0.0
            || size.height < 0.0
        {
            return Err(EditorSessionError::InvalidValue);
        }
        self.before_ops(ops)?;
        let request = self.begin_recover(mode)?;
        if self.editor_live {
            if let Err(error) = ops.close(self.id) {
                if error == EditorOpError::WindowLost {
                    self.notify_terminated(SessionFailCause::WindowLost);
                    return Err(EditorSessionError::Ops(error));
                }
                self.mark_failed(fail_cause(error));
                return Err(EditorSessionError::Ops(error));
            }
            self.editor_live = false;
        }
        match ops.open(self.id, lease, size, mode) {
            Ok(capabilities) => {
                self.complete_attach(request, Ok(()))?;
                Ok(capabilities)
            }
            Err(error) => {
                let _ = self.complete_attach(request, Err(error));
                Err(EditorSessionError::Ops(error))
            }
        }
    }

    /// Open with an explicit degrade fallback: tries `preferred`,
    /// and only when the adapter refuses it with
    /// [`EditorOpError::Unsupported`] retries **once** with
    /// `fallback` under the same request id.
    ///
    /// A fallback attach lands `Attached{fallback}` and emits
    /// [`EditorSessionEvent::Degraded`] — *not* `Attached` — and the
    /// result is [`OpenOutcome::Degraded`], so a degrade is never
    /// mistaken for a requested-mode (Native Dock) PASS. Any other
    /// adapter error fails without retry; a failed fallback lands
    /// `Failed` and its error is returned.
    ///
    /// `preferred == fallback` degenerates to a plain open (no retry
    /// is possible). Note the contract assumption shared with the
    /// refused-open discipline: an `Unsupported` open produced no
    /// adapter editor, so the retry cannot orphan one.
    ///
    /// # Errors
    /// [`EditorSessionError::InvalidState`] unless `Closed`;
    /// [`EditorSessionError::InvalidValue`] on a non-finite/negative
    /// size; [`EditorSessionError::Ops`] on adapter refusal.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn open_or_degrade<O: EditorSessionOps>(
        &mut self,
        ops: &mut O,
        lease: &ParentSlotLease,
        size: EditorSize,
        preferred: AttachMode,
        fallback: AttachMode,
    ) -> Result<OpenOutcome, EditorSessionError> {
        if preferred == fallback {
            return self
                .open(ops, lease, size, preferred)
                .map(OpenOutcome::Attached);
        }
        if !size.width.is_finite()
            || !size.height.is_finite()
            || size.width < 0.0
            || size.height < 0.0
        {
            return Err(EditorSessionError::InvalidValue);
        }
        let request = self.begin_open(preferred)?;
        self.before_ops(ops)?;
        match ops.open(self.id, lease, size, preferred) {
            Ok(capabilities) => {
                self.complete_attach(request, Ok(()))?;
                Ok(OpenOutcome::Attached(capabilities))
            }
            Err(EditorOpError::Unsupported) => {
                // The preferred mode was refused — retry once under
                // the fallback, marked so the landing emits
                // `Degraded`, never `Attached`.
                self.pending_mode = fallback;
                self.pending_attach = PendingAttach::Degrade;
                match ops.open(self.id, lease, size, fallback) {
                    Ok(capabilities) => {
                        self.complete_attach(request, Ok(()))?;
                        Ok(OpenOutcome::Degraded {
                            mode: fallback,
                            capabilities,
                        })
                    }
                    Err(error) => {
                        let _ = self.complete_attach(request, Err(error));
                        Err(EditorSessionError::Ops(error))
                    }
                }
            }
            Err(error) => {
                let _ = self.complete_attach(request, Err(error));
                Err(EditorSessionError::Ops(error))
            }
        }
    }
}

/// Registry owning [`PluginEditorSession`]s and their ids.
///
/// Mints [`PluginEditorSessionId`]s from a `{slot,generation}` table
/// (indices recycle with a bumped generation on [`Self::end_session`]),
/// enforces at most one live (non-`Closed`) session per plugin instance,
/// and converges a destroyed instance's live sessions on
/// [`Self::notify_terminated`] or the automatically bound L1 observation
/// seam when the UI driver calls [`Self::tick_all`] or drains events on
/// a session. The separate host notification queue remains available to
/// diagnostics/supervision consumers; session reconciliation does not
/// depend on being its sole receiver.
///
/// **RT contract:** non-RT only — UI-thread only.
#[derive(Debug, Default)]
pub struct PluginEditorSessions {
    gui: HashMap<PluginEditorSessionId, gui::Binding>,
    /// Per-slot generation; index = session slot.
    generations: Vec<u32>,
    /// Live/recent sessions by id.
    sessions: HashMap<PluginEditorSessionId, PluginEditorSession>,
    /// instance → live session id.
    by_instance: HashMap<PluginHandle, PluginEditorSessionId>,
}

impl PluginEditorSessions {
    /// Creates an empty registry.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Begins a session for `instance`, returning its id.
    ///
    /// Reuses a freed slot index (bumping its generation) when
    /// available. A prior `Closed` session on the same instance is
    /// retired automatically before minting.
    ///
    /// # Errors
    /// [`EditorSessionError::SessionBusy`] if the instance already has a
    /// live (non-`Closed`) session — one editor per instance.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn begin_session(
        &mut self,
        instance: PluginHandle,
    ) -> Result<PluginEditorSessionId, EditorSessionError> {
        if self
            .gui
            .values()
            .any(|binding| binding.instance == instance)
        {
            return Err(EditorSessionError::SessionBusy);
        }
        if let Some(&old) = self.by_instance.get(&instance) {
            let old_live = self.sessions.get_mut(&old).is_some_and(|session| {
                session.observe_instance_lifecycle();
                !session.concluded()
            });
            if old_live {
                return Err(EditorSessionError::SessionBusy);
            }
            // The previous session concluded (graceful close or
            // termination) — retire its slot before minting a fresh
            // session for this instance. Propagating the `Closed`-only
            // guard keeps a future invariant break loud instead of
            // silently leaking the old session.
            self.end_session(old)?;
        }
        // Find a free slot index: one whose generation entry exists but
        // has no session occupying it.
        let mut index = None;
        for i in 0..self.generations.len() {
            let occupied = self
                .sessions
                .keys()
                .any(|id| u32::try_from(i).is_ok_and(|index| id.slot() == index));
            if !occupied {
                index = u32::try_from(i).ok();
                break;
            }
        }
        let index = if let Some(i) = index {
            i
        } else {
            self.generations.push(0);
            u32::try_from(self.generations.len() - 1)
                .map_err(|_| EditorSessionError::InvalidValue)?
        };
        let id = PluginEditorSessionId::new(index, self.generations[index as usize]);
        let session = PluginEditorSession::new(id, instance);
        self.sessions.insert(id, session);
        self.by_instance.insert(instance, id);
        Ok(id)
    }

    /// The session for `id`, if live/present.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn session(&self, id: PluginEditorSessionId) -> Option<&PluginEditorSession> {
        self.sessions.get(&id)
    }

    /// Mutable access to the session for `id`. Managed L1 GUI sessions
    /// are read-only until their correlated cleanup has completed.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn session_mut(&mut self, id: PluginEditorSessionId) -> Option<&mut PluginEditorSession> {
        if self.gui.contains_key(&id) {
            return None;
        }
        self.sessions.get_mut(&id)
    }

    /// Session binding for `instance`, if any. Graceful close keeps
    /// the binding until retirement; observed abnormal termination frees
    /// it even when the session reconciled independently of the registry.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn session_for_instance(&self, instance: PluginHandle) -> Option<PluginEditorSessionId> {
        self.by_instance.get(&instance).copied().filter(|id| {
            self.sessions
                .get(id)
                .is_some_and(|session| !session.terminated)
        })
    }

    /// Ends `id`: removes the session and frees its slot index (bumping
    /// the generation so stale ids are rejected).
    ///
    /// # Errors
    /// [`EditorSessionError::UnknownSession`] if `id` names no session.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn end_session(&mut self, id: PluginEditorSessionId) -> Result<(), EditorSessionError> {
        if self.gui.contains_key(&id) {
            return Err(EditorSessionError::SessionBusy);
        }
        let session = self
            .sessions
            .get(&id)
            .ok_or(EditorSessionError::UnknownSession)?;
        // Only a `Closed` session may be retired — removing a live one
        // would orphan the plugin-side editor (no `CloseGui` is ever
        // dispatched here) and free the instance binding for a second
        // live session. Close or converge it first.
        if !matches!(session.state(), EditorSessionState::Closed) {
            return Err(EditorSessionError::InvalidState);
        }
        self.sessions.remove(&id);
        self.by_instance.retain(|_, v| *v != id);
        self.generations[id.slot() as usize] = self.generations[id.slot() as usize].wrapping_add(1);
        Ok(())
    }

    /// Converges `instance`'s live session on a terminal event —
    /// instance destroy, host crash, child exit or window loss. The
    /// session emits `Terminated` once and lands `Closed`; its instance
    /// binding is freed so a new session may begin. The session object
    /// stays queryable until [`Self::end_session`].
    ///
    /// DSP independence: this only touches the session ledger — the
    /// plugin instance's RT/processing lifetime is unaffected.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn notify_terminated(&mut self, instance: PluginHandle, cause: SessionFailCause) {
        if let Some(&id) = self.by_instance.get(&instance) {
            if let Some(binding) = self.gui.get_mut(&id) {
                binding.terminate(cause);
            }
            if let Some(session) = self.sessions.get_mut(&id) {
                session.notify_terminated(cause);
            }
            self.by_instance.remove(&instance);
        }
    }

    /// Evaluates every session's deadline policy once — sessions
    /// whose in-flight request passed its deadline converge to
    /// `Failed{Timeout}`. Reconciles bound L1 instance losses before
    /// evaluating deadlines. Returns only the number of requests that
    /// timed out, not the number of terminated sessions.
    /// Drivers call this from their periodic GUI timer.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    pub fn tick_all(&mut self) -> usize {
        self.sessions
            .values_mut()
            .map(PluginEditorSession::tick)
            .filter(|timed_out| *timed_out)
            .count()
    }
}

/// L0 editor-session ops: drives the existing [`InProcessHost`]
/// `OpenGui`/`CloseGui` command path for one instance.
///
/// Every `OpenGui` carries a [`ParentLease`] minted by the
/// injected [`LeaseRedeemer`] — the only path from a session
/// [`ParentSlotLease`] to a native parent. There is no pass-through: a
/// lease payload is never reinterpreted as a raw token. A plugin whose
/// `open_gui` is the default `Unsupported` surfaces
/// [`EditorOpError::Unsupported`].
///
/// **RT contract:** non-RT only — UI-thread only.
pub struct InProcessEditorOps<'a> {
    host: &'a mut InProcessHost,
    instance: PluginHandle,
    redeemer: Box<LeaseRedeemer<'a>>,
    /// The configured plugin→host request arbiter — `None` keeps
    /// every request at the defined `Unrouted` refusal.
    arbiter: Option<GuiRequestArbiterHandle>,
}

/// Redeems an opaque [`ParentSlotLease`] into the [`ParentLease`] a
/// plugin's `open_gui` consumes.
///
/// This is the composition-side seam: the lease payload is the
/// issuer's private encoding, and only the issuer-side adapter (e.g.
/// a GUI driver's surface-slot implementation) can validate it and
/// map it to a real OS parent handle. The host's L0 command surface
/// speaks [`ParentLease`]; this callback is where the
/// redemption — including staleness checks — happens. A failed
/// redemption surfaces as the returned [`EditorOpError`] (typically
/// [`EditorOpError::LeaseRejected`]).
///
/// **RT contract:** non-RT only — UI-thread only.
pub type LeaseRedeemer<'a> = dyn FnMut(&ParentSlotLease) -> Result<ParentLease, EditorOpError> + 'a;

/// The injected plugin→host GUI-request adjudicator — the
/// composition-side seam a GUI driver configures (Issue #873), the
/// mirror of [`LeaseRedeemer`]: the arbiter owns container-geometry
/// policy and answers the [`GuiRequestVerdict`] the request path
/// returns to the plugin.
///
/// `Accepted` must mean the container-side effect is confirmed —
/// the arbiter performs (or synchronously verifies) it before
/// answering, never grants a request whose effect is still pending.
/// `Refused` maps onto the format's honest decline (VST3
/// `kResultFalse`, CLAP `false`).
///
/// `Send + 'static` because the plugin-side sink installed at open
/// outlives the ops borrow; the `Mutex` keeps `FnMut` callable
/// behind the shared `Arc`.
///
/// **RT contract:** non-RT only — UI-thread only.
pub type GuiRequestArbiter =
    dyn FnMut(PluginEditorSessionId, GuiRequest) -> GuiRequestVerdict + Send;

/// Shared handle to a configured [`GuiRequestArbiter`] — the `Arc`
/// lets the installed plugin-side sink and the ops reference the
/// same adjudicator. The `Box` makes the handle constructible: an
/// unsized `Mutex<dyn _>` has no value form, so the arbiter is
/// boxed behind `Arc<Mutex<Box<dyn _>>>`.
///
/// **RT contract:** non-RT only — UI-thread only.
pub type GuiRequestArbiterHandle = Arc<Mutex<Box<GuiRequestArbiter>>>;

/// Routes one [`GuiRequest`] to `arbiter` — the shared adjudication
/// step the installed sink and
/// [`EditorSessionOps::adjudicate_gui_request`] both run. A
/// `try_lock` failure maps to the defined refusal: `WouldBlock` →
/// [`GuiRequestRefusal::Busy`] (re-entrant/concurrent request),
/// `Poisoned` → [`GuiRequestRefusal::Gone`] (the arbiter panicked
/// mid-adjudication). Never blocks — a synchronous request path
/// must not wait behind an in-flight adjudication.
fn arbitrate(
    arbiter: &GuiRequestArbiterHandle,
    session: PluginEditorSessionId,
    request: GuiRequest,
) -> GuiRequestVerdict {
    match arbiter.try_lock() {
        Ok(mut arbiter) => arbiter(session, request),
        Err(TryLockError::WouldBlock) => GuiRequestVerdict::Refused {
            reason: GuiRequestRefusal::Busy,
        },
        Err(TryLockError::Poisoned(_)) => GuiRequestVerdict::Refused {
            reason: GuiRequestRefusal::Gone,
        },
    }
}

impl<'a> InProcessEditorOps<'a> {
    /// Wraps `host` to drive editor ops for `instance`, redeeming leases
    /// through `redeemer` — the adapter validates the lease against its
    /// own ledger before yielding the raw parent token, so a stale or
    /// forged lease never reaches the plugin.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn with_redeemer(
        host: &'a mut InProcessHost,
        instance: PluginHandle,
        redeemer: Box<LeaseRedeemer<'a>>,
    ) -> Self {
        Self {
            host,
            instance,
            redeemer,
            arbiter: None,
        }
    }

    /// [`Self::with_redeemer`] plus the plugin→host request arbiter —
    /// `open` installs a request sink that routes the plugin's
    /// synchronous requests (VST3 `resizeView`) to `arbiter`, and
    /// [`EditorSessionOps::adjudicate_gui_request`] answers queued
    /// requests (CLAP `request_*`) through the same handle.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn with_redeemer_and_arbiter(
        host: &'a mut InProcessHost,
        instance: PluginHandle,
        redeemer: Box<LeaseRedeemer<'a>>,
        arbiter: GuiRequestArbiterHandle,
    ) -> Self {
        Self {
            host,
            instance,
            redeemer,
            arbiter: Some(arbiter),
        }
    }
}

/// Maps an `Opened.capabilities` bitfield onto
/// [`EditorCapabilities`] — bits 0-9 name the fields in declaration
/// order (`dock`..`focus`, the wire v6 `Opened.capabilities` layout a
/// [`HostReply::Opened`] carries verbatim). A set bit claims
/// `Supported`; a clear bit stays `Unsupported`, and bits past
/// `focus` are future-assignment space this version has no field
/// for — the host ignores them per the wire contract.
fn capabilities_from_bits(bits: u32) -> EditorCapabilities {
    let support = |bit: u32| {
        if bits & (1 << bit) != 0 {
            Support::Supported
        } else {
            Support::Unsupported
        }
    };
    EditorCapabilities {
        dock: support(0),
        float: support(1),
        resize: support(2),
        hide_show: support(3),
        reparent: support(4),
        ime: support(5),
        popup: support(6),
        close: support(7),
        input: support(8),
        focus: support(9),
    }
}

/// Maps a [`HostError`] to [`EditorOpError`].
fn map_host_error(error: HostError) -> EditorOpError {
    match error {
        HostError::Unsupported => EditorOpError::Unsupported,
        HostError::InvalidHandle | HostError::Failed | HostError::CommandTimeout => {
            EditorOpError::HostLost
        }
        HostError::PluginFailed => EditorOpError::Plugin,
        HostError::WindowLost => EditorOpError::WindowLost,
        HostError::Ipc => EditorOpError::Io,
        HostError::InvalidValue => EditorOpError::InvalidValue,
        HostError::EndpointUnavailable => EditorOpError::InvalidState,
        // `HostError` is `#[non_exhaustive]` — unmapped variants (spawn
        // failures, lifecycle/prepare, registry limits, ...) are not a
        // GUI concept and map conservatively.
        _ => EditorOpError::Internal,
    }
}

impl EditorSessionOps for InProcessEditorOps<'_> {
    fn capabilities(
        &self,
        _session: PluginEditorSessionId,
    ) -> Result<EditorCapabilities, EditorOpError> {
        // The L0 command surface has no GUI capability query, so nothing
        // is advertised before an open proves what the plugin supports.
        Ok(EditorCapabilities::default())
    }

    fn open(
        &mut self,
        session: PluginEditorSessionId,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorOpError> {
        // The L0 command surface carries a plain (docked) open only —
        // a non-docked mode would silently land as a docked attach, a
        // fake success. Refuse it explicitly.
        match mode {
            AttachMode::Docked => {}
            _ => return Err(EditorOpError::Unsupported),
        }
        let parent = (self.redeemer)(lease)?;
        match self.host.execute(HostCommand::OpenGui {
            handle: self.instance,
            parent,
            // Advisory on L0 — the in-process `open_gui` has no size
            // vocabulary and opens at the plugin's preferred size.
            size: GuiSize {
                width: size.width,
                height: size.height,
            },
        }) {
            // An accepted docked open proves dock and close — the
            // `0x81` the host reports maps straight onto the caps.
            // The resize/visibility/reparent verbs exist on this
            // surface now, but per-plugin support is only known when
            // a verb is invoked (there is no capability query), so
            // the flags stay unclaimed rather than over-claiming.
            Ok(HostReply::Opened { capabilities, .. }) => {
                if let Some(arbiter) = &self.arbiter {
                    let arbiter = Arc::clone(arbiter);
                    let sink: Box<GuiRequestSink> =
                        Box::new(move |request| arbitrate(&arbiter, session, request));
                    // Keep the "open ⇒ request route live" invariant: an
                    // install failure rolls the just-opened GUI back
                    // rather than leaving an unrouted editor.
                    if let Err(error) = self.host.set_gui_request_sink(self.instance, Some(sink)) {
                        let _ = self.host.execute(HostCommand::CloseGui {
                            handle: self.instance,
                        });
                        return Err(map_host_error(error));
                    }
                }
                Ok(capabilities_from_bits(capabilities))
            }
            // Any other successful reply shape is an invariant violation
            // in the host mapping — surfaced as a plugin-level failure.
            Ok(_) => Err(EditorOpError::Plugin),
            Err(error) => Err(map_host_error(error)),
        }
    }

    fn close(&mut self, _session: PluginEditorSessionId) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::CloseGui {
                handle: self.instance,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => {
                if self.arbiter.is_some() {
                    // The route dies with the editor — a stale frame
                    // must never reach an arbiter for a dead session.
                    let _ = self.host.set_gui_request_sink(self.instance, None);
                }
                Ok(())
            }
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_size(
        &mut self,
        _session: PluginEditorSessionId,
        size: EditorSize,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiSize {
                handle: self.instance,
                size: GuiSize {
                    width: size.width,
                    height: size.height,
                },
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_visibility(
        &mut self,
        _session: PluginEditorSessionId,
        visible: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiVisibility {
                handle: self.instance,
                visible,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn reattach(
        &mut self,
        _session: PluginEditorSessionId,
        lease: &ParentSlotLease,
    ) -> Result<(), EditorOpError> {
        // Reattach redeems the new parent lease through the same
        // issuer-side seam `open` uses — a stale or forged lease is
        // rejected before it can reach the plugin.
        let parent = (self.redeemer)(lease)?;
        match self
            .host
            .execute(HostCommand::SetGuiParent {
                handle: self.instance,
                parent,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_focus(
        &mut self,
        _session: PluginEditorSessionId,
        focused: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiFocus {
                handle: self.instance,
                focused,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn send_key(
        &mut self,
        _session: PluginEditorSessionId,
        event: GuiKeyEvent,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SendGuiKey {
                handle: self.instance,
                event,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_focus_target(
        &mut self,
        _session: PluginEditorSessionId,
        target: GuiFocusTarget,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiFocusTarget {
                handle: self.instance,
                target,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_popup(
        &mut self,
        _session: PluginEditorSessionId,
        kind: GuiPopupKind,
        open: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiPopup {
                handle: self.instance,
                kind,
                open,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn drain_gui_requests(
        &mut self,
        _session: PluginEditorSessionId,
        out: &mut Vec<GuiRequest>,
    ) -> Result<(), EditorOpError> {
        self.host
            .drain_gui_requests(self.instance, out)
            .map_err(map_host_error)
    }

    fn adjudicate_gui_request(
        &mut self,
        session: PluginEditorSessionId,
        request: GuiRequest,
    ) -> Result<GuiRequestVerdict, EditorOpError> {
        let Some(arbiter) = &self.arbiter else {
            return Ok(GuiRequestVerdict::Refused {
                reason: GuiRequestRefusal::Unrouted,
            });
        };
        Ok(arbitrate(arbiter, session, request))
    }
}

/// L1 editor-session ops: drives the out-of-process GUI path for
/// one instance through the composite [`PluginHost`].
///
/// The child's `Hello` carries the negotiated GUI mechanism bits —
/// `GUI_FLOATING` (bit 0) and, since wire v15, `GUI_DOCKED` (bit 4)
/// — plus the v8 editor verbs of Issue #630 riding the same family
/// with no new bit. Every op that produces wire traffic passes
/// the `L1Instance::execute` gate: `OpenGui` is mode-specific
/// (`Floating` needs bit 0, `Docked` needs bit 4) while the
/// post-open verb family is satisfied by either bit; an
/// unadvertised child answers the defined
/// `Err(EditorOpError::Unsupported)` before a frame is
/// written. [`PluginHost::negotiated_gui_capabilities`] exposes
/// the same mask to `capabilities`/`open` so a doomed `open` never
/// spends a lease.
///
/// Defined refusals that stay refused by design: `Docked` attach
/// *unless the child advertises `GUI_DOCKED` and this ops has a lease
/// redeemer* — the negotiated check answers the typed `Unsupported`
/// and no floating surface is substituted — and `reattach` (the wire
/// ships no `SetGuiParent` verb; adding one would be a wire semantic
/// change outside this adapter's authority), plus the plugin→host
/// request channel (`drain_gui_requests`/`adjudicate_gui_request` —
/// the wire has no request verbs, Issue #873's channel is L0-local).
/// The ops never silently degrades to L0.
///
/// **RT contract:** non-RT only — UI-thread only.
pub struct L1EditorOps<'a> {
    /// The composite host — every verb is one `HostCommand` through
    /// `execute`, so slot/generation routing stays composite-owned.
    host: &'a mut PluginHost,
    /// The out-of-process instance this ops drives.
    instance: PluginHandle,
    /// The session-lease redeemer — `None` (the [`Self::new`]
    /// construction) opens an owner-less floating toplevel by
    /// passing `ParentLease::new(0, 0)`; no foreign owner is transmitted.
    redeemer: Option<Box<LeaseRedeemer<'a>>>,
    /// The last `Opened.capabilities` a successful `open` reported —
    /// the reply is the capability-discovery path (L0 precedent:
    /// pre-open only the mechanism advertisement is claimable).
    opened_capabilities: Option<EditorCapabilities>,
}

impl<'a> L1EditorOps<'a> {
    /// Wraps `host` to drive editor ops for the out-of-process
    /// `instance` with no foreign owner — `open` passes
    /// `ParentLease::new(0, 0)`, a standalone floating toplevel. Docked
    /// opens require [`Self::with_redeemer`].
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn new(host: &'a mut PluginHost, instance: PluginHandle) -> Self {
        Self {
            host,
            instance,
            redeemer: None,
            opened_capabilities: None,
        }
    }

    /// [`Self::new`] plus a lease redeemer — `open` redeems the
    /// session's opaque [`ParentSlotLease`] into the [`ParentLease`]
    /// the wire `OpenGui` payload carries. For Floating the redeemer
    /// must issue a zero payload; a nonzero owner request returns
    /// [`EditorOpError::Unsupported`]. A `GUI_DOCKED`-advertising child
    /// can receive its own dock parent lease —
    /// Issue #115's banned `SetParent` topology stays refused
    /// wherever the bit is unadvertised.
    ///
    /// **RT contract:** non-RT only — UI-thread only.
    #[must_use]
    pub fn with_redeemer(
        host: &'a mut PluginHost,
        instance: PluginHandle,
        redeemer: Box<LeaseRedeemer<'a>>,
    ) -> Self {
        Self {
            host,
            instance,
            redeemer: Some(redeemer),
            opened_capabilities: None,
        }
    }

    /// A Hello bit is necessary, but the adapter also needs a way to
    /// redeem the session's parent slot before it can offer Docked.
    fn attach_mechanisms(&self) -> Result<EditorCapabilities, EditorOpError> {
        let mask = self
            .host
            .negotiated_gui_capabilities(self.instance)
            .map_err(map_host_error)?;
        Self::mechanisms(mask, self.redeemer.is_some())
    }

    fn mechanisms(mask: u32, has_redeemer: bool) -> Result<EditorCapabilities, EditorOpError> {
        let docked = mask & wire::WIRE_CAPABILITY_GUI_DOCKED != 0 && has_redeemer;
        let floating = mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0;
        // Shared post-open verbs also work on an already attached editor:
        // a fresh ops without a redeemer can still close a Docked-only child.
        if mask & (wire::WIRE_CAPABILITY_GUI_DOCKED | wire::WIRE_CAPABILITY_GUI_FLOATING) == 0 {
            return Err(EditorOpError::Unsupported);
        }
        Ok(EditorCapabilities {
            dock: if docked {
                Support::Supported
            } else {
                Support::Unsupported
            },
            float: if floating {
                Support::Supported
            } else {
                Support::Unsupported
            },
            close: Support::Supported,
            ..EditorCapabilities::default()
        })
    }

    fn narrowed(bits: u32, mechanisms: EditorCapabilities) -> EditorCapabilities {
        let mut capabilities = capabilities_from_bits(bits);
        if mechanisms.dock == Support::Unsupported {
            capabilities.dock = Support::Unsupported;
        }
        if mechanisms.float == Support::Unsupported {
            capabilities.float = Support::Unsupported;
        }
        capabilities
    }
}

impl EditorSessionOps for L1EditorOps<'_> {
    fn instance_lifecycle_reader(
        &self,
        instance: PluginHandle,
    ) -> Option<Box<dyn Fn() -> LifecycleState>> {
        // Never attach a reader from a different instance/mint to this
        // session, even if the caller reused a numeric slot.
        if instance != self.instance {
            return None;
        }
        self.host.editor_session_lifecycle_reader(instance)
    }

    fn capabilities(
        &self,
        _session: PluginEditorSessionId,
    ) -> Result<EditorCapabilities, EditorOpError> {
        let mechanisms = self.attach_mechanisms()?;
        Ok(self.opened_capabilities.unwrap_or(mechanisms))
    }

    fn open(
        &mut self,
        _session: PluginEditorSessionId,
        lease: &ParentSlotLease,
        size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorOpError> {
        let mechanisms = self.attach_mechanisms()?;
        let (wire_mode, available) = match mode {
            AttachMode::Floating => (wire::OpenGuiMode::Floating, mechanisms.float),
            AttachMode::Docked => (wire::OpenGuiMode::Docked, mechanisms.dock),
        };
        // The negotiated check precedes the redeem: an unadvertised
        // child must not spend a lease on an op the wire gate will
        // refuse anyway. A missing docked bit is the typed
        // capability-unsupported verdict, never a floating substitution.
        if available == Support::Unsupported {
            return Err(EditorOpError::Unsupported);
        }
        let parent = match &mut self.redeemer {
            Some(redeemer) => redeemer(lease)?,
            None => ParentLease::new(0, 0),
        };
        match self.host.execute(HostCommand::OpenGuiWithMode {
            handle: self.instance,
            mode: wire_mode,
            parent,
            size: GuiSize {
                width: size.width,
                height: size.height,
            },
        }) {
            Ok(HostReply::Opened { capabilities, .. }) => {
                let capabilities = Self::narrowed(capabilities, mechanisms);
                self.opened_capabilities = Some(capabilities);
                Ok(capabilities)
            }
            // Any other successful reply shape is an invariant violation
            // in the host mapping — surfaced as a plugin-level failure.
            Ok(_) => Err(EditorOpError::Plugin),
            Err(error) => Err(map_host_error(error)),
        }
    }

    fn close(&mut self, _session: PluginEditorSessionId) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::CloseGui {
                handle: self.instance,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_size(
        &mut self,
        _session: PluginEditorSessionId,
        size: EditorSize,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiSize {
                handle: self.instance,
                size: GuiSize {
                    width: size.width,
                    height: size.height,
                },
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_visibility(
        &mut self,
        _session: PluginEditorSessionId,
        visible: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiVisibility {
                handle: self.instance,
                visible,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn reattach(
        &mut self,
        _session: PluginEditorSessionId,
        _lease: &ParentSlotLease,
    ) -> Result<(), EditorOpError> {
        // `SetGuiParent` has no wire verb (Issue #115 owns the
        // docked/reparent scope) — refused at the ops layer, so it
        // never reaches dispatch.
        Err(EditorOpError::Unsupported)
    }

    fn set_focus(
        &mut self,
        _session: PluginEditorSessionId,
        focused: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiFocus {
                handle: self.instance,
                focused,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn send_key(
        &mut self,
        _session: PluginEditorSessionId,
        event: GuiKeyEvent,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SendGuiKey {
                handle: self.instance,
                event,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_focus_target(
        &mut self,
        _session: PluginEditorSessionId,
        target: GuiFocusTarget,
    ) -> Result<(), EditorOpError> {
        // Wire v8 carries the target verbatim —
        // `GuiFocusTarget::HostWindow` is realised child-side, not
        // in this ops (the same gate covers it as the v6 family).
        match self
            .host
            .execute(HostCommand::SetGuiFocusTarget {
                handle: self.instance,
                target,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn set_popup(
        &mut self,
        _session: PluginEditorSessionId,
        kind: GuiPopupKind,
        open: bool,
    ) -> Result<(), EditorOpError> {
        match self
            .host
            .execute(HostCommand::SetGuiPopup {
                handle: self.instance,
                kind,
                open,
            })
            .map_err(map_host_error)?
        {
            HostReply::Ok => Ok(()),
            _ => Err(EditorOpError::Plugin),
        }
    }

    fn drain_gui_requests(
        &mut self,
        _session: PluginEditorSessionId,
        _out: &mut Vec<GuiRequest>,
    ) -> Result<(), EditorOpError> {
        // The wire has no request-channel verb — the plugin→host
        // channel stays L0-local (Issue #873), so L1 keeps the
        // defined refusal rather than faking an empty drain.
        Err(EditorOpError::Unsupported)
    }

    fn adjudicate_gui_request(
        &mut self,
        _session: PluginEditorSessionId,
        _request: GuiRequest,
    ) -> Result<GuiRequestVerdict, EditorOpError> {
        Err(EditorOpError::Unsupported)
    }
}

/// Delivers pending host notifications to `sessions` — the delivery
/// contract bridging the composite's `InstanceFailed` fan-out
/// ([`PluginHost::try_recv_notification`]) and the registry's
/// `Terminated{HostLost}` exactly-once vocabulary
/// ([`PluginEditorSessions::notify_terminated`]). Each drained
/// `InstanceFailed` is forwarded as [`SessionFailCause::HostLost`];
/// every other notification kind is consumed for its own contract.
/// Returns how many `InstanceFailed` notifications were delivered.
///
/// The pump belongs to the caller that owns the registry. It is retained
/// for custom/bare asynchronous drivers; an L1 session whose ordinary
/// synchronous ops bound the lifecycle reader terminates on its own UI
/// tick/event drain even if the host's queue was consumed elsewhere.
/// Session termination is logical host loss, not an observed OS exit
/// status: the separate queue/diagnostic contract still applies.
///
/// **RT contract:** non-RT only — UI-thread only; `try_recv` never
/// blocks on an empty queue.
pub fn pump_notifications(host: &mut PluginHost, sessions: &mut PluginEditorSessions) -> usize {
    let mut delivered = 0;
    while let Some(notification) = host.try_recv_notification() {
        // `InstanceFailed` is the only variant today — the
        // irrefutable `let` keeps a future variant a compile-time
        // follow-up rather than a silently dropped notification.
        let HostNotification::InstanceFailed { handle, cause, .. } = notification;
        let managed = sessions
            .gui
            .values()
            .find(|binding| binding.instance == handle);
        if managed.is_none_or(|binding| binding.run == host.gui_run()) {
            let reason = if managed.is_some() && cause == crate::FailureCause::Timeout {
                SessionFailCause::Timeout
            } else {
                SessionFailCause::HostLost
            };
            sessions.notify_terminated(handle, reason);
        }
        delivered += 1;
    }
    delivered
}
