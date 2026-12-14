//! The non-RT → RT control channel and the RT → non-RT report channel
//! of a [`crate::PluginNode`].
//!
//! `NodeControl` messages are staged by [`PluginNodeControl`] (non-RT)
//! and applied at the head of the node's next `process` callback —
//! bounded, non-allocating, FIFO. `NodeReport` messages flow the other
//! way; the control side drains them whenever convenient.

use std::sync::Arc;

use ruviform_media_core::{
    AppliedReceipt, BeatPosition, ClockAnchor, ClockEpochId, EngineFrame, MediaTime,
    MusicalTimeInfo, PlanGeneration, RejectReason, ScheduleCorrelationToken, ScheduleFault,
    TimeBase, TransportCommand, TransportPlan, TransportPlanBuilder,
};
use ruviform_plugin_core::{
    CapabilityGeneration, ControlChunkPlan, EventKind, FrameRingDiagnosticsBatch,
    FrameRingDiagnosticsControl, FrameRingDiagnosticsRecord, ProcessResult,
};
use ruviform_plugin_host::{EndpointDetachToken, ProcessOutcomeProvenance};
use ruviform_rt::{Consumer, Producer};

use crate::status::{Counter, NodeStatus};

/// Maximum number of items in one fixed-size scheduled control group.
///
/// The bound is public so consumers can size their batching policy before
/// enqueueing. It is independent of `CTRL_DRAIN_MAX`: one group is one
/// control message, not one message per item.
pub const SCHEDULED_GROUP_MAX_ITEMS: usize = 64;

/// Bounded non-RT retention slots used to keep scheduled plan `Arc`s
/// alive until the RT side has either committed them to the node vault or
/// finished dropping a rejected group. Report loss can retain slots
/// longer; enqueueing then fails closed with [`ScheduledControlError::Full`]
/// instead of moving a last `Arc` drop onto the RT path.
pub const SCHEDULED_PLAN_RETENTION_CAPACITY: usize = 64 * SCHEDULED_GROUP_MAX_ITEMS;

/// Maximum segments one installed [`ControlChunkPlan`] may carry —
/// the node's per-block stream bound (the `max_streams_per_block`
/// analog of [`crate::ControlResourceBudget`]), enforced by
/// [`PluginNodeControl::install_chunk_plan`] before enqueueing.
///
/// The bound exists because per-call scratch is node-owned and sized
/// once at attach: `resolved`/`priming` scratch is exactly this many
/// slots, so a larger plan could never be served without an RT-side
/// allocation the contract forbids.
pub const CHUNK_PLAN_MAX_SEGMENTS: usize = 32;

/// Maximum chunk events one physical call may emit — the node's
/// per-call value bound (the `max_values_per_block` analog of
/// [`crate::ControlResourceBudget`]), enforced by
/// [`PluginNodeControl::install_chunk_plan`] through
/// [`ControlChunkPlan::call_scratch_bounds`] at the attach-time
/// `BlockContract::max_frames`.
///
/// A plan whose conservative per-call bound
/// (`grid.max_events_per_call(max_frames, segments)`) exceeds this
/// ceiling is rejected at install — delivery capacity is a defined
/// activation-time bound, never a runtime truncation surprise. At
/// `max_frames == 512` this admits e.g. a per-sample (stride-1)
/// stream set of 8 segments, or 32 segments at stride ≥ 8.
pub const CHUNK_MAX_EVENTS_PER_CALL: usize = 4096;

/// Installed [`ControlChunkPlan`]s kept alive in the node's
/// [`crate::ChunkPlanVault`] — the bounded retained set. Installs past
/// the bound evict the oldest entry through the non-RT retirement
/// channel ([`crate::CHUNK_PLAN_RETIRE_CAPACITY`]); a saturated
/// channel rejects with [`NodeReport::ChunkPlanVaultExceeded`].
pub const CHUNK_PLAN_VAULT_CAPACITY: usize = 64;

/// A control message the RT node applies at callback head.
///
/// `due_frames` are *callback-relative*: the node adds them to its own
/// engine-frame cursor, so the non-RT side never needs the node's raw
/// frame counter.
#[non_exhaustive]
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "the scheduled group is intentionally fixed inline storage; boxing it would move a heap free onto the RT pop path"
)]
pub enum NodeControl {
    /// `TransportScheduler::request` — `due_frames` ahead of the next
    /// callback's start.
    Request {
        /// The transport command.
        cmd: TransportCommand,
        /// Frames ahead of the next callback start.
        due_frames: u64,
    },
    /// `TransportScheduler::install_plan` — same due convention. The
    /// node clones the `Arc` into its [`crate::PlanVault`] *before*
    /// staging so the RT-side apply/reject/restart can never run the
    /// plan's destructor.
    InstallPlan {
        /// The compiled plan.
        plan: Arc<TransportPlan<EventKind>>,
        /// Frames ahead of the next callback start.
        due_frames: u64,
    },
    /// capability validation済み plan install。`EventKind::ParamValue` payloadは
    /// raw id/valueのままにし、stampだけを control-plane metadataとして保持する。
    InstallPlanStamped {
        /// The compiled plan.
        plan: Arc<TransportPlan<EventKind>>,
        /// Frames ahead of the next callback start.
        due_frames: u64,
        /// install前 validationで確認した capability generation。
        capability_generation: CapabilityGeneration,
    },
    /// Rebase the node's frame cursor (e.g. after a stream re-anchor).
    SetClock {
        /// New clock epoch.
        epoch: ClockEpochId,
        /// New frame inside the epoch.
        frame: u64,
    },
    /// `TransportScheduler::device_restart` — rebase the epoch.
    DeviceRestart {
        /// Frame the new epoch starts at.
        base_frame: u64,
    },
    /// An atomic group of absolute-due scheduled controls. The group is
    /// one control message for drain-cap accounting; every item is either
    /// staged for the same callback ordering or the whole group is
    /// rejected without partial vault/stamp/scheduler effects.
    ScheduledGroup {
        /// Monotonic envelope identity used by node reports and non-RT
        /// plan-retention release. It is not a consumer correlation token.
        sequence: u64,
        /// Fixed inline group payload.
        group: ScheduledControlGroup,
    },
    /// Publish (or clear) the live-input stamp→frame anchor — the
    /// node's [`crate::InputStage`] maps backend stamps against it at
    /// the next callback's `collect_block`. A defined no-op on nodes
    /// attached without an input leg (`AttachConfig::input == None`).
    SetClockAnchor {
        /// The anchor, or `None` to suspend input mapping until the
        /// next anchor lands.
        anchor: Option<ClockAnchor>,
    },
    /// Install the node's single active [`ControlChunkPlan`] —
    /// applied at the next callback head (no due staging: the plan is
    /// not scheduler state, and per-segment `plan_generation` binding
    /// already fails closed against transport-plan ordering). The
    /// node vault-clones the `Arc` before activating so no RT-side
    /// apply/reject/restart can run the plan destructor; past the
    /// vault bound the oldest entry is evicted through the non-RT
    /// retirement channel.
    ///
    /// Replaces any previously installed chunk plan — the merge
    /// source budget ([`ruviform_plugin_core::MAX_MERGE_SOURCES`])
    /// admits exactly one chunk plan's priming+chunk pair alongside
    /// the existing sources, so multi-plan concurrency is a defined
    /// rejection at install, not a silent second stream.
    InstallChunkPlan {
        /// The compiled chunk plan.
        plan: Arc<ControlChunkPlan>,
    },
    /// Preflighted, fail-stop audio-rate plan; unlike a raw install it
    /// carries an activation correlation, not an audible-delivery claim.
    InstallAudioRatePlan {
        /// The compiled chunk plan.
        plan: Arc<ControlChunkPlan>,
        /// Caller-owned correlation.
        correlation: ScheduleCorrelationToken,
        /// Generation required by every segment.
        generation: PlanGeneration,
    },
}

/// One absolute-due scheduled control item.
///
/// `apply_at` is an absolute engine frame including its clock epoch. The
/// scheduled path never reinterprets it as callback-relative
/// `due_frames`. Consumers are responsible for resolving window-relative
/// predictions into this absolute frame plus epoch before enqueueing;
/// Ruviform does not reconstruct consumer intent from the current cursor.
/// A later typed late rejection is Exact evidence that the item did not
/// apply.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum ScheduledControlItem {
    /// A transport command at an absolute engine frame.
    Transport {
        /// The transport command.
        command: TransportCommand,
        /// Absolute engine frame, including clock epoch.
        apply_at: EngineFrame,
        /// Caller-owned correlation token echoed by receipts/reports.
        correlation: ScheduleCorrelationToken,
    },
    /// A plan install at an absolute engine frame.
    InstallPlan {
        /// The compiled plan.
        plan: Arc<TransportPlan<EventKind>>,
        /// Absolute engine frame, including clock epoch.
        apply_at: EngineFrame,
        /// Caller-owned correlation token echoed by receipts/reports.
        correlation: ScheduleCorrelationToken,
    },
    /// A capability-stamped plan install at an absolute engine frame.
    InstallPlanStamped {
        /// The compiled plan.
        plan: Arc<TransportPlan<EventKind>>,
        /// Absolute engine frame, including clock epoch.
        apply_at: EngineFrame,
        /// Generation confirmed by pre-install capability validation.
        capability_generation: CapabilityGeneration,
        /// Caller-owned correlation token echoed by receipts/reports.
        correlation: ScheduleCorrelationToken,
    },
}

impl ScheduledControlItem {
    /// Absolute frame at which this item must apply.
    #[must_use]
    pub const fn apply_at(&self) -> EngineFrame {
        match *self {
            Self::Transport { apply_at, .. }
            | Self::InstallPlan { apply_at, .. }
            | Self::InstallPlanStamped { apply_at, .. } => apply_at,
        }
    }

    /// Caller-owned correlation token carried by this item.
    #[must_use]
    pub const fn correlation(&self) -> ScheduleCorrelationToken {
        match *self {
            Self::Transport { correlation, .. }
            | Self::InstallPlan { correlation, .. }
            | Self::InstallPlanStamped { correlation, .. } => correlation,
        }
    }

    pub(crate) const fn plan(&self) -> Option<&Arc<TransportPlan<EventKind>>> {
        match self {
            Self::InstallPlan { plan, .. } | Self::InstallPlanStamped { plan, .. } => Some(plan),
            Self::Transport { .. } => None,
        }
    }

    pub(crate) const fn capability_generation(&self) -> Option<CapabilityGeneration> {
        match self {
            Self::InstallPlanStamped {
                capability_generation,
                ..
            } => Some(*capability_generation),
            _ => None,
        }
    }
}

/// Fixed-inline bounded group of scheduled control items.
///
/// The storage is part of the value itself rather than a `Vec` or `Box`:
/// popping the control message on the RT path never frees a heap buffer.
/// Plan references inside a rejected group are protected by the non-RT
/// bounded retention described on [`SCHEDULED_PLAN_RETENTION_CAPACITY`].
/// construction is non-RT; draining a committed group is bounded and
/// allocation-free.
#[derive(Debug)]
pub struct ScheduledControlGroup {
    items: [Option<ScheduledControlItem>; SCHEDULED_GROUP_MAX_ITEMS],
    len: usize,
}

impl ScheduledControlGroup {
    /// Creates an empty bounded group. Construction is non-RT because the
    /// inline array must be initialized; enqueue/drain do not allocate.
    #[must_use]
    pub fn new() -> Self {
        Self {
            items: core::array::from_fn(|_| None),
            len: 0,
        }
    }

    /// Number of items currently in the group.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the group is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns an item by enqueue-order index.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&ScheduledControlItem> {
        if index >= self.len {
            return None;
        }
        self.items[index].as_ref()
    }

    /// Iterates items in caller enqueue order.
    pub fn iter(&self) -> impl Iterator<Item = &ScheduledControlItem> {
        self.items[..self.len].iter().filter_map(Option::as_ref)
    }

    fn push(&mut self, item: ScheduledControlItem) -> Result<(), ScheduledControlError> {
        if self.len >= SCHEDULED_GROUP_MAX_ITEMS {
            return Err(ScheduledControlError::TooLarge {
                len: self.len + 1,
                max: SCHEDULED_GROUP_MAX_ITEMS,
            });
        }
        self.items[self.len] = Some(item);
        self.len += 1;
        Ok(())
    }

    /// Appends a transport command in caller order.
    ///
    /// # Errors
    ///
    /// [`ScheduledControlError::TooLarge`] when the fixed group capacity
    /// would be exceeded; the item is not inserted.
    pub fn push_transport(
        &mut self,
        command: TransportCommand,
        apply_at: EngineFrame,
        correlation: ScheduleCorrelationToken,
    ) -> Result<(), ScheduledControlError> {
        self.push(ScheduledControlItem::Transport {
            command,
            apply_at,
            correlation,
        })
    }

    /// Appends a plan install in caller order.
    ///
    /// # Errors
    ///
    /// [`ScheduledControlError::TooLarge`] when the fixed group capacity
    /// would be exceeded; the item is not inserted.
    pub fn push_install_plan(
        &mut self,
        plan: Arc<TransportPlan<EventKind>>,
        apply_at: EngineFrame,
        correlation: ScheduleCorrelationToken,
    ) -> Result<(), ScheduledControlError> {
        self.push(ScheduledControlItem::InstallPlan {
            plan,
            apply_at,
            correlation,
        })
    }

    /// Appends a capability-stamped plan install in caller order.
    ///
    /// # Errors
    ///
    /// [`ScheduledControlError::TooLarge`] when the fixed group capacity
    /// would be exceeded; the item is not inserted.
    pub fn push_install_plan_stamped(
        &mut self,
        plan: Arc<TransportPlan<EventKind>>,
        apply_at: EngineFrame,
        capability_generation: CapabilityGeneration,
        correlation: ScheduleCorrelationToken,
    ) -> Result<(), ScheduledControlError> {
        self.push(ScheduledControlItem::InstallPlanStamped {
            plan,
            apply_at,
            capability_generation,
            correlation,
        })
    }
}

impl Default for ScheduledControlGroup {
    fn default() -> Self {
        Self::new()
    }
}

/// Non-RT enqueue failure for a scheduled control group. Every variant is
/// fail-closed: nothing was pushed to the control queue and no vault,
/// stamp table, scheduler, or transport state changed.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScheduledControlError {
    /// The control queue or bounded non-RT plan-retention store is full.
    Full,
    /// The fixed group capacity would be exceeded.
    TooLarge {
        /// Attempted group length.
        len: usize,
        /// Maximum supported length.
        max: usize,
    },
    /// The group has no items. Accepting it as success would fabricate an
    /// outcome for a control that never existed.
    Empty,
    /// One install plan was built against a foreign frame base.
    FrameBaseMismatch {
        /// Zero-based item index in caller enqueue order.
        item: usize,
        /// Attach-time expected base.
        expected: TimeBase,
        /// Plan-provided actual base.
        actual: TimeBase,
    },
}

impl core::fmt::Display for ScheduledControlError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::Full => f.write_str("scheduled control capacity is full"),
            Self::TooLarge { len, max } => {
                write!(
                    f,
                    "scheduled control group length {len} exceeds maximum {max}"
                )
            }
            Self::Empty => f.write_str("scheduled control group is empty"),
            Self::FrameBaseMismatch {
                item,
                expected,
                actual,
            } => write!(
                f,
                "scheduled control item {item} frame base {actual:?} does not match {expected:?}"
            ),
        }
    }
}

impl core::error::Error for ScheduledControlError {}

/// Typed cause attached to one rejected scheduled-control item.
///
/// `GroupAborted` is deliberately distinct from the root cause: it marks
/// sibling items rejected only because the atomic group was not committed.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ScheduledControlRejectionKind {
    /// Scheduler pending capacity or another bounded group capacity was full.
    Full,
    /// `apply_at` belongs to a different clock epoch.
    InvalidEpoch {
        /// Scheduler epoch at validation time.
        expected: ClockEpochId,
        /// Epoch carried by `apply_at`.
        actual: ClockEpochId,
    },
    /// The item was already behind the callback start at drain time and
    /// therefore was not quantized or applied.
    ApplyInPast {
        /// Callback start against which the item was late.
        callback_start: EngineFrame,
    },
    /// The bounded plan vault could not hold every install in the group.
    VaultExceeded,
    /// An install reused a retained plan generation with a different
    /// plan `Arc`; only identical-`Arc` re-install is valid.
    PlanGenerationConflict,
    /// A plan frame base did not match the node frame base.
    FrameBaseMismatch,
    /// A stamped install named an invalidated capability generation.
    CapabilityStale,
    /// A stamped plan generation conflicted with an existing or earlier
    /// stamped plan generation.
    ParamStampConflict,
    /// The bounded stamp table could not hold every stamped install.
    ParamStampOverflow,
    /// Core scheduler validation rejected the item.
    SchedulerRejected {
        /// Scheduler-local typed reason.
        reason: RejectReason,
    },
    /// The item itself was valid, but atomicity rejected it because
    /// another item in the same group failed.
    GroupAborted {
        /// Zero-based index of the item that caused the rejection.
        failed_item: usize,
    },
}

/// A report the RT node emits toward the non-RT control side. Kept
/// `Copy`-free where payloads own data; the channel is bounded so a
/// full queue drops (and counts) rather than blocking.
#[non_exhaustive]
#[derive(Debug)]
pub enum NodeReport {
    /// A scheduler receipt (Requested/Pending/Applied/Rejected).
    Receipt(AppliedReceipt),
    /// A scheduler fault (stale generation, undeliverable apply, …).
    Fault(ScheduleFault),
    /// A span the contract could not partition — emitted as silence.
    UndeliverableSpan {
        /// Span start frame.
        start: u64,
        /// Span end frame (exclusive).
        end: u64,
    },
    /// An event window exceeded the per-call event scratch; events
    /// for that call were dropped.
    EventScratchOverflow,
    /// `PluginEndpoint::process` returned `Err` — the call's output
    /// region was silenced. Payload is a coarse category (`0`
    /// lifecycle, `1` prepare, `2` busy/unavailable, `3` other).
    EndpointError {
        /// Coarse error category.
        kind: u8,
    },
    /// A plan install was rejected because the [`crate::PlanVault`]
    /// is full — the scheduler never saw it.
    VaultExceeded,
    /// A plan install was rejected because a different retained plan
    /// `Arc` already used the same generation. Generation reuse is valid
    /// only for the identical `Arc`; the scheduler never saw the
    /// conflicting install, so no Applied receipt can exist for it.
    PlanGenerationConflict {
        /// Generation whose reuse was rejected.
        generation: PlanGeneration,
    },
    /// A scheduled control group was validated, committed, and its inline
    /// envelope retired on the RT side. This is resolution evidence for
    /// non-RT plan retention, not a per-item apply receipt.
    ScheduledControlAccepted {
        /// Envelope identity assigned by [`PluginNodeControl`].
        group: u64,
    },
    /// One item of a scheduled control group rejected atomically. The
    /// root-cause item carries its actual typed `kind`; sibling items
    /// carry `GroupAborted` so every caller token has a terminal outcome
    /// in enqueue order without predicting scheduler-local command ids.
    ScheduledControlRejected {
        /// Envelope identity assigned by [`PluginNodeControl`].
        group: u64,
        /// Zero-based item index in caller enqueue order.
        item: usize,
        /// Typed rejection cause.
        kind: ScheduledControlRejectionKind,
        /// Caller-owned token echoed from the item.
        correlation: ScheduleCorrelationToken,
        /// Absolute frame requested by the item.
        apply_at: EngineFrame,
    },
    /// The delivered-note ledger force-released an entry on overflow —
    /// an active note was cut early (bounded-table defined loss).
    LedgerOverflow,
    /// Chase could not reconstruct every note/controller state at a
    /// span's start — `dropped` counts capacity/budget loss (scratch or
    /// tracker-table truncation, plus one incident for an incomplete
    /// bounded scan). Duplicate-pitch normalization is reported
    /// separately so capacity loss remains distinguishable.
    ChaseOverflow {
        /// State events or reconstruction incidents not delivered.
        dropped: u64,
    },
    /// Duplicate-pitch discontinuity reconstruction normalized active
    /// overlapping Note Ons down to the one logical Note On the MIDI
    /// wire can represent. This is intentional defined loss, not a
    /// capacity/budget overflow.
    ChaseDuplicatePitchCollapsed {
        /// Excess active overlapping Note Ons not re-fired.
        collapsed: u64,
    },
    /// invalidation済み capability generationに stampされた parameter eventを
    /// RT pathで適用せず落とした。`start`/`end`は発生した span、`dropped`は
    /// その callで抑止した event数である。
    StaleParamEvents {
        /// Span start frame.
        start: u64,
        /// Span end frame (exclusive).
        end: u64,
        /// Dropした parameter event数。
        dropped: u64,
    },
    /// stamped plan generationが既存 stampと競合したため installしなかった。
    ParamStampConflict,
    /// bounded stamp tableが満杯で installしなかった。
    ParamStampOverflow,
    /// A `SetClock` control named a different clock epoch than the
    /// scheduler's — the move was ignored. Moving the frame cursor to
    /// a foreign epoch makes every callback boundary unrepresentable
    /// (a hard output stall); epoch rebases go through
    /// `DeviceRestart`, which bumps the scheduler epoch itself.
    StaleEpochControl,
    /// A `ControlChunkPlan` install was rejected because the node's
    /// [`crate::ChunkPlanVault`] is full — the previously installed
    /// plan keeps delivering.
    ChunkPlanVaultExceeded,
    /// Result of the checked swap at callback head. Even a successful
    /// swap does not establish a Playing span, current transport plan,
    /// endpoint delivery, deadline compliance or audible PCM.
    AudioRateActivation {
        /// Opaque token from the checked install.
        correlation: ScheduleCorrelationToken,
        /// Required generation; stale segments still fail closed per span.
        generation: PlanGeneration,
        /// Engine epoch and frame at the swap attempt.
        at: EngineFrame,
        /// False if the vault rejected the plan; the old plan stays active.
        installed: bool,
    },
    /// `materialize_control_chunk_call` rejected a physical call —
    /// the activation-time scratch bound was undersized. Unreachable
    /// by construction (install validates
    /// [`ControlChunkPlan::call_scratch_bounds`] against the same
    /// ceilings the node scratch was sized with); surfaced so a
    /// mis-sized future path cannot fail silently.
    ChunkCallRejected,
}

/// The bounded control queue was full — the message was dropped, the
/// `control_overflows` counter bumped. Retry is the caller's policy.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QueueFull;

impl core::fmt::Display for QueueFull {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("plugin-node control queue full")
    }
}

impl core::error::Error for QueueFull {}

/// A supplied `TimeBase` differs from the node's attach-time frame
/// base — the verified context minted by [`crate::attach`] from
/// `AttachConfig::frame_base`.
///
/// A `TransportPlan` compiled in a different tick base would have its
/// `position_ticks` misread in the scheduler's frame space;
/// `TimedParamEvent`/Seek/Plan-Receipt alignment and offline accuracy
/// all depend on the bases being substantively equal.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FrameBaseMismatch {
    /// The node's attach-time frame base (the verified context).
    pub expected: TimeBase,
    /// The foreign frame base that was supplied.
    pub actual: TimeBase,
}

impl core::fmt::Display for FrameBaseMismatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "frame base mismatch: expected {}/{}, got {}/{}",
            self.expected.numerator(),
            self.expected.denominator(),
            self.actual.numerator(),
            self.actual.denominator(),
        )
    }
}

impl core::error::Error for FrameBaseMismatch {}

/// `install_plan` failure — the plan was *not* staged.
///
/// [`FrameBaseMismatch`](InstallPlanError::FrameBaseMismatch) means the
/// plan was compiled in a foreign frame base and was rejected before
/// any queue interaction: nothing was pushed, `control_overflows` was
/// not bumped, and the previously installed plan/graph/node state is
/// untouched.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InstallPlanError {
    /// The bounded control queue was full — the message was dropped
    /// and `control_overflows` bumped (unchanged `QueueFull` semantics).
    QueueFull(QueueFull),
    /// `plan.frame_base` differs from the attach-time frame base.
    FrameBaseMismatch(FrameBaseMismatch),
}

impl core::fmt::Display for InstallPlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::QueueFull(e) => write!(f, "{e}"),
            Self::FrameBaseMismatch(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for InstallPlanError {}

/// `install_chunk_plan` failure — the plan was *not* staged.
///
/// Every variant is checked *before* any queue interaction: nothing
/// was pushed, `control_overflows` was not bumped (except
/// [`QueueFull`](InstallChunkPlanError::QueueFull), which is the
/// queue's own defined drop), and the previously installed chunk plan
/// and node state are untouched.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InstallChunkPlanError {
    /// The bounded control queue was full — the message was dropped
    /// and `control_overflows` bumped (unchanged `QueueFull` semantics).
    QueueFull(QueueFull),
    /// `plan.frame_base` differs from the attach-time frame base.
    FrameBaseMismatch(FrameBaseMismatch),
    /// The plan carries more segments than
    /// [`CHUNK_PLAN_MAX_SEGMENTS`] — the node's per-block stream
    /// bound; per-call scratch is fixed at attach and cannot grow.
    TooManySegments {
        /// Segments the plan carries.
        segments: usize,
        /// The enforced ceiling.
        max: usize,
    },
    /// The plan's conservative per-call chunk bound at the
    /// attach-time `BlockContract::max_frames` exceeds
    /// [`CHUNK_MAX_EVENTS_PER_CALL`] — the node's per-call value
    /// bound. Coarsen the grid or reduce the segment count.
    ChunkBudgetExceeded {
        /// `call_scratch_bounds(max_frames).chunks` the plan needs.
        required: usize,
        /// The enforced ceiling.
        max: usize,
    },
}

impl core::fmt::Display for InstallChunkPlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::QueueFull(e) => write!(f, "{e}"),
            Self::FrameBaseMismatch(e) => write!(f, "{e}"),
            Self::TooManySegments { segments, max } => write!(
                f,
                "control chunk plan segment count {segments} exceeds maximum {max}"
            ),
            Self::ChunkBudgetExceeded { required, max } => write!(
                f,
                "control chunk plan per-call bound {required} exceeds maximum {max}"
            ),
        }
    }
}

impl core::error::Error for InstallChunkPlanError {}

/// One bounded RT → non-RT process-outcome observation.
///
/// `provenance` is authoritative: only `Observed` means
/// `result.status`/`result.tail_frames` came from the plugin/child.
/// `Substituted` and `Unobservable` carry the bounded fallback value and
/// must never be read as observed success.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProcessOutcomeReport {
    /// Physical call start frame in the node's engine-frame space.
    pub start: u64,
    /// Physical call length in frames.
    pub frames: u32,
    /// Legacy process result value plus its provenance.
    pub result: ProcessResult,
    /// Whether `result` was observed, substituted, or unobservable.
    pub provenance: ProcessOutcomeProvenance,
}

/// One bounded RT → non-RT musical-transport conversion observation.
///
/// The record is fixed-size and `Copy`: the RT path can only construct it
/// from values already present in the physical call and push it into the
/// bounded diagnostics channel. `musical` is the legacy PPQN-projected
/// snapshot; `exact_position` is the unquantized rational source carried
/// with the transport. Generation fields identify the scheduler context
/// that produced the call.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransportDiagnosticsRecord {
    /// Physical call start frame in the node's engine-frame space.
    pub start: u64,
    /// Physical call length in frames.
    pub frames: u32,
    /// Start offset inside the logical transport span.
    pub span_relative_start: u32,
    /// Media position passed to musical conversion.
    pub media_position: MediaTime,
    /// Exact rational beat position, when musical conversion was available.
    pub exact_position: Option<BeatPosition>,
    /// Legacy integer PPQN snapshot preserved for compatibility.
    pub musical: Option<MusicalTimeInfo>,
    /// Transport generation active for the physical call.
    pub transport_generation: u64,
    /// Plan generation active for the physical call.
    pub plan_generation: u64,
    /// Tempo-map revision active for the physical call.
    pub tempo_revision: u64,
}

/// One drained batch of transport diagnostics plus the loss counters
/// bracketing the drain. The counters are cumulative; nonzero
/// `transport_diagnostics_overflows_after` means diagnostics loss exists
/// in the node's history.
#[derive(Debug)]
#[must_use]
pub struct TransportDiagnosticsBatch {
    /// Diagnostics records popped before the bounded channel emptied.
    pub records: Vec<TransportDiagnosticsRecord>,
    /// Cumulative dropped-diagnostics count immediately before draining.
    pub transport_diagnostics_overflows_before: u64,
    /// Cumulative dropped-diagnostics count immediately after draining.
    pub transport_diagnostics_overflows_after: u64,
}

impl TransportDiagnosticsBatch {
    /// Diagnostics records dropped while this drain was in progress.
    #[must_use]
    pub const fn loss_while_draining(&self) -> u64 {
        self.transport_diagnostics_overflows_after - self.transport_diagnostics_overflows_before
    }
}

/// One drained batch of process outcomes plus the outcome-loss counters
/// bracketing the drain. The counters are cumulative; a nonzero
/// `outcome_overflows_after` means outcome loss exists in the node's
/// history and an absence of outcomes is not evidence of success.
#[derive(Debug)]
#[must_use]
pub struct ProcessOutcomeBatch {
    /// Outcomes popped before the bounded channel emptied.
    pub outcomes: Vec<ProcessOutcomeReport>,
    /// Cumulative dropped-outcome count immediately before draining.
    pub outcome_overflows_before: u64,
    /// Cumulative dropped-outcome count immediately after draining.
    pub outcome_overflows_after: u64,
}

impl ProcessOutcomeBatch {
    /// Outcomes dropped while this drain was in progress.
    #[must_use]
    pub const fn loss_while_draining(&self) -> u64 {
        self.outcome_overflows_after - self.outcome_overflows_before
    }
}

/// One drained batch of reports plus the report-loss counters bracketing
/// the drain.
///
/// `report_overflows_after` is cumulative. A nonzero value means report
/// loss exists somewhere in the node's history; consumers tracking their
/// own high-water mark can compare it with the last value they accepted.
/// `loss_while_draining` is only the bounded concurrency window of this
/// drain call and must not be treated as a complete causal attribution.
#[derive(Debug)]
#[must_use]
pub struct NodeReportBatch {
    /// Reports popped before the bounded channel emptied.
    pub reports: Vec<NodeReport>,
    /// Cumulative dropped-report count immediately before draining.
    pub report_overflows_before: u64,
    /// Cumulative dropped-report count immediately after draining.
    pub report_overflows_after: u64,
}

impl NodeReportBatch {
    /// Reports dropped while this drain was in progress.
    #[must_use]
    pub const fn loss_while_draining(&self) -> u64 {
        self.report_overflows_after - self.report_overflows_before
    }
}

/// Control-plane diagnostics handoffs owned by one node control handle.
#[derive(Debug)]
pub(crate) struct PluginNodeDiagnostics {
    transport_rx: Consumer<TransportDiagnosticsRecord>,
    frame_ring_rx: Consumer<FrameRingDiagnosticsRecord>,
    frame_ring_control: FrameRingDiagnosticsControl,
}

impl PluginNodeDiagnostics {
    pub(crate) const fn new(
        transport_rx: Consumer<TransportDiagnosticsRecord>,
        frame_ring_rx: Consumer<FrameRingDiagnosticsRecord>,
        frame_ring_control: FrameRingDiagnosticsControl,
    ) -> Self {
        Self {
            transport_rx,
            frame_ring_rx,
            frame_ring_control,
        }
    }
}

/// The non-RT handle of a [`crate::PluginNode`]: stage transport
/// control, drain reports, read fault counters.
///
/// **RT contract:** non-RT only — `try_push`/`try_pop` never block,
/// `drain_reports` allocates.
#[derive(Debug)]
pub struct PluginNodeControl {
    tx: Producer<NodeControl>,
    rx: Consumer<NodeReport>,
    outcome_rx: Consumer<ProcessOutcomeReport>,
    diagnostics: PluginNodeDiagnostics,
    status: Arc<NodeStatus>,
    frame_base: TimeBase,
    /// The attach-time `BlockContract::max_frames` — the call-length
    /// ceiling [`Self::install_chunk_plan`] evaluates
    /// [`ControlChunkPlan::call_scratch_bounds`] against.
    max_frames: u32,
    endpoint_detach_token: Option<EndpointDetachToken>,
    next_scheduled_group: u64,
    scheduled_retention: Vec<(u64, Arc<TransportPlan<EventKind>>)>,
    /// Consuming ends of the plan-retirement channels — vault-evicted
    /// and reject-path `Arc`s land here so their destructors run on
    /// this non-RT side ([`Self::drain_reports_with_loss`] drains).
    plan_retire_rx: Consumer<Arc<TransportPlan<EventKind>>>,
    chunk_retire_rx: Consumer<Arc<ControlChunkPlan>>,
}

impl PluginNodeControl {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        tx: Producer<NodeControl>,
        rx: Consumer<NodeReport>,
        outcome_rx: Consumer<ProcessOutcomeReport>,
        diagnostics: PluginNodeDiagnostics,
        plan_retire_rx: Consumer<Arc<TransportPlan<EventKind>>>,
        chunk_retire_rx: Consumer<Arc<ControlChunkPlan>>,
        status: Arc<NodeStatus>,
        frame_base: TimeBase,
        max_frames: u32,
        endpoint_detach_token: Option<EndpointDetachToken>,
    ) -> Self {
        Self {
            tx,
            rx,
            outcome_rx,
            diagnostics,
            status,
            frame_base,
            max_frames,
            endpoint_detach_token,
            next_scheduled_group: 1,
            scheduled_retention: Vec::with_capacity(SCHEDULED_PLAN_RETENTION_CAPACITY),
            plan_retire_rx,
            chunk_retire_rx,
        }
    }

    /// The detach-receipt token of the L1 endpoint moved into the RT node.
    /// `None` means the attach has no L1 detach observability target (for
    /// example an L0 endpoint); it is neither success nor failure.
    ///
    /// **RT contract:** non-RT — control-surface read.
    #[must_use]
    pub const fn endpoint_detach_token(&self) -> Option<EndpointDetachToken> {
        self.endpoint_detach_token
    }

    /// The attach-time frame base — the same `AttachConfig::frame_base`
    /// the node's `TransportScheduler` runs on (one tick = one engine
    /// frame). This is the verified clock context for plan/dispatcher
    /// construction: values obtained anywhere else must be validated
    /// with [`Self::check_frame_base`] before use.
    ///
    /// Invariant: fixed at `attach` and never mutated — clock-epoch
    /// identity (`SetClock`/`DeviceRestart`), transport position
    /// (Play/Seek/Stop) and plan generations are independent and do
    /// not change it.
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub const fn frame_base(&self) -> TimeBase {
        self.frame_base
    }

    /// Verifies `base` against the attach-time frame base using the
    /// contract's substantive equality (gcd-normalized `TimeBase`
    /// `PartialEq`). Returns [`FrameBaseMismatch`] carrying
    /// `expected`/`actual` so consumer constructors (e.g. a param
    /// dispatcher taking an external `frame_base`) can propagate the
    /// typed rejection with `?`.
    ///
    /// **RT contract:** non-RT.
    ///
    /// # Errors
    ///
    /// [`FrameBaseMismatch`] when `base` differs from
    /// [`Self::frame_base`].
    pub fn check_frame_base(&self, base: TimeBase) -> Result<(), FrameBaseMismatch> {
        if base == self.frame_base {
            Ok(())
        } else {
            Err(FrameBaseMismatch {
                expected: self.frame_base,
                actual: base,
            })
        }
    }

    /// Mints a [`TransportPlanBuilder`] bound to this node's verified
    /// attach-time frame base. Plans built through it always satisfy
    /// [`Self::install_plan`]'s base check — the correct-construction
    /// path for consumers (plan generation stays the caller's choice,
    /// matching the scheduler's `PlanGeneration` adoption contract).
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn plan_builder(&self, generation: PlanGeneration) -> TransportPlanBuilder<EventKind> {
        TransportPlanBuilder::new(self.frame_base, generation)
    }

    /// Stages a transport command `due_frames` ahead of the next
    /// callback.
    ///
    /// # Errors
    ///
    /// [`QueueFull`] when the control queue is full — the message is
    /// dropped and `control_overflows` is bumped.
    pub fn request(&mut self, cmd: TransportCommand, due_frames: u64) -> Result<(), QueueFull> {
        self.tx
            .try_push(NodeControl::Request { cmd, due_frames })
            .map_err(|_| self.queue_full())
    }

    /// Stages a plan install `due_frames` ahead of the next callback.
    /// The node vault-clones the `Arc` before staging.
    ///
    /// **legacy/unstamped API:** capability generationを持たない。dynamic parameter
    /// writeを含む production planは [`ParamTargetTable::install_validated_plan`] /
    /// [`Self::install_plan_stamped`] を使う。このAPIの semanticは変えず、
    /// 既存 callerの MIDI/static plan互換のために残す。
    ///
    /// [`ParamTargetTable::install_validated_plan`]: crate::ParamTargetTable::install_validated_plan
    ///
    /// `plan.frame_base` is verified against the attach-time frame base
    /// *before* any queue interaction — a mismatched plan is rejected
    /// with [`InstallPlanError::FrameBaseMismatch`] and nothing is
    /// staged, queued, or counted; the installed plan and node state
    /// are untouched.
    ///
    /// Plan generation is plan identity for the node's lifetime. Because
    /// the RT plan vault is hold-forever, a generation already retained
    /// for one plan `Arc` may later be reused only by the identical
    /// `Arc`. A different `Arc` reusing it is rejected when the install
    /// control drains with [`NodeReport::PlanGenerationConflict`] and
    /// never reaches the scheduler; this asynchronous rejection is the
    /// defined contract even when the original generation has retired.
    ///
    /// Retry semantics are intentionally generation-strict once the RT
    /// control has drained: a direct install vaults the accepted `Arc`
    /// before scheduler staging, and that vault entry is not rolled back
    /// if the scheduler later rejects the due install. Such a retry must
    /// either reuse the identical `Arc` or mint a fresh plan generation;
    /// rebuilding a different `Arc` with the same generation remains a
    /// permanent [`NodeReport::PlanGenerationConflict`] for this node.
    /// Scheduled groups are different: core staging is validated before
    /// vault commit, so a group rejected before
    /// [`NodeReport::ScheduledControlAccepted`] has no vault/stamp effect
    /// and may be corrected and retried as a new group.
    ///
    /// # Errors
    ///
    /// [`InstallPlanError::FrameBaseMismatch`] when `plan.frame_base`
    /// differs from [`Self::frame_base`];
    /// [`InstallPlanError::QueueFull`] when the control queue is full.
    pub fn install_plan(
        &mut self,
        plan: Arc<TransportPlan<EventKind>>,
        due_frames: u64,
    ) -> Result<(), InstallPlanError> {
        self.check_frame_base(plan.frame_base)
            .map_err(InstallPlanError::FrameBaseMismatch)?;
        self.tx
            .try_push(NodeControl::InstallPlan { plan, due_frames })
            .map_err(|_| InstallPlanError::QueueFull(self.queue_full()))
    }

    /// structural invalidationを RT側の atomic epochへpublishする。
    ///
    /// この操作は bounded queueへ入らず、`generation`以下に stampされた planの
    /// parameter eventを直ちに失格扱いする。観測した host generationのraw値を
    /// monotonic epochとして伝えるだけで、bridge/consumerは generationを mintしない。
    /// queue fullが発生しないため、invalidation自体を silent dropしない。
    pub fn invalidate_parameter_capability(&self, generation: CapabilityGeneration) {
        self.status
            .invalidate_param_capability_through(generation.get());
    }

    /// validation済み capability generationに紐付けて plan installをstageする。
    ///
    /// `plan.frame_base`検査、queue overflow semantics、vault-global plan
    /// generation identity、retry semanticsは [`Self::install_plan`] と同じ。
    /// production parameter write pathではこの stamped APIを使い、無印 installは
    /// legacy/unstampedとして扱う。
    ///
    /// The stamp namespace is intentionally stricter than the vault
    /// identity rule: a plan generation may be stamped at most once for
    /// a node. Re-stamping even the identical `Arc` is rejected with
    /// [`NodeReport::ParamStampConflict`] because the stamp records the
    /// capability-validation provenance consumed by RT gating; replacing
    /// it could silently reinterpret already validated parameter writes.
    /// A revised dynamic-parameter plan must use a fresh plan generation
    /// (and current capability generation). When both namespaces would
    /// conflict, the more specific stamp conflict keeps precedence.
    ///
    /// # Errors
    ///
    /// [`InstallPlanError::FrameBaseMismatch`] または [`InstallPlanError::QueueFull`]。
    pub fn install_plan_stamped(
        &mut self,
        plan: Arc<TransportPlan<EventKind>>,
        due_frames: u64,
        capability_generation: CapabilityGeneration,
    ) -> Result<(), InstallPlanError> {
        self.check_frame_base(plan.frame_base)
            .map_err(InstallPlanError::FrameBaseMismatch)?;
        self.tx
            .try_push(NodeControl::InstallPlanStamped {
                plan,
                due_frames,
                capability_generation,
            })
            .map_err(|_| InstallPlanError::QueueFull(self.queue_full()))
    }

    /// Atomically stages a fixed-size group of absolute-due scheduled
    /// controls. The group travels as one control message: either every
    /// item is accepted for the same drain ordering, or the whole group
    /// is rejected without partial queue/vault/stamp/scheduler effects.
    ///
    /// `apply_at` values remain absolute epoch-scoped frames end to end;
    /// this API never converts them to callback-relative `due_frames`.
    /// Consumers must resolve window-relative predictions into absolute
    /// frame plus epoch before enqueueing. Typed late rejection is Exact
    /// evidence that an item did not apply and must not be treated as an
    /// approximate application.
    ///
    /// Plan installs in the group follow the same lifetime generation
    /// identity contract as [`Self::install_plan`]: reuse is valid only
    /// for the identical `Arc`. A different-`Arc` collision, whether
    /// against the retained vault or an earlier install in the same
    /// group, rejects atomically. When the item is stamped and the
    /// generation also conflicts in the stamp namespace, the existing
    /// [`ScheduledControlRejectionKind::ParamStampConflict`] keeps its
    /// more specific precedence; otherwise the rejection is
    /// [`ScheduledControlRejectionKind::PlanGenerationConflict`].
    ///
    /// **RT contract:** non-RT control-surface operation. The group
    /// payload is fixed inline storage; plan references are cloned into a
    /// bounded non-RT retention store before enqueue so a rejected RT
    /// group never performs the last `Arc` drop inside the audio callback.
    ///
    /// # Errors
    ///
    /// [`ScheduledControlError::FrameBaseMismatch`] when any install plan
    /// has a foreign frame base, [`ScheduledControlError::Full`] when the
    /// control queue or bounded retention store is full, or
    /// [`ScheduledControlError::Empty`] for an empty group. On every error
    /// nothing is enqueued and no node state changes.
    pub fn schedule_control_group(
        &mut self,
        group: ScheduledControlGroup,
    ) -> Result<(), ScheduledControlError> {
        if group.is_empty() {
            return Err(ScheduledControlError::Empty);
        }
        for (item_index, item) in group.iter().enumerate() {
            if let Some(plan) = item.plan()
                && plan.frame_base != self.frame_base
            {
                return Err(ScheduledControlError::FrameBaseMismatch {
                    item: item_index,
                    expected: self.frame_base,
                    actual: plan.frame_base,
                });
            }
        }
        let install_count = group.iter().filter(|item| item.plan().is_some()).count();
        if self.scheduled_retention.len() + install_count > self.scheduled_retention.capacity() {
            return Err(ScheduledControlError::Full);
        }

        let sequence = self.next_scheduled_group;
        let retention_before = self.scheduled_retention.len();
        for item in group.iter() {
            if let Some(plan) = item.plan() {
                self.scheduled_retention.push((sequence, Arc::clone(plan)));
            }
        }
        if self
            .tx
            .try_push(NodeControl::ScheduledGroup { sequence, group })
            .is_ok()
        {
            self.next_scheduled_group = self.next_scheduled_group.saturating_add(1);
            Ok(())
        } else {
            self.scheduled_retention.truncate(retention_before);
            self.status.bump(Counter::ControlOverflow);
            Err(ScheduledControlError::Full)
        }
    }

    /// Rebases the node's frame cursor.
    ///
    /// # Errors
    ///
    /// [`QueueFull`] when the control queue is full.
    pub fn set_clock(&mut self, epoch: ClockEpochId, frame: u64) -> Result<(), QueueFull> {
        self.tx
            .try_push(NodeControl::SetClock { epoch, frame })
            .map_err(|_| self.queue_full())
    }

    /// Schedules a device restart (new clock epoch).
    ///
    /// # Errors
    ///
    /// [`QueueFull`] when the control queue is full.
    pub fn device_restart(&mut self, base_frame: u64) -> Result<(), QueueFull> {
        self.tx
            .try_push(NodeControl::DeviceRestart { base_frame })
            .map_err(|_| self.queue_full())
    }

    /// Publishes the live-input stamp→frame anchor (or clears it with
    /// `None`) — applied at the node's next callback head.
    ///
    /// # Errors
    ///
    /// [`QueueFull`] when the control queue is full.
    pub fn set_clock_anchor(&mut self, anchor: Option<ClockAnchor>) -> Result<(), QueueFull> {
        self.tx
            .try_push(NodeControl::SetClockAnchor { anchor })
            .map_err(|_| self.queue_full())
    }

    /// Installs `plan` as the node's single active
    /// [`ControlChunkPlan`] — the Event Chunks wire of Issue #318.
    /// Applied at the next callback head; the previously installed
    /// plan is replaced (its `Arc` stays vault-kept until evicted
    /// through the non-RT retirement channel, so no RT-side drop runs
    /// its destructor).
    ///
    /// `plan.frame_base` is verified against the attach-time frame
    /// base and the plan's activation-time scratch bounds are
    /// validated against the node's fixed ceilings *before* any queue
    /// interaction — a rejected plan is never staged, queued, or
    /// counted; the installed plan and node state are untouched.
    ///
    /// This is the *unstamped* install path — the same legacy/unstamped
    /// semantics [`Self::install_plan`] documents: chunk-delivered
    /// `ParamValue` events are not covered by param capability
    /// invalidation stamps. Installing a plan delivers wire-legal
    /// events but certifies no class — negotiating and grading the
    /// [`ruviform_plugin_core::ControlDeliveryClass`] claim remains
    /// the consumer's
    /// [`evaluate_control_delivery`] / [`certify_chunk_delivery`]
    /// responsibility.
    ///
    /// [`Self::install_plan`]: Self::install_plan
    /// [`evaluate_control_delivery`]: crate::evaluate_control_delivery
    /// [`certify_chunk_delivery`]: crate::certify_chunk_delivery
    ///
    /// # Errors
    ///
    /// [`InstallChunkPlanError::FrameBaseMismatch`] when
    /// `plan.frame_base` differs from [`Self::frame_base`],
    /// [`InstallChunkPlanError::TooManySegments`] /
    /// [`InstallChunkPlanError::ChunkBudgetExceeded`] when the plan
    /// exceeds the node's activation-time bounds, or
    /// [`InstallChunkPlanError::QueueFull`] when the control queue is
    /// full.
    pub fn install_chunk_plan(
        &mut self,
        plan: Arc<ControlChunkPlan>,
    ) -> Result<(), InstallChunkPlanError> {
        self.check_frame_base(plan.frame_base())
            .map_err(InstallChunkPlanError::FrameBaseMismatch)?;
        let segments = plan.segments().len();
        if segments > CHUNK_PLAN_MAX_SEGMENTS {
            return Err(InstallChunkPlanError::TooManySegments {
                segments,
                max: CHUNK_PLAN_MAX_SEGMENTS,
            });
        }
        let bounds = plan.call_scratch_bounds(self.max_frames);
        if bounds.chunks > CHUNK_MAX_EVENTS_PER_CALL {
            return Err(InstallChunkPlanError::ChunkBudgetExceeded {
                required: bounds.chunks,
                max: CHUNK_MAX_EVENTS_PER_CALL,
            });
        }
        self.tx
            .try_push(NodeControl::InstallChunkPlan { plan })
            .map_err(|_| InstallChunkPlanError::QueueFull(self.queue_full()))
    }

    /// Strict V1 audio-rate admission. Derives the maximum stream, value
    /// and update-rate requirements from the frozen plan and attachment,
    /// including held priming and caller-reserved coevents. Queue success
    /// is not activation: inspect [`NodeReport::AudioRateActivation`] and
    /// [`Self::drain_reports_with_loss`]. Reinstall on capability changes.
    ///
    /// **RT contract:** non-RT only; never waits on the callback.
    ///
    /// # Errors
    ///
    /// Rejects before enqueueing on unverified timebase/precision, stale
    /// segments, unsupported targets, excessive load or a full queue.
    pub fn install_audio_rate_plan(
        &mut self,
        plan: Arc<ControlChunkPlan>,
        admission: crate::AudioRateAdmission<'_>,
    ) -> Result<crate::ControlResourceBudget, crate::AudioRateError> {
        self.check_frame_base(plan.frame_base())
            .map_err(InstallChunkPlanError::FrameBaseMismatch)
            .map_err(crate::AudioRateError::Install)?;
        let budget = crate::audio_rate::admit(&plan, self.max_frames, admission)?;
        self.tx
            .try_push(NodeControl::InstallAudioRatePlan {
                plan,
                correlation: admission.correlation,
                generation: admission.generation,
            })
            .map_err(|_| {
                crate::AudioRateError::Install(InstallChunkPlanError::QueueFull(self.queue_full()))
            })?;
        Ok(budget)
    }

    /// Drains every pending report — non-RT.
    ///
    /// This legacy convenience discards the loss bracket. Consumers that
    /// need completeness evidence use [`Self::drain_reports_with_loss`]
    /// and inspect its cumulative overflow counters.
    #[must_use]
    pub fn drain_reports(&mut self) -> Vec<NodeReport> {
        self.drain_reports_with_loss().reports
    }

    /// Drains every pending report and exposes the report-overflow
    /// counters bracketing the drain — non-RT.
    pub fn drain_reports_with_loss(&mut self) -> NodeReportBatch {
        let report_overflows_before = self.status.snapshot().report_overflows;
        let mut reports = Vec::new();
        while let Ok(report) = self.rx.try_pop() {
            match &report {
                NodeReport::ScheduledControlAccepted { group }
                | NodeReport::ScheduledControlRejected { group, .. } => {
                    self.scheduled_retention
                        .retain(|(retained_group, _)| *retained_group != *group);
                }
                _ => {}
            }
            reports.push(report);
        }
        // Retired plan `Arc`s are dropped here so their destructors
        // run on the non-RT side — the guarantee the node vaults make.
        while self.plan_retire_rx.try_pop().is_ok() {}
        while self.chunk_retire_rx.try_pop().is_ok() {}
        let report_overflows_after = self.status.snapshot().report_overflows;
        NodeReportBatch {
            reports,
            report_overflows_before,
            report_overflows_after,
        }
    }

    /// Drains every pending process-outcome observation — non-RT.
    ///
    /// This convenience discards the loss bracket. Completeness-sensitive
    /// consumers use [`Self::drain_process_outcomes_with_loss`].
    #[must_use]
    pub fn drain_process_outcomes(&mut self) -> Vec<ProcessOutcomeReport> {
        self.drain_process_outcomes_with_loss().outcomes
    }

    /// Drains every pending process-outcome observation and exposes the
    /// outcome-overflow counters bracketing the drain — non-RT.
    pub fn drain_process_outcomes_with_loss(&mut self) -> ProcessOutcomeBatch {
        let outcome_overflows_before = self.status.snapshot().outcome_overflows;
        let mut outcomes = Vec::new();
        while let Ok(outcome) = self.outcome_rx.try_pop() {
            outcomes.push(outcome);
        }
        let outcome_overflows_after = self.status.snapshot().outcome_overflows;
        ProcessOutcomeBatch {
            outcomes,
            outcome_overflows_before,
            outcome_overflows_after,
        }
    }

    /// Enables or disables per-call musical-transport diagnostics.
    ///
    /// The observer is opt-in. When disabled the RT path performs no
    /// diagnostics record construction or queue operation beyond one
    /// relaxed atomic load; the bounded handoff itself is allocated at
    /// attach time, never in the audio callback.
    pub fn set_transport_diagnostics_enabled(&self, enabled: bool) {
        self.status.set_transport_diagnostics_enabled(enabled);
    }

    /// Drains every pending transport-diagnostics record and exposes the
    /// diagnostics-overflow counters bracketing the drain — non-RT.
    pub fn drain_transport_diagnostics_with_loss(&mut self) -> TransportDiagnosticsBatch {
        let before = self.status.snapshot().transport_diagnostics_overflows;
        let mut records = Vec::new();
        while let Ok(record) = self.diagnostics.transport_rx.try_pop() {
            records.push(record);
        }
        let after = self.status.snapshot().transport_diagnostics_overflows;
        TransportDiagnosticsBatch {
            records,
            transport_diagnostics_overflows_before: before,
            transport_diagnostics_overflows_after: after,
        }
    }

    /// Drains every pending transport-diagnostics record — non-RT.
    /// Completeness-sensitive consumers use
    /// [`Self::drain_transport_diagnostics_with_loss`].
    #[must_use]
    pub fn drain_transport_diagnostics(&mut self) -> Vec<TransportDiagnosticsRecord> {
        self.drain_transport_diagnostics_with_loss().records
    }

    /// Enables or disables the frame-indexed PCM ring diagnostics observer.
    ///
    /// This control is separate from the rf#1220 musical-transport seam.
    /// Configure it at a non-RT attach/session boundary. The RT leg performs
    /// one relaxed atomic load while disabled and does not scan ring tags or
    /// construct an observation. Controls are attach-scoped: after endpoint
    /// reattach, reacquire the new node control and opt in again.
    pub fn set_frame_ring_diagnostics_enabled(&self, enabled: bool) {
        self.diagnostics.frame_ring_control.set_enabled(enabled);
    }

    /// Drains up to one bounded batch of frame-ring diagnostics records and
    /// exposes handoff-drop counters bracketing the drain — non-RT.
    pub fn drain_frame_ring_diagnostics_with_loss(&mut self) -> FrameRingDiagnosticsBatch {
        let dropped_before = self.status.snapshot().frame_ring_diagnostics_overflows;
        let mut batch = FrameRingDiagnosticsBatch::default();
        while batch.len < batch.records.len() {
            let Ok(record) = self.diagnostics.frame_ring_rx.try_pop() else {
                break;
            };
            batch.records[batch.len] = record;
            batch.len += 1;
        }
        batch.dropped_before = dropped_before;
        batch.dropped_after = self.status.snapshot().frame_ring_diagnostics_overflows;
        batch
    }

    /// Drains up to one bounded batch of frame-ring diagnostics records —
    /// non-RT. Completeness-sensitive consumers use
    /// [`Self::drain_frame_ring_diagnostics_with_loss`].
    #[must_use]
    pub fn drain_frame_ring_diagnostics(&mut self) -> Vec<FrameRingDiagnosticsRecord> {
        self.drain_frame_ring_diagnostics_with_loss()
            .as_slice()
            .to_vec()
    }

    fn queue_full(&self) -> QueueFull {
        self.status.bump(Counter::ControlOverflow);
        QueueFull
    }

    /// The node's shared counters.
    #[must_use]
    pub const fn status(&self) -> &Arc<NodeStatus> {
        &self.status
    }

    /// Counter snapshot convenience.
    #[must_use]
    pub fn snapshot(&self) -> crate::NodeStatusSnapshot {
        self.status.snapshot()
    }
}
