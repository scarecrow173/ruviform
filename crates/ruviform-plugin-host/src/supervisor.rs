//! `supervisor` — the opt-in L1 crash-recovery util layer (Issue
//! #116; `f0fccbd03243:docs/designs/issue-116-supervisor.md` is the authoritative
//! contract).
//!
//! The core [`PluginHost`] stays restart-free (AC4: it reports
//! [`HostNotification::InstanceFailed`] and leaves the decision to the
//! caller). [`Supervisor`] is the opt-in machinery a caller chooses to
//! drive for a watched handle: [`Supervisor::watch`] adopts the
//! handle, [`Supervisor::poll`] — called from the caller's non-RT
//! control loop with an injected `now` — drains the notification
//! queue, destroys the dead instance, replays `Instantiate` →
//! `Initialize` → `RestoreState` (checkpoint) → `Activate` →
//! `StartProcessing` per the entry's [`RestartRecipe`], and reports
//! [`SupervisionEvent`]s. Bounded retries (`RestartPolicy` exponential
//! backoff + `stable_window` episode reset + `max_attempts_per_poll`
//! burst cap) end in [`SupervisionEvent::GaveUp`], a separate
//! vocabulary from [`HostError::Failed`].
//!
//! The supervisor accesses runners through `PluginHost`, including its
//! crate-private exit check. Only poll drains failure notifications.
//!
//! **Drive contract:** the supervisor owns no host, thread, timer or
//! async runtime — `poll(&mut host, now)` does all work synchronously
//! on the caller's thread, so it composes with `PluginHost`'s
//! `!Send`/`!Sync`. **`poll` is the sole `try_recv_notification`
//! drain point** for the bound host — see its doc for the WARNING.
//! One `Supervisor` binds to one `PluginHost` (first host-receiving
//! call records the pointer as a `usize`); every later foreign-host
//! call is the defined rejection `WrongHost` without draining or
//! attempting — it must not steal another supervisor's notifications.

use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

use ruviform_plugin_core::{LifecycleState, ProcessConfig, wire};

use crate::composite::command_handle;
use crate::{
    EndpointBounds, HostCommand, HostError, HostNotification, HostReply, LivenessProbe,
    LivenessProbeKind, LivenessProbePoll, PluginHandle, PluginHost, RunnerSharing,
};

/// Byte overhead one wire command frame adds around its payload —
/// `seq` 8 + `instance` 4 + `verb` 1 + `len` prefix 4 = 17 B. The
/// `set_checkpoint` bound exists so a `RestoreState` command built
/// from a registered blob always fits a single
/// `wire::WIRE_MAX_PAYLOAD` frame: the encoder does not check
/// `WIRE_MAX_*` bounds itself, and an oversized frame fails the
/// runner's `read_frame`/`decode` and kills the whole child
/// (child-scope `Failed` + fan-out — a repeated kill every attempt).
const WIRE_COMMAND_ENVELOPE: usize = 17;

/// The opt-in crash-recovery driver — watches [`PluginHandle`]s on one
/// bound [`PluginHost`] and replays their recovery.
///
/// A `Supervisor` holds only sendable bookkeeping (`entries`, an id
/// counter, the [`RestartPolicy`] and the `usize` host binding) — it
/// never owns the host, so `Send`/`Sync` stay intact while
/// `PluginHost` remains `!Send`/`!Sync`. The host is borrowed per
/// call; drive [`Supervisor::poll`] from the same non-RT control loop
/// that owns the host.
///
/// **RT contract:** every operation is non-RT — `poll` drains
/// notifications, destroys dead instances and replays
/// spawn/handshake/lifecycle commands with reply waits.
pub struct Supervisor {
    /// Per-supervised logical instance bookkeeping, keyed by the
    /// supervisor-minted [`SupervisedId`] (stable across handle
    /// remints — restart always mints a fresh handle).
    entries: BTreeMap<SupervisedId, Entry>,
    /// Id allocator — monotonically increasing, wraps only after
    /// 2^64 `watch` calls (unreachable in practice).
    next_id: u64,
    /// The supervisor-wide restart policy — per-entry overrides are
    /// a deferred concern.
    policy: RestartPolicy,
    /// The bound host's address (`host as *const PluginHost as
    /// usize`), set on the first host-receiving call — `usize`, not a
    /// raw pointer, so `Send`/`Sync` stay derivable. Address identity
    /// is deliberately strict: moving the host value reads as a
    /// foreign host and is rejected, the safe direction.
    bound_host: Option<usize>,
    /// Latest caller-supplied host UI heartbeat. `None` means no
    /// heartbeat was ever observed; per-entry policy decides whether
    /// that absence matters. GUI-less/non-GUI runners leave their
    /// host-UI timeout disabled and are never required to supply one.
    host_ui_heartbeat: Option<Instant>,
}

/// Opaque logical key for one watched instance — stable across the
/// `PluginHandle` remint every restart performs.
///
/// `Ord` is part of the contract: attempt issuance sorts ready
/// entries by `(next_attempt_at, id)` for determinism.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SupervisedId(u64);

/// Bounded-retry policy shared by every entry on one [`Supervisor`].
///
/// `failures` counts attempts consumed inside one episode — a
/// successful `Restarted` does **not** reset it; an entry that stays
/// alive `stable_window` after its last restart resets `failures`
/// (and `last_error`) to zero, so sporadic crashes recover unbounded
/// while crash-loops stay bounded. The same predicate also runs at
/// drain time, before the give-up check — a crash landing past the
/// window resets the episode first instead of giving up on stale
/// `failures`.
#[derive(Clone, Debug)]
pub struct RestartPolicy {
    /// Total recovery attempts an episode may consume — `0` means
    /// "report failures but never attempt": a watched `InstanceFailed`
    /// still drains/destroys, then gives up immediately
    /// (`GaveUp { attempts: 0, last_error: None }`).
    pub max_attempts: u32,
    /// First backoff delay after an attempt failure —
    /// `delay(k) = min(base_delay * 2^(k-1), max_delay)` for `k`
    /// consumed attempts.
    pub base_delay: Duration,
    /// Backoff ceiling.
    pub max_delay: Duration,
    /// Episode boundary: `failures`/`last_error` reset once a
    /// `Restarted` instance stays alive this long. `0` resets on every
    /// restart — crash-loops then retry forever (documented edge).
    pub stable_window: Duration,
    /// Attempts issued per `poll` — bounds a bundle-crash burst's
    /// spawn concentration; overflow `Pending` entries carry to the
    /// next poll (they emit no event until their attempt runs). `0`
    /// makes the supervisor inert, so [`Supervisor::new`] rejects it
    /// with [`SupervisionError::InertPolicy`] rather than silently
    /// clamping the caller's intent.
    pub max_attempts_per_poll: u32,
}

impl Default for RestartPolicy {
    /// `max_attempts` 3, `base_delay` 250 ms, `max_delay` 30 s,
    /// `stable_window` 60 s, `max_attempts_per_poll` 8.
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base_delay: Duration::from_millis(250),
            max_delay: Duration::from_secs(30),
            stable_window: Duration::from_secs(60),
            max_attempts_per_poll: 8,
        }
    }
}

/// The recovery declaration one watched instance replays —
/// registered at [`Supervisor::watch`], fully replaceable via
/// [`Supervisor::set_recipe`].
#[derive(Clone, Debug)]
pub struct RestartRecipe {
    /// The `plugin_id` handed to `Instantiate` — the caller's
    /// registration-time claim, verified only as "registered" by
    /// `Scan` at `watch`/`set_recipe`. Whether the *watched handle*
    /// really belongs to that plugin is unverifiable caller
    /// responsibility (the host exposes no `handle→plugin_id` lookup):
    /// misdeclaration resurrects a different plugin
    /// (cross-plugin resurrection).
    pub plugin_id: String,
    /// `Some` replays `Activate { config }` after `Initialize`;
    /// `None` stops the recovered instance at `Initialized`.
    pub config: Option<ProcessConfig>,
    /// Replays `StartProcessing` after a successful `Activate` — the
    /// effective guard is `config.is_some() && start_processing`:
    /// with `config: None` no `Activate` runs, `StartProcessing` is
    /// not issued (`Initialized` rejects it with `Err(Lifecycle)`),
    /// and the flag is ignored.
    pub start_processing: bool,
    /// Caller-side endpoint re-attach bounds, echoed verbatim into
    /// [`SupervisionEvent::Restarted`]'s `bounds` — the supervisor
    /// never calls `prepare_endpoint` (a `PluginEndpoint` is `Send`
    /// and must move to the RT-side owner; no hand-off path exists).
    /// Meaningful only when `config` is `Some` — an `Initialized`
    /// instance rejects `prepare_endpoint` with `Err(Lifecycle)`, so
    /// the echo is dead data there.
    pub endpoint_bounds: Option<EndpointBounds>,
}

impl RestartRecipe {
    /// The minimal recipe: recover `plugin_id` up to `Initialized`
    /// (`config: None`, `start_processing: false`,
    /// `endpoint_bounds: None`). Set `config`/`start_processing` for
    /// a `Processing` recovery.
    #[must_use]
    pub fn new(plugin_id: impl Into<String>) -> Self {
        Self {
            plugin_id: plugin_id.into(),
            config: None,
            start_processing: false,
            endpoint_bounds: None,
        }
    }
}

/// Independent non-RT responsiveness policy for one watched L1
/// instance. Monitoring is opt-in per entry; every deadline is
/// evaluated only inside [`Supervisor::poll`], so the policy never
/// owns a timer or runtime.
///
/// `plugin_ui_visible` is `None` for GUI-less instances. When `Some`,
/// the value must describe the UI's current visibility so the
/// `SetGuiVisibility` challenge is a no-op; update it through
/// [`Supervisor::set_plugin_ui_probe_visibility`] when the caller
/// deliberately changes visibility.
#[derive(Clone, Debug)]
pub struct ResponsivenessPolicy {
    /// Minimum interval between probe starts for one channel.
    pub probe_interval: Duration,
    /// Answer latency at which a still-responsive channel is typed
    /// slow/CPU-delayed rather than healthy.
    pub slow_after: Duration,
    /// Deadline after which an unanswered probe is expired. Modal or
    /// initialization activity receives `busy_grace` instead of being
    /// immediately attributed as a hang.
    pub probe_timeout: Duration,
    /// How long caller-declared modal/initialization activity may
    /// suppress UI-hang attribution. After this bounded grace the same
    /// unanswered probe expires explicitly instead of waiting forever.
    pub busy_grace: Duration,
    /// Audio-service stall deadline. `None` disables audio monitoring
    /// (for non-audio or intentionally unobserved instances).
    pub audio_timeout: Option<Duration>,
    /// Host-UI heartbeat deadline. `None` means no host UI is required
    /// — the correct shape for GUI-less runners and non-GUI hosts.
    pub host_ui_timeout: Option<Duration>,
    /// Current plugin-UI visibility used as the no-op pump challenge,
    /// or `None` to disable plugin-UI monitoring.
    pub plugin_ui_visible: Option<bool>,
    /// Total bounded wait for the graceful lifecycle teardown sequence
    /// before a forced runner kill may be considered. Unlike the normal
    /// command timeout, exhausting this budget never converges or kills
    /// the child by itself.
    pub graceful_timeout: Duration,
    /// Bounded wait for forced-death confirmation. This is a backstop
    /// for host/driver failure; a kill request alone never satisfies it.
    pub termination_timeout: Duration,
}

impl Default for ResponsivenessPolicy {
    /// Conservative defaults: 1 s probe spacing, 250 ms slow typing,
    /// 2 s probe expiry, 5 s modal/init grace, 500 ms audio stall,
    /// no host-UI requirement, no plugin-UI probe, 2 s graceful teardown,
    /// 5 s death backstop.
    fn default() -> Self {
        Self {
            probe_interval: Duration::from_secs(1),
            slow_after: Duration::from_millis(250),
            probe_timeout: Duration::from_secs(2),
            busy_grace: Duration::from_secs(5),
            audio_timeout: Some(Duration::from_millis(500)),
            host_ui_timeout: None,
            plugin_ui_visible: None,
            graceful_timeout: Duration::from_secs(2),
            termination_timeout: Duration::from_secs(5),
        }
    }
}

/// Caller-declared plugin UI activity that can legitimately delay a
/// pump challenge without being a hang.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginUiActivity {
    /// The UI is loading or initializing.
    Initializing,
    /// The UI is inside a normal modal loop or modal dialog.
    Modal,
}

/// Independent liveness channel vocabulary used by monitor outcomes.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthChannel {
    /// Plugin UI pump challenge path.
    PluginUi,
    /// Child command serve loop.
    CommandIpc,
    /// Child audio block-service completions.
    Audio,
    /// Host UI heartbeat supplied by the caller.
    HostUi,
}

/// The current typed health observation for one watched entry.
/// Durations are evidence for diagnostics; event emission is
/// transition-based and does not repeat merely because a duration
/// increased.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HealthStatus {
    /// Every enabled channel currently has healthy evidence.
    Responsive,
    /// A channel is answering, but slower than `slow_after` — the CPU
    /// delay/loading-performance outcome rather than a hang.
    Slow {
        /// Channel whose evidence is slow.
        channel: HealthChannel,
        /// Observed age of the oldest pending or just-answered probe.
        elapsed: Duration,
    },
    /// Caller-declared initialization/modal activity is suppressing
    /// UI-hang attribution inside its bounded grace.
    Busy {
        /// Declared activity kind.
        activity: PluginUiActivity,
        /// Time since that activity was declared.
        elapsed: Duration,
    },
    /// A probe/channel crossed its expiry deadline with enough
    /// independent evidence to attribute it.
    Unresponsive {
        /// Expired channel.
        channel: HealthChannel,
        /// Time since the oldest outstanding evidence request started.
        elapsed: Duration,
    },
    /// The caller-required host UI heartbeat is stale. This never
    /// terminates the plugin by itself.
    HostUiUnresponsive {
        /// Time since the last heartbeat (or monitor start when none
        /// was ever supplied).
        elapsed: Duration,
    },
    /// Plugin UI evidence and host UI evidence are both absent, so the
    /// monitor refuses to misattribute the cause to the plugin.
    Indeterminate {
        /// Channel whose attribution is indeterminate.
        channel: HealthChannel,
        /// Time since the oldest outstanding evidence request started.
        elapsed: Duration,
    },
    /// The runner did not negotiate the mechanism needed for this
    /// channel, so no liveness claim is made for it.
    Unsupported {
        /// Unobservable channel.
        channel: HealthChannel,
    },
    /// The execution context carrying this channel converged or now
    /// rejects even a probe challenge — process/transport evidence,
    /// never a hang attribution: a wedged channel would still carry
    /// the challenge, so this says nothing about any serve loop.
    /// Recovery belongs to the death-notification path; this status
    /// exists so the window before that notification never reports
    /// `Responsive` (a lie) or `Unresponsive` (a misattribution).
    TransportLost {
        /// Channel whose transport evidence was lost.
        channel: HealthChannel,
        /// Time since the loss was first observed.
        elapsed: Duration,
    },
}

/// The independently attributed fault that started a recovery
/// intervention.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultAttribution {
    /// The plugin UI pump expired while command IPC remained responsive
    /// and the host UI heartbeat was not stale.
    PluginUi,
    /// The child command serve loop expired.
    CommandIpc,
    /// Host audio callbacks kept submitting while child block
    /// completions stopped.
    Audio,
}

/// Whether the terminated instance had a caller-confirmed checkpoint
/// available before recovery. `NoCheckpoint` makes unsaved-state loss
/// explicit instead of silently presenting default state as restored.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatePreservation {
    /// A checkpoint blob was registered for this logical entry.
    CheckpointRegistered,
    /// No checkpoint was registered; pre-termination state is lost.
    NoCheckpoint,
}

/// How an intervention terminated the old instance.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminationMethod {
    /// Lifecycle teardown plus `Destroy` completed without a forced
    /// process kill.
    GracefulDestroy,
    /// The runner process was force-killed and its terminal/death
    /// observation was confirmed before generation revocation.
    ForcedRunnerKill,
}

/// Why recovery could not proceed to the normal restart replay.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryFailure {
    /// Forced termination was requested but the process-terminal
    /// observation needed before generation revocation did not arrive
    /// inside `termination_timeout`.
    TerminationUnconfirmed,
    /// Neither graceful teardown nor the forced-kill request could be
    /// issued against the watched handle.
    TerminationRequestFailed,
}

/// Whether an entry currently accepts new non-teardown operations.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperationGate {
    /// No intervention is active.
    Open,
    /// A fault intervention owns the instance; new operations are
    /// restricted while bounded termination/death confirmation runs.
    Restricted,
}

/// The defined rejections of [`Supervisor::execute_monitored`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy and stays `Copy` like [`SupervisionError`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitoredCommandError {
    /// The supervisor is bound to another host.
    WrongHost,
    /// The `SupervisedId` names no entry.
    NotWatched,
    /// The command is `Scan`/`Instantiate` or targets a handle other
    /// than the entry's current handle.
    InvalidCommand,
    /// An active intervention restricts this non-teardown command.
    Restricted,
    /// The underlying host rejected the command.
    Host(HostError),
}

/// The checkpoint application result echoed by
/// [`SupervisionEvent::Restarted`]'s `restored` — emitted only on a
/// successful attempt.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// No checkpoint was registered — `RestoreState` was not issued;
    /// the instance recovered on its plugin-default state.
    NotRequested,
    /// `RestoreState` returned `Ok` — the registered blob applied.
    Applied,
    /// `RestoreState` returned `Err(Unsupported)` — the plugin has no
    /// state support, so the restore was skipped **without consuming
    /// the attempt**; the checkpoint stays registered for the next
    /// attempt.
    Skipped,
}

/// One recovery fact surfaced by [`Supervisor::poll`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy; each struct variant is `#[non_exhaustive]` too, so new
/// fields stay additive for downstream matchers.
///
/// A watched `InstanceFailed`'s `exit` is consumed but not echoed —
/// ordinary supervised failures never branch on `ChildExit` (every
/// supervised failure is a recovery candidate; the value is also
/// ambiguous — see the design doc), while a monitor-owned forced
/// intervention uses an observed status only as internal death
/// confirmation. No variant carries it. The raw notification survives
/// verbatim only on the `Unsupervised` pass-through — an intentional
/// asymmetry.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum SupervisionEvent {
    /// A watched entry recovered: `old` is the dead handle (now
    /// `Err(InvalidHandle)`-stale — generation-bumped on remint),
    /// `new` the freshly minted one. The new instance has **no
    /// endpoint attached** — call `prepare_endpoint` with `bounds`
    /// (the recipe's `endpoint_bounds` echo) and re-wire handle
    /// bookkeeping yourself.
    #[non_exhaustive]
    Restarted {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// The dead instance's handle.
        old: PluginHandle,
        /// The replacement instance's handle.
        new: PluginHandle,
        /// Recipe `endpoint_bounds` echo — caller's `prepare_endpoint`
        /// input (`None` unless declared).
        bounds: Option<EndpointBounds>,
        /// Checkpoint application result of this attempt.
        restored: RestoreOutcome,
    },
    /// One recovery attempt failed — `attempt` is the episode's
    /// consumed-attempt count after this failure. A backoff delay was
    /// scheduled (or `GaveUp` follows in this same event batch when
    /// the episode budget just exhausted).
    #[non_exhaustive]
    AttemptFailed {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Consumed attempts including this one.
        attempt: u32,
        /// Why the attempt failed — the first `Err` of the replay.
        error: HostError,
    },
    /// The typed health observation for a monitored entry changed
    /// class. Duration-only progression inside the same class does
    /// not re-emit; the event is a diagnostic fact, not a stream of
    /// timer ticks.
    #[non_exhaustive]
    HealthChanged {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// New health classification.
        status: HealthStatus,
    },
    /// A monitor-attributed fault started the ordered intervention:
    /// new operations are restricted before teardown begins. `impact`
    /// is the pre-termination runner-sharing snapshot and
    /// `state_preservation` makes unsaved-state loss explicit.
    #[non_exhaustive]
    TerminationRequested {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Independently attributed fault.
        fault: FaultAttribution,
        /// Runner-sharing impact snapshot.
        impact: RunnerSharing,
        /// Checkpoint availability before termination.
        state_preservation: StatePreservation,
    },
    /// Graceful teardown could not retire the instance, so a
    /// process-wide forced kill was requested. This is only a request;
    /// death is reported separately after a reaped-exit notification.
    #[non_exhaustive]
    ForcedTerminationRequested {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Runner-sharing impact snapshot — bundled co-residents are
        /// sacrificed by this process-wide action.
        impact: RunnerSharing,
    },
    /// The old instance's termination reached the point where its
    /// generation could be revoked and recovery may proceed. For a
    /// forced kill `process_death_confirmed` is always true; a graceful
    /// bundled instance-level destroy intentionally reports false when
    /// co-residents kept the shared runner alive.
    #[non_exhaustive]
    TerminationConfirmed {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Independently attributed fault.
        fault: FaultAttribution,
        /// Runner-sharing impact snapshot.
        impact: RunnerSharing,
        /// Teardown path that completed.
        method: TerminationMethod,
        /// Checkpoint availability before termination.
        state_preservation: StatePreservation,
        /// Whether runner death was confirmed before revocation. A
        /// graceful instance-only bundled destroy reports `false` by
        /// design rather than pretending a process died.
        process_death_confirmed: bool,
    },
    /// A monitor intervention itself failed before the ordinary
    /// restart replay could begin. The entry is terminal (`GaveUp`)
    /// unless a later event says otherwise.
    #[non_exhaustive]
    RecoveryFailed {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Fault whose recovery failed.
        fault: FaultAttribution,
        /// Why recovery could not proceed.
        failure: RecoveryFailure,
        /// Runner-sharing impact snapshot.
        impact: RunnerSharing,
    },
    /// The episode's attempt budget is exhausted — terminal until
    /// the caller `unwatch`es (entries are kept, never auto-removed).
    /// Any minted residue was unwound/`Destroy`ed or is exposed via
    /// `current_handle` as lingering. A re-emit (same `attempts` and
    /// `last_error`) reports a lingering handle's late death —
    /// dedupe on `(id, attempts)` if the first `GaveUp` and that
    /// report must be told apart.
    #[non_exhaustive]
    GaveUp {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// Attempts the episode consumed.
        attempts: u32,
        /// The episode's last attempt error — `None` when give-up
        /// happened with no attempt issued (`max_attempts` 0).
        last_error: Option<HostError>,
    },
    /// A live minted handle was dropped from cleanup tracking — the
    /// double unwind-failure corner: the entry's single `lingering`
    /// slot stayed occupied by an older residue whose inline retry
    /// failed again, so the newer handle is left to the caller's own
    /// bookkeeping. It is **not** destroyed — `Destroy`/salvage is
    /// the caller's call; its late death arrives as
    /// [`SupervisionEvent::Unsupervised`] (an orphan matches no
    /// entry's watch set).
    #[non_exhaustive]
    Orphaned {
        /// The entry's stable logical key.
        id: SupervisedId,
        /// The live handle no longer tracked for cleanup.
        handle: PluginHandle,
    },
    /// A notification for a handle no entry watches — pass-through,
    /// since `poll` is the sole drain point and unwatched instances
    /// stay the caller's manual-recovery responsibility.
    #[non_exhaustive]
    Unsupervised {
        /// The drained notification, unmodified.
        notification: HostNotification,
    },
    /// `poll` was called on a host different from the bound one —
    /// nothing was drained, reset or attempted (the foreign host's
    /// notifications stay queued for their own supervisor). An
    /// event rather than an `Err` because `poll`'s signature is
    /// `-> Vec<SupervisionEvent>`.
    WrongHost,
}

/// The defined rejections of [`Supervisor`] calls.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy and stays `Copy` — future payloads are limited to `Copy`
/// types; dropping `Copy` for a richer payload is a separate
/// breaking-change decision.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SupervisionError {
    /// `lifecycle_state` returned `None` — a stale or unknown handle.
    InvalidHandle,
    /// An entry already watches a matching handle — the match set is
    /// the entry's current `Live` handle, `Pending.failed` and any
    /// state's `lingering` residue.
    AlreadyWatched,
    /// `recipe.plugin_id` is not in `Scan`'s registered descriptors
    /// (the only check possible — registration, not ownership).
    UnknownPluginId,
    /// The `SupervisedId` names no entry.
    NotWatched,
    /// The call targeted a host different from the bound one — one
    /// `Supervisor` serves one `PluginHost`.
    WrongHost,
    /// `set_checkpoint`'s blob cannot fit one `RestoreState` wire
    /// frame (`bytes.len() + WIRE_COMMAND_ENVELOPE >
    /// wire::WIRE_MAX_PAYLOAD`). Rejected before the wire: an
    /// oversized frame kills the whole child (`Failed` + fan-out),
    /// turning recovery into a repeated kill loop.
    CheckpointTooLarge,
    /// `max_attempts_per_poll == 0` — an inert policy that can never
    /// issue an attempt. Rejected rather than clamped: rewriting `0`
    /// to a default changes the caller's intent.
    InertPolicy,
}

impl fmt::Display for SupervisionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHandle => f.write_str("stale or unknown plugin handle"),
            Self::AlreadyWatched => f.write_str("handle is already watched"),
            Self::UnknownPluginId => f.write_str("plugin id is not registered"),
            Self::NotWatched => f.write_str("supervised id is not watched"),
            Self::WrongHost => f.write_str("supervisor is bound to a different plugin host"),
            Self::CheckpointTooLarge => f.write_str("checkpoint blob exceeds the wire frame limit"),
            Self::InertPolicy => f.write_str("policy allows no attempts per poll"),
        }
    }
}

impl fmt::Display for MonitoredCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongHost => f.write_str("supervisor is bound to a different plugin host"),
            Self::NotWatched => f.write_str("supervised id is not watched"),
            Self::InvalidCommand => {
                f.write_str("command is host-scoped or targets another instance")
            }
            Self::Restricted => f.write_str("operation is restricted by an active intervention"),
            Self::Host(error) => write!(f, "host command failed: {error}"),
        }
    }
}

impl std::error::Error for MonitoredCommandError {}

impl std::error::Error for SupervisionError {}

/// One in-flight liveness probe plus the evidence window it owns.
struct TrackedProbe {
    /// The non-blocking wire probe.
    probe: LivenessProbe,
    /// `poll`-clock start time.
    started: Instant,
}

/// Host-side audio counter progress used to distinguish "the host
/// audio callback stopped" from "the child stopped completing blocks".
#[derive(Clone, Copy, Debug, Default)]
struct AudioMonitorState {
    /// Last observed `submitted_blocks + dropped_submits`.
    activity: Option<u64>,
    /// Last observed child completion count.
    completed: Option<u64>,
    /// First poll at which activity advanced without completion.
    stall_since: Option<Instant>,
}

/// The intervention phase after independent fault attribution.
/// `DetachWindow` is the bounded integration seam in which the host UI
/// owner may attempt retirement while new work is already restricted;
/// `ForcedTermination` is the reaped-exit confirmation phase after the
/// process kill request.
#[derive(Clone, Copy, Debug)]
enum InterventionPhase {
    /// Teardown has not started yet; the window started at `since`.
    DetachWindow {
        /// Window start time on the caller's poll clock.
        since: Instant,
    },
    /// A forced runner kill was requested at `since`; only a reaped
    /// exit notification may set `death_confirmed`.
    ForcedTermination {
        /// Kill-request time on the caller's poll clock.
        since: Instant,
        /// The instance's one-shot failure notification carrying a
        /// reaped exit status has arrived. Terminal convergence alone
        /// does not set this: EOF/protocol classification can precede
        /// the driver's process-status observation.
        death_confirmed: bool,
    },
}

/// Termination bookkeeping for an attributed monitor intervention.
struct MonitorIntervention {
    /// Fault whose recovery is in progress.
    fault: FaultAttribution,
    /// Runner impact captured before termination.
    impact: RunnerSharing,
    /// Checkpoint availability before termination.
    state_preservation: StatePreservation,
    /// Current termination phase.
    phase: InterventionPhase,
}

/// Transition key for health events — deliberately drops durations so
/// a pending probe does not spam one event per poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HealthStatusKey {
    Responsive,
    Slow(HealthChannel),
    Busy(PluginUiActivity),
    Unresponsive(HealthChannel),
    HostUiUnresponsive,
    Indeterminate(HealthChannel),
    Unsupported(HealthChannel),
    TransportLost(HealthChannel),
}

fn health_key(status: HealthStatus) -> HealthStatusKey {
    match status {
        HealthStatus::Responsive => HealthStatusKey::Responsive,
        HealthStatus::Slow { channel, .. } => HealthStatusKey::Slow(channel),
        HealthStatus::Busy { activity, .. } => HealthStatusKey::Busy(activity),
        HealthStatus::Unresponsive { channel, .. } => HealthStatusKey::Unresponsive(channel),
        HealthStatus::HostUiUnresponsive { .. } => HealthStatusKey::HostUiUnresponsive,
        HealthStatus::Indeterminate { channel, .. } => HealthStatusKey::Indeterminate(channel),
        HealthStatus::Unsupported { channel } => HealthStatusKey::Unsupported(channel),
        HealthStatus::TransportLost { channel, .. } => HealthStatusKey::TransportLost(channel),
    }
}

/// Non-blocking probe evaluation for one poll. `Answered` and
/// `TransportLost` retire that single-flight probe; `Expired` does
/// not. A wedged-but-alive child neither replies nor converges, so a
/// retired-but-unanswered probe would leave its waiter registered
/// forever and every re-issue would add one more — an unbounded leak
/// against a permanently `Indeterminate` UI. The outstanding probe is
/// itself the re-challenge: it stays waiter-correlated inside L1, its
/// late reply is exactly the recovery evidence (and can never be
/// misattributed to a replacement probe, because none is issued while
/// one is outstanding), and per channel at most one waiter exists per
/// instance at any time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeObservation {
    Idle,
    Pending { elapsed: Duration },
    Answered { elapsed: Duration },
    Expired { elapsed: Duration },
    TransportLost,
}

fn elapsed_since(now: Instant, since: Instant) -> Duration {
    now.checked_duration_since(since).unwrap_or(Duration::ZERO)
}

fn observe_probe(
    slot: &mut Option<TrackedProbe>,
    now: Instant,
    probe_timeout: Duration,
    suppress_expiry: bool,
) -> ProbeObservation {
    let Some(tracked) = slot.as_ref() else {
        return ProbeObservation::Idle;
    };
    let elapsed = elapsed_since(now, tracked.started);
    match tracked.probe.poll() {
        LivenessProbePoll::Pending if elapsed >= probe_timeout && !suppress_expiry => {
            // Expiry is a continuing verdict about the outstanding
            // challenge, not a reason to abandon it: the probe stays
            // registered so its waiter is reclaimed by the reply,
            // convergence, or instance reclamation that can remove it
            // soundly, and no replacement probe is issued meanwhile (see
            // the enum docs). When the confounder clears, this same
            // challenge's late answer is the recovery evidence.
            ProbeObservation::Expired { elapsed }
        }
        LivenessProbePoll::Pending => ProbeObservation::Pending { elapsed },
        LivenessProbePoll::Answered => {
            *slot = None;
            ProbeObservation::Answered { elapsed }
        }
        LivenessProbePoll::TransportLost => {
            *slot = None;
            ProbeObservation::TransportLost
        }
    }
}

/// The independent observations gathered in one monitor tick.
struct MonitorEvidence {
    command_observation: ProbeObservation,
    ui_observation: ProbeObservation,
    /// A probe channel lost its transport: start rejections or
    /// host-side convergence proved the challenge can no longer be
    /// carried. Never a terminal verdict — the exactly-once failure
    /// notification owns recovery for a dead execution context — and
    /// never a hang attribution either: the evidence is convergence,
    /// not an expired challenge.
    transport_lost: Option<(HealthChannel, Duration)>,
    audio_stall: Option<Duration>,
    host_ui_stale: Option<Duration>,
    busy: Option<(PluginUiActivity, Instant)>,
    busy_active: bool,
    unsupported: Option<HealthChannel>,
}

/// The health classification plus the terminal fault, if the evidence
/// crossed an attribution threshold in this tick.
struct MonitorEvaluation {
    status: HealthStatus,
    terminal: Option<(FaultAttribution, Duration)>,
}

fn start_due_probes(
    host: &mut PluginHost,
    monitor: &mut MonitorState,
    handle: PluginHandle,
    now: Instant,
) {
    let due = monitor.next_probe_at.is_none_or(|deadline| now >= deadline);
    if !due {
        return;
    }
    monitor.next_probe_at = Some(
        now.checked_add(monitor.policy.probe_interval)
            .unwrap_or(now),
    );
    if monitor.command_probe.is_none()
        && !monitor.command_probe_unsupported
        && monitor.command_transport_lost.is_none()
    {
        match host.begin_liveness_probe(handle, LivenessProbeKind::CommandIpc) {
            Ok(probe) => {
                monitor.command_probe = Some(TrackedProbe {
                    probe,
                    started: now,
                });
            }
            Err(HostError::Unsupported) => monitor.command_probe_unsupported = true,
            // Every other rejection is execution-context evidence
            // (terminal convergence, a failed/removed instance, a dead
            // driver channel): the transport layer can no longer carry
            // even the challenge. Latching it keeps the break out of
            // the `Responsive` classification; the death-notification
            // path owns recovery, so this never starts an intervention.
            Err(_) => {
                monitor.command_transport_lost.get_or_insert(now);
            }
        }
    }
    if monitor.ui_probe.is_none()
        && !monitor.ui_probe_unsupported
        && monitor.ui_transport_lost.is_none()
        && let Some(visible) = monitor.policy.plugin_ui_visible
    {
        match host.begin_liveness_probe(handle, LivenessProbeKind::PluginUiPump { visible }) {
            Ok(probe) => {
                monitor.ui_probe = Some(TrackedProbe {
                    probe,
                    started: now,
                });
            }
            Err(HostError::Unsupported) => monitor.ui_probe_unsupported = true,
            Err(_) => {
                monitor.ui_transport_lost.get_or_insert(now);
            }
        }
    }
}

fn audio_stall_elapsed(
    host: &PluginHost,
    monitor: &mut MonitorState,
    handle: PluginHandle,
    now: Instant,
) -> Option<Duration> {
    let timeout = monitor.policy.audio_timeout?;
    if host.lifecycle_state(handle) != Some(LifecycleState::Processing) {
        // An intentional processing stop freezes the comparison; it is
        // host-audio inactivity, not child-service evidence.
        monitor.audio.stall_since = None;
        return None;
    }
    let counters = host.audio_counters(handle)?;
    let activity = counters
        .submitted_blocks
        .saturating_add(counters.dropped_submits);
    let completed = counters.completed_blocks;
    if monitor.audio.activity.is_none() {
        monitor.audio.activity = Some(activity);
        monitor.audio.completed = Some(completed);
        monitor.audio.stall_since = None;
        return None;
    }
    let previous_activity = monitor.audio.activity.unwrap_or(activity);
    let previous_completed = monitor.audio.completed.unwrap_or(completed);
    let activity_advanced = activity > previous_activity;
    if activity_advanced {
        monitor.audio.activity = Some(activity);
        if completed > previous_completed {
            monitor.audio.completed = Some(completed);
            monitor.audio.stall_since = None;
        } else if monitor.audio.stall_since.is_none() {
            monitor.audio.stall_since = Some(now);
        }
    } else if completed > previous_completed {
        monitor.audio.completed = Some(completed);
        monitor.audio.stall_since = None;
    }
    if activity_advanced
        && let Some(since) = monitor.audio.stall_since
        && deadline_passed(since, timeout, now)
    {
        Some(elapsed_since(now, since))
    } else {
        None
    }
}

fn gather_monitor_evidence(
    host: &mut PluginHost,
    monitor: &mut MonitorState,
    handle: PluginHandle,
    now: Instant,
    host_ui_heartbeat: Option<Instant>,
) -> MonitorEvidence {
    start_due_probes(host, monitor, handle, now);
    let busy = monitor.ui_busy;
    let busy_active =
        busy.is_some_and(|(_, since)| !deadline_passed(since, monitor.policy.busy_grace, now));
    let command_observation = observe_probe(
        &mut monitor.command_probe,
        now,
        monitor.policy.probe_timeout,
        false,
    );
    if matches!(command_observation, ProbeObservation::Answered { .. }) {
        monitor.command_last_answered = Some(now);
    }
    if matches!(command_observation, ProbeObservation::TransportLost) {
        monitor.command_transport_lost.get_or_insert(now);
    }
    let ui_observation = observe_probe(
        &mut monitor.ui_probe,
        now,
        monitor.policy.probe_timeout,
        busy_active,
    );
    if matches!(ui_observation, ProbeObservation::TransportLost) {
        monitor.ui_transport_lost.get_or_insert(now);
    }
    let transport_lost = match (
        monitor.command_transport_lost,
        monitor.ui_transport_lost,
        monitor.policy.plugin_ui_visible.is_some(),
    ) {
        (Some(since), ..) => Some((HealthChannel::CommandIpc, elapsed_since(now, since))),
        (None, Some(since), true) => Some((HealthChannel::PluginUi, elapsed_since(now, since))),
        _ => None,
    };
    // Host callback activity is `submitted + dropped`; child service
    // progress is only `completed`. Pass-through/substituted output
    // never counts as child work.
    let audio_stall = audio_stall_elapsed(host, monitor, handle, now);
    let host_ui_stale = monitor.policy.host_ui_timeout.and_then(|timeout| {
        let baseline = *monitor.host_ui_baseline.get_or_insert(now);
        let reference = host_ui_heartbeat.unwrap_or(baseline);
        let elapsed = elapsed_since(now, reference);
        (elapsed >= timeout).then_some(elapsed)
    });
    let unsupported = if monitor.command_probe_unsupported {
        Some(HealthChannel::CommandIpc)
    } else if monitor.ui_probe_unsupported && monitor.policy.plugin_ui_visible.is_some() {
        Some(HealthChannel::PluginUi)
    } else {
        None
    };
    MonitorEvidence {
        command_observation,
        ui_observation,
        transport_lost,
        audio_stall,
        host_ui_stale,
        busy,
        busy_active,
        unsupported,
    }
}

fn slow_observation(
    channel: HealthChannel,
    observation: ProbeObservation,
    slow_after: Duration,
) -> Option<(HealthChannel, Duration)> {
    let (ProbeObservation::Pending { elapsed } | ProbeObservation::Answered { elapsed }) =
        observation
    else {
        return None;
    };
    (elapsed >= slow_after).then_some((channel, elapsed))
}

fn classify_monitor_evidence(
    monitor: &MonitorState,
    evidence: &MonitorEvidence,
    now: Instant,
) -> MonitorEvaluation {
    let mut terminal = None;
    let mut terminal_elapsed = None;
    let mut indeterminate = None;
    if let ProbeObservation::Expired { elapsed } = evidence.command_observation {
        terminal = Some((FaultAttribution::CommandIpc, elapsed));
        terminal_elapsed = Some((HealthChannel::CommandIpc, elapsed));
    }
    if terminal.is_none()
        && let Some(elapsed) = evidence.audio_stall
    {
        terminal = Some((FaultAttribution::Audio, elapsed));
        terminal_elapsed = Some((HealthChannel::Audio, elapsed));
    }
    if terminal.is_none()
        && let ProbeObservation::Expired { elapsed } = evidence.ui_observation
    {
        let command_fresh = !monitor.command_probe_unsupported
            && monitor.command_last_answered.is_some_and(|answered| {
                !deadline_passed(answered, monitor.policy.probe_timeout, now)
            });
        if evidence.host_ui_stale.is_none() && command_fresh {
            terminal = Some((FaultAttribution::PluginUi, elapsed));
            terminal_elapsed = Some((HealthChannel::PluginUi, elapsed));
        } else {
            indeterminate = Some((HealthChannel::PluginUi, elapsed));
        }
    }
    let slow = slow_observation(
        HealthChannel::CommandIpc,
        evidence.command_observation,
        monitor.policy.slow_after,
    )
    .or_else(|| {
        slow_observation(
            HealthChannel::PluginUi,
            evidence.ui_observation,
            monitor.policy.slow_after,
        )
    });
    let status = if let Some((channel, elapsed)) = terminal_elapsed {
        HealthStatus::Unresponsive { channel, elapsed }
    } else if let Some((channel, elapsed)) = indeterminate {
        HealthStatus::Indeterminate { channel, elapsed }
    } else if let Some((channel, elapsed)) = evidence.transport_lost {
        HealthStatus::TransportLost { channel, elapsed }
    } else if let Some((activity, since)) = evidence.busy
        && evidence.busy_active
        && monitor.policy.plugin_ui_visible.is_some()
    {
        HealthStatus::Busy {
            activity,
            elapsed: elapsed_since(now, since),
        }
    } else if let Some(elapsed) = evidence.host_ui_stale {
        HealthStatus::HostUiUnresponsive { elapsed }
    } else if let Some((channel, elapsed)) = slow {
        HealthStatus::Slow { channel, elapsed }
    } else if let Some(channel) = evidence.unsupported {
        HealthStatus::Unsupported { channel }
    } else {
        HealthStatus::Responsive
    };
    MonitorEvaluation { status, terminal }
}

fn evaluate_intervention(
    host: &mut PluginHost,
    entry: &mut Entry,
    id: SupervisedId,
    now: Instant,
    events: &mut Vec<SupervisionEvent>,
) -> bool {
    let EntryState::Live { handle, .. } = entry.state else {
        return false;
    };
    let Some((phase, detach_window, termination_timeout)) =
        entry.monitor.as_ref().and_then(|monitor| {
            monitor.intervention.as_ref().map(|intervention| {
                (
                    intervention.phase,
                    monitor.detach_window,
                    monitor.policy.termination_timeout,
                )
            })
        })
    else {
        return false;
    };

    match phase {
        InterventionPhase::DetachWindow { since } => {
            if deadline_passed(since, detach_window, now) {
                continue_monitor_termination(host, entry, id, now, events);
            }
        }
        InterventionPhase::ForcedTermination {
            since,
            death_confirmed,
        } => {
            if death_confirmed {
                let destroyed = matches!(
                    host.execute(HostCommand::Destroy { handle }),
                    Ok(_) | Err(HostError::InvalidHandle)
                );
                if destroyed {
                    let intervention = entry
                        .monitor
                        .as_mut()
                        .and_then(|monitor| monitor.intervention.take())
                        .expect("intervention checked above");
                    entry.state = EntryState::Pending {
                        next_attempt_at: Some(now),
                        failed: handle,
                    };
                    events.push(SupervisionEvent::TerminationConfirmed {
                        id,
                        fault: intervention.fault,
                        impact: intervention.impact,
                        method: TerminationMethod::ForcedRunnerKill,
                        state_preservation: intervention.state_preservation,
                        process_death_confirmed: true,
                    });
                }
            } else if deadline_passed(since, termination_timeout, now) {
                let intervention = entry
                    .monitor
                    .as_mut()
                    .and_then(|monitor| monitor.intervention.take())
                    .expect("intervention checked above");
                let orphan = Supervisor::store_lingering(host, entry, handle);
                entry.state = EntryState::GaveUp;
                if let Some(handle) = orphan {
                    events.push(SupervisionEvent::Orphaned { id, handle });
                }
                events.push(SupervisionEvent::RecoveryFailed {
                    id,
                    fault: intervention.fault,
                    failure: RecoveryFailure::TerminationUnconfirmed,
                    impact: intervention.impact,
                });
            }
        }
    }
    true
}

/// Runs the graceful-then-forced termination sequence after the
/// detach-integration window (immediately when that window is zero).
/// Graceful success clears the intervention; a forced kill moves the same
/// intervention into the reaped-exit confirmation phase instead of
/// revoking the generation on the kill request alone.
fn continue_monitor_termination(
    host: &mut PluginHost,
    entry: &mut Entry,
    id: SupervisedId,
    now: Instant,
    events: &mut Vec<SupervisionEvent>,
) {
    let EntryState::Live { handle, .. } = entry.state else {
        return;
    };
    let Some((fault, impact, state_preservation, graceful_timeout)) =
        entry.monitor.as_ref().and_then(|monitor| {
            monitor.intervention.as_ref().map(|intervention| {
                (
                    intervention.fault,
                    intervention.impact,
                    intervention.state_preservation,
                    monitor.policy.graceful_timeout,
                )
            })
        })
    else {
        return;
    };
    if host.observe_runner_exit(handle) {
        return;
    }
    let graceful = match Supervisor::cleanup_instance_monitored(host, handle, graceful_timeout) {
        Ok(()) | Err(HostError::InvalidHandle) => true,
        Err(_) => false,
    };
    if graceful {
        if let Some(monitor) = entry.monitor.as_mut() {
            monitor.intervention = None;
        }
        let co_residents_alive = matches!(
            impact,
            RunnerSharing::Bundled { co_residents } if co_residents > 0
        );
        entry.state = EntryState::Pending {
            next_attempt_at: Some(now),
            failed: handle,
        };
        events.push(SupervisionEvent::TerminationConfirmed {
            id,
            fault,
            impact,
            method: TerminationMethod::GracefulDestroy,
            state_preservation,
            process_death_confirmed: !co_residents_alive
                && !matches!(impact, RunnerSharing::InProcess),
        });
        return;
    }
    if host.observe_runner_exit(handle) {
        return;
    }
    if let Ok(kill_impact) = host.force_kill_runner(handle) {
        if let Some(intervention) = entry
            .monitor
            .as_mut()
            .and_then(|monitor| monitor.intervention.as_mut())
        {
            intervention.impact = kill_impact;
            intervention.phase = InterventionPhase::ForcedTermination {
                since: now,
                death_confirmed: false,
            };
        }
        events.push(SupervisionEvent::ForcedTerminationRequested {
            id,
            impact: kill_impact,
        });
    } else {
        if let Some(monitor) = entry.monitor.as_mut() {
            monitor.intervention = None;
        }
        let orphan = Supervisor::store_lingering(host, entry, handle);
        entry.state = EntryState::GaveUp;
        if let Some(handle) = orphan {
            events.push(SupervisionEvent::Orphaned { id, handle });
        }
        events.push(SupervisionEvent::RecoveryFailed {
            id,
            fault,
            failure: RecoveryFailure::TerminationRequestFailed,
            impact,
        });
    }
}

fn begin_monitor_recovery(
    host: &mut PluginHost,
    entry: &mut Entry,
    id: SupervisedId,
    now: Instant,
    fault: FaultAttribution,
    events: &mut Vec<SupervisionEvent>,
) {
    let EntryState::Live { handle, .. } = entry.state else {
        return;
    };
    let Some(monitor) = entry.monitor.as_mut() else {
        return;
    };
    let state_preservation = if entry.checkpoint.is_some() {
        StatePreservation::CheckpointRegistered
    } else {
        StatePreservation::NoCheckpoint
    };
    let Ok(impact) = host.runner_sharing(handle) else {
        entry.state = EntryState::GaveUp;
        events.push(SupervisionEvent::RecoveryFailed {
            id,
            fault,
            failure: RecoveryFailure::TerminationRequestFailed,
            impact: RunnerSharing::Dedicated,
        });
        return;
    };
    events.push(SupervisionEvent::TerminationRequested {
        id,
        fault,
        impact,
        state_preservation,
    });
    let detach_window = monitor.detach_window;
    monitor.intervention = Some(MonitorIntervention {
        fault,
        impact,
        state_preservation,
        phase: InterventionPhase::DetachWindow { since: now },
    });
    if detach_window.is_zero() {
        continue_monitor_termination(host, entry, id, now, events);
    }
}

/// Per-entry monitor runtime. The policy survives restarts; probes,
/// counter cursors and intervention state do not — a reminted instance
/// must prove its own liveness from zero.
struct MonitorState {
    /// Caller-owned responsiveness policy.
    policy: ResponsivenessPolicy,
    /// Bounded post-detection window in which the host UI owner may
    /// attempt detach/retirement before lifecycle teardown starts.
    detach_window: Duration,
    command_probe: Option<TrackedProbe>,
    ui_probe: Option<TrackedProbe>,
    /// Most recent command-IPC acknowledgement — the independent
    /// evidence needed before a UI timeout can be attributed to the UI.
    command_last_answered: Option<Instant>,
    command_probe_unsupported: bool,
    ui_probe_unsupported: bool,
    /// First poll at which command-channel transport evidence was lost
    /// — a probe start rejected for execution-context reasons or a
    /// probe ended by host-side convergence. Monotonic for the instance
    /// lifetime: convergence and terminal state never reverse.
    command_transport_lost: Option<Instant>,
    /// Same loss latch for the plugin-UI channel.
    ui_transport_lost: Option<Instant>,
    /// Earliest next probe start; shared by both channels to keep the
    /// independent oracles correlated in time.
    next_probe_at: Option<Instant>,
    /// Caller-declared modal/initialization activity and its start.
    ui_busy: Option<(PluginUiActivity, Instant)>,
    audio: AudioMonitorState,
    status: HealthStatus,
    status_key: HealthStatusKey,
    intervention: Option<MonitorIntervention>,
    /// First poll that evaluated host-UI evidence — the baseline when
    /// no heartbeat has ever been supplied.
    host_ui_baseline: Option<Instant>,
}

impl MonitorState {
    fn new(policy: ResponsivenessPolicy, detach_window: Duration) -> Self {
        Self {
            policy,
            detach_window,
            command_probe: None,
            ui_probe: None,
            command_last_answered: None,
            command_probe_unsupported: false,
            ui_probe_unsupported: false,
            command_transport_lost: None,
            ui_transport_lost: None,
            next_probe_at: None,
            ui_busy: None,
            audio: AudioMonitorState::default(),
            status: HealthStatus::Responsive,
            status_key: HealthStatusKey::Responsive,
            intervention: None,
            host_ui_baseline: None,
        }
    }

    /// Drops every old-instance observation while preserving policy.
    /// Called on a successful remint so stale probe/counter evidence
    /// cannot bless or condemn the replacement instance.
    fn reset_runtime(&mut self) {
        self.command_probe = None;
        self.ui_probe = None;
        self.command_last_answered = None;
        self.command_probe_unsupported = false;
        self.ui_probe_unsupported = false;
        self.command_transport_lost = None;
        self.ui_transport_lost = None;
        self.next_probe_at = None;
        self.ui_busy = None;
        self.audio = AudioMonitorState::default();
        self.status = HealthStatus::Responsive;
        self.status_key = HealthStatusKey::Responsive;
        self.intervention = None;
        self.host_ui_baseline = None;
    }
}

/// Per-entry bookkeeping shared by every state — the recipe the next
/// attempt replays, the caller-pushed checkpoint, the episode
/// counters (`failures`/`last_error`) and the cleanup residue
/// (`lingering`) all live across state transitions.
struct Entry {
    /// What the next attempt replays (`watch`/`set_recipe` owned).
    recipe: RestartRecipe,
    /// Caller-registered pre-failure `SaveState` blob — `id`-keyed,
    /// so it applies to every remint unconditionally. Always inside
    /// the `set_checkpoint` bound, so the replayed `RestoreState`
    /// frame always fits `wire::WIRE_MAX_PAYLOAD`.
    checkpoint: Option<Vec<u8>>,
    /// Attempts consumed inside this episode — survives `Restarted`
    /// (restart is not a reset) and clears only on `stable_window`
    /// survival. Give-up fires at `failures >= max_attempts`.
    failures: u32,
    /// The episode's most recent attempt error — the payload source
    /// for `AttemptFailed`/`GaveUp.last_error`.
    last_error: Option<HostError>,
    /// A live minted handle the unwind could not destroy — kept so
    /// it neither leaks nor orphans: `current_handle` exposes it and
    /// every `poll` retries its cleanup (Phase 2). Carried over a
    /// `Pending → Live` transition; cleared by `Ok`/`Err(InvalidHandle)`
    /// (externally destroyed) cleanup or a matching late-death
    /// notification. Single slot: a second residue arriving while the
    /// first stays stuck leaves tracking and is reported as
    /// [`SupervisionEvent::Orphaned`] — see `store_lingering`.
    lingering: Option<PluginHandle>,
    /// Optional independent health monitor. `None` is the pre-existing
    /// crash-only supervision behavior.
    monitor: Option<MonitorState>,
    /// The state machine position.
    state: EntryState,
}

/// The per-entry recovery state machine: `Live → Pending → (Live |
/// GaveUp)`; `GaveUp` is terminal until `unwatch`.
#[derive(Copy, Clone, Debug)]
enum EntryState {
    /// Watched and alive. `healthy_since` is `Some(now)` of the last
    /// `Restarted` success — `None` after `watch` (which takes no
    /// `Instant`; `failures` can only grow through a `Restarted`, so
    /// the reset predicate never evaluates on `None`).
    Live {
        /// The current minted handle — the match set's "current".
        handle: PluginHandle,
        /// Last `Restarted` timestamp, for the `stable_window` check.
        healthy_since: Option<Instant>,
    },
    /// Dead, waiting for its retry window. `next_attempt_at` `None`
    /// means "ready immediately" — the `watch`-adopt path, which
    /// receives no `Instant`; notification-driven entries get
    /// `Some(now)` (first attempt immediate) or `Some(now + delay)`
    /// (post-failure backoff). `failed` is the dead handle —
    /// `Restarted.old`'s echo source — and the match set's "failed".
    Pending {
        /// Earliest `poll`-time the next attempt may issue.
        next_attempt_at: Option<Instant>,
        /// The dead handle this entry is recovering.
        failed: PluginHandle,
    },
    /// Episode budget exhausted — terminal bookkeeping (`unwatch` to
    /// remove). `failures`/`last_error`/`lingering` stay live for
    /// `GaveUp` re-emits and `current_handle` exposure.
    GaveUp,
}

/// Which match-set member `find_watched` hit — the drain handler
/// needs the distinction: only a `Live` current-handle death runs the
/// give-up check, and only a `Lingering` hit clears `lingering`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum MatchKind {
    /// `Live.handle` — the watched current instance died.
    Current,
    /// `Pending.failed` — the already-dead handle reported again
    /// (unreachable under exactly-once delivery, harmless anyway).
    Failed,
    /// `lingering` residue of any state — the cleanup survivor died.
    Lingering,
}

/// Why one attempt failed, plus the minted handle it left for
/// cleanup (`None` when `Instantiate` itself failed — nothing to
/// unwind).
struct AttemptFailure {
    /// The first `Err` of the replay.
    error: HostError,
    /// The handle `Instantiate` minted before the failure, if any.
    minted: Option<PluginHandle>,
}

/// `now >= since + window` with overflow-safe arithmetic — an
/// unrepresentable deadline reads as "not yet past" (the window check
/// stays conservative; `checked_add` never panics on outlier input).
fn deadline_passed(since: Instant, window: Duration, now: Instant) -> bool {
    since
        .checked_add(window)
        .is_some_and(|deadline| now >= deadline)
}

/// `delay(k) = min(base_delay * 2^(k-1), max_delay)` — `k` is the
/// consumed-attempt count (`failures` after increment), so attempt 1
/// waits `base_delay`. The exponent saturates at 31; a
/// `Duration::checked_mul` overflow clamps to `max_delay`.
fn attempt_delay(policy: &RestartPolicy, failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(31);
    // `shift <= 31 < 32` by construction — the shift cannot overflow.
    let factor = 1u32 << shift;
    policy
        .base_delay
        .checked_mul(factor)
        .map_or(policy.max_delay, |delay| delay.min(policy.max_delay))
}

/// Instance-command target extraction for [`Supervisor::execute_monitored`].
/// `Scan`/`Instantiate` are host-scope commands and therefore invalid
/// on the per-entry monitored surface.
fn monitored_target(command: &HostCommand) -> Option<PluginHandle> {
    match command {
        HostCommand::Scan | HostCommand::Instantiate { .. } => None,
        _ => Some(command_handle(command)),
    }
}

impl Supervisor {
    /// Creates a supervisor under `policy`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SupervisionError::InertPolicy`] when
    /// `policy.max_attempts_per_poll` is `0` — an attempt can never
    /// issue, so the supervisor would watch-and-drain forever without
    /// recovering anything. Rejected rather than clamped.
    pub fn new(policy: RestartPolicy) -> Result<Self, SupervisionError> {
        if policy.max_attempts_per_poll == 0 {
            return Err(SupervisionError::InertPolicy);
        }
        Ok(Self {
            entries: BTreeMap::new(),
            next_id: 0,
            policy,
            bound_host: None,
            host_ui_heartbeat: None,
        })
    }

    /// Starts watching `handle` and returns its stable
    /// [`SupervisedId`].
    ///
    /// Validation order: live check (`lifecycle_state` `None` →
    /// `InvalidHandle`), registration check (`Scan` has
    /// `recipe.plugin_id`, else `UnknownPluginId` — proof of
    /// registration only; whether the handle belongs to that plugin
    /// is unverifiable caller responsibility), duplicate check (the
    /// handle already appears in some entry's match set →
    /// `AlreadyWatched`).
    ///
    /// A live handle registers `Live` — note an L0 handle is legal
    /// but inert (L0 never notifies; only the `Failed`-adopt path
    /// below can still recover one). A `Failed` handle is **adopted**
    /// instead: `Destroy` frees its slot (dropping any still-queued
    /// `InstanceFailed` with it — no double recovery), then the entry
    /// registers `Pending { next_attempt_at: None }` so the next
    /// `poll` issues an attempt immediately even if the caller
    /// already consumed the notification — or gives up immediately
    /// when the episode's attempt budget is already exhausted
    /// (`max_attempts = 0`: adoption skipped the drain's give-up
    /// gate, so `poll` applies the `failures >= max_attempts` check
    /// before issuing and reports `GaveUp { attempts: 0, .. }`).
    /// A `Destroy` error is absorbed — adoption continues, the slot
    /// release is best-effort.
    ///
    /// The first host-receiving call binds `bound_host`; later calls
    /// on a different host are rejected `Err(WrongHost)`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SupervisionError`] — `WrongHost`/`InvalidHandle`/
    /// `UnknownPluginId`/`AlreadyWatched` per the checks above.
    pub fn watch(
        &mut self,
        host: &mut PluginHost,
        handle: PluginHandle,
        recipe: RestartRecipe,
    ) -> Result<SupervisedId, SupervisionError> {
        self.watch_inner(host, handle, recipe, None)
    }

    /// [`Supervisor::watch`] plus independent non-RT responsiveness
    /// monitoring. The monitor observes command IPC, audio completion
    /// progress and optionally the plugin UI pump / host UI heartbeat;
    /// process death remains the notification/terminal observation.
    /// It is meaningful for L1 audio instances. L0 handles remain
    /// legal but the probes answer `Unsupported` and no process exists
    /// to terminate independently.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// Same validation as [`Supervisor::watch`].
    pub fn watch_with_monitor(
        &mut self,
        host: &mut PluginHost,
        handle: PluginHandle,
        recipe: RestartRecipe,
        policy: ResponsivenessPolicy,
    ) -> Result<SupervisedId, SupervisionError> {
        self.watch_with_monitor_and_detach_window(host, handle, recipe, policy, Duration::ZERO)
    }

    /// [`Supervisor::watch_with_monitor`] plus a bounded post-detection
    /// window during which the operation gate is already restricted but
    /// lifecycle teardown has not started. The host UI owner can use that
    /// window to attempt a safe detach/retirement outside the supervisor.
    /// The window never waits for detach success: once it expires the
    /// normal bounded graceful/forced termination sequence proceeds
    /// regardless. `0` is exactly [`Supervisor::watch_with_monitor`].
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// Same validation as [`Supervisor::watch`].
    pub fn watch_with_monitor_and_detach_window(
        &mut self,
        host: &mut PluginHost,
        handle: PluginHandle,
        recipe: RestartRecipe,
        policy: ResponsivenessPolicy,
        detach_window: Duration,
    ) -> Result<SupervisedId, SupervisionError> {
        self.watch_inner(host, handle, recipe, Some((policy, detach_window)))
    }

    fn watch_inner(
        &mut self,
        host: &mut PluginHost,
        handle: PluginHandle,
        recipe: RestartRecipe,
        monitor_policy: Option<(ResponsivenessPolicy, Duration)>,
    ) -> Result<SupervisedId, SupervisionError> {
        self.bind_host(host)?;
        let state = host
            .lifecycle_state(handle)
            .ok_or(SupervisionError::InvalidHandle)?;
        Self::scan_plugin_id(host, &recipe.plugin_id)?;
        if self.find_watched(handle).is_some() {
            return Err(SupervisionError::AlreadyWatched);
        }
        let state = if state == LifecycleState::Failed {
            // Adopt: free the failed slot — its still-queued
            // `InstanceFailed` drops with it, so no later drain can
            // double-recover this handle. `Err` absorbed (e.g. an
            // external `Destroy` already freed it) — the caller's
            // intent is recovery, freeing is best-effort.
            let _ = host.execute(HostCommand::Destroy { handle });
            EntryState::Pending {
                next_attempt_at: None,
                failed: handle,
            }
        } else {
            EntryState::Live {
                handle,
                healthy_since: None,
            }
        };
        let id = SupervisedId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.insert(
            id,
            Entry {
                recipe,
                checkpoint: None,
                failures: 0,
                last_error: None,
                lingering: None,
                monitor: monitor_policy
                    .map(|(policy, detach_window)| MonitorState::new(policy, detach_window)),
                state,
            },
        );
        Ok(id)
    }

    /// Removes the entry and returns the handle the caller should
    /// keep managing — `Some(current)` for `Live`, `Some(lingering)`
    /// for `Pending`/`GaveUp` carrying cleanup residue, `None` for an
    /// unknown id or a residue-free entry. The returned instance is
    /// **not** destroyed (supervision stops, the instance lives on —
    /// `Destroy`/salvage is the caller's call). `None` alone cannot
    /// distinguish "unknown id" from "no live handle" — query
    /// [`Supervisor::current_handle`] first if that matters.
    ///
    /// A `Live` entry can still carry lingering cleanup residue —
    /// returning the current handle abandons it to the caller's own
    /// bookkeeping (only one handle can be returned): the residue
    /// stays live and leaves tracking entirely, so a late death
    /// arrives as [`SupervisionEvent::Unsupervised`].
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn unwatch(&mut self, id: SupervisedId) -> Option<PluginHandle> {
        let entry = self.entries.remove(&id)?;
        match entry.state {
            EntryState::Live { handle, .. } => Some(handle),
            _ => entry.lingering,
        }
    }

    /// Replaces `id`'s recipe wholesale — the `plugin_id` passes the
    /// same `Scan` registration check `watch` performs.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SupervisionError::WrongHost`] on a foreign host,
    /// [`SupervisionError::NotWatched`] for an unknown id,
    /// [`SupervisionError::UnknownPluginId`] for an unregistered id.
    pub fn set_recipe(
        &mut self,
        host: &mut PluginHost,
        id: SupervisedId,
        recipe: RestartRecipe,
    ) -> Result<(), SupervisionError> {
        self.bind_host(host)?;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(SupervisionError::NotWatched)?;
        Self::scan_plugin_id(host, &recipe.plugin_id)?;
        entry.recipe = recipe;
        Ok(())
    }

    /// Registers the caller's pre-failure `SaveState` blob for `id` —
    /// applied by `RestoreState` on every subsequent recovery (`id`-
    /// keyed, so reminted handles inherit it). `Failed` makes
    /// `SaveState` impossible, so checkpointing is push-only: the
    /// caller decides save timing (the supervisor never runs
    /// `SaveState` inside `poll`).
    ///
    /// **RT contract:** non-RT only — stores the blob.
    ///
    /// # Errors
    ///
    /// [`SupervisionError::NotWatched`] for an unknown id — the entry
    /// lookup runs first, the same validation order `set_recipe`
    /// applies. [`SupervisionError::CheckpointTooLarge`] when the
    /// blob cannot fit one `RestoreState` frame — rejected before
    /// the wire so an oversized frame never kills the child;
    /// `SaveState` output itself already fits the shared codec bound.
    pub fn set_checkpoint(
        &mut self,
        id: SupervisedId,
        bytes: Vec<u8>,
    ) -> Result<(), SupervisionError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(SupervisionError::NotWatched)?;
        if bytes.len().saturating_add(WIRE_COMMAND_ENVELOPE) > wire::WIRE_MAX_PAYLOAD as usize {
            return Err(SupervisionError::CheckpointTooLarge);
        }
        entry.checkpoint = Some(bytes);
        Ok(())
    }

    /// Drops `id`'s registered checkpoint — later recoveries skip
    /// `RestoreState`. Returns whether a checkpoint existed;
    /// `false` for an unknown id.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn clear_checkpoint(&mut self, id: SupervisedId) -> bool {
        self.entries
            .get_mut(&id)
            .is_some_and(|entry| entry.checkpoint.take().is_some())
    }

    /// The handle the caller may still act on: `Some(current)` for
    /// `Live` (current wins over lingering residue — residue is an
    /// internal cleanup concern), `Some(lingering)` for
    /// `Pending`/`GaveUp` carrying a live cleanup survivor so the
    /// caller can `Destroy`/salvage it instead of orphaning it,
    /// `None` otherwise.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn current_handle(&self, id: SupervisedId) -> Option<PluginHandle> {
        let entry = self.entries.get(&id)?;
        match entry.state {
            EntryState::Live { handle, .. } => Some(handle),
            _ => entry.lingering,
        }
    }

    /// Records one host UI heartbeat. Only callers that enable
    /// `host_ui_timeout` need to call this; GUI-less runners and
    /// non-GUI hosts are valid with no heartbeat at all.
    ///
    /// **RT contract:** non-RT only.
    pub fn note_host_ui_heartbeat(&mut self, now: Instant) {
        self.host_ui_heartbeat = Some(now);
    }

    /// Declares or clears plugin UI initialization/modal activity.
    /// The declaration is evidence supplied by the host UI owner, not
    /// a plugin-side proof; it suppresses UI-hang attribution only for
    /// the policy's bounded `busy_grace`.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SupervisionError::NotWatched`] for an unknown id.
    pub fn note_plugin_ui_activity(
        &mut self,
        id: SupervisedId,
        activity: Option<PluginUiActivity>,
        now: Instant,
    ) -> Result<(), SupervisionError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(SupervisionError::NotWatched)?;
        if let Some(monitor) = &mut entry.monitor {
            monitor.ui_busy = activity.map(|kind| (kind, now));
        }
        Ok(())
    }

    /// Updates the visibility value used for the no-op UI pump
    /// challenge. Call this after an intentional visibility change;
    /// otherwise the probe itself could alter the UI and stop being a
    /// pure challenge.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    ///
    /// [`SupervisionError::NotWatched`] for an unknown id.
    pub fn set_plugin_ui_probe_visibility(
        &mut self,
        id: SupervisedId,
        visible: bool,
    ) -> Result<(), SupervisionError> {
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(SupervisionError::NotWatched)?;
        if let Some(monitor) = &mut entry.monitor
            && monitor.policy.plugin_ui_visible.is_some()
        {
            monitor.policy.plugin_ui_visible = Some(visible);
        }
        Ok(())
    }

    /// The latest typed health classification for a monitored entry —
    /// `None` for an unknown or unmonitored id.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn health_status(&self, id: SupervisedId) -> Option<HealthStatus> {
        self.entries
            .get(&id)
            .and_then(|entry| entry.monitor.as_ref())
            .map(|monitor| monitor.status)
    }

    /// Whether new non-teardown operations are currently restricted
    /// by an active intervention — `None` for an unknown id.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn operation_gate(&self, id: SupervisedId) -> Option<OperationGate> {
        let entry = self.entries.get(&id)?;
        Some(
            if entry
                .monitor
                .as_ref()
                .is_some_and(|monitor| monitor.intervention.is_some())
            {
                OperationGate::Restricted
            } else {
                OperationGate::Open
            },
        )
    }

    /// Executes one instance command under the entry's operation
    /// gate. During an active intervention only teardown verbs
    /// (`StopProcessing`/`Deactivate`/`CloseGui`/`Destroy`) pass; new
    /// work is rejected before it can enter a wedged runner. Host
    /// scope commands and commands for another handle are rejected as
    /// `InvalidCommand` so attribution cannot be laundered through the
    /// wrong entry.
    ///
    /// This wrapper also keeps the monitor's UI-visibility challenge
    /// state synchronized after successful visibility changes. Direct
    /// `PluginHost::execute` remains available but bypasses both the
    /// gate and that bookkeeping.
    ///
    /// **RT contract:** non-RT only — the underlying command may wait.
    ///
    /// # Errors
    ///
    /// [`MonitoredCommandError`] for binding, target, restriction or
    /// underlying host failures.
    pub fn execute_monitored(
        &mut self,
        host: &mut PluginHost,
        id: SupervisedId,
        command: HostCommand,
    ) -> Result<HostReply, MonitoredCommandError> {
        self.bind_host(host)
            .map_err(|_| MonitoredCommandError::WrongHost)?;
        let target = monitored_target(&command).ok_or(MonitoredCommandError::InvalidCommand)?;
        let (current, restricted) = {
            let entry = self
                .entries
                .get(&id)
                .ok_or(MonitoredCommandError::NotWatched)?;
            let EntryState::Live { handle, .. } = entry.state else {
                return Err(MonitoredCommandError::InvalidCommand);
            };
            let restricted = entry
                .monitor
                .as_ref()
                .is_some_and(|monitor| monitor.intervention.is_some());
            (handle, restricted)
        };
        if target != current {
            return Err(MonitoredCommandError::InvalidCommand);
        }
        let teardown = matches!(
            command,
            HostCommand::StopProcessing { .. }
                | HostCommand::Deactivate { .. }
                | HostCommand::CloseGui { .. }
                | HostCommand::Destroy { .. }
        );
        if restricted && !teardown {
            return Err(MonitoredCommandError::Restricted);
        }
        let visibility = match command {
            HostCommand::SetGuiVisibility { visible, .. } => Some(visible),
            _ => None,
        };
        let result = host.execute(command).map_err(MonitoredCommandError::Host)?;
        if let Some(visible) = visibility
            && let Some(monitor) = self
                .entries
                .get_mut(&id)
                .and_then(|entry| entry.monitor.as_mut())
            && monitor.policy.plugin_ui_visible.is_some()
        {
            monitor.policy.plugin_ui_visible = Some(visible);
        }
        Ok(result)
    }

    /// One supervision tick: host-binding check → notification drain
    /// → monitor observation/intervention → `stable_window` sweep +
    /// lingering cleanup retry → capped
    /// attempt issuance, returning every [`SupervisionEvent`] raised.
    ///
    /// Inject `Instant::now()` (or a test value) from the caller's
    /// non-RT control loop; `now` must be non-decreasing — deadlines
    /// resolve at `poll` granularity, so a backwards `now` only warps
    /// backoff/window decisions (caller contract, unchecked).
    /// Attempts a `max_attempts_per_poll` cap leaves pending emit no
    /// event until their attempt runs (`current_handle` observes the
    /// `Pending` state as `None`, or `Some(lingering)` while cleanup
    /// residue is still carried).
    ///
    /// **WARNING — sole drain point:** this call is the bound host's
    /// only `try_recv_notification` drain. Draining notifications
    /// outside `poll` loses a watched `InstanceFailed` — the entry
    /// then points at a dead instance while stuck `Live` and neither
    /// recovers nor gives up (silent unrecoverable loss). Unwatched
    /// handles are never lost either way: they pass through as
    /// [`SupervisionEvent::Unsupervised`].
    ///
    /// A foreign host yields [`SupervisionEvent::WrongHost`] only —
    /// nothing is drained, reset or attempted on it.
    ///
    /// **RT contract:** non-RT only — commands wait on replies.
    #[must_use]
    pub fn poll(&mut self, host: &mut PluginHost, now: Instant) -> Vec<SupervisionEvent> {
        let mut events = Vec::new();
        // Phase 0 — host binding: the first host-receiving call
        // records the address; a mismatch rejects without touching
        // the foreign host (its queue belongs to another drainer).
        if self.bind_host(host).is_err() {
            events.push(SupervisionEvent::WrongHost);
            return events;
        }
        // Phase 1 — notification drain: the bound host's sole drain
        // point (`try_recv_notification` also runs the endpoint-leg
        // housekeeping drain).
        while let Some(notification) = host.try_recv_notification() {
            if let Some(event) = self.handle_notification(host, now, notification) {
                events.push(event);
            }
        }
        // Monitor phase — independent non-RT observation of live
        // entries. A confirmed termination may move an entry to
        // `Pending` before the normal attempt phase below.
        self.evaluate_monitors(host, now, &mut events);
        // Phase 2 — `stable_window` sweep on `Live` entries + lingering
        // cleanup retry. The drain already applied the same reset
        // predicate to entries its notifications touched (a death
        // notification moves `Live` out of this sweep's reach), so a
        // plain sweep over the survivors is enough — the reset is
        // idempotent.
        for entry in self.entries.values_mut() {
            if let EntryState::Live {
                healthy_since: Some(since),
                ..
            } = entry.state
                && entry.failures > 0
                && deadline_passed(since, self.policy.stable_window, now)
            {
                entry.failures = 0;
                entry.last_error = None;
            }
            if let Some(handle) = entry.lingering {
                match Self::cleanup_instance(host, handle) {
                    Ok(()) | Err(HostError::InvalidHandle) => entry.lingering = None,
                    Err(_) => {}
                }
            }
        }
        // Phase 3 — attempt issuance (`issue_attempts` owns the ready
        // sort, the `max_attempts_per_poll` budget and the per-entry
        // replay bookkeeping).
        self.issue_attempts(host, now, &mut events);
        events
    }

    /// Evaluates every monitored live entry. This is the non-RT
    /// observer phase: probes are polled/started without blocking,
    /// audio counter progress is compared, host-UI evidence is only a
    /// confounding input, and an attributed fault enters the ordered
    /// termination path. It runs on the same caller thread as the rest
    /// of `poll`, never on a monitor-owned runtime.
    fn evaluate_monitors(
        &mut self,
        host: &mut PluginHost,
        now: Instant,
        events: &mut Vec<SupervisionEvent>,
    ) {
        let ids: Vec<SupervisedId> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| {
                (matches!(entry.state, EntryState::Live { .. }) && entry.monitor.is_some())
                    .then_some(*id)
            })
            .collect();
        for id in ids {
            self.evaluate_monitor(host, id, now, events);
        }
    }

    fn evaluate_monitor(
        &mut self,
        host: &mut PluginHost,
        id: SupervisedId,
        now: Instant,
        events: &mut Vec<SupervisionEvent>,
    ) {
        let host_ui_heartbeat = self.host_ui_heartbeat;
        let Some(entry) = self.entries.get_mut(&id) else {
            return;
        };
        let EntryState::Live { handle, .. } = entry.state else {
            return;
        };
        if entry.monitor.is_none() {
            return;
        }

        // A forced intervention never advances on the kill request
        // or terminal convergence alone. Only the notification whose
        // payload carries the driver's reaped exit status permits
        // `Destroy`/generation revocation.
        if evaluate_intervention(host, entry, id, now, events) {
            return;
        }

        let (evaluation, changed) = {
            let Some(monitor) = entry.monitor.as_mut() else {
                return;
            };
            let evidence = gather_monitor_evidence(host, monitor, handle, now, host_ui_heartbeat);
            let evaluation = classify_monitor_evidence(monitor, &evidence, now);
            if evaluation.terminal.is_some() && host.observe_runner_exit(handle) {
                return;
            }
            let key = health_key(evaluation.status);
            let changed = key != monitor.status_key;
            monitor.status = evaluation.status;
            monitor.status_key = key;
            (evaluation, changed)
        };
        if changed {
            events.push(SupervisionEvent::HealthChanged {
                id,
                status: evaluation.status,
            });
        }
        if let Some((fault, _elapsed)) = evaluation.terminal {
            begin_monitor_recovery(host, entry, id, now, fault, events);
        }
    }

    /// Phase 3 of [`Supervisor::poll`] — ready `Pending` entries
    /// (`None` deadline = immediate, else `now >= next_attempt_at`)
    /// run in `(next_attempt_at, id)` order — `None` sorts first —
    /// capped at `max_attempts_per_poll`; overflow stays `Pending`
    /// for the next poll with no event.
    fn issue_attempts(
        &mut self,
        host: &mut PluginHost,
        now: Instant,
        events: &mut Vec<SupervisionEvent>,
    ) {
        let mut ready: Vec<(Option<Instant>, SupervisedId)> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| match entry.state {
                EntryState::Pending {
                    next_attempt_at, ..
                } if next_attempt_at.is_none_or(|deadline| now >= deadline) => {
                    Some((next_attempt_at, *id))
                }
                _ => None,
            })
            .collect();
        ready.sort_unstable();
        let mut budget = self.policy.max_attempts_per_poll;
        for (_deadline, id) in ready {
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            let EntryState::Pending { failed, .. } = entry.state else {
                continue;
            };
            // An episode already at the attempt cap gives up without
            // issuing — reachable only through the `watch` adopt path,
            // which enters `Pending` without passing the drain's
            // give-up gate (drain-admitted `Pending` always has
            // `failures < max_attempts`). Under `max_attempts = 0` an
            // adopted `failures = 0` entry lands here and reports the
            // same `GaveUp { 0, None }` the drain produces. Emitted
            // before/outside the budget: no attempt is issued, so the
            // `max_attempts_per_poll` cap does not apply.
            if entry.failures >= self.policy.max_attempts {
                entry.state = EntryState::GaveUp;
                events.push(SupervisionEvent::GaveUp {
                    id,
                    attempts: entry.failures,
                    last_error: entry.last_error,
                });
                continue;
            }
            if budget == 0 {
                break;
            }
            budget -= 1;
            match Self::attempt(host, entry) {
                Ok((new, restored)) => {
                    entry.state = EntryState::Live {
                        handle: new,
                        healthy_since: Some(now),
                    };
                    if let Some(monitor) = entry.monitor.as_mut() {
                        monitor.reset_runtime();
                    }
                    events.push(SupervisionEvent::Restarted {
                        id,
                        old: failed,
                        new,
                        bounds: entry.recipe.endpoint_bounds,
                        restored,
                    });
                }
                Err(AttemptFailure { error, minted }) => {
                    entry.failures = entry.failures.saturating_add(1);
                    entry.last_error = Some(error);
                    if let Some(minted) = minted
                        && let Some(orphan) = Self::unwind_minted(host, entry, minted)
                    {
                        events.push(SupervisionEvent::Orphaned { id, handle: orphan });
                    }
                    if entry.failures >= self.policy.max_attempts {
                        entry.state = EntryState::GaveUp;
                        events.push(SupervisionEvent::GaveUp {
                            id,
                            attempts: entry.failures,
                            last_error: entry.last_error,
                        });
                    } else {
                        let next = now
                            .checked_add(attempt_delay(&self.policy, entry.failures))
                            .unwrap_or(now);
                        entry.state = EntryState::Pending {
                            next_attempt_at: Some(next),
                            failed,
                        };
                        events.push(SupervisionEvent::AttemptFailed {
                            id,
                            attempt: entry.failures,
                            error,
                        });
                    }
                }
            }
        }
    }

    /// The 1 `Supervisor` = 1 `PluginHost` binding: the first
    /// host-receiving call records the host's address as a `usize`
    /// (a raw pointer would break `Send`/`Sync`); later foreign hosts
    /// are the defined rejection `WrongHost`.
    fn bind_host(&mut self, host: &PluginHost) -> Result<(), SupervisionError> {
        let key = std::ptr::from_ref(host) as usize;
        match self.bound_host {
            None => {
                self.bound_host = Some(key);
                Ok(())
            }
            Some(bound) if bound == key => Ok(()),
            Some(_) => Err(SupervisionError::WrongHost),
        }
    }

    /// `recipe.plugin_id` ∈ `Scan` — proof of registration only.
    /// `Scan` cannot fail on the composite surface, so an `Err` or a
    /// non-`Scanned` reply still lands on the defined rejection.
    fn scan_plugin_id(host: &mut PluginHost, plugin_id: &str) -> Result<(), SupervisionError> {
        let Ok(HostReply::Scanned(descriptors)) = host.execute(HostCommand::Scan) else {
            return Err(SupervisionError::UnknownPluginId);
        };
        if descriptors.iter().any(|d| d.id == plugin_id) {
            Ok(())
        } else {
            Err(SupervisionError::UnknownPluginId)
        }
    }

    /// Looks up which entry (if any) claims `handle` — the match set
    /// is `Live.handle` (current), `Pending.failed` and any state's
    /// `lingering`; `GaveUp` entries match only via `lingering`.
    fn find_watched(&self, handle: PluginHandle) -> Option<(SupervisedId, MatchKind)> {
        self.entries.iter().find_map(|(id, entry)| {
            let kind = match entry.state {
                EntryState::Live {
                    handle: current, ..
                } if current == handle => MatchKind::Current,
                EntryState::Pending { failed, .. } if failed == handle => MatchKind::Failed,
                _ if entry.lingering == Some(handle) => MatchKind::Lingering,
                _ => return None,
            };
            Some((*id, kind))
        })
    }

    /// Phase-1 handler for one drained notification — separated from
    /// the `try_recv_notification` loop so unit tests can drive it
    /// directly (an L0 host never produces `InstanceFailed` — the
    /// queue carries L1 `Failed` transitions only). Returns the single
    /// event the notification can raise, if any.
    fn handle_notification(
        &mut self,
        host: &mut PluginHost,
        now: Instant,
        notification: HostNotification,
    ) -> Option<SupervisionEvent> {
        // `#[allow]` instead of `#[expect]`: `HostNotification` is
        // `#[non_exhaustive]`, so this let-else is irrefutable only
        // while `InstanceFailed` stays the sole variant — a future
        // variant makes the `else` live and must pass through as
        // `Unsupervised`, not break the build.
        // Ordinary watched failures never branch on `ChildExit`; the
        // monitor-owned path uses it because only a reaped status is
        // death confirmation. A status-unknown flush is not.
        #[allow(irrefutable_let_patterns)]
        let HostNotification::InstanceFailed { handle, exit, .. } = notification else {
            return Some(SupervisionEvent::Unsupervised { notification });
        };
        let Some((id, kind)) = self.find_watched(handle) else {
            // Not watched — pass through: `poll` is the sole drain
            // point, so every notification must still reach someone.
            return Some(SupervisionEvent::Unsupervised { notification });
        };
        // A monitor-initiated forced termination owns this death:
        // its entry must keep the slot valid until this notification's
        // reaped-status evidence lets the monitor phase emit
        // `TerminationConfirmed`. Ordinary crashes keep the existing
        // immediate best-effort slot release.
        let monitor_owned = kind == MatchKind::Current
            && self.entries.get(&id).is_some_and(|entry| {
                entry.monitor.as_ref().is_some_and(|monitor| {
                    monitor.intervention.as_ref().is_some_and(|intervention| {
                        matches!(
                            intervention.phase,
                            InterventionPhase::ForcedTermination { .. }
                        )
                    })
                })
            });
        if !monitor_owned {
            // The failed/cleanup handle's slot is freed unconditionally —
            // `Err` is absorbed: an external `Destroy` may already have
            // freed it, and recovery is decided by the notification, not
            // by this cleanup racing.
            let _ = host.execute(HostCommand::Destroy { handle });
        }
        let max_attempts = self.policy.max_attempts;
        let stable_window = self.policy.stable_window;
        let entry = self.entries.get_mut(&id)?;
        match kind {
            MatchKind::Current => {
                let EntryState::Live { healthy_since, .. } = entry.state else {
                    return None; // unreachable — `Current` implies `Live`
                };
                if monitor_owned {
                    if (exit.code.is_some() || exit.signal.is_some())
                        && let Some(intervention) = entry
                            .monitor
                            .as_mut()
                            .and_then(|monitor| monitor.intervention.as_mut())
                        && let InterventionPhase::ForcedTermination {
                            death_confirmed, ..
                        } = &mut intervention.phase
                    {
                        *death_confirmed = true;
                    }
                    return None;
                }
                // Episode reset runs BEFORE the give-up check — a
                // sporadic crash landing past `stable_window` must not
                // carry a stale episode's `failures` into `GaveUp`.
                if let Some(since) = healthy_since
                    && deadline_passed(since, stable_window, now)
                {
                    entry.failures = 0;
                    entry.last_error = None;
                }
                if entry.failures >= max_attempts {
                    entry.state = EntryState::GaveUp;
                    Some(SupervisionEvent::GaveUp {
                        id,
                        attempts: entry.failures,
                        last_error: entry.last_error,
                    })
                } else {
                    entry.state = EntryState::Pending {
                        next_attempt_at: Some(now),
                        failed: handle,
                    };
                    None
                }
            }
            // `Pending.failed` reporting again — the entry already
            // destroyed/recovered this handle; the idempotent
            // `Destroy` above is all it needs (state unchanged).
            MatchKind::Failed => None,
            MatchKind::Lingering => {
                // Only a lingering match clears the residue — clearing
                // on a current/failed match would orphan the real
                // survivor.
                entry.lingering = None;
                match entry.state {
                    // The last live residue of a `GaveUp` entry died —
                    // re-emit so the caller sees `current_handle`
                    // change, with identical `attempts`/`last_error`
                    // (`(id, attempts)` dedupes against the first).
                    EntryState::GaveUp => Some(SupervisionEvent::GaveUp {
                        id,
                        attempts: entry.failures,
                        last_error: entry.last_error,
                    }),
                    _ => None,
                }
            }
        }
    }

    /// One recovery attempt: `Instantiate` → `Initialize` →
    /// `RestoreState` (checkpoint; `Err(Unsupported)` skips, other
    /// `Err` fails) → `Activate` (`config: Some`) → `StartProcessing`
    /// (`config: Some` + `start_processing`). `RestoreState` runs
    /// before `Activate` so `prepare` sees the restored state, and
    /// needs no lifecycle gate.
    fn attempt(
        host: &mut PluginHost,
        entry: &Entry,
    ) -> Result<(PluginHandle, RestoreOutcome), AttemptFailure> {
        let new = match host.execute(HostCommand::Instantiate {
            plugin_id: entry.recipe.plugin_id.clone(),
        }) {
            Ok(HostReply::Instantiated { handle }) => handle,
            // `Instantiate` replies only `Instantiated` — anything
            // else violates the public surface contract.
            Ok(_) => unreachable!("Instantiate replies only Instantiated"),
            Err(error) => {
                // Nothing minted — no cleanup owed.
                return Err(AttemptFailure {
                    error,
                    minted: None,
                });
            }
        };
        if let Err(error) = host.execute(HostCommand::Initialize { handle: new }) {
            return Err(AttemptFailure {
                error,
                minted: Some(new),
            });
        }
        let mut restored = RestoreOutcome::NotRequested;
        if let Some(bytes) = &entry.checkpoint {
            // `bytes` passed the `set_checkpoint` bound, so the frame
            // always fits `wire::WIRE_MAX_PAYLOAD`.
            match host.execute(HostCommand::RestoreState {
                handle: new,
                bytes: bytes.clone(),
            }) {
                Ok(_) => restored = RestoreOutcome::Applied,
                // State-less plugins skip the restore without burning
                // the attempt; the checkpoint stays registered.
                Err(HostError::Unsupported) => restored = RestoreOutcome::Skipped,
                Err(error) => {
                    return Err(AttemptFailure {
                        error,
                        minted: Some(new),
                    });
                }
            }
        }
        if let Some(config) = entry.recipe.config {
            if let Err(error) = host.execute(HostCommand::Activate {
                handle: new,
                config,
            }) {
                return Err(AttemptFailure {
                    error,
                    minted: Some(new),
                });
            }
            if entry.recipe.start_processing
                && let Err(error) = host.execute(HostCommand::StartProcessing { handle: new })
            {
                return Err(AttemptFailure {
                    error,
                    minted: Some(new),
                });
            }
        }
        Ok((new, restored))
    }

    /// Monitor-owned graceful teardown. Unlike
    /// [`Self::cleanup_instance`], every wire wait is independent of the
    /// destructive post-mint command timeout: exhausting the bounded
    /// wait returns `Err` so the caller can make an explicit forced-kill
    /// decision, instead of the timeout itself converging the child.
    /// The whole stop/deactivate/destroy sequence shares one budget.
    fn cleanup_instance_monitored(
        host: &mut PluginHost,
        handle: PluginHandle,
        timeout: Duration,
    ) -> Result<(), HostError> {
        let started = Instant::now();
        let remaining = || {
            timeout
                .checked_sub(started.elapsed())
                .unwrap_or(Duration::ZERO)
        };
        match host.lifecycle_state(handle) {
            None | Some(LifecycleState::Destroyed) => return Ok(()),
            Some(LifecycleState::Processing) => {
                host.execute_l1_teardown_timed(handle, wire::Command::StopProcessing, remaining())?;
                host.execute_l1_teardown_timed(handle, wire::Command::Deactivate, remaining())?;
            }
            Some(LifecycleState::Activated) => {
                host.execute_l1_teardown_timed(handle, wire::Command::Deactivate, remaining())?;
            }
            Some(_) => {}
        }
        host.execute_l1_teardown_timed(handle, wire::Command::DestroyInstance, remaining())?;
        host.destroy_after_wire_teardown(handle)
    }

    /// Best-effort destroy of a minted handle after a failed attempt:
    /// the lifecycle mirror picks the unwind chain — `Processing`
    /// steps `StopProcessing` → `Deactivate` → `Destroy`, `Activated`
    /// steps `Deactivate` → `Destroy`, `Created`/`Initialized`/`Failed`
    /// (and any future state, conservatively) go straight to
    /// `Destroy`. The first `Err` aborts the chain.
    fn cleanup_instance(host: &mut PluginHost, handle: PluginHandle) -> Result<(), HostError> {
        let destroy =
            |host: &mut PluginHost| host.execute(HostCommand::Destroy { handle }).map(|_| ());
        match host.lifecycle_state(handle) {
            // Gone (or beyond the mirror's live vocabulary) — nothing
            // owed.
            None | Some(LifecycleState::Destroyed) => Ok(()),
            Some(LifecycleState::Activated) => {
                host.execute(HostCommand::Deactivate { handle })?;
                destroy(host)
            }
            Some(LifecycleState::Processing) => {
                host.execute(HostCommand::StopProcessing { handle })?;
                host.execute(HostCommand::Deactivate { handle })?;
                destroy(host)
            }
            // `Created`/`Initialized`/`Failed` and any future variant
            // — `Destroy` directly; an illegal transition's `Err`
            // keeps it as residue instead of forcing it.
            Some(_) => destroy(host),
        }
    }

    /// Runs [`Self::cleanup_instance`] on a failed attempt's minted
    /// handle; a persistent `Err` keeps it as `lingering` (exposed via
    /// `current_handle`, retried every Phase 2), while
    /// `Ok`/`Err(InvalidHandle)` — already freed externally — leaves
    /// nothing to track. Returns the live handle that could not be
    /// tracked, if any — see [`Self::store_lingering`].
    fn unwind_minted(
        host: &mut PluginHost,
        entry: &mut Entry,
        minted: PluginHandle,
    ) -> Option<PluginHandle> {
        match Self::cleanup_instance(host, minted) {
            Ok(()) | Err(HostError::InvalidHandle) => None,
            Err(_) => Self::store_lingering(host, entry, minted),
        }
    }

    /// Tracks `handle` as the entry's cleanup residue. `lingering`
    /// holds one handle, so a residue already recorded gets one
    /// inline retry first — freed, the new failure takes the slot;
    /// still stuck, the oldest outstanding stays tracked (FIFO) and
    /// the newer live handle is left to the caller's own bookkeeping —
    /// a double unwind-failure corner, not the design's normal path.
    /// Returns that dropped handle so the caller can surface it as
    /// [`SupervisionEvent::Orphaned`]; `None` when `handle` was
    /// stored or already tracked.
    fn store_lingering(
        host: &mut PluginHost,
        entry: &mut Entry,
        handle: PluginHandle,
    ) -> Option<PluginHandle> {
        match entry.lingering {
            None => {
                entry.lingering = Some(handle);
                None
            }
            Some(old) if old == handle => None,
            Some(old) => match Self::cleanup_instance(host, old) {
                Ok(()) | Err(HostError::InvalidHandle) => {
                    entry.lingering = Some(handle);
                    None
                }
                Err(_) => Some(handle),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{ChildStdin, Command, ExitStatus, Stdio};

    use ruviform_audio_core::SampleRate;
    use ruviform_plugin_core::{
        BufferView, BufferViewMut, EventList, FailureCause, ParamInfo, PluginDescriptor,
        PluginProcessor, PrepareError, ProcessContext, ProcessResult, TransportInfo,
    };
    use static_assertions::{assert_impl_all, assert_not_impl_any};

    use super::*;
    use crate::l1::{L1Child, L1Instance};
    use crate::{ChildExit, ErasedPlugin, Plugin, PluginFactory, erase};

    // `Send`/`Sync` witnesses (test-spec §型・語彙 witness): the
    // supervisor holds only sendable data (`usize` binding, plain
    // bookkeeping) so it stays `Send`/`Sync`-able while the host it
    // borrows keeps `!Send`/`!Sync`. `SupervisionError` pins `Copy`.
    assert_impl_all!(Supervisor: Send, Sync);
    assert_impl_all!(SupervisionError: Copy);
    assert_not_impl_any!(PluginHost: Send, Sync);

    const PID: &str = "org.ruviform.test.supervisor";
    const PID_B: &str = "org.ruviform.test.supervisor.b";

    const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
        id: PID,
        name: "Supervisor Test",
        vendor: "Ruviform",
        version: "0.1.0",
        features: &[],
    };

    const DESCRIPTOR_B: PluginDescriptor = PluginDescriptor {
        id: PID_B,
        ..DESCRIPTOR
    };

    /// Minimal fixture plugin: `prepare`/`restore_state` outcomes are
    /// injection points, `process` is an inert `Continue` stub.
    struct TestPlugin {
        descriptor: PluginDescriptor,
        fail_prepare: bool,
        restore: Result<(), HostError>,
    }

    impl PluginProcessor for TestPlugin {
        fn prepare(
            &mut self,
            _config: &ProcessConfig,
            _context: &mut ProcessContext,
        ) -> Result<(), PrepareError> {
            if self.fail_prepare {
                Err(PrepareError::ActivationFailed)
            } else {
                Ok(())
            }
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

    impl Plugin for TestPlugin {
        fn descriptor(&self) -> PluginDescriptor {
            self.descriptor
        }

        fn params(&self) -> &[ParamInfo] {
            &[]
        }

        fn restore_state(&mut self, _state: &[u8]) -> Result<(), HostError> {
            self.restore
        }
    }

    struct TestFactory {
        descriptor: PluginDescriptor,
        fail_prepare: bool,
        restore: Result<(), HostError>,
    }

    impl PluginFactory for TestFactory {
        fn descriptor(&self) -> PluginDescriptor {
            self.descriptor
        }

        fn create(&self) -> Box<dyn ErasedPlugin> {
            erase(TestPlugin {
                descriptor: self.descriptor,
                fail_prepare: self.fail_prepare,
                restore: self.restore,
            })
        }
    }

    fn host_with(
        descriptor: PluginDescriptor,
        restore: Result<(), HostError>,
        fail_prepare: bool,
    ) -> PluginHost {
        let mut host = PluginHost::new();
        host.register_factory(Box::new(TestFactory {
            descriptor,
            fail_prepare,
            restore,
        }));
        host
    }

    fn default_host() -> PluginHost {
        host_with(DESCRIPTOR, Ok(()), false)
    }

    fn instantiate(host: &mut PluginHost, plugin_id: &str) -> PluginHandle {
        let Ok(HostReply::Instantiated { handle }) = host.execute(HostCommand::Instantiate {
            plugin_id: plugin_id.to_owned(),
        }) else {
            panic!("Instantiate must succeed for {plugin_id}");
        };
        handle
    }

    fn config() -> ProcessConfig {
        ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap()
    }

    fn supervisor() -> Supervisor {
        Supervisor::new(RestartPolicy::default()).unwrap()
    }

    fn live_entry(handle: PluginHandle) -> Entry {
        Entry {
            recipe: RestartRecipe::new(PID),
            checkpoint: None,
            monitor: None,
            failures: 0,
            last_error: None,
            lingering: None,
            state: EntryState::Live {
                handle,
                healthy_since: None,
            },
        }
    }

    fn pending_entry(next_attempt_at: Option<Instant>, failed: PluginHandle) -> Entry {
        Entry {
            recipe: RestartRecipe::new(PID),
            checkpoint: None,
            monitor: None,
            failures: 0,
            last_error: None,
            lingering: None,
            state: EntryState::Pending {
                next_attempt_at,
                failed,
            },
        }
    }

    /// A synthesized `InstanceFailed` — constructible here because
    /// `HostNotification`/`ChildExit` live in this crate. (An L0 host
    /// never emits notifications, so `poll`'s drain loop is fed by
    /// calling `handle_notification` directly.)
    fn failed_notification(handle: PluginHandle) -> HostNotification {
        HostNotification::InstanceFailed {
            handle,
            exit: ChildExit {
                code: Some(1),
                signal: None,
            },
            // Interim until T7 wires the classified cause through.
            cause: FailureCause::Internal,
        }
    }

    fn restarted(event: &SupervisionEvent) -> (PluginHandle, PluginHandle, RestoreOutcome) {
        match event {
            SupervisionEvent::Restarted {
                old, new, restored, ..
            } => (*old, *new, *restored),
            other => panic!("expected Restarted, got {other:?}"),
        }
    }

    fn attempt_failed(event: &SupervisionEvent) -> (u32, HostError) {
        match event {
            SupervisionEvent::AttemptFailed { attempt, error, .. } => (*attempt, *error),
            other => panic!("expected AttemptFailed, got {other:?}"),
        }
    }

    fn gave_up(event: &SupervisionEvent) -> (u32, Option<HostError>) {
        match event {
            SupervisionEvent::GaveUp {
                attempts,
                last_error,
                ..
            } => (*attempts, *last_error),
            other => panic!("expected GaveUp, got {other:?}"),
        }
    }

    #[test]
    fn policy_validation_and_defaults() {
        // `matches!` — `Result<Supervisor, _>` equality would need
        // `Supervisor: PartialEq + Debug`, which is not part of the
        // public contract.
        assert!(matches!(
            Supervisor::new(RestartPolicy {
                max_attempts_per_poll: 0,
                ..RestartPolicy::default()
            }),
            Err(SupervisionError::InertPolicy)
        ));

        let policy = RestartPolicy::default();
        assert_eq!(policy.max_attempts, 3);
        assert_eq!(policy.base_delay, Duration::from_millis(250));
        assert_eq!(policy.max_delay, Duration::from_secs(30));
        assert_eq!(policy.stable_window, Duration::from_secs(60));
        assert_eq!(policy.max_attempts_per_poll, 8);

        let recipe = RestartRecipe::new(PID);
        assert_eq!(recipe.plugin_id, PID);
        assert_eq!(recipe.config, None);
        assert!(!recipe.start_processing);
        assert_eq!(recipe.endpoint_bounds, None);
    }

    #[test]
    fn watch_registers_live_handle() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();

        let id = sup
            .watch(&mut host, handle, RestartRecipe::new(PID))
            .unwrap();
        assert_eq!(sup.current_handle(id), Some(handle));
        assert_eq!(sup.find_watched(handle), Some((id, MatchKind::Current)));
    }

    #[test]
    fn watch_rejects_stale_handle() {
        let mut host = default_host();
        let mut sup = supervisor();
        assert_eq!(
            sup.watch(
                &mut host,
                PluginHandle::new(999, 0),
                RestartRecipe::new(PID)
            ),
            Err(SupervisionError::InvalidHandle)
        );
    }

    #[test]
    fn watch_rejects_unregistered_plugin_id() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        assert_eq!(
            sup.watch(
                &mut host,
                handle,
                RestartRecipe::new("org.example.unregistered")
            ),
            Err(SupervisionError::UnknownPluginId)
        );
    }

    #[test]
    fn watch_rejects_duplicate_match_set() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        sup.watch(&mut host, handle, RestartRecipe::new(PID))
            .unwrap();
        // Current-handle re-watch.
        assert_eq!(
            sup.watch(&mut host, handle, RestartRecipe::new(PID)),
            Err(SupervisionError::AlreadyWatched)
        );
        // Same handle appearing as another entry's `Pending.failed` —
        // a *live* handle is required: `watch` runs `lifecycle_state`
        // before the duplicate check, so a synthesized handle would
        // land on `InvalidHandle` first.
        let failed = instantiate(&mut host, PID);
        sup.entries
            .insert(SupervisedId(100), pending_entry(None, failed));
        assert_eq!(
            sup.watch(&mut host, failed, RestartRecipe::new(PID)),
            Err(SupervisionError::AlreadyWatched)
        );
        // ... and as another entry's `lingering` residue.
        let mut entry = live_entry(handle);
        let lingering = instantiate(&mut host, PID);
        entry.lingering = Some(lingering);
        sup.entries.insert(SupervisedId(101), entry);
        assert_eq!(
            sup.watch(&mut host, lingering, RestartRecipe::new(PID)),
            Err(SupervisionError::AlreadyWatched)
        );
    }

    #[test]
    fn host_binding_rejects_foreign_host() {
        let mut host_a = default_host();
        let mut host_b = default_host();
        let handle = instantiate(&mut host_a, PID);
        let mut sup = supervisor();
        let id = sup
            .watch(&mut host_a, handle, RestartRecipe::new(PID))
            .unwrap();

        assert_eq!(
            sup.watch(
                &mut host_b,
                PluginHandle::new(1, 0),
                RestartRecipe::new(PID)
            ),
            Err(SupervisionError::WrongHost)
        );
        assert_eq!(
            sup.set_recipe(&mut host_b, id, RestartRecipe::new(PID)),
            Err(SupervisionError::WrongHost)
        );

        // A foreign `poll` emits WrongHost only — no drain, no reset,
        // no attempt on the other host's queue or on this entry.
        let ready = pending_entry(None, PluginHandle::new(52, 0));
        sup.entries.insert(SupervisedId(102), ready);
        let events = sup.poll(&mut host_b, Instant::now());
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], SupervisionEvent::WrongHost));
        assert!(matches!(
            sup.entries[&SupervisedId(102)].state,
            EntryState::Pending { .. }
        ));

        // The bound host keeps working — the ready entry's attempt
        // was not spent on the foreign poll.
        let events = sup.poll(&mut host_a, Instant::now());
        assert_eq!(events.len(), 1);
        match &events[0] {
            SupervisionEvent::Restarted { id, .. } => assert_eq!(*id, SupervisedId(102)),
            other => panic!("expected Restarted, got {other:?}"),
        }
    }

    #[test]
    fn poll_binds_host_on_first_call() {
        let mut host_a = default_host();
        let mut host_b = PluginHost::new();
        let mut sup = supervisor();

        assert!(sup.poll(&mut host_a, Instant::now()).is_empty());
        let events = sup.poll(&mut host_b, Instant::now());
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], SupervisionEvent::WrongHost));
        assert!(sup.poll(&mut host_a, Instant::now()).is_empty());
    }

    #[test]
    fn unwatch_returns_handle_by_state() {
        let mut sup = supervisor();
        let current = PluginHandle::new(10, 0);
        let lingering = PluginHandle::new(11, 0);
        let failed = PluginHandle::new(12, 0);

        sup.entries.insert(SupervisedId(1), live_entry(current));
        let mut pending = pending_entry(None, failed);
        pending.lingering = Some(lingering);
        sup.entries.insert(SupervisedId(2), pending);
        sup.entries
            .insert(SupervisedId(3), pending_entry(None, failed));

        assert_eq!(sup.unwatch(SupervisedId(1)), Some(current));
        assert_eq!(sup.unwatch(SupervisedId(2)), Some(lingering));
        assert_eq!(sup.unwatch(SupervisedId(3)), None);
        assert_eq!(sup.unwatch(SupervisedId(1)), None);
        assert_eq!(sup.unwatch(SupervisedId(999)), None);
    }

    #[test]
    fn set_recipe_replaces_and_validates() {
        let mut host = default_host();
        host.register_factory(Box::new(TestFactory {
            descriptor: DESCRIPTOR_B,
            fail_prepare: false,
            restore: Ok(()),
        }));
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = sup
            .watch(&mut host, handle, RestartRecipe::new(PID))
            .unwrap();

        assert_eq!(
            sup.set_recipe(&mut host, SupervisedId(999), RestartRecipe::new(PID)),
            Err(SupervisionError::NotWatched)
        );
        assert_eq!(
            sup.set_recipe(&mut host, id, RestartRecipe::new("org.example.missing")),
            Err(SupervisionError::UnknownPluginId)
        );

        let mut replacement = RestartRecipe::new(PID_B);
        replacement.config = Some(config());
        replacement.start_processing = true;
        sup.set_recipe(&mut host, id, replacement).unwrap();
        let recipe = &sup.entries[&id].recipe;
        assert_eq!(recipe.plugin_id, PID_B);
        assert!(recipe.start_processing);
        assert!(recipe.config.is_some());
    }

    #[test]
    fn set_checkpoint_wire_bound() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = sup
            .watch(&mut host, handle, RestartRecipe::new(PID))
            .unwrap();

        let max_payload = wire::WIRE_MAX_PAYLOAD as usize;
        // `len + 17 == WIRE_MAX_PAYLOAD` still fits — the boundary's
        // two sides are pinned.
        let fitting = vec![0_u8; max_payload - WIRE_COMMAND_ENVELOPE];
        sup.set_checkpoint(id, fitting).unwrap();
        let oversized = vec![0_u8; max_payload - WIRE_COMMAND_ENVELOPE + 1];
        assert_eq!(
            sup.set_checkpoint(id, oversized),
            Err(SupervisionError::CheckpointTooLarge)
        );
        assert_eq!(
            sup.set_checkpoint(SupervisedId(999), vec![1, 2, 3]),
            Err(SupervisionError::NotWatched)
        );
        // The entry lookup wins over the blob bound — the same
        // validation order `set_recipe` applies.
        let oversized = vec![0_u8; max_payload - WIRE_COMMAND_ENVELOPE + 1];
        assert_eq!(
            sup.set_checkpoint(SupervisedId(999), oversized),
            Err(SupervisionError::NotWatched)
        );
    }

    #[test]
    fn clear_checkpoint_reports_presence() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = sup
            .watch(&mut host, handle, RestartRecipe::new(PID))
            .unwrap();

        assert!(!sup.clear_checkpoint(id));
        sup.set_checkpoint(id, vec![9, 9]).unwrap();
        assert!(sup.clear_checkpoint(id));
        assert!(!sup.clear_checkpoint(id));
        assert!(!sup.clear_checkpoint(SupervisedId(999)));
    }

    #[test]
    fn current_handle_prefers_current_then_residue() {
        let mut sup = supervisor();
        let current = PluginHandle::new(10, 0);
        let lingering = PluginHandle::new(11, 0);
        let failed = PluginHandle::new(12, 0);

        let mut live = live_entry(current);
        live.lingering = Some(lingering);
        sup.entries.insert(SupervisedId(1), live);

        let mut pending = pending_entry(None, failed);
        pending.lingering = Some(lingering);
        sup.entries.insert(SupervisedId(2), pending);

        sup.entries
            .insert(SupervisedId(3), pending_entry(None, failed));

        let mut gave_up_entry = pending_entry(None, failed);
        gave_up_entry.state = EntryState::GaveUp;
        gave_up_entry.lingering = Some(lingering);
        sup.entries.insert(SupervisedId(4), gave_up_entry);

        assert_eq!(sup.current_handle(SupervisedId(1)), Some(current));
        assert_eq!(sup.current_handle(SupervisedId(2)), Some(lingering));
        assert_eq!(sup.current_handle(SupervisedId(3)), None);
        assert_eq!(sup.current_handle(SupervisedId(4)), Some(lingering));
        assert_eq!(sup.current_handle(SupervisedId(999)), None);
    }

    #[test]
    fn delay_grows_exponentially_and_clamps() {
        let policy = RestartPolicy::default();
        assert_eq!(attempt_delay(&policy, 1), Duration::from_millis(250));
        assert_eq!(attempt_delay(&policy, 2), Duration::from_millis(500));
        assert_eq!(attempt_delay(&policy, 7), Duration::from_secs(16));
        // 250 ms * 2^7 = 32 s — past the 30 s ceiling.
        assert_eq!(attempt_delay(&policy, 8), Duration::from_secs(30));
        assert_eq!(attempt_delay(&policy, 100), Duration::from_secs(30));

        let custom = RestartPolicy {
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(2),
            ..RestartPolicy::default()
        };
        assert_eq!(attempt_delay(&custom, 1), Duration::from_secs(1));
        assert_eq!(attempt_delay(&custom, 2), Duration::from_secs(2));
        assert_eq!(attempt_delay(&custom, 3), Duration::from_secs(2));

        // `checked_mul` overflow clamps to `max_delay` too.
        let overflowing = RestartPolicy {
            base_delay: Duration::MAX,
            ..custom
        };
        assert_eq!(attempt_delay(&overflowing, 31), Duration::from_secs(2));
    }

    #[test]
    fn find_watched_distinguishes_match_set() {
        let mut sup = supervisor();
        let h_a = PluginHandle::new(20, 0);
        let h_b = PluginHandle::new(21, 0);
        let h_c = PluginHandle::new(22, 0);
        let h_d = PluginHandle::new(23, 0);
        let h_e = PluginHandle::new(24, 0);

        let mut live = live_entry(h_a);
        live.lingering = Some(h_b);
        sup.entries.insert(SupervisedId(1), live);
        let mut pending = pending_entry(None, h_c);
        pending.lingering = Some(h_d);
        sup.entries.insert(SupervisedId(2), pending);
        let mut gave_up_entry = pending_entry(None, h_c);
        gave_up_entry.state = EntryState::GaveUp;
        gave_up_entry.lingering = Some(h_e);
        sup.entries.insert(SupervisedId(3), gave_up_entry);

        assert_eq!(
            sup.find_watched(h_a),
            Some((SupervisedId(1), MatchKind::Current))
        );
        assert_eq!(
            sup.find_watched(h_b),
            Some((SupervisedId(1), MatchKind::Lingering))
        );
        assert_eq!(
            sup.find_watched(h_c),
            Some((SupervisedId(2), MatchKind::Failed))
        );
        assert_eq!(
            sup.find_watched(h_d),
            Some((SupervisedId(2), MatchKind::Lingering))
        );
        assert_eq!(
            sup.find_watched(h_e),
            Some((SupervisedId(3), MatchKind::Lingering))
        );
        assert_eq!(sup.find_watched(PluginHandle::new(99, 0)), None);
    }

    #[test]
    fn drain_current_death_destroys_and_pends() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        sup.entries.insert(id, live_entry(handle));
        let now = Instant::now();

        let event = sup.handle_notification(&mut host, now, failed_notification(handle));
        assert!(event.is_none());
        // The failed slot is freed — `Destroy` ran on drain.
        assert_eq!(host.lifecycle_state(handle), None);
        assert!(matches!(
            sup.entries[&id].state,
            EntryState::Pending {
                next_attempt_at: Some(deadline),
                failed
            } if deadline == now && failed == handle
        ));
    }

    #[test]
    fn drain_resets_stable_window_before_give_up() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);

        // failures already at the cap — a crash past `stable_window`
        // must reset the episode first, not give up on stale counts.
        let mut entry = live_entry(handle);
        let t0 = Instant::now();
        entry.state = EntryState::Live {
            handle,
            healthy_since: Some(t0),
        };
        entry.failures = 3;
        entry.last_error = Some(HostError::Ipc);
        sup.entries.insert(id, entry);

        let now = t0 + Duration::from_secs(60);
        let event = sup.handle_notification(&mut host, now, failed_notification(handle));
        assert!(event.is_none());
        assert!(matches!(sup.entries[&id].state, EntryState::Pending { .. }));
        assert_eq!(sup.entries[&id].failures, 0);
        assert_eq!(sup.entries[&id].last_error, None);

        // Same setup, crash inside the window: `failures` stands and
        // the entry gives up immediately.
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let mut entry = live_entry(handle);
        entry.state = EntryState::Live {
            handle,
            healthy_since: Some(t0),
        };
        entry.failures = 3;
        entry.last_error = Some(HostError::Ipc);
        sup.entries.insert(id, entry);

        let event = sup.handle_notification(
            &mut host,
            t0 + Duration::from_secs(30),
            failed_notification(handle),
        );
        let (attempts, last_error) = gave_up(&event.unwrap());
        assert_eq!(attempts, 3);
        assert_eq!(last_error, Some(HostError::Ipc));
        assert!(matches!(sup.entries[&id].state, EntryState::GaveUp));
    }

    #[test]
    fn drain_zero_max_attempts_gives_up() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = Supervisor::new(RestartPolicy {
            max_attempts: 0,
            ..RestartPolicy::default()
        })
        .unwrap();
        let id = SupervisedId(1);
        sup.entries.insert(id, live_entry(handle));

        let event = sup
            .handle_notification(&mut host, Instant::now(), failed_notification(handle))
            .unwrap();
        assert_eq!(gave_up(&event), (0, None));
        assert!(matches!(sup.entries[&id].state, EntryState::GaveUp));
        assert_eq!(host.lifecycle_state(handle), None);
    }

    #[test]
    fn adopt_zero_max_attempts_gives_up() {
        // The `watch(Failed)` adopt path registers exactly this
        // fixture — `Pending { next_attempt_at: None, failed }` with
        // `failures = 0` — without passing the drain's give-up gate,
        // so Phase 3 must apply `failures >= max_attempts` itself:
        // `max_attempts = 0` means "never attempt" even on the adopt
        // path. (A `Failed` handle needs L1 machinery — the fixture
        // is the state `watch` inserts, so this pins the Phase-3
        // half of adoption; the `Failed`-detection half is L1 E2E.)
        let mut host = default_host();
        let failed = instantiate(&mut host, PID);
        let mut sup = Supervisor::new(RestartPolicy {
            max_attempts: 0,
            ..RestartPolicy::default()
        })
        .unwrap();
        let id = SupervisedId(1);
        sup.entries.insert(id, pending_entry(None, failed));

        let events = sup.poll(&mut host, Instant::now());
        // Zero `Instantiate` issued — an attempt would have emitted
        // `Restarted`/`AttemptFailed`; the only event is the give-up,
        // identical to the drain path's `GaveUp { 0, None }`.
        assert_eq!(events.len(), 1);
        assert_eq!(gave_up(&events[0]), (0, None));
        assert!(matches!(sup.entries[&id].state, EntryState::GaveUp));
        // The dead handle was never touched either.
        assert_eq!(host.lifecycle_state(failed), Some(LifecycleState::Created));
    }

    #[test]
    fn drain_failed_match_preserves_pending() {
        let mut host = default_host();
        // `failed` holds a still-live L0 handle — the drain `Destroy`
        // frees it regardless (the notification is the authority).
        let failed = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let next = Instant::now() + Duration::from_secs(1);
        sup.entries.insert(id, pending_entry(Some(next), failed));

        let event = sup.handle_notification(&mut host, Instant::now(), failed_notification(failed));
        assert!(event.is_none());
        assert_eq!(host.lifecycle_state(failed), None);
        assert!(matches!(
            sup.entries[&id].state,
            EntryState::Pending {
                next_attempt_at: Some(deadline),
                failed: f
            } if deadline == next && f == failed
        ));
    }

    #[test]
    fn drain_lingering_match_clears_residue_only() {
        let mut host = default_host();
        let current = instantiate(&mut host, PID);
        let lingering = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let mut entry = live_entry(current);
        entry.lingering = Some(lingering);
        sup.entries.insert(id, entry);

        let event =
            sup.handle_notification(&mut host, Instant::now(), failed_notification(lingering));
        assert!(event.is_none());
        assert_eq!(host.lifecycle_state(lingering), None);
        assert_eq!(sup.entries[&id].lingering, None);
        // Current stays untouched and still watched.
        assert!(matches!(
            sup.entries[&id].state,
            EntryState::Live { handle, .. } if handle == current
        ));
        assert_eq!(host.lifecycle_state(current), Some(LifecycleState::Created));
    }

    #[test]
    fn drain_gave_up_lingering_reemits() {
        let mut host = default_host();
        let lingering = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let mut entry = pending_entry(None, PluginHandle::new(7, 0));
        entry.state = EntryState::GaveUp;
        entry.failures = 3;
        entry.last_error = Some(HostError::PluginFailed);
        entry.lingering = Some(lingering);
        sup.entries.insert(id, entry);

        let event = sup
            .handle_notification(&mut host, Instant::now(), failed_notification(lingering))
            .unwrap();
        // Identical payload to the first give-up — `(id, attempts)`
        // dedupes it for consumers.
        assert_eq!(gave_up(&event), (3, Some(HostError::PluginFailed)));
        assert_eq!(sup.entries[&id].lingering, None);
        assert!(matches!(sup.entries[&id].state, EntryState::GaveUp));
    }

    #[test]
    fn drain_unwatched_passes_through() {
        let mut host = default_host();
        let mut sup = supervisor();
        sup.entries
            .insert(SupervisedId(1), live_entry(PluginHandle::new(1, 0)));

        // A *live* unwatched handle — the drain must neither swallow
        // its notification nor destroy the instance.
        let unknown = instantiate(&mut host, PID);
        let notification = failed_notification(unknown);
        let event = sup
            .handle_notification(&mut host, Instant::now(), notification)
            .unwrap();
        match event {
            SupervisionEvent::Unsupervised { notification: n } => {
                assert_eq!(n, notification);
            }
            other => panic!("expected Unsupervised, got {other:?}"),
        }
        assert_eq!(host.lifecycle_state(unknown), Some(LifecycleState::Created));
    }

    #[test]
    fn poll_restarts_pending_entry() {
        let mut host = default_host();
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let stale = PluginHandle::new(50, 0);
        sup.entries.insert(id, pending_entry(None, stale));
        let now = Instant::now();

        let events = sup.poll(&mut host, now);
        assert_eq!(events.len(), 1);
        let (old, new, restored) = restarted(&events[0]);
        assert_eq!(old, stale);
        assert_ne!(new, stale);
        assert_eq!(restored, RestoreOutcome::NotRequested);
        // `config: None` stops at `Initialized`.
        assert_eq!(host.lifecycle_state(new), Some(LifecycleState::Initialized));
        assert_eq!(sup.current_handle(id), Some(new));
        assert!(matches!(
            sup.entries[&id].state,
            EntryState::Live {
                handle,
                healthy_since: Some(t)
            } if handle == new && t == now
        ));
    }

    #[test]
    fn poll_restart_replays_recipe() {
        let mut host = default_host();
        let mut sup = supervisor();
        let stale = PluginHandle::new(50, 0);

        // `config: Some` + `start_processing` reaches `Processing`.
        let id_full = SupervisedId(1);
        let mut entry = pending_entry(None, stale);
        entry.recipe.config = Some(config());
        entry.recipe.start_processing = true;
        entry.recipe.endpoint_bounds = Some(EndpointBounds {
            max_frames: 512,
            channels: 2,
        });
        sup.entries.insert(id_full, entry);

        // `start_processing` alone is ignored while `config: None` —
        // the guard keeps `StartProcessing` off an `Initialized`
        // instance that would reject it.
        let id_min = SupervisedId(2);
        let mut entry = pending_entry(None, PluginHandle::new(51, 0));
        entry.recipe.start_processing = true;
        sup.entries.insert(id_min, entry);

        let events = sup.poll(&mut host, Instant::now());
        assert_eq!(events.len(), 2);
        let (_, full_new, _) = restarted(&events[0]);
        let (_, min_new, _) = restarted(&events[1]);
        assert_eq!(
            host.lifecycle_state(full_new),
            Some(LifecycleState::Processing)
        );
        assert_eq!(
            host.lifecycle_state(min_new),
            Some(LifecycleState::Initialized)
        );

        match &events[0] {
            SupervisionEvent::Restarted { bounds, .. } => {
                assert_eq!(
                    *bounds,
                    Some(EndpointBounds {
                        max_frames: 512,
                        channels: 2
                    })
                );
            }
            other => panic!("expected Restarted, got {other:?}"),
        }
    }

    #[test]
    fn poll_restart_checkpoint_outcomes() {
        // Applied — the fixture's `restore_state` returns `Ok`.
        let mut host = default_host();
        let mut sup = supervisor();
        let id = SupervisedId(1);
        sup.entries
            .insert(id, pending_entry(None, PluginHandle::new(50, 0)));
        sup.set_checkpoint(id, vec![1, 2, 3]).unwrap();
        let events = sup.poll(&mut host, Instant::now());
        assert_eq!(events.len(), 1);
        let (_, _, restored) = restarted(&events[0]);
        assert_eq!(restored, RestoreOutcome::Applied);

        // Skipped — `Err(Unsupported)` does not consume the attempt.
        let mut host = host_with(DESCRIPTOR, Err(HostError::Unsupported), false);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        sup.entries
            .insert(id, pending_entry(None, PluginHandle::new(50, 0)));
        sup.set_checkpoint(id, vec![1, 2, 3]).unwrap();
        let events = sup.poll(&mut host, Instant::now());
        assert_eq!(events.len(), 1);
        let (_, _, restored) = restarted(&events[0]);
        assert_eq!(restored, RestoreOutcome::Skipped);
        assert_eq!(sup.entries[&id].failures, 0);
    }

    #[test]
    fn poll_restore_rejection_burns_attempts() {
        let mut host = host_with(DESCRIPTOR, Err(HostError::PluginFailed), false);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        sup.entries
            .insert(id, pending_entry(None, PluginHandle::new(50, 0)));
        sup.set_checkpoint(id, vec![1, 2, 3]).unwrap();

        let t0 = Instant::now();
        // attempt 1 → AttemptFailed + 250 ms backoff.
        let events = sup.poll(&mut host, t0);
        assert_eq!(events.len(), 1);
        assert_eq!(attempt_failed(&events[0]), (1, HostError::PluginFailed));
        assert!(matches!(
            sup.entries[&id].state,
            EntryState::Pending {
                next_attempt_at: Some(deadline),
                ..
            } if deadline == t0 + Duration::from_millis(250)
        ));
        // The minted `Initialized` instance was destroyed — no residue.
        assert_eq!(sup.entries[&id].lingering, None);
        assert_eq!(sup.current_handle(id), None);

        // attempt 2 (250 ms later — deadline reached) → AttemptFailed.
        let events = sup.poll(&mut host, t0 + Duration::from_millis(250));
        assert_eq!(events.len(), 1);
        assert_eq!(attempt_failed(&events[0]), (2, HostError::PluginFailed));
        // attempt 3 exhausts the episode — `GaveUp` replaces
        // `AttemptFailed` at the cap.
        let events = sup.poll(&mut host, t0 + Duration::from_millis(750));
        assert_eq!(events.len(), 1);
        assert_eq!(gave_up(&events[0]), (3, Some(HostError::PluginFailed)));
        assert!(matches!(sup.entries[&id].state, EntryState::GaveUp));
    }

    #[test]
    fn poll_backoff_gates_attempt_timing() {
        let mut host = default_host();
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let t0 = Instant::now();
        let next = t0 + Duration::from_millis(250);
        sup.entries
            .insert(id, pending_entry(Some(next), PluginHandle::new(50, 0)));

        // Deadline not yet reached — no attempt, no events.
        assert!(sup.poll(&mut host, t0).is_empty());
        assert!(matches!(sup.entries[&id].state, EntryState::Pending { .. }));
        // Reached — the attempt runs.
        let events = sup.poll(&mut host, next);
        assert_eq!(events.len(), 1);
        restarted(&events[0]);
    }

    #[test]
    fn poll_caps_attempts_and_orders_ready() {
        let mut host = default_host();
        let mut sup = Supervisor::new(RestartPolicy {
            max_attempts_per_poll: 2,
            ..RestartPolicy::default()
        })
        .unwrap();
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(10);

        // Ready order: `None` (adopt — immediate) first, then by
        // `next_attempt_at`, `id` as tiebreak.
        sup.entries.insert(
            SupervisedId(30),
            pending_entry(Some(t1), PluginHandle::new(60, 0)),
        );
        sup.entries.insert(
            SupervisedId(10),
            pending_entry(None, PluginHandle::new(61, 0)),
        );
        sup.entries.insert(
            SupervisedId(20),
            pending_entry(Some(t0), PluginHandle::new(62, 0)),
        );

        let events = sup.poll(&mut host, t1);
        assert_eq!(events.len(), 2);
        match &events[0] {
            SupervisionEvent::Restarted { id, .. } => assert_eq!(*id, SupervisedId(10)),
            other => panic!("expected Restarted, got {other:?}"),
        }
        match &events[1] {
            SupervisionEvent::Restarted { id, .. } => assert_eq!(*id, SupervisedId(20)),
            other => panic!("expected Restarted, got {other:?}"),
        }
        // The capped entry carries over silently — still `Pending`,
        // no event.
        assert!(matches!(
            sup.entries[&SupervisedId(30)].state,
            EntryState::Pending { .. }
        ));
        let events = sup.poll(&mut host, t1);
        assert_eq!(events.len(), 1);
        match &events[0] {
            SupervisionEvent::Restarted { id, .. } => assert_eq!(*id, SupervisedId(30)),
            other => panic!("expected Restarted, got {other:?}"),
        }
    }

    #[test]
    fn poll_window_reset_sweeps_live_entries() {
        let mut host = default_host();
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let t0 = Instant::now();
        let handle = PluginHandle::new(10, 0);
        let mut entry = live_entry(handle);
        entry.state = EntryState::Live {
            handle,
            healthy_since: Some(t0),
        };
        entry.failures = 2;
        entry.last_error = Some(HostError::Ipc);
        sup.entries.insert(id, entry);

        // Inside the window — untouched.
        assert!(sup.poll(&mut host, t0 + Duration::from_secs(30)).is_empty());
        assert_eq!(sup.entries[&id].failures, 2);
        // Past it — reset silently (no event either way).
        assert!(sup.poll(&mut host, t0 + Duration::from_secs(60)).is_empty());
        assert_eq!(sup.entries[&id].failures, 0);
        assert_eq!(sup.entries[&id].last_error, None);
    }

    #[test]
    fn poll_retries_lingering_cleanup() {
        let mut host = default_host();
        let lingering = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let id = SupervisedId(1);
        let mut entry = pending_entry(None, PluginHandle::new(50, 0));
        entry.lingering = Some(lingering);
        sup.entries.insert(id, entry);

        // Phase 2 runs before Phase 3: the residue is destroyed first,
        // then the ready attempt mints the replacement.
        let events = sup.poll(&mut host, Instant::now());
        assert_eq!(host.lifecycle_state(lingering), None);
        assert_eq!(sup.entries[&id].lingering, None);
        assert_eq!(events.len(), 1);
        restarted(&events[0]);
    }

    #[test]
    fn poll_l0_host_is_inert() {
        let mut host = default_host();
        let mut sup = supervisor();
        assert!(sup.poll(&mut host, Instant::now()).is_empty());
    }

    #[test]
    fn cleanup_unwinds_by_mirror_state() {
        let mut host = default_host();
        // `Created` → straight `Destroy`.
        let created = instantiate(&mut host, PID);
        Supervisor::cleanup_instance(&mut host, created).unwrap();
        assert_eq!(host.lifecycle_state(created), None);

        // `Initialized` → `Destroy`.
        let initialized = instantiate(&mut host, PID);
        host.execute(HostCommand::Initialize {
            handle: initialized,
        })
        .unwrap();
        Supervisor::cleanup_instance(&mut host, initialized).unwrap();
        assert_eq!(host.lifecycle_state(initialized), None);

        // `Activated` → `Deactivate` → `Destroy`.
        let activated = instantiate(&mut host, PID);
        host.execute(HostCommand::Initialize { handle: activated })
            .unwrap();
        host.execute(HostCommand::Activate {
            handle: activated,
            config: config(),
        })
        .unwrap();
        Supervisor::cleanup_instance(&mut host, activated).unwrap();
        assert_eq!(host.lifecycle_state(activated), None);

        // `Processing` → `StopProcessing` → `Deactivate` → `Destroy`.
        let processing = instantiate(&mut host, PID);
        host.execute(HostCommand::Initialize { handle: processing })
            .unwrap();
        host.execute(HostCommand::Activate {
            handle: processing,
            config: config(),
        })
        .unwrap();
        host.execute(HostCommand::StartProcessing { handle: processing })
            .unwrap();
        Supervisor::cleanup_instance(&mut host, processing).unwrap();
        assert_eq!(host.lifecycle_state(processing), None);

        // Already gone — `Ok(())`, nothing owed.
        Supervisor::cleanup_instance(&mut host, PluginHandle::new(99, 0)).unwrap();
    }

    #[test]
    fn store_lingering_retries_occupied_slot() {
        let mut host = default_host();
        let old = instantiate(&mut host, PID);
        let new = instantiate(&mut host, PID);
        let mut entry = pending_entry(None, PluginHandle::new(50, 0));

        // Empty slot takes the residue; the same handle is idempotent.
        assert_eq!(
            Supervisor::store_lingering(&mut host, &mut entry, old),
            None
        );
        assert_eq!(entry.lingering, Some(old));
        assert_eq!(
            Supervisor::store_lingering(&mut host, &mut entry, old),
            None
        );
        assert_eq!(entry.lingering, Some(old));

        // Occupied slot: the stored residue gets one inline retry —
        // freed here, so the newer failure takes the slot and no
        // `Orphaned` is reported.
        assert_eq!(
            Supervisor::store_lingering(&mut host, &mut entry, new),
            None
        );
        assert_eq!(entry.lingering, Some(new));
        assert_eq!(host.lifecycle_state(old), None);
        assert_eq!(host.lifecycle_state(new), Some(LifecycleState::Created));

        // The `Err(_)` arm — residue stays stuck and the newer handle
        // is returned for `SupervisionEvent::Orphaned` — needs a
        // cleanup failure the L0 fixture cannot produce: residues are
        // minted handles (`Created`/`Initialized`/`Activated` at most),
        // whose unwind verbs (`Deactivate`/`Destroy`) carry no
        // fallible plugin hook on L0. That corner is L1 E2E territory.
    }

    /// The B3 integration seam: fault attribution already restricts new
    /// work, but the bounded detach window must not start lifecycle
    /// teardown early. Once that window expires the ordinary graceful
    /// sequence runs without waiting for a detach ACK.
    #[test]
    fn monitor_detach_window_delays_lifecycle_teardown_until_deadline() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let start = Instant::now();
        let policy = ResponsivenessPolicy {
            termination_timeout: Duration::from_secs(60),
            ..ResponsivenessPolicy::default()
        };
        let mut monitor = MonitorState::new(policy, Duration::from_millis(50));
        monitor.intervention = Some(MonitorIntervention {
            fault: FaultAttribution::PluginUi,
            impact: RunnerSharing::Dedicated,
            state_preservation: StatePreservation::CheckpointRegistered,
            phase: InterventionPhase::DetachWindow { since: start },
        });
        let mut entry = live_entry(handle);
        entry.monitor = Some(monitor);
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        let events = sup.poll(&mut host, start + Duration::from_millis(10));
        assert!(
            events.is_empty(),
            "detach window must not start teardown early: {events:?}"
        );
        assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Created));
        assert_eq!(sup.operation_gate(id), Some(OperationGate::Restricted));

        let events = sup.poll(&mut host, start + Duration::from_millis(60));
        assert!(
            events.iter().any(|event| matches!(
                event,
                SupervisionEvent::RecoveryFailed {
                    failure: RecoveryFailure::TerminationRequestFailed,
                    ..
                }
            )),
            "window expiry must start the bounded termination sequence: {events:?}"
        );
        assert!(
            !matches!(
                sup.entries[&id]
                    .monitor
                    .as_ref()
                    .and_then(|monitor| monitor.intervention.as_ref())
                    .map(|intervention| intervention.phase),
                Some(InterventionPhase::DetachWindow { .. })
            ),
            "expiry must advance out of DetachWindow"
        );
    }

    /// Regression for the terminal-before-reap window: `Terminal::Failed`
    /// alone must not revoke the generation, even when the forced kill was
    /// already requested. Only the one-shot notification carrying a reaped
    /// status may confirm death; a status-unknown flush cannot.
    #[test]
    fn monitor_terminal_without_reaped_exit_waits_for_death_notification() {
        let child = L1Child::test_fixture(0);
        let instance =
            L1Instance::test_fixture_on(&child, 0, LifecycleState::Processing, Some(512));
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sup = supervisor();
        let start = Instant::now();
        let mut monitor = MonitorState::new(
            ResponsivenessPolicy {
                termination_timeout: Duration::from_secs(60),
                ..ResponsivenessPolicy::default()
            },
            Duration::ZERO,
        );
        monitor.intervention = Some(MonitorIntervention {
            fault: FaultAttribution::CommandIpc,
            impact: RunnerSharing::Dedicated,
            state_preservation: StatePreservation::NoCheckpoint,
            phase: InterventionPhase::ForcedTermination {
                since: start,
                death_confirmed: false,
            },
        });
        let mut entry = live_entry(handle);
        entry.monitor = Some(monitor);
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        // Terminal convergence is already visible, but no exit status has
        // been reaped: no confirmation, no destroy, no recovery failure.
        child.test_converge_without_exit();
        assert!(child.is_terminal());
        let events = sup.poll(&mut host, start + Duration::from_millis(1));
        assert!(
            events.is_empty(),
            "terminal convergence alone must not start recovery: {events:?}"
        );
        assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));

        // The remove-instance backstop can flush a notification before the
        // status is known. It is delivery of failure state, not process-death
        // evidence, so it must not confirm either.
        assert!(
            sup.handle_notification(
                &mut host,
                start + Duration::from_millis(2),
                HostNotification::InstanceFailed {
                    handle,
                    exit: ChildExit::default(),
                    cause: FailureCause::Transport,
                },
            )
            .is_none()
        );
        let events = sup.poll(&mut host, start + Duration::from_millis(3));
        assert!(
            events.is_empty(),
            "a status-unknown flush must not start recovery: {events:?}"
        );
        assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));

        // Supplying the reaped status completes the pending notification;
        // the next poll may destroy the dead instance and only then emit
        // `process_death_confirmed: true`.
        child.test_converge();
        let events = sup.poll(&mut host, start + Duration::from_millis(4));
        assert!(events.iter().any(|event| matches!(
            event,
            SupervisionEvent::TerminationConfirmed {
                id: hit,
                process_death_confirmed: true,
                method: TerminationMethod::ForcedRunnerKill,
                ..
            } if *hit == id
        )));
        assert_eq!(host.lifecycle_state(handle), None);
    }

    /// Forced-death confirmation is a bounded backstop, not a kill
    /// request: when no reaped-exit notification arrives inside the policy
    /// deadline the intervention fails closed and is surfaced as
    /// `RecoveryFailed` instead of revoking the generation or waiting
    /// forever. The L0 host can never produce that notification, which makes
    /// it a deterministic synthetic missing-confirmation oracle for this
    /// internal state-machine transition.
    #[test]
    fn monitor_termination_unconfirmed_is_bounded_recovery_failure() {
        let mut host = default_host();
        let handle = instantiate(&mut host, PID);
        let mut sup = supervisor();
        let start = Instant::now();
        let policy = ResponsivenessPolicy {
            termination_timeout: Duration::from_millis(20),
            ..ResponsivenessPolicy::default()
        };
        let mut monitor = MonitorState::new(policy, Duration::ZERO);
        monitor.intervention = Some(MonitorIntervention {
            fault: FaultAttribution::CommandIpc,
            impact: RunnerSharing::Dedicated,
            state_preservation: StatePreservation::NoCheckpoint,
            phase: InterventionPhase::ForcedTermination {
                since: start,
                death_confirmed: false,
            },
        });
        let mut entry = live_entry(handle);
        entry.monitor = Some(monitor);
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        let events = sup.poll(&mut host, start + Duration::from_millis(25));
        assert!(events.iter().any(|event| matches!(
            event,
            SupervisionEvent::RecoveryFailed {
                id: hit,
                fault: FaultAttribution::CommandIpc,
                failure: RecoveryFailure::TerminationUnconfirmed,
                ..
            } if *hit == id
        )));
        assert!(matches!(
            sup.entries.get(&id).map(|entry| entry.state),
            Some(EntryState::GaveUp)
        ));
    }

    /// Regression for the unbounded waiter leak: an expired probe is
    /// not retired while its challenge is still outstanding, so a
    /// permanently wedged `Indeterminate` UI keeps exactly one waiter
    /// registered instead of leaking one per probe interval forever.
    #[test]
    fn monitor_expired_ui_probe_stays_single_flight_waiters_bounded() {
        let child = L1Child::test_fixture(0);
        let _sink = child.test_install_sink_driver();
        child.test_set_hello_capabilities(wire::WIRE_CAPABILITY_GUI_FLOATING);
        let instance =
            L1Instance::test_fixture_on(&child, 0, LifecycleState::Processing, Some(512));
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sup = supervisor();
        let start = Instant::now();
        let mut monitor = MonitorState::new(
            ResponsivenessPolicy {
                probe_interval: Duration::from_millis(5),
                probe_timeout: Duration::from_millis(10),
                plugin_ui_visible: Some(false),
                audio_timeout: None,
                ..ResponsivenessPolicy::default()
            },
            Duration::ZERO,
        );
        // Isolate the UI channel: with no command-IPC oracle the wedged
        // UI stays `Indeterminate` forever — the leak scenario.
        monitor.command_probe_unsupported = true;
        let mut entry = live_entry(handle);
        entry.monitor = Some(monitor);
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        let mut events = Vec::new();
        for step in 0..20u64 {
            events.extend(sup.poll(&mut host, start + Duration::from_millis(5 * step)));
        }
        // Twenty poll ticks span several probe lifetimes: a re-issuing
        // monitor would hold a dozen waiters by now; the single-flight
        // monitor holds exactly the one outstanding challenge.
        assert_eq!(child.test_waiter_count(), 1);
        assert!(
            sup.entries[&id]
                .monitor
                .as_ref()
                .is_some_and(|monitor| monitor.ui_probe.is_some()),
            "the expired probe must stay registered as the re-challenge"
        );
        assert_eq!(
            sup.health_status(id),
            Some(HealthStatus::Indeterminate {
                channel: HealthChannel::PluginUi,
                elapsed: Duration::from_millis(95),
            })
        );
        assert!(!events.iter().any(|event| matches!(
            event,
            SupervisionEvent::TerminationRequested { .. }
                | SupervisionEvent::ForcedTerminationRequested { .. }
        )));
    }

    /// Regression for the swallowed probe-start rejection: when the
    /// transport can no longer carry even a challenge, the monitor must
    /// classify the break instead of falling through to `Responsive`.
    /// Recovery stays with the death-notification path, so no
    /// intervention may start.
    #[test]
    fn monitor_probe_start_rejection_is_transport_lost_not_responsive() {
        let child = L1Child::test_fixture(0);
        let _sink = child.test_install_sink_driver();
        let instance =
            L1Instance::test_fixture_on(&child, 0, LifecycleState::Processing, Some(512));
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sup = supervisor();
        let start = Instant::now();
        let mut entry = live_entry(handle);
        entry.monitor = Some(MonitorState::new(
            ResponsivenessPolicy {
                probe_interval: Duration::from_millis(5),
                audio_timeout: None,
                ..ResponsivenessPolicy::default()
            },
            Duration::ZERO,
        ));
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        // The EOF window: convergence already failed every instance,
        // but no reaped status exists, so the notification stays
        // pending and the entry is still `Live` for the monitor.
        child.test_converge_without_exit();
        let events = sup.poll(&mut host, start);
        assert!(
            matches!(
                sup.health_status(id),
                Some(HealthStatus::TransportLost {
                    channel: HealthChannel::CommandIpc,
                    ..
                })
            ),
            "transport-lost must classify TransportLost, got {:?}",
            sup.health_status(id)
        );
        assert!(!events.iter().any(|event| matches!(
            event,
            SupervisionEvent::TerminationRequested { .. }
                | SupervisionEvent::ForcedTerminationRequested { .. }
        )));

        // The latch is monotonic: later polls never decay back to
        // `Responsive` while the execution context stays dead.
        let _ = sup.poll(&mut host, start + Duration::from_millis(30));
        assert!(matches!(
            sup.health_status(id),
            Some(HealthStatus::TransportLost {
                channel: HealthChannel::CommandIpc,
                ..
            })
        ));
    }

    const PROBE_CHILD: &str = "RUVIFORM_RF1906_PROBE_CHILD";

    #[test]
    fn probe_stdin_child() {
        if std::env::var(PROBE_CHILD).as_deref() != Ok("1") {
            return;
        }
        writeln!(std::io::stdout(), "\nRF1906_READY").unwrap();
        std::io::stdout().flush().unwrap();
        std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ProbeExit {
        BeforeExpiry,
        DuringDetach,
        Live,
    }

    struct Reap(std::sync::Arc<L1Child>);
    impl Drop for Reap {
        fn drop(&mut self) {
            self.0.test_reap_child();
        }
    }

    fn spawn_probe_child() -> (
        std::sync::Arc<L1Child>,
        Reap,
        ChildStdin,
        std::thread::JoinHandle<()>,
        std::sync::mpsc::Receiver<crate::l1::DriverCmd>,
    ) {
        let child = L1Child::test_fixture(0);
        let sink = child.test_install_sink_driver();
        let mut process = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "supervisor::tests::probe_stdin_child",
                "--nocapture",
            ])
            .env(PROBE_CHILD, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = process.stdin.take().unwrap();
        let stdout = process.stdout.take().unwrap();
        child.test_install_child(process);
        let cleanup = Reap(child.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let stdout_thread = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line == "RF1906_READY" {
                    let _ = tx.send(());
                }
            }
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("child ready marker");
        assert_eq!(child.test_try_wait_child(), Ok(None));
        (child, cleanup, stdin, stdout_thread, sink)
    }

    fn monitored_probe_fixture(
        child: &std::sync::Arc<L1Child>,
    ) -> (PluginHost, PluginHandle, Supervisor, SupervisedId, Instant) {
        let instance = L1Instance::test_fixture_on(child, 0, LifecycleState::Processing, Some(512));
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sup = supervisor();
        let mut entry = live_entry(handle);
        entry.monitor = Some(MonitorState::new(
            ResponsivenessPolicy {
                probe_interval: Duration::from_millis(5),
                probe_timeout: Duration::from_millis(10),
                audio_timeout: None,
                ..ResponsivenessPolicy::default()
            },
            Duration::from_secs(1),
        ));
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);
        (host, handle, sup, id, Instant::now())
    }

    fn probe_at_expiry(exit_mode: ProbeExit) -> Vec<FaultAttribution> {
        let (child, cleanup, stdin, stdout_thread, _sink) = spawn_probe_child();
        let mut stdin = Some(stdin);
        let wait_eof_exit = |stdin: ChildStdin| -> ExitStatus {
            drop(stdin);
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(status) = child.test_try_wait_child().unwrap() {
                    assert!(status.success(), "exit: {status:?}");
                    return status;
                }
                assert!(Instant::now() < deadline, "child did not exit on EOF");
                std::thread::sleep(Duration::from_millis(1));
            }
        };

        let (mut host, handle, mut sup, id, start) = monitored_probe_fixture(&child);
        let _ = sup.poll(&mut host, start);
        assert!(
            sup.entries[&id]
                .monitor
                .as_ref()
                .is_some_and(|monitor| monitor.command_probe.is_some())
        );
        assert_eq!(child.test_waiter_count(), 1);

        let exit_status = if exit_mode == ProbeExit::BeforeExpiry {
            Some(wait_eof_exit(stdin.take().expect("probe child stdin")))
        } else {
            assert_eq!(child.test_try_wait_child(), Ok(None));
            None
        };
        let events = sup.poll(&mut host, start + Duration::from_millis(20));
        let termination_faults = events
            .iter()
            .filter_map(|event| match event {
                SupervisionEvent::TerminationRequested { fault, .. } => Some(*fault),
                _ => None,
            })
            .collect::<Vec<_>>();

        if exit_mode == ProbeExit::BeforeExpiry {
            assert!(events.is_empty(), "+20ms events: {events:?}");
            assert_eq!(child.test_waiter_count(), 0);
            assert!(child.observe_process_exit());
            assert_eq!(sup.unwatch(id), Some(handle));
            let events = sup.poll(&mut host, start + Duration::from_millis(21));
            let status = exit_status.expect("before-expiry exit status");
            assert!(matches!(
                events.as_slice(),
                [SupervisionEvent::Unsupervised {
                    notification: HostNotification::InstanceFailed {
                        handle: actual,
                        exit,
                        cause: FailureCause::ExitObserved,
                    },
                }] if *actual == handle && exit.code == status.code() && exit.signal.is_none()
            ));
            assert!(
                sup.poll(&mut host, start + Duration::from_millis(22))
                    .is_empty()
            );
        } else {
            assert!(
                sup.poll(&mut host, start + Duration::from_millis(21))
                    .is_empty()
            );
            wait_eof_exit(stdin.take().expect("probe child stdin"));
            if exit_mode == ProbeExit::DuringDetach {
                let events = sup.poll(&mut host, start + Duration::from_millis(1021));
                assert!(events.is_empty(), "+1021ms events: {events:?}");
                let events = sup.poll(&mut host, start + Duration::from_millis(1022));
                assert!(matches!(
                    events.as_slice(),
                    [SupervisionEvent::AttemptFailed { id: actual, .. }] if *actual == id
                ));
            }
        }

        drop(cleanup);
        let reaped = child.test_try_wait_child().unwrap().unwrap();
        assert!(reaped.success());
        stdout_thread.join().unwrap();
        termination_faults
    }

    #[test]
    fn monitor_probe_os_exit_before_driver_observation() {
        assert_eq!(probe_at_expiry(ProbeExit::BeforeExpiry), vec![]);
    }

    #[test]
    fn monitor_probe_os_exit_during_detach() {
        assert_eq!(
            probe_at_expiry(ProbeExit::DuringDetach),
            vec![FaultAttribution::CommandIpc]
        );
    }

    #[test]
    fn monitor_probe_os_exit_live_control() {
        assert_eq!(
            probe_at_expiry(ProbeExit::Live),
            vec![FaultAttribution::CommandIpc]
        );
    }

    /// The in-flight probe half of transport-loss evidence: a probe
    /// ended by host-side convergence is `TransportLost` — process
    /// evidence, never an acknowledgement — and must latch the same
    /// non-`Responsive` classification as a rejected start.
    #[test]
    fn monitor_probe_convergence_is_transport_lost_not_responsive() {
        let child = L1Child::test_fixture(0);
        let _sink = child.test_install_sink_driver();
        let instance =
            L1Instance::test_fixture_on(&child, 0, LifecycleState::Processing, Some(512));
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sup = supervisor();
        let start = Instant::now();
        let mut entry = live_entry(handle);
        entry.monitor = Some(MonitorState::new(
            ResponsivenessPolicy {
                probe_interval: Duration::from_millis(5),
                probe_timeout: Duration::from_millis(10),
                audio_timeout: None,
                ..ResponsivenessPolicy::default()
            },
            Duration::ZERO,
        ));
        let id = SupervisedId(0);
        sup.entries.insert(id, entry);

        // The probe starts and pends on the sink; convergence then ends
        // it without a child-processed reply.
        let _ = sup.poll(&mut host, start);
        assert!(
            sup.entries[&id]
                .monitor
                .as_ref()
                .is_some_and(|monitor| monitor.command_probe.is_some())
        );
        child.test_converge_without_exit();
        let _ = sup.poll(&mut host, start + Duration::from_millis(1));
        assert!(matches!(
            sup.health_status(id),
            Some(HealthStatus::TransportLost {
                channel: HealthChannel::CommandIpc,
                ..
            })
        ));
        // No waiters leak through the convergence path either: the
        // converged waiter was drained by `converge_child` itself.
        assert_eq!(child.test_waiter_count(), 0);
    }
}
