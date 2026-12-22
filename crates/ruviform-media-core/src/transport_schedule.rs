//! Generic transport scheduling contract (Issue #190): epoch/generation
//! identity, [`TransportCommand`] → [`AppliedReceipt`] pipeline, bounded
//! half-open logical span scheduling and plugin block-contract legality.
//!
//! The canonical position authority is [`EngineFrame`] inside a
//! [`ClockEpochId`] frame series. All intervals are half-open
//! `[start, end)` — an event at a span's end boundary belongs to the next
//! span exactly once.
//!
//! Layering: the canonical contract and scheduler live in media-core so
//! generic consumers (engines, clock/device, composition, graph) can use
//! them without depending on the plugin extension layer. Plugin wire
//! conversion (`EventList`/`TransportInfo`) lives in `ruviform-plugin-core`.
//! Decisions: `f0fccbd03243:docs/adr/transport-span-scheduler-applied-receipt.md`.
//!
//! ## RT contract
//!
//! [`TransportScheduler::run_callback`] is RT-suitable: allocation-free
//! (the pending/receipt/fault buffers are pre-allocated at construction or
//! `request` time and only pushed within capacity), non-blocking, and
//! every boundary/legality scan is bounded by [`ScheduleBudget`]. All
//! `request`/`preflight`/`install_plan`/`device_restart`/drain methods are
//! non-RT and may allocate. Value types are `Copy` where the type allows.

use std::num::NonZeroU64;
use std::sync::Arc;

use crate::{MediaRange, MediaTime, Ppqn, TempoMap, TimeBase, TransportStatus};

/// Identity of a device-clock epoch: a frame series restarted on device
/// restart. `EngineFrame`s from different epochs are never equal and must
/// not be subtracted.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClockEpochId(u64);

impl ClockEpochId {
    /// Creates an epoch id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Generation of the transport position lineage: bumped by
/// Play/Pause/Stop/Seek (position-epoch changes). Loop wraps and
/// SetLoop/ClearLoop do not bump it — absolute-position events remain
/// valid across loop changes.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransportGeneration(u64);

impl TransportGeneration {
    /// Creates a generation id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Generation of the installed execution plan (tempo map + scheduled
/// events). Bumped when a new [`TransportPlan`] is applied.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlanGeneration(u64);

impl PlanGeneration {
    /// Creates a generation id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Revision of the [`TempoMap`] basis carried by a plan.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TempoMapRevision(u64);

impl TempoMapRevision {
    /// Creates a revision id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Loop occurrence counter: incremented at each loop wrap. Distinguishes
/// the Nth pass through a loop region — a wrap is neither a clock-epoch
/// discontinuity nor a new transport generation.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LoopOccurrence(u64);

impl LoopOccurrence {
    /// Creates an occurrence id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Identifier of a submitted transport command; links a command's
/// `Pending` and `Applied`/`Rejected` receipts.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CommandId(u64);

impl CommandId {
    /// The raw id.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Caller-supplied correlation token for scheduled control items.
///
/// The token is opaque to the scheduler: it is never interpreted,
/// renumbered, or made unique by Ruviform. Consumers that need
/// unambiguous correlation should mint distinct tokens for in-flight
/// items. Scheduled receipts echo this value; legacy callback-relative
/// controls carry `None` instead.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScheduleCorrelationToken(NonZeroU64);

impl ScheduleCorrelationToken {
    /// Creates a caller-owned correlation token.
    ///
    /// Zero is reserved so `Option<ScheduleCorrelationToken>` keeps the
    /// nullable-pointer optimization in bounded RT receipts; use
    /// [`Self::try_new`] when the value is not statically known.
    ///
    /// # Panics
    ///
    /// Panics when `raw` is zero.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        match NonZeroU64::new(raw) {
            Some(value) => Self(value),
            None => panic!("schedule correlation token zero is reserved"),
        }
    }

    /// Creates a caller-owned correlation token, returning `None` for
    /// the reserved zero value.
    #[must_use]
    pub const fn try_new(raw: u64) -> Option<Self> {
        match NonZeroU64::new(raw) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }

    /// The caller-owned raw value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

/// Canonical engine frame inside a [`ClockEpochId`]: the position
/// authority from which callback-relative, span-relative and
/// process-relative offsets are derived.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EngineFrame {
    epoch: ClockEpochId,
    frame: u64,
}

impl EngineFrame {
    /// Creates a frame in `epoch`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(epoch: ClockEpochId, frame: u64) -> Self {
        Self { epoch, frame }
    }

    /// The clock epoch this frame belongs to.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn epoch(self) -> ClockEpochId {
        self.epoch
    }

    /// The raw frame index inside the epoch.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn frame(self) -> u64 {
        self.frame
    }

    /// Whether both frames belong to the same epoch — frames of
    /// different epochs must not be compared or subtracted.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn same_epoch(self, other: Self) -> bool {
        self.epoch.get() == other.epoch.get()
    }

    /// `self - earlier` in frames when both share an epoch and
    /// `self >= earlier`, else `None`. This is the single authority for
    /// frame→offset conversion.
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn checked_offset(self, earlier: Self) -> Option<u64> {
        self.same_epoch(earlier)
            .then(|| self.frame.checked_sub(earlier.frame))
            .flatten()
    }

    /// The exact frame `frames` later in this epoch, or `None` on overflow.
    ///
    /// **RT contract:** RT-suitable — checked integer math.
    #[must_use]
    pub fn checked_advance(self, frames: u64) -> Option<Self> {
        self.frame
            .checked_add(frames)
            .map(|frame| Self::new(self.epoch, frame))
    }

    /// The frame `frames` later in the same epoch, saturated to `u64::MAX`.
    /// Use [`Self::checked_advance`] for exact timestamps and window ends.
    ///
    /// **RT contract:** RT-suitable — saturating pure integer math.
    #[must_use]
    pub fn advance(self, frames: u64) -> Self {
        Self::new(self.epoch, self.frame.saturating_add(frames))
    }
}

/// Generic transport command submitted to the scheduler. `Seek` carries a
/// media-time target; `SetLoop` carries a non-empty half-open region.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TransportCommand {
    /// Begin or resume position advance.
    Play,
    /// Freeze position.
    Pause,
    /// Stop and reset position to zero.
    Stop,
    /// Jump position.
    Seek(MediaTime),
    /// Activate a loop region. Start and duration must each be exactly
    /// representable in the scheduler frame base, with a checked end.
    SetLoop(MediaRange),
    /// Deactivate the loop region.
    ClearLoop,
}

/// How a discontinuity that cannot be represented as a legal physical
/// call boundary is handled.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DeliveryPolicy {
    /// Exact transport: unrepresentable boundaries are rejected — never
    /// silently quantized. Required for offline/exact rendering.
    Exact,
    /// Live-degraded transport: the caller has explicitly opted into
    /// deferring a discontinuity to the next legal boundary within
    /// [`ScheduleBudget::max_deferral`]. The receipt records the actual
    /// applied frame and [`ApplyDegradation`].
    Degraded,
}

/// Lifecycle status of a transport command.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ApplyStatus {
    /// Submitted, not yet staged.
    Requested,
    /// Validated and staged; will be applied at its due frame.
    Pending,
    /// Applied at a frame boundary inside a callback.
    Applied,
    /// Rejected before or instead of application; `reason` is set.
    Rejected,
}

/// Why a command was rejected.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum RejectReason {
    /// The command is semantically invalid (negative position, empty
    /// loop, wrong epoch, …).
    InvalidCommand,
    /// The requested frame belongs to a different clock epoch.
    InvalidEpoch,
    /// A fail-closed scheduled apply reached a callback whose start is
    /// already later than its requested absolute frame.
    ApplyInPast,
    /// A position cannot be represented in the scheduler's frame base.
    PositionUnrepresentable,
    /// The discontinuity cannot be placed on a legal physical-call
    /// boundary under the delivery contract (`Exact` policy).
    UnsupportedExactTransport,
    /// The command/event's generation tag does not match the live
    /// generation (stale).
    StaleGeneration,
    /// A bounded capacity (pending applies, spans, events) is full.
    BudgetExceeded,
    /// A degraded deferral found no legal boundary within
    /// `max_deferral`.
    DeferralExceeded,
}

/// Accuracy loss actually applied under [`DeliveryPolicy::Degraded`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ApplyDegradation {
    /// The discontinuity was applied later than requested.
    DeferredApply {
        /// Requested boundary frame.
        requested: EngineFrame,
        /// Actual applied boundary frame.
        applied: EngineFrame,
    },
}

/// Outcome of a command: the receipt a host observes. Accepted ≠ Applied
/// — the receipt reports the *actual* applied frame, the relevant
/// generations/epoch, an optional degradation and an optional reject
/// reason.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct AppliedReceipt {
    /// The command this receipt belongs to.
    pub id: CommandId,
    /// Terminal/intermediate lifecycle status.
    pub status: ApplyStatus,
    /// The requested apply frame.
    pub requested_frame: EngineFrame,
    /// The frame the command was actually applied at (`Applied` only).
    pub applied_frame: Option<EngineFrame>,
    /// Transport generation after this receipt was produced.
    pub transport_generation: TransportGeneration,
    /// Plan generation after this receipt was produced.
    pub plan_generation: PlanGeneration,
    /// Clock epoch after this receipt was produced.
    pub clock_epoch: ClockEpochId,
    /// Applied degradation, if any.
    pub degradation: Option<ApplyDegradation>,
    /// Reject reason, if `status == Rejected`.
    pub reason: Option<RejectReason>,
    /// Caller-supplied correlation token for scheduled controls.
    /// Legacy callback-relative controls do not own a token and use
    /// `None`.
    pub correlation: Option<ScheduleCorrelationToken>,
}

/// Classification of a bounded, observable RT fault.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum FaultKind {
    /// A callback window or command apply boundary was not representable.
    UnrepresentableBoundary,
    /// A loop wrap could not be represented legally (transport keeps
    /// running; the span is marked undeliverable).
    UnrepresentableLoopWrap,
    /// An event whose generation tag mismatched the live span was
    /// skipped.
    StaleEventGeneration,
    /// More span boundaries than `max_spans_per_callback` arose; the
    /// callback tail was emitted as a single best-effort span.
    SpanBudgetExceeded,
    /// More matching events than `max_events_per_span`; the tail was
    /// dropped.
    EventBudgetExceeded,
    /// The fault ledger itself overflowed; further faults increment
    /// `TransportScheduler::fault_overflow` only.
    FaultLedgerOverflow,
}

/// A bounded observable fault from the RT path. RT work never panics or
/// silently succeeds on a contract violation — it records a fault.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScheduleFault {
    /// What went wrong.
    pub kind: FaultKind,
    /// Callback-relative context: the frame at which it happened.
    pub at: EngineFrame,
    /// Kind-specific detail (span length, event count, …).
    pub detail: u64,
    /// Correlation token when the fault is attributable to one
    /// scheduled control item. In particular, an
    /// [`FaultKind::UnrepresentableBoundary`] caused by an apply boundary
    /// with exactly one pending item echoes that item's token. Faults
    /// shared by multiple items, loop/event/budget faults, and faults
    /// otherwise not attributable to a single control item use `None`;
    /// Ruviform does not invent correlation.
    pub correlation: Option<ScheduleCorrelationToken>,
}

/// Bounded-work budgets evaluated non-RT and enforced on the RT path.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScheduleBudget {
    /// Maximum logical spans emitted per callback.
    pub max_spans_per_callback: u32,
    /// Maximum events delivered per span.
    pub max_events_per_span: u32,
    /// Maximum staged pending applies.
    pub max_pending_applies: u32,
    /// Maximum deferral distance (frames) for
    /// [`DeliveryPolicy::Degraded`].
    pub max_deferral: u32,
}

impl ScheduleBudget {
    /// Creates a budget.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(
        max_spans_per_callback: u32,
        max_events_per_span: u32,
        max_pending_applies: u32,
        max_deferral: u32,
    ) -> Self {
        Self {
            max_spans_per_callback,
            max_events_per_span,
            max_pending_applies,
            max_deferral,
        }
    }
}

impl Default for ScheduleBudget {
    fn default() -> Self {
        Self::new(64, 256, 16, 4096)
    }
}

/// Whether the target can accept in-block transport updates (e.g. CLAP
/// `CLAP_EVENT_TRANSPORT`). `Unknown`/`Declared` are *not* treated as
/// supported — only `Verified` may enable the in-block path.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum InBlockTransportSupport {
    /// Support not established — never treated as supported.
    Unknown,
    /// Declared by the plugin but not yet verified by the adapter —
    /// never treated as supported.
    Declared,
    /// Verified end-to-end by the adapter for this plugin.
    Verified,
}

/// Activated plugin block contract: the physical `process` call must
/// satisfy `min_frames <= frames <= max_frames` (an L1 contract may
/// delegate `min_frames` to a child contract — that is the caller's
/// `min_frames` input, see `transport_bridge` in plugin-core).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlockContract {
    /// Minimum legal frames per physical call (0 = unconstrained).
    pub min_frames: u32,
    /// Maximum legal frames per physical call.
    pub max_frames: u32,
    /// Verified in-block transport-update capability.
    pub in_block: InBlockTransportSupport,
}

impl BlockContract {
    /// Creates a contract.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(min_frames: u32, max_frames: u32, in_block: InBlockTransportSupport) -> Self {
        Self {
            min_frames,
            max_frames,
            in_block,
        }
    }

    /// Whether a physical call of exactly `len` frames is legal.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn legal_call_len(&self, len: u32) -> bool {
        len >= self.min_frames && len <= self.max_frames
    }

    /// Whether a span of `len` frames can be delivered as one or more
    /// legal physical calls: either one call (`min <= len <= max`) or an
    /// even split into `ceil(len/max)` chunks each `>= min`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure integer math.
    #[must_use]
    pub const fn legal_span_len(&self, len: u32) -> bool {
        if len == 0 {
            return false;
        }
        if len <= self.max_frames {
            return len >= self.min_frames;
        }
        let chunks = len.div_ceil(self.max_frames);
        len >= chunks * self.min_frames
    }

    /// The legal call partition for `len`, or `None` when
    /// [`Self::legal_span_len`] is false.
    ///
    /// **RT contract:** RT-suitable — `const`, pure integer math.
    #[must_use]
    pub const fn partition(&self, len: u32) -> Option<CallPartition> {
        if !self.legal_span_len(len) {
            return None;
        }
        let chunks = len.div_ceil(self.max_frames);
        Some(CallPartition {
            len,
            chunks,
            base: len / chunks,
            rem: len % chunks,
        })
    }
}

/// An even split of a span into `chunks` physical calls each in
/// `[min_frames, max_frames]`: the first `rem` chunks carry `base + 1`
/// frames, the rest `base`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct CallPartition {
    len: u32,
    chunks: u32,
    base: u32,
    rem: u32,
}

impl CallPartition {
    /// Number of physical calls.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn chunks(&self) -> u32 {
        self.chunks
    }

    /// The `(offset, frames)` of chunk `i` — `i < chunks`.
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn chunk(&self, i: u32) -> (u32, u32) {
        debug_assert!(i < self.chunks);
        let offset = if i <= self.rem {
            i * (self.base + 1)
        } else {
            self.rem * (self.base + 1) + (i - self.rem) * self.base
        };
        let frames = self.base + u32::from(i < self.rem);
        debug_assert!(offset + frames <= self.len);
        (offset, frames)
    }
}

/// A plan-scheduled event: canonical absolute `position`, causal
/// `source_sequence` ordering key, generation tags and an opaque payload.
///
/// `transport_generation: Some(tg)` binds the event to one position epoch
/// (e.g. a live-injected one-shot); `None` marks it absolute — it fires
/// whenever the transport position passes `position` under the same plan.
///
/// **RT contract:** RT-suitable — `Copy` when `P` is `Copy`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ScheduledEvent<P> {
    /// Canonical absolute position (converted to scheduler ticks at
    /// plan build).
    pub position: MediaTime,
    /// Explicit causal ordering key for same-position events — stable
    /// source order is preserved, no universal note-off-before-note-on
    /// rule is imposed.
    pub source_sequence: u64,
    /// Plan the event was compiled under.
    pub plan_generation: PlanGeneration,
    /// Optional transport-generation binding (`None` = absolute).
    pub transport_generation: Option<TransportGeneration>,
    /// Opaque payload.
    pub payload: P,
    /// `position` in the plan's frame base, stamped by the builder.
    pub(crate) position_ticks: i64,
}

impl<P> ScheduledEvent<P> {
    /// Creates an absolute-position event.
    ///
    /// **RT contract:** non-RT — construction happens at plan build.
    #[must_use]
    pub const fn new(position: MediaTime, source_sequence: u64, payload: P) -> Self {
        Self {
            position,
            source_sequence,
            plan_generation: PlanGeneration::new(0),
            transport_generation: None,
            payload,
            position_ticks: 0,
        }
    }

    /// Returns a copy bound to transport generation `tg`.
    ///
    /// **RT contract:** non-RT — construction happens at plan build.
    #[must_use]
    pub fn bound_to(self, tg: TransportGeneration) -> Self {
        Self {
            transport_generation: Some(tg),
            ..self
        }
    }

    /// `position` expressed in the plan's `frame_base` ticks — the
    /// value span windows and chase scans compare against
    /// `SpanContext::position_ticks`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn position_ticks(&self) -> i64 {
        self.position_ticks
    }
}

/// An immutable compiled plan: tempo map + scheduled events, installed
/// atomically under a new [`PlanGeneration`].
///
/// Built non-RT by [`TransportPlanBuilder`]; the RT path only reads it
/// through `Arc`.
#[derive(Debug)]
pub struct TransportPlan<P> {
    /// The plan's generation tag (matched against event tags).
    pub generation: PlanGeneration,
    /// Tempo-map revision this plan was compiled from.
    pub tempo_revision: TempoMapRevision,
    /// Tempo map used for `musical` transport info (optional).
    ///
    /// Musical transport is available only when this map and
    /// [`Self::musical_ppqn`] are both present. A missing half is an
    /// honest negative state — the scheduler never substitutes a
    /// fallback tempo map or the conventional 960 PPQN.
    pub tempo_map: Option<Arc<TempoMap>>,
    /// Plugin-facing tick resolution for `musical` transport info
    /// (optional, independent of [`Self::tempo_map`]).
    pub musical_ppqn: Option<Ppqn>,
    /// Events sorted by `(position_ticks, source_sequence)`.
    pub events: Box<[ScheduledEvent<P>]>,
    /// Time base the event `position_ticks` are expressed in.
    pub frame_base: TimeBase,
}

/// Non-RT builder for [`TransportPlan`]: validates event positions,
/// stamps generation tags and enforces sorted order.
#[derive(Debug)]
pub struct TransportPlanBuilder<P> {
    frame_base: TimeBase,
    generation: PlanGeneration,
    tempo_revision: TempoMapRevision,
    tempo_map: Option<Arc<TempoMap>>,
    musical_ppqn: Option<Ppqn>,
    events: Vec<ScheduledEvent<P>>,
}

impl<P> TransportPlanBuilder<P> {
    /// Creates a builder for plan `generation` in `frame_base` (one tick
    /// == one engine frame in this `PoC`).
    ///
    /// **RT contract:** non-RT — allocates.
    #[must_use]
    pub fn new(frame_base: TimeBase, generation: PlanGeneration) -> Self {
        Self {
            frame_base,
            generation,
            tempo_revision: TempoMapRevision::new(0),
            tempo_map: None,
            musical_ppqn: None,
            events: Vec::new(),
        }
    }

    /// Attaches a tempo map + revision without selecting a plugin-facing
    /// PPQN. This is an honest negative musical state: the compiled plan
    /// carries the tempo source, but musical transport remains unavailable
    /// until a PPQN is also supplied.
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn with_tempo_map(mut self, map: Arc<TempoMap>, revision: TempoMapRevision) -> Self {
        self.tempo_map = Some(map);
        self.tempo_revision = revision;
        self
    }

    /// Selects the plugin-facing PPQN without attaching a tempo map.
    /// This is also an honest negative musical state when no map is
    /// present; the value is never treated as a fallback resolution.
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn with_musical_ppqn(mut self, ppqn: Ppqn) -> Self {
        self.musical_ppqn = Some(ppqn);
        self
    }

    /// Supplies the complete plan-owned musical transport source in one
    /// builder call: tempo map, its revision, and the consumer-selected
    /// plugin-facing PPQN. Both halves then share the plan's generation
    /// and apply boundary, so spans never mix a new tempo map with an
    /// older PPQN policy.
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn with_musical_transport(
        mut self,
        map: Arc<TempoMap>,
        revision: TempoMapRevision,
        ppqn: Ppqn,
    ) -> Self {
        self.tempo_map = Some(map);
        self.tempo_revision = revision;
        self.musical_ppqn = Some(ppqn);
        self
    }

    /// Adds an event. Positions must convert exactly to the frame base.
    ///
    /// **RT contract:** non-RT — allocates.
    ///
    /// # Errors
    ///
    /// [`crate::Error::TimeOverflow`] when the position cannot be
    /// represented in the plan frame base or overflows `i64` ticks.
    pub fn event(
        &mut self,
        position: MediaTime,
        source_sequence: u64,
        payload: P,
    ) -> crate::Result<&mut Self> {
        let ticks =
            media_time_ticks(position, self.frame_base).ok_or(crate::Error::TimeOverflow)?;
        self.events.push(ScheduledEvent {
            position_ticks: ticks,
            ..ScheduledEvent::new(position, source_sequence, payload)
        });
        Ok(self)
    }

    /// Adds a generation-bound event.
    ///
    /// **RT contract:** non-RT — allocates.
    ///
    /// # Errors
    ///
    /// Same as [`Self::event`].
    pub fn bound_event(
        &mut self,
        position: MediaTime,
        source_sequence: u64,
        tg: TransportGeneration,
        payload: P,
    ) -> crate::Result<&mut Self> {
        let ticks =
            media_time_ticks(position, self.frame_base).ok_or(crate::Error::TimeOverflow)?;
        self.events.push(
            ScheduledEvent::new(position, source_sequence, payload)
                .bound_to(tg)
                .with_ticks(ticks),
        );
        Ok(self)
    }

    /// Sorts events by `(position, source_sequence)`, stamps the plan
    /// generation and freezes the plan.
    ///
    /// **RT contract:** non-RT — allocates.
    #[must_use]
    pub fn build(mut self) -> TransportPlan<P> {
        self.events
            .sort_by_key(|e| (e.position_ticks, e.source_sequence));
        for e in &mut self.events {
            e.plan_generation = self.generation;
        }
        TransportPlan {
            generation: self.generation,
            tempo_revision: self.tempo_revision,
            tempo_map: self.tempo_map,
            musical_ppqn: self.musical_ppqn,
            events: self.events.into_boxed_slice(),
            frame_base: self.frame_base,
        }
    }
}

impl<P> ScheduledEvent<P> {
    pub(crate) const fn with_ticks(mut self, ticks: i64) -> Self {
        self.position_ticks = ticks;
        self
    }
}

/// Transport context carried by one logical span. All values are the
/// context *at the span start*; during `Playing`, position advances by
/// one frame-base tick per frame.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SpanContext {
    /// Playback status for the span.
    pub status: TransportStatus,
    /// Position at the span start, in `position_base` ticks.
    pub position_ticks: i64,
    /// Base of `position_ticks` (one tick == one frame in this `PoC`).
    pub position_base: TimeBase,
    /// Active loop region `(start, end)` in `position_base` ticks.
    pub loop_ticks: Option<(i64, i64)>,
    /// Which pass through the loop this span belongs to.
    pub occurrence: LoopOccurrence,
    /// Clock epoch of the span's frame series.
    pub clock_epoch: ClockEpochId,
    /// Live transport generation for event tag matching.
    pub transport_generation: TransportGeneration,
    /// Live plan generation for event tag matching.
    pub plan_generation: PlanGeneration,
    /// Tempo-map revision the plan was compiled from.
    pub tempo_revision: TempoMapRevision,
}

impl SpanContext {
    /// Position as a [`MediaTime`] `offset` frames after the span start
    /// (position advances only while `Playing`).
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn position_at_offset(&self, offset: u32) -> MediaTime {
        let advance = i64::from(offset) * i64::from(self.status == TransportStatus::Playing);
        MediaTime::new(self.position_ticks + advance, self.position_base)
    }

    /// Position at the span start.
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn position(&self) -> MediaTime {
        MediaTime::new(self.position_ticks, self.position_base)
    }

    /// The active loop region as a [`MediaRange`].
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn loop_range(&self) -> Option<MediaRange> {
        self.loop_ticks.map(|(s, e)| {
            MediaRange::new(
                MediaTime::new(s, self.position_base),
                crate::MediaDuration::new(e - s, self.position_base),
            )
        })
    }
}

/// One half-open logical transport span `[start, end)` inside a
/// callback. `deliverable == false` means no legal physical-call
/// partition exists under the delivery contract — the span is still
/// emitted (time keeps running) with a recorded fault; the sink must not
/// deliver it.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TransportSpan {
    /// Span start frame.
    pub start: EngineFrame,
    /// Span end frame (exclusive).
    pub end: EngineFrame,
    /// Transport context for the whole span.
    pub ctx: SpanContext,
    /// Whether a legal physical-call partition exists.
    pub deliverable: bool,
}

impl TransportSpan {
    /// Span length in frames.
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn frames(&self) -> u32 {
        u32::try_from(self.end.frame.saturating_sub(self.start.frame)).unwrap_or(u32::MAX)
    }
}

/// The generation-tag half of [`event_engine_frame`]: `true` when the
/// event's `plan_generation` matches the span context's live plan
/// generation and its optional `transport_generation` binding matches
/// the live transport generation (`None` = absolute, always matches).
///
/// Span-chase / replay code that scans plan events *outside* the
/// current window uses this to apply the same staleness rule — an
/// event whose tags do not match can never fire and must not count
/// toward reconstructed note state.
///
/// **RT contract:** RT-suitable — pure comparisons.
#[must_use]
pub fn event_generation_matches<P>(ctx: &SpanContext, event: &ScheduledEvent<P>) -> bool {
    if event.plan_generation != ctx.plan_generation {
        return false;
    }
    if let Some(tg) = event.transport_generation
        && tg != ctx.transport_generation
    {
        return false;
    }
    true
}

/// The single authority mapping a scheduled event to its engine frame
/// inside a span: `Some(frame)` when the event's generation tags match
/// the span's live generations and its position falls inside the span's
/// `[pos_start, pos_end)` range; `None` = stale or out of range (do not
/// deliver).
///
/// **RT contract:** RT-suitable — pure integer math.
#[must_use]
pub fn event_engine_frame<P>(
    span: &TransportSpan,
    event: &ScheduledEvent<P>,
) -> Option<EngineFrame> {
    if !event_generation_matches(&span.ctx, event) {
        return None;
    }
    if span.ctx.status != TransportStatus::Playing {
        return None;
    }
    let offset = event.position_ticks.checked_sub(span.ctx.position_ticks)?;
    if offset < 0 || offset >= i64::from(span.frames()) {
        return None;
    }
    Some(span.start.advance(u64::try_from(offset).ok()?))
}

/// The sub-slice of `plan.events` whose absolute positions fall inside
/// the span's `[pos_start, pos_start + frames)` position range, in
/// stable `(position, source_sequence)` order. Empty when the span is
/// not `Playing` (position does not advance, so nothing fires).
///
/// Because positions are absolute and the scheduler re-walks the plan
/// per span, the same in-loop event matches exactly once per loop
/// occurrence — never duplicated inside one occurrence, never dropped.
///
/// **RT contract:** RT-suitable — binary search, no allocation.
#[must_use]
pub fn span_event_window<'a, P>(
    plan: &'a TransportPlan<P>,
    span: &TransportSpan,
) -> &'a [ScheduledEvent<P>] {
    if span.ctx.status != TransportStatus::Playing {
        return &[];
    }
    let lo = span.ctx.position_ticks;
    let hi = lo.saturating_add(i64::from(span.frames()));
    let start = plan.events.partition_point(|e| e.position_ticks < lo);
    let end = plan.events.partition_point(|e| e.position_ticks < hi);
    &plan.events[start..end.max(start)]
}

/// The plan-owned musical transport source for one emitted span.
///
/// `tempo_map` is borrowed from the active plan only for the duration
/// of the sink call; `ppqn` is the consumer-selected projection
/// resolution carried by the same plan. Both are independent optional
/// inputs. Musical transport is defined only when both are `Some`;
/// neither the scheduler nor downstream nodes may invent the missing
/// half or fall back to fixed PPQN 960.
///
/// **RT contract:** RT-suitable — `Copy` value type holding references
/// the scheduler already owns through the active plan.
#[derive(Copy, Clone, Debug, Default)]
pub struct MusicalTimeSource<'a> {
    /// Tempo map of the active plan, when the plan carries one.
    pub tempo_map: Option<&'a TempoMap>,
    /// Plugin-facing tick resolution of the active plan, when supplied.
    pub ppqn: Option<Ppqn>,
}

/// Sink receiving each emitted logical span plus its scheduled events
/// (the position-windowed slice of the active plan; per-event
/// deliverability is decided by [`event_engine_frame`]) and the musical
/// source of the plan active for that span.
pub trait SpanSink<P> {
    /// Called once per emitted span, in frame order.
    ///
    /// `musical` always describes the plan active for this specific
    /// span. After a mid-callback plan install, earlier spans keep the
    /// previous plan's source and later spans use the new plan's source.
    ///
    /// **RT contract:** RT-suitable — the implementation must not
    /// allocate, block or do I/O.
    fn span(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<P>],
        musical: MusicalTimeSource<'_>,
    );

    /// Delivers the same window together with the actual active plan.
    /// A sink reconstructing prefix state needs this distinction:
    /// generation zero can mean no plan yet *or* a valid installed plan.
    /// Queued and rejected installs are never exposed here. Existing
    /// sinks receive exactly one ordinary [`Self::span`] call by default.
    ///
    /// **RT contract:** borrowed only for this call; no allocation,
    /// blocking, or I/O.
    fn span_with_plan(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<P>],
        musical: MusicalTimeSource<'_>,
        _active_plan: Option<&TransportPlan<P>>,
    ) {
        self.span(span, events, musical);
    }
}

/// Command payload after validation, with positions converted to
/// frame-base ticks.
#[derive(Copy, Clone, Debug)]
enum Validated {
    Simple,
    ClearLoop,
    Seek(i64),
    Loop(i64, i64),
}

#[derive(Debug)]
enum PendingKind<P> {
    Command(TransportCommand),
    InstallPlan(Arc<TransportPlan<P>>),
}

#[derive(Debug)]
struct PendingApply<P> {
    id: CommandId,
    due: u64,
    kind: PendingKind<P>,
    policy: DeliveryPolicy,
    correlation: Option<ScheduleCorrelationToken>,
    fail_closed_late: bool,
}

/// One absolute-due scheduler submission borrowed by the atomic staging
/// API.
///
/// The borrowed plan reference is cloned into scheduler-owned pending
/// state only after the whole group validates. The caller-facing bridge
/// envelope owns the plan; this view exists so bounded RT callers can
/// stage a fixed-size group without allocating or moving a temporary
/// `Vec`.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug)]
pub enum ScheduledApply<'a, P> {
    /// A transport command at an absolute engine frame.
    Transport {
        /// The command to validate and apply.
        command: TransportCommand,
        /// Absolute engine frame, including its clock epoch.
        apply_at: EngineFrame,
        /// Caller-owned correlation token echoed into receipts.
        correlation: ScheduleCorrelationToken,
    },
    /// A plan install at an absolute engine frame.
    InstallPlan {
        /// The plan reference committed into pending state after the
        /// whole group validates.
        plan: &'a Arc<TransportPlan<P>>,
        /// Absolute engine frame, including its clock epoch.
        apply_at: EngineFrame,
        /// Caller-owned correlation token echoed into receipts.
        correlation: ScheduleCorrelationToken,
    },
}

impl<P> ScheduledApply<'_, P> {
    const fn apply_at(&self) -> EngineFrame {
        match *self {
            Self::Transport { apply_at, .. } | Self::InstallPlan { apply_at, .. } => apply_at,
        }
    }

    const fn correlation(&self) -> ScheduleCorrelationToken {
        match *self {
            Self::Transport { correlation, .. } | Self::InstallPlan { correlation, .. } => {
                correlation
            }
        }
    }
}

/// Atomic scheduled-group staging rejection. `item` is the zero-based
/// index inside the submitted group; `receipt` carries the typed reason
/// and the caller-supplied correlation token.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ScheduledApplyRejection {
    /// Zero-based item index inside the submitted group.
    pub item: usize,
    /// The rejected receipt that would be observable for this item.
    pub receipt: AppliedReceipt,
}

/// Generic transport scheduler (`PoC`, Issue #190): a non-RT request side
/// ([`Self::request`], [`Self::preflight`], [`Self::install_plan`],
/// [`Self::device_restart`], drain methods) and the RT
/// [`Self::run_callback`] that splits each callback into bounded half-open
/// logical spans at transport-context discontinuities.
///
/// One scheduler instance models one downstream delivery contract; a host
/// with several plugins evaluates each plugin's [`BlockContract`]
/// independently (per-plugin delivery is issue #196's adapter scope).
#[derive(Debug)]
pub struct TransportScheduler<P> {
    frame_base: TimeBase,
    contract: BlockContract,
    policy: DeliveryPolicy,
    budget: ScheduleBudget,
    epoch: ClockEpochId,
    tg: TransportGeneration,
    pg: PlanGeneration,
    tempo_rev: TempoMapRevision,
    status: TransportStatus,
    anchor_frame: u64,
    anchor_pos: i64,
    loop_ticks: Option<(i64, i64)>,
    occurrence: LoopOccurrence,
    plan: Option<Arc<TransportPlan<P>>>,
    pending: Vec<PendingApply<P>>,
    receipts: Vec<AppliedReceipt>,
    faults: Vec<ScheduleFault>,
    /// Faults dropped because the ledger was full.
    pub fault_overflow: u64,
    next_cmd: u64,
    next_pg: u64,
}

impl<P> TransportScheduler<P> {
    /// Creates a scheduler. `frame_base` is the media-time base where one
    /// tick equals one engine frame (`PoC`: no varispeed).
    ///
    /// **RT contract:** non-RT — allocates the bounded ledgers.
    #[must_use]
    pub fn new(
        frame_base: TimeBase,
        contract: BlockContract,
        policy: DeliveryPolicy,
        budget: ScheduleBudget,
    ) -> Self {
        let cap = (budget.max_pending_applies as usize) * 3 + 8;
        Self {
            frame_base,
            contract,
            policy,
            budget,
            epoch: ClockEpochId::new(0),
            tg: TransportGeneration::new(0),
            pg: PlanGeneration::new(0),
            tempo_rev: TempoMapRevision::new(0),
            status: TransportStatus::Stopped,
            anchor_frame: 0,
            anchor_pos: 0,
            loop_ticks: None,
            occurrence: LoopOccurrence::new(0),
            plan: None,
            pending: Vec::with_capacity(budget.max_pending_applies as usize),
            receipts: Vec::with_capacity(cap),
            faults: Vec::with_capacity(64),
            fault_overflow: 0,
            next_cmd: 1,
            next_pg: 1,
        }
    }

    /// The active clock epoch.
    #[must_use]
    pub const fn epoch(&self) -> ClockEpochId {
        self.epoch
    }

    /// Live transport generation.
    #[must_use]
    pub const fn transport_generation(&self) -> TransportGeneration {
        self.tg
    }

    /// Live plan generation.
    #[must_use]
    pub const fn plan_generation(&self) -> PlanGeneration {
        self.pg
    }

    /// Live tempo-map revision.
    #[must_use]
    pub const fn tempo_revision(&self) -> TempoMapRevision {
        self.tempo_rev
    }

    /// Current status.
    #[must_use]
    pub const fn status(&self) -> TransportStatus {
        self.status
    }

    /// Current loop occurrence.
    #[must_use]
    pub const fn occurrence(&self) -> LoopOccurrence {
        self.occurrence
    }

    /// The delivery contract.
    #[must_use]
    pub const fn contract(&self) -> BlockContract {
        self.contract
    }

    /// The frame base.
    #[must_use]
    pub const fn frame_base(&self) -> TimeBase {
        self.frame_base
    }

    /// The active plan, if one is installed — shared so an RT sink can
    /// consult it (e.g. span-chase prefix scans) without a heavier
    /// accessor. Cloning the returned `Arc` is a refcount bump only;
    /// the caller's plan-lifetime discipline (e.g. a vault) must still
    /// ensure the last `Arc` never drops on the RT path.
    ///
    /// **RT contract:** RT-suitable — read-only borrow.
    #[must_use]
    pub const fn plan(&self) -> Option<&Arc<TransportPlan<P>>> {
        self.plan.as_ref()
    }

    /// Mints the next plan generation for a [`TransportPlanBuilder`].
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn next_plan_generation(&self) -> PlanGeneration {
        PlanGeneration::new(self.next_pg)
    }

    /// A [`TransportPlanBuilder`] bound to this scheduler's frame base and
    /// next plan generation.
    ///
    /// **RT contract:** non-RT.
    #[must_use]
    pub fn plan_builder(&self) -> TransportPlanBuilder<P> {
        TransportPlanBuilder::new(self.frame_base, self.next_plan_generation())
    }

    /// Converts a media time to frame ticks; `None` when not exactly
    /// representable.
    ///
    /// **RT contract:** RT-suitable — pure integer math.
    #[must_use]
    pub fn ticks(&self, t: MediaTime) -> Option<i64> {
        media_time_ticks(t, self.frame_base)
    }

    /// Position (in frame ticks) at absolute `frame` under the current
    /// anchor.
    fn pos_at(&self, frame: u64) -> i64 {
        let d = i64::try_from(frame.saturating_sub(self.anchor_frame)).unwrap_or(i64::MAX);
        if self.status == TransportStatus::Playing {
            self.anchor_pos.saturating_add(d)
        } else {
            self.anchor_pos
        }
    }

    /// The frame at which the playing position next reaches the loop end
    /// (`> after` required — a wrap due at or before `after` is handled
    /// by the caller's start-of-span logic).
    fn next_wrap_after(&self, after: u64) -> Option<u64> {
        if self.status != TransportStatus::Playing {
            return None;
        }
        let (_, le) = self.loop_ticks?;
        let pos = self.pos_at(after);
        let delta = le.saturating_sub(pos);
        Some(after.saturating_add(u64::try_from(delta.max(0)).unwrap_or(u64::MAX)))
    }

    fn context_at(&self, frame: u64) -> SpanContext {
        SpanContext {
            status: self.status,
            position_ticks: self.pos_at(frame),
            position_base: self.frame_base,
            loop_ticks: self.loop_ticks,
            occurrence: self.occurrence,
            clock_epoch: self.epoch,
            transport_generation: self.tg,
            plan_generation: self.pg,
            tempo_revision: self.tempo_rev,
        }
    }

    fn push_receipt(&mut self, r: AppliedReceipt) {
        if self.receipts.len() < self.receipts.capacity() {
            self.receipts.push(r);
        } else {
            self.fault_overflow = self.fault_overflow.saturating_add(1);
        }
    }

    fn push_fault(&mut self, kind: FaultKind, at: EngineFrame, detail: u64) {
        self.push_fault_with_correlation(kind, at, detail, None);
    }

    fn push_fault_with_correlation(
        &mut self,
        kind: FaultKind,
        at: EngineFrame,
        detail: u64,
        correlation: Option<ScheduleCorrelationToken>,
    ) {
        if self.faults.len() < self.faults.capacity() {
            self.faults.push(ScheduleFault {
                kind,
                at,
                detail,
                correlation,
            });
        } else {
            self.fault_overflow = self.fault_overflow.saturating_add(1);
        }
    }

    /// Returns the caller token only when exactly one pending apply is
    /// attributable to a boundary fault. Shared boundaries and legacy
    /// items do not invent correlation.
    fn single_pending_correlation_at(&self, due: u64) -> Option<ScheduleCorrelationToken> {
        let mut matches = self.pending.iter().filter(|p| p.due == due);
        let first = matches.next()?;
        if matches.next().is_some() {
            None
        } else {
            first.correlation
        }
    }

    fn receipt(
        &self,
        id: CommandId,
        status: ApplyStatus,
        requested: EngineFrame,
    ) -> AppliedReceipt {
        AppliedReceipt {
            id,
            status,
            requested_frame: requested,
            applied_frame: None,
            transport_generation: self.tg,
            plan_generation: self.pg,
            clock_epoch: self.epoch,
            degradation: None,
            reason: None,
            correlation: None,
        }
    }

    fn rejected_receipt(
        &self,
        id: CommandId,
        requested: EngineFrame,
        reason: RejectReason,
        correlation: Option<ScheduleCorrelationToken>,
    ) -> AppliedReceipt {
        let mut r = self.receipt(id, ApplyStatus::Rejected, requested);
        r.reason = Some(reason);
        r.correlation = correlation;
        r
    }

    fn reject(
        &mut self,
        id: CommandId,
        requested: EngineFrame,
        reason: RejectReason,
        correlation: Option<ScheduleCorrelationToken>,
    ) {
        let r = self.rejected_receipt(id, requested, reason, correlation);
        self.push_receipt(r);
    }

    /// Validates a command's shape and converts media positions to ticks.
    fn validate(&self, cmd: &TransportCommand) -> Result<Validated, RejectReason> {
        match *cmd {
            TransportCommand::Play | TransportCommand::Pause | TransportCommand::Stop => {
                Ok(Validated::Simple)
            }
            TransportCommand::ClearLoop => Ok(Validated::ClearLoop),
            TransportCommand::Seek(pos) => {
                let t = self
                    .ticks(pos)
                    .ok_or(RejectReason::PositionUnrepresentable)?;
                if t < 0 {
                    return Err(RejectReason::InvalidCommand);
                }
                Ok(Validated::Seek(t))
            }
            TransportCommand::SetLoop(range) => {
                let s = self
                    .ticks(range.start())
                    .ok_or(RejectReason::PositionUnrepresentable)?;
                // MediaRange::end rounds in the *start* base and saturates:
                // e.g. ZERO (seconds) + 64 samples would become ZERO again.
                let length = range
                    .duration()
                    .convert_exact(self.frame_base)
                    .ok_or(RejectReason::PositionUnrepresentable)?
                    .value();
                if s < 0 || length <= 0 {
                    return Err(RejectReason::InvalidCommand);
                }
                let e = s
                    .checked_add(length)
                    .ok_or(RejectReason::PositionUnrepresentable)?;
                Ok(Validated::Loop(s, e))
            }
        }
    }

    /// Stages a command for RT application at `due` — non-RT
    /// validate/prepare. The command enters `Pending`; the apply itself
    /// happens inside [`Self::run_callback`] (accepted ≠ applied). For a
    /// legality check against a declared callback window first, call
    /// [`Self::preflight`].
    ///
    /// **RT contract:** non-RT — may allocate on first growth of the
    /// pending buffer; capacity is bounded by
    /// `budget.max_pending_applies`.
    ///
    /// # Errors
    ///
    /// Returns a `Rejected` [`AppliedReceipt`] when validation or the
    /// pending budget fails (the receipt is also recorded).
    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    pub fn request(
        &mut self,
        cmd: TransportCommand,
        due: EngineFrame,
    ) -> Result<CommandId, AppliedReceipt> {
        self.stage(PendingKind::Command(cmd), due, self.policy, None, false)
    }

    /// Stages a fail-closed absolute-due command with a caller-owned
    /// correlation token. Unlike the legacy [`Self::request`] path, a
    /// command whose due frame is already behind a later callback start
    /// is rejected as [`RejectReason::ApplyInPast`] instead of being
    /// clamped to that callback start.
    ///
    /// Consumers remain responsible for turning window-relative
    /// predictions into an absolute frame plus epoch before calling this
    /// API. A late rejection is Exact evidence that the command did not
    /// apply; it is not an approximate application.
    ///
    /// **RT contract:** allocation-free while the preallocated pending
    /// budget has capacity; bounded and non-blocking.
    ///
    /// # Errors
    ///
    /// Returns a rejected [`AppliedReceipt`] when validation, epoch, or
    /// pending budget fails.
    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    pub fn request_scheduled(
        &mut self,
        cmd: TransportCommand,
        apply_at: EngineFrame,
        correlation: ScheduleCorrelationToken,
    ) -> Result<CommandId, AppliedReceipt> {
        self.stage(
            PendingKind::Command(cmd),
            apply_at,
            self.policy,
            Some(correlation),
            true,
        )
    }

    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    fn stage(
        &mut self,
        kind: PendingKind<P>,
        due: EngineFrame,
        policy: DeliveryPolicy,
        correlation: Option<ScheduleCorrelationToken>,
        fail_closed_late: bool,
    ) -> Result<CommandId, AppliedReceipt> {
        let id = CommandId(self.next_cmd);
        if due.epoch() != self.epoch {
            let mut r = self.receipt(id, ApplyStatus::Rejected, due);
            r.reason = Some(if fail_closed_late {
                RejectReason::InvalidEpoch
            } else {
                RejectReason::StaleGeneration
            });
            r.correlation = correlation;
            self.push_receipt(r);
            return Err(r);
        }
        if let PendingKind::Command(cmd) = &kind
            && let Err(reason) = self.validate(cmd)
        {
            let mut r = self.receipt(id, ApplyStatus::Rejected, due);
            r.reason = Some(reason);
            r.correlation = correlation;
            self.push_receipt(r);
            return Err(r);
        }
        if self.pending.len() >= self.budget.max_pending_applies as usize {
            let mut r = self.receipt(id, ApplyStatus::Rejected, due);
            r.reason = Some(RejectReason::BudgetExceeded);
            r.correlation = correlation;
            self.push_receipt(r);
            return Err(r);
        }
        self.next_cmd += 1;
        let mut requested = self.receipt(id, ApplyStatus::Requested, due);
        requested.correlation = correlation;
        self.push_receipt(requested);
        let mut pending = self.receipt(id, ApplyStatus::Pending, due);
        pending.correlation = correlation;
        self.push_receipt(pending);
        let idx = self
            .pending
            .iter()
            .position(|p| p.due > due.frame())
            .unwrap_or(self.pending.len());
        self.pending.insert(
            idx,
            PendingApply {
                id,
                due: due.frame(),
                kind,
                policy,
                correlation,
                fail_closed_late,
            },
        );
        Ok(id)
    }

    /// Installs a compiled plan at `due`: applies as a
    /// [`PlanGeneration`]/[`TempoMapRevision`] boundary inside a callback.
    ///
    /// **RT contract:** non-RT — allocates.
    ///
    /// # Errors
    ///
    /// Same contract as [`Self::request`].
    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    pub fn install_plan(
        &mut self,
        plan: Arc<TransportPlan<P>>,
        due: EngineFrame,
    ) -> Result<CommandId, AppliedReceipt> {
        self.stage(
            PendingKind::InstallPlan(plan),
            due,
            self.policy,
            None,
            false,
        )
    }

    /// Installs a compiled plan as a fail-closed absolute-due scheduled
    /// control with a caller-owned correlation token. See
    /// [`Self::request_scheduled`] for the late-rejection and consumer
    /// responsibility contract.
    ///
    /// **RT contract:** allocation-free while the preallocated pending
    /// budget has capacity; bounded and non-blocking. The caller retains
    /// ownership of the moved `Arc` until it is committed into pending;
    /// plan lifetime discipline at reject/drain boundaries belongs to
    /// the surrounding node/consumer.
    ///
    /// # Errors
    ///
    /// Returns a rejected [`AppliedReceipt`] when validation, epoch, or
    /// pending budget fails.
    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    pub fn install_plan_scheduled(
        &mut self,
        plan: Arc<TransportPlan<P>>,
        apply_at: EngineFrame,
        correlation: ScheduleCorrelationToken,
    ) -> Result<CommandId, AppliedReceipt> {
        self.stage(
            PendingKind::InstallPlan(plan),
            apply_at,
            self.policy,
            Some(correlation),
            true,
        )
    }

    /// Atomically stages a bounded caller-assembled group of
    /// absolute-due scheduled controls.
    ///
    /// The method validates every item before committing any item:
    /// epoch, transport-command shape, and the total pending budget.
    /// On failure no pending item and no success-side receipt is
    /// created; the returned rejection carries the zero-based group
    /// item index, the typed reason, and that item's caller token. On
    /// success every item is inserted in caller order. Items with the
    /// same `apply_at` keep the scheduler's stable FIFO ordering.
    ///
    /// The caller owns group boundedness. The bridge passes at most its
    /// fixed group capacity; direct callers must keep the slice bounded
    /// by their own real-time contract. This method itself performs no
    /// allocation: borrowed plan references are cloned into pending only
    /// after validation, and insertion stays inside the preallocated
    /// pending capacity.
    ///
    /// Consumers remain responsible for turning window-relative
    /// predictions into an absolute frame plus epoch before calling this
    /// API. A later [`RejectReason::ApplyInPast`] receipt is Exact
    /// evidence that the item did not apply.
    ///
    /// **RT contract:** allocation-free, bounded by the caller-provided
    /// group length and [`ScheduleBudget::max_pending_applies`], and
    /// non-blocking.
    ///
    /// # Errors
    ///
    /// Returns [`ScheduledApplyRejection`] when any item fails epoch,
    /// command, or pending-budget validation. The group is all-or-nothing:
    /// no partial pending insertion is performed.
    #[expect(
        clippy::result_large_err,
        reason = "AppliedReceipt is a bounded Copy RT evidence value; boxing it would allocate"
    )]
    pub fn stage_scheduled_group(
        &mut self,
        items: &[ScheduledApply<'_, P>],
    ) -> Result<(), ScheduledApplyRejection> {
        let available =
            (self.budget.max_pending_applies as usize).saturating_sub(self.pending.len());
        if items.len() > available {
            let item = available.min(items.len().saturating_sub(1));
            let receipt = self.rejected_receipt(
                CommandId(self.next_cmd + item as u64),
                items[item].apply_at(),
                RejectReason::BudgetExceeded,
                Some(items[item].correlation()),
            );
            return Err(ScheduledApplyRejection { item, receipt });
        }
        for (item_index, item) in items.iter().enumerate() {
            let apply_at = item.apply_at();
            let correlation = Some(item.correlation());
            let id = CommandId(self.next_cmd + item_index as u64);
            if apply_at.epoch() != self.epoch {
                return Err(ScheduledApplyRejection {
                    item: item_index,
                    receipt: self.rejected_receipt(
                        id,
                        apply_at,
                        RejectReason::InvalidEpoch,
                        correlation,
                    ),
                });
            }
            if let ScheduledApply::Transport { command, .. } = item
                && let Err(reason) = self.validate(command)
            {
                return Err(ScheduledApplyRejection {
                    item: item_index,
                    receipt: self.rejected_receipt(id, apply_at, reason, correlation),
                });
            }
        }

        for item in items {
            let due = item.apply_at();
            let correlation = Some(item.correlation());
            let id = CommandId(self.next_cmd);
            self.next_cmd += 1;
            let mut requested = self.receipt(id, ApplyStatus::Requested, due);
            requested.correlation = correlation;
            self.push_receipt(requested);
            let mut pending = self.receipt(id, ApplyStatus::Pending, due);
            pending.correlation = correlation;
            self.push_receipt(pending);
            let kind = match item {
                ScheduledApply::Transport { command, .. } => PendingKind::Command(*command),
                ScheduledApply::InstallPlan { plan, .. } => {
                    PendingKind::InstallPlan(Arc::clone(plan))
                }
            };
            let idx = self
                .pending
                .iter()
                .position(|p| p.due > due.frame())
                .unwrap_or(self.pending.len());
            self.pending.insert(
                idx,
                PendingApply {
                    id,
                    due: due.frame(),
                    kind,
                    policy: self.policy,
                    correlation,
                    fail_closed_late: true,
                },
            );
        }
        Ok(())
    }

    /// Non-RT preflight of a command apply at `due` inside the declared
    /// callback window `[window_start, +frames)`: simulates the pending
    /// set plus this command's discontinuity and post-command loop wraps.
    ///
    /// Returns `Ok(applied_frame)` — `due` under `Exact`, or the legal
    /// boundary it would defer to under `Degraded` — and
    /// `Err(RejectReason)` when the discontinuity cannot be represented.
    ///
    /// **RT contract:** non-RT — allocates.
    ///
    /// # Errors
    ///
    /// [`RejectReason::UnsupportedExactTransport`] (Exact policy),
    /// [`RejectReason::DeferralExceeded`] (Degraded with no legal
    /// boundary inside `max_deferral`), [`RejectReason::PositionUnrepresentable`]
    /// for a window end outside the epoch's frame range, or the validation reason.
    #[allow(clippy::too_many_lines)]
    pub fn preflight(
        &self,
        cmd: TransportCommand,
        due: EngineFrame,
        window_start: EngineFrame,
        frames: u32,
    ) -> Result<EngineFrame, RejectReason> {
        self.validate(&cmd)?;
        if due.epoch() != self.epoch || window_start.epoch() != self.epoch {
            return Err(RejectReason::StaleGeneration);
        }
        let ws = window_start.frame;
        let we = window_start
            .checked_advance(u64::from(frames))
            .ok_or(RejectReason::PositionUnrepresentable)?
            .frame();
        // Simulate the window: boundaries are pending dues (applying
        // their commands to the sim state), the candidate `due`, and
        // loop wraps — all walked in frame order on a scalar state copy.
        let mut sim = SimState {
            status: self.status,
            anchor_frame: self.anchor_frame,
            anchor_pos: self.anchor_pos,
            loop_ticks: self.loop_ticks,
        };
        // Applies due at or before the window start fire first.
        for p in &self.pending {
            if p.due <= ws
                && let PendingKind::Command(c) = &p.kind
            {
                sim.apply_command(c, p.due, self);
            }
        }
        let mut bounds: Vec<(u64, Option<&TransportCommand>)> = Vec::new();
        for p in &self.pending {
            if p.due > ws && p.due < we {
                let c = match &p.kind {
                    PendingKind::Command(c) => Some(c),
                    PendingKind::InstallPlan(_) => None,
                };
                bounds.push((p.due, c));
            }
        }
        let due_in_window = due.frame() > ws && due.frame() < we;
        if due_in_window {
            bounds.push((due.frame(), Some(&cmd)));
        }
        bounds.sort_by_key(|b| b.0);
        let mut applied = due;
        let mut bi = 0usize;
        let mut prev = ws;
        loop {
            let mut b = we;
            let mut wrap = false;
            if bi < bounds.len() && bounds[bi].0 < b {
                b = bounds[bi].0;
            }
            if let Some(w) = sim.next_wrap(prev)
                && w < b
            {
                b = w;
                wrap = true;
            }
            if b >= we {
                break;
            }
            if b <= prev {
                if wrap {
                    sim.wrap(b);
                }
                if bi < bounds.len() && bounds[bi].0 <= prev {
                    if let Some(c) = bounds[bi].1 {
                        sim.apply_command(c, b, self);
                    }
                    bi += 1;
                }
                continue;
            }
            let len = u32::try_from(b - prev).unwrap_or(u32::MAX);
            let is_due = due_in_window && b == due.frame();
            if !self.contract.legal_span_len(len) {
                if self.policy == DeliveryPolicy::Exact {
                    return Err(RejectReason::UnsupportedExactTransport);
                }
                // Same-frame entries may move together; a later queued boundary may not.
                let next_bound = bounds[bi..]
                    .iter()
                    .map(|entry| entry.0)
                    .find(|&frame| frame > b)
                    .unwrap_or(we);
                let nb = self
                    .find_legal_boundary(prev, b, next_bound)
                    .ok_or(RejectReason::DeferralExceeded)?;
                prev = nb;
                if wrap {
                    sim.wrap(nb);
                } else {
                    while bi < bounds.len() && bounds[bi].0 == b {
                        if let Some(c) = bounds[bi].1 {
                            sim.apply_command(c, nb, self);
                        }
                        bi += 1;
                    }
                    if is_due {
                        applied = EngineFrame::new(self.epoch, nb);
                    }
                }
                continue;
            }
            prev = b;
            if wrap {
                sim.wrap(b);
            }
            while bi < bounds.len() && bounds[bi].0 <= b {
                if let Some(c) = bounds[bi].1 {
                    sim.apply_command(c, b, self);
                }
                bi += 1;
            }
        }
        let tail = u32::try_from(we - prev).unwrap_or(u32::MAX);
        if !self.contract.legal_span_len(tail) {
            return Err(match self.policy {
                DeliveryPolicy::Exact => RejectReason::UnsupportedExactTransport,
                DeliveryPolicy::Degraded => RejectReason::DeferralExceeded,
            });
        }
        Ok(applied)
    }

    /// `b` is already known to be illegal. The maximum shift is inclusive,
    /// but the next queued boundary (or callback end) is exclusive.
    fn find_legal_boundary(&self, prev: u64, b: u64, next_bound: u64) -> Option<u64> {
        for distance in 1..=self.budget.max_deferral {
            let cand = b.checked_add(u64::from(distance))?;
            if cand >= next_bound {
                break;
            }
            let left = u32::try_from(cand - prev).unwrap_or(u32::MAX);
            let right = u32::try_from(next_bound - cand).unwrap_or(u32::MAX);
            if self.contract.legal_span_len(left) && self.contract.legal_span_len(right) {
                return Some(cand);
            }
        }
        None
    }

    /// Device restart: bumps the clock epoch, resets the frame base and
    /// rejects every pending apply without rewriting its requested frame
    /// into the new epoch. Scheduled pending applies reject as
    /// [`RejectReason::InvalidEpoch`]; legacy pending applies retain the
    /// compatibility [`RejectReason::StaleGeneration`]. Distinct from a
    /// seek (which bumps transport generation inside the same epoch).
    ///
    /// **RT contract:** RT-suitable — pending applies are rejected in
    /// place and `pending` cleared without releasing its reserved
    /// capacity (reachable from the audio callback via node controls).
    pub fn device_restart(&mut self, base_frame: u64) -> ClockEpochId {
        let old_epoch = self.epoch;
        self.epoch = ClockEpochId::new(self.epoch.get() + 1);
        let at = EngineFrame::new(self.epoch, base_frame);
        for i in 0..self.pending.len() {
            let (id, due, correlation, fail_closed_late) = (
                self.pending[i].id,
                self.pending[i].due,
                self.pending[i].correlation,
                self.pending[i].fail_closed_late,
            );
            self.reject(
                id,
                EngineFrame::new(old_epoch, due),
                if fail_closed_late {
                    RejectReason::InvalidEpoch
                } else {
                    RejectReason::StaleGeneration
                },
                correlation,
            );
        }
        self.pending.clear();
        self.status = TransportStatus::Stopped;
        self.anchor_frame = base_frame;
        self.anchor_pos = 0;
        self.occurrence = LoopOccurrence::new(0);
        let _ = at;
        self.epoch
    }

    /// Drains all recorded receipts (Requested/Pending/Applied/Rejected
    /// lifecycle entries, in order).
    ///
    /// **RT contract:** non-RT — allocates the returned vec. `drain`
    /// keeps the ledger's reserved capacity so recording continues
    /// (`mem::take` would drop it, permanently shrinking the ring).
    #[allow(clippy::drain_collect)] // reason: drain preserves reserved capacity
    pub fn drain_receipts(&mut self) -> Vec<AppliedReceipt> {
        self.receipts.drain(..).collect()
    }

    /// Drains all recorded faults.
    ///
    /// **RT contract:** non-RT — allocates the returned vec. `drain`
    /// keeps the ledger's reserved capacity so recording continues
    /// (`mem::take` would drop it, permanently shrinking the ring).
    #[allow(clippy::drain_collect)] // reason: drain preserves reserved capacity
    pub fn drain_faults(&mut self) -> Vec<ScheduleFault> {
        self.faults.drain(..).collect()
    }

    /// Removes and returns the oldest recorded receipt, or `None`.
    ///
    /// **RT contract:** RT-suitable — `receipts` has a fixed capacity
    /// derived from [`ScheduleBudget::max_pending_applies`]; a
    /// `remove(0)` shift stays within that bound and performs no
    /// allocation.
    pub fn pop_receipt(&mut self) -> Option<AppliedReceipt> {
        if self.receipts.is_empty() {
            None
        } else {
            Some(self.receipts.remove(0))
        }
    }

    /// Removes and returns the oldest recorded fault, or `None`.
    ///
    /// **RT contract:** RT-suitable — `faults` has a fixed capacity of
    /// 64; a `remove(0)` shift stays within that bound and performs no
    /// allocation.
    pub fn pop_fault(&mut self) -> Option<ScheduleFault> {
        if self.faults.is_empty() {
            None
        } else {
            Some(self.faults.remove(0))
        }
    }

    fn apply(&mut self, p: PendingApply<P>, frame: u64, degradation: Option<ApplyDegradation>) {
        let correlation = p.correlation;
        match p.kind {
            PendingKind::Command(cmd) => {
                let pos = self.pos_at(frame);
                let valid = self.validate(&cmd);
                match (cmd, valid) {
                    (TransportCommand::Play, _) => {
                        self.status = TransportStatus::Playing;
                        self.anchor_frame = frame;
                        self.anchor_pos = pos;
                        self.tg = TransportGeneration::new(self.tg.get() + 1);
                    }
                    (TransportCommand::Pause, _) => {
                        self.status = TransportStatus::Paused;
                        self.anchor_frame = frame;
                        self.anchor_pos = pos;
                        self.tg = TransportGeneration::new(self.tg.get() + 1);
                    }
                    (TransportCommand::Stop, _) => {
                        self.status = TransportStatus::Stopped;
                        self.anchor_frame = frame;
                        self.anchor_pos = 0;
                        self.tg = TransportGeneration::new(self.tg.get() + 1);
                    }
                    (TransportCommand::Seek(_), Ok(Validated::Seek(t))) => {
                        self.anchor_frame = frame;
                        self.anchor_pos = t;
                        self.tg = TransportGeneration::new(self.tg.get() + 1);
                    }
                    (TransportCommand::SetLoop(_), Ok(Validated::Loop(s, e))) => {
                        self.loop_ticks = Some((s, e));
                        self.occurrence = LoopOccurrence::new(0);
                    }
                    (TransportCommand::ClearLoop, _) => {
                        self.loop_ticks = None;
                    }
                    _ => {
                        self.reject(
                            p.id,
                            EngineFrame::new(self.epoch, p.due),
                            RejectReason::InvalidCommand,
                            p.correlation,
                        );
                        return;
                    }
                }
            }
            PendingKind::InstallPlan(plan) => {
                // A same-generation install of a *different* plan leaves
                // the span-context identity unchanged: consumers never
                // see a discontinuity and sounding notes are never
                // released. Plan generation is plan identity — reject
                // the collision. Reinstalling the identical plan
                // (same `Arc`) is a benign no-op.
                let collision = self.plan.as_ref().is_some_and(|live| {
                    live.generation == plan.generation && !Arc::ptr_eq(live, &plan)
                });
                if collision {
                    self.reject(
                        p.id,
                        EngineFrame::new(self.epoch, p.due),
                        RejectReason::StaleGeneration,
                        p.correlation,
                    );
                    return;
                }
                self.pg = plan.generation;
                self.tempo_rev = plan.tempo_revision;
                self.plan = Some(plan);
                self.next_pg = self.next_pg.max(self.pg.get() + 1);
            }
        }
        let mut r = self.receipt(
            p.id,
            ApplyStatus::Applied,
            EngineFrame::new(self.epoch, p.due),
        );
        r.applied_frame = Some(EngineFrame::new(self.epoch, frame));
        r.degradation = degradation;
        r.correlation = correlation;
        self.push_receipt(r);
    }

    /// Applies or fail-closed rejects every pending entry due at or
    /// before `frame`. Legacy entries retain the historical callback-head
    /// compatibility semantic; scheduled entries strictly in the past are
    /// rejected without touching transport or plan state.
    fn apply_due_through(&mut self, frame: u64) {
        while self.pending.first().is_some_and(|p| p.due <= frame) {
            let p = self.pending.remove(0);
            if p.fail_closed_late && p.due < frame {
                self.reject(
                    p.id,
                    EngineFrame::new(self.epoch, p.due),
                    RejectReason::ApplyInPast,
                    p.correlation,
                );
            } else {
                self.apply(p, frame, None);
            }
        }
    }

    /// Runs one callback `[start, +frames)` in the scheduler's epoch:
    /// applies due commands/installs at their boundary frames, splits the
    /// window into half-open logical spans at discontinuities (applies,
    /// loop wraps, plan-generation changes) and calls `sink` per span.
    /// A stale epoch or unrepresentable end records
    /// [`FaultKind::UnrepresentableBoundary`] before applying any commands.
    ///
    /// **RT contract:** RT-suitable — allocation-free, bounded by
    /// `budget`: boundary scans are `O(pending + wraps)` with
    /// `max_spans_per_callback` as the hard cap, deferral scans are
    /// capped by `max_deferral`, event windows by `max_events_per_span`.
    /// Contract violations record bounded [`ScheduleFault`]s and produce
    /// `Rejected` receipts or undeliverable spans — never unbounded work
    /// or silent success.
    pub fn run_callback<S: SpanSink<P>>(&mut self, start: EngineFrame, frames: u32, sink: &mut S) {
        if start.epoch() != self.epoch {
            self.push_fault(FaultKind::UnrepresentableBoundary, start, 0);
            return;
        }
        let Some(end) = start
            .checked_advance(u64::from(frames))
            .map(EngineFrame::frame)
        else {
            self.push_fault(FaultKind::UnrepresentableBoundary, start, u64::from(frames));
            return;
        };
        // Apply everything due at or before the callback start. Scheduled
        // entries strictly behind the start fail closed instead of being
        // quantized to the head; legacy entries keep the historical clamp.
        self.apply_due_through(start.frame);
        let mut prev = start.frame;
        let mut spans: u32 = 0;
        loop {
            // Next boundary: earliest pending apply or loop wrap. On a
            // tie the apply wins; the wrap is re-evaluated under the new
            // state on the next iteration.
            let mut b = end;
            let mut wrap = false;
            if let Some(p) = self.pending.first()
                && p.due < b
            {
                b = p.due;
            }
            if let Some(w) = self.next_wrap_after(prev)
                && w < b
            {
                b = w;
                wrap = true;
            }
            if b >= end {
                break;
            }
            if b <= prev {
                // Boundary at the span start: applies due now plus a
                // wrap due now take effect without emitting a span.
                self.apply_due_through(prev);
                if wrap {
                    self.do_wrap(prev);
                }
                if spans >= self.budget.max_spans_per_callback {
                    self.push_fault(
                        FaultKind::SpanBudgetExceeded,
                        EngineFrame::new(self.epoch, prev),
                        u64::from(spans),
                    );
                    break;
                }
                continue;
            }
            let len32 = u32::try_from(b - prev).unwrap_or(u32::MAX);
            if self.contract.legal_span_len(len32) {
                self.emit(prev, b, true, sink);
                prev = b;
                if wrap {
                    self.do_wrap(b);
                } else {
                    self.apply_due_through(b);
                }
            } else {
                prev = self.resolve_illegal_boundary(prev, b, wrap, end, sink);
            }
            spans += 1;
            if spans >= self.budget.max_spans_per_callback {
                self.push_fault(
                    FaultKind::SpanBudgetExceeded,
                    EngineFrame::new(self.epoch, prev),
                    u64::from(spans),
                );
                // Emit the remainder as one span and stop splitting.
                if prev < end {
                    self.emit(
                        prev,
                        end,
                        self.contract
                            .legal_span_len(u32::try_from(end - prev).unwrap_or(u32::MAX)),
                        sink,
                    );
                }
                // Drop no state: applies/wraps beyond the cap still occur
                // next callback via `pending`/wrap computation.
                return;
            }
        }
        if prev < end {
            self.emit(
                prev,
                end,
                self.contract
                    .legal_span_len(u32::try_from(end - prev).unwrap_or(u32::MAX)),
                sink,
            );
        }
    }

    fn effective_policy_at(&self, b: u64) -> DeliveryPolicy {
        self.pending
            .iter()
            .find(|p| p.due == b)
            .map_or(self.policy, |p| p.policy)
    }

    /// Handles a boundary `b` whose closing span `[prev, b)` has no legal
    /// physical-call partition. Returns the new `prev` for the next
    /// boundary scan.
    ///
    /// - `Exact` + wrap: time cannot stop — emit the span undeliverable
    ///   with `UnrepresentableLoopWrap` and wrap anyway.
    /// - `Exact` + apply: keep last-good state, reject the applies at
    ///   `b` (`UnsupportedExactTransport`), drop the boundary.
    /// - `Degraded`: defer the boundary to the next legal frame within
    ///   `max_deferral` (bounded scan); applies record
    ///   [`ApplyDegradation::DeferredApply`]. No legal frame → wrap is
    ///   emitted undeliverable / applies rejected (`DeferralExceeded`).
    fn resolve_illegal_boundary<S: SpanSink<P>>(
        &mut self,
        prev: u64,
        b: u64,
        wrap: bool,
        end: u64,
        sink: &mut S,
    ) -> u64 {
        let len32 = u32::try_from(b - prev).unwrap_or(u32::MAX);
        let at = EngineFrame::new(self.epoch, b);
        if self.effective_policy_at(b) == DeliveryPolicy::Degraded {
            let next_bound = self
                .pending
                .iter()
                .map(|p| p.due)
                .filter(|d| *d > b)
                .min()
                .unwrap_or(end)
                .min(end);
            if let Some(nb) = self.find_legal_boundary(prev, b, next_bound) {
                self.emit(prev, nb, true, sink);
                if wrap {
                    self.do_wrap(nb);
                } else {
                    let applied = EngineFrame::new(self.epoch, nb);
                    let deg = ApplyDegradation::DeferredApply {
                        requested: at,
                        applied,
                    };
                    while self.pending.first().is_some_and(|p| p.due == b) {
                        let p = self.pending.remove(0);
                        self.apply(p, nb, Some(deg));
                    }
                }
                return nb;
            }
        }
        let reason = if self.effective_policy_at(b) == DeliveryPolicy::Degraded {
            RejectReason::DeferralExceeded
        } else {
            RejectReason::UnsupportedExactTransport
        };
        if wrap {
            self.push_fault(FaultKind::UnrepresentableLoopWrap, at, u64::from(len32));
            self.emit(prev, b, false, sink);
            self.do_wrap(b);
            b
        } else {
            // Reject all applies at b; keep last-good state (boundary
            // dropped — the span continues under the current context).
            let correlation = self.single_pending_correlation_at(b);
            self.push_fault_with_correlation(
                FaultKind::UnrepresentableBoundary,
                at,
                u64::from(len32),
                correlation,
            );
            while self.pending.first().is_some_and(|p| p.due == b) {
                let p = self.pending.remove(0);
                self.reject(p.id, at, reason, p.correlation);
            }
            prev
        }
    }

    fn do_wrap(&mut self, frame: u64) {
        if let Some((ls, _)) = self.loop_ticks {
            let pos = self.pos_at(frame);
            // Degraded deferral: position may have passed the loop end;
            // the post-wrap anchor keeps the overflow so position stays
            // continuous.
            let overflow = self
                .loop_ticks
                .map_or(0, |(_, le)| pos.saturating_sub(le).max(0));
            self.anchor_frame = frame;
            self.anchor_pos = ls.saturating_add(overflow);
            self.occurrence = LoopOccurrence::new(self.occurrence.get() + 1);
        }
    }

    fn emit<S: SpanSink<P>>(&mut self, from: u64, to: u64, deliverable: bool, sink: &mut S) {
        if to <= from {
            return;
        }
        let span = TransportSpan {
            start: EngineFrame::new(self.epoch, from),
            end: EngineFrame::new(self.epoch, to),
            ctx: self.context_at(from),
            deliverable,
        };
        let plan = self.plan.clone();
        let events: &[ScheduledEvent<P>] = plan
            .as_ref()
            .map_or(&[], |p| span_event_window(p.as_ref(), &span));
        let musical =
            plan.as_ref()
                .map_or_else(MusicalTimeSource::default, |p| MusicalTimeSource {
                    tempo_map: p.tempo_map.as_deref(),
                    ppqn: p.musical_ppqn,
                });
        // Bounded observable faults: stale generation tags and the
        // per-span event budget. The sink receives the position-matched
        // window; per-event deliverability is `event_engine_frame`.
        let mut delivered = 0u32;
        for e in events {
            if event_engine_frame(&span, e).is_none() {
                self.push_fault(
                    FaultKind::StaleEventGeneration,
                    span.start,
                    e.source_sequence,
                );
            } else {
                delivered += 1;
                if delivered > self.budget.max_events_per_span {
                    self.push_fault(
                        FaultKind::EventBudgetExceeded,
                        span.start,
                        u64::from(delivered),
                    );
                    break;
                }
            }
        }
        sink.span_with_plan(&span, events, musical, plan.as_deref());
    }
}

/// A light clone of the mutable scalar transport state used by non-RT
/// [`TransportScheduler::preflight`] simulation.
#[derive(Copy, Clone)]
struct SimState {
    status: TransportStatus,
    anchor_frame: u64,
    anchor_pos: i64,
    loop_ticks: Option<(i64, i64)>,
}

impl SimState {
    fn pos_at(&self, frame: u64) -> i64 {
        let d = i64::try_from(frame.saturating_sub(self.anchor_frame)).unwrap_or(i64::MAX);
        if self.status == TransportStatus::Playing {
            self.anchor_pos.saturating_add(d)
        } else {
            self.anchor_pos
        }
    }

    fn next_wrap(&self, after: u64) -> Option<u64> {
        if self.status != TransportStatus::Playing {
            return None;
        }
        let (_, le) = self.loop_ticks?;
        let delta = le.saturating_sub(self.pos_at(after)).max(0);
        Some(after.saturating_add(u64::try_from(delta).unwrap_or(u64::MAX)))
    }

    fn wrap(&mut self, frame: u64) {
        if let Some((ls, le)) = self.loop_ticks {
            let overflow = self.pos_at(frame).saturating_sub(le).max(0);
            self.anchor_frame = frame;
            self.anchor_pos = ls + overflow;
        }
    }

    fn apply_command<Q>(
        &mut self,
        cmd: &TransportCommand,
        frame: u64,
        sched: &TransportScheduler<Q>,
    ) {
        let pos = self.pos_at(frame);
        match sched.validate(cmd) {
            Ok(Validated::Seek(t)) => {
                self.anchor_frame = frame;
                self.anchor_pos = t;
            }
            Ok(Validated::Loop(s, e)) => {
                self.loop_ticks = Some((s, e));
            }
            Ok(Validated::ClearLoop) => self.loop_ticks = None,
            Ok(Validated::Simple) => match cmd {
                TransportCommand::Play => {
                    self.status = TransportStatus::Playing;
                    self.anchor_frame = frame;
                    self.anchor_pos = pos;
                }
                TransportCommand::Pause => {
                    self.status = TransportStatus::Paused;
                    self.anchor_frame = frame;
                    self.anchor_pos = pos;
                }
                _ => {
                    self.status = TransportStatus::Stopped;
                    self.anchor_frame = frame;
                    self.anchor_pos = 0;
                }
            },
            Err(_) => {}
        }
    }
}

/// Converts `t` to ticks in `base` exactly; `None` when not
/// representable. The single position→tick authority shared by the
/// controller and plan builder.
///
/// **RT contract:** RT-suitable — pure integer math.
#[must_use]
pub fn media_time_ticks(t: MediaTime, base: TimeBase) -> Option<i64> {
    t.convert_exact(base).map(MediaTime::value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BeatPosition, MediaDuration, TempoEvent, TempoMapBuilder};
    use std::sync::Arc;

    fn base() -> TimeBase {
        TimeBase::sample_rate(48_000).unwrap()
    }

    fn t(v: i64) -> MediaTime {
        MediaTime::new(v, base())
    }

    fn range(s: i64, e: i64) -> MediaRange {
        MediaRange::new(t(s), MediaDuration::new(e - s, base()))
    }

    fn contract(min: u32, max: u32) -> BlockContract {
        BlockContract::new(min, max, InBlockTransportSupport::Unknown)
    }

    fn scheduler<P>(min: u32, max: u32, policy: DeliveryPolicy) -> TransportScheduler<P> {
        TransportScheduler::new(
            base(),
            contract(min, max),
            policy,
            ScheduleBudget::default(),
        )
    }

    struct Collect {
        spans: Vec<TransportSpan>,
        events: Vec<Vec<u64>>,
    }

    impl SpanSink<u32> for Collect {
        fn span(
            &mut self,
            span: &TransportSpan,
            events: &[ScheduledEvent<u32>],
            _musical: MusicalTimeSource<'_>,
        ) {
            self.spans.push(*span);
            self.events.push(
                events
                    .iter()
                    .filter_map(|e| event_engine_frame(span, e))
                    .map(EngineFrame::frame)
                    .collect(),
            );
        }
    }

    fn collect() -> Collect {
        Collect {
            spans: Vec::new(),
            events: Vec::new(),
        }
    }

    /// Non-allocating sink for the `rt_` no-alloc contract test.
    struct CountSink {
        spans: u32,
        events: u32,
    }

    impl SpanSink<u32> for CountSink {
        fn span(
            &mut self,
            span: &TransportSpan,
            events: &[ScheduledEvent<u32>],
            _musical: MusicalTimeSource<'_>,
        ) {
            self.spans += 1;
            self.events += u32::try_from(events.len()).unwrap_or(u32::MAX);
            let _ = span;
        }
    }

    /// Records the musical source identity each span receives.
    struct MusicalSink {
        rows: Vec<(Option<usize>, Option<u16>)>,
    }

    impl SpanSink<u32> for MusicalSink {
        fn span(
            &mut self,
            _span: &TransportSpan,
            _events: &[ScheduledEvent<u32>],
            musical: MusicalTimeSource<'_>,
        ) {
            self.rows.push((
                musical
                    .tempo_map
                    .map(|m| std::ptr::from_ref::<TempoMap>(m) as usize),
                musical.ppqn.map(Ppqn::ticks_per_quarter),
            ));
        }
    }

    fn tempo_map(bpm_milli: u32) -> Arc<TempoMap> {
        let mut b = TempoMapBuilder::new();
        b.add_tempo_event(TempoEvent::at(BeatPosition::from_int(0), bpm_milli));
        Arc::new(b.build().unwrap())
    }

    fn receipts_for(r: &[AppliedReceipt], id: CommandId) -> Vec<ApplyStatus> {
        r.iter().filter(|x| x.id == id).map(|x| x.status).collect()
    }

    #[test]
    fn legal_span_len_partitions() {
        let c = contract(128, 256);
        assert!(!c.legal_span_len(0));
        assert!(!c.legal_span_len(100)); // below min, no split possible
        assert!(c.legal_span_len(128));
        assert!(c.legal_span_len(156)); // single call <= max
        assert!(c.legal_span_len(256));
        assert!(c.legal_span_len(300)); // 150+150
        assert!(c.legal_span_len(257)); // 129+128
        let c2 = contract(128, 128);
        assert!(!c2.legal_span_len(156)); // chunks would be 128+28 < min
        assert!(c2.legal_span_len(256)); // 128+128
        let c1 = contract(1, 256);
        assert!(c1.legal_span_len(100));
    }

    #[test]
    fn partition_chunks_cover_len() {
        let c = contract(1, 128);
        let p = c.partition(300).unwrap();
        assert_eq!(p.chunks(), 3);
        let mut sum = 0;
        let mut off = 0;
        for i in 0..p.chunks() {
            let (o, f) = p.chunk(i);
            assert_eq!(o, off);
            assert!((1..=128).contains(&f));
            off += f;
            sum += f;
        }
        assert_eq!(sum, 300);
        let p = c.partition(100).unwrap();
        assert_eq!(p.chunks(), 1);
        assert_eq!(p.chunk(0), (0, 100));
    }

    #[test]
    fn engine_frame_offsets_are_epoch_scoped() {
        let e0 = ClockEpochId::new(0);
        let e1 = ClockEpochId::new(1);
        let a = EngineFrame::new(e0, 100);
        let b = EngineFrame::new(e0, 156);
        assert_eq!(b.checked_offset(a), Some(56));
        assert_eq!(a.checked_offset(b), None);
        assert_eq!(a.checked_offset(EngineFrame::new(e1, 100)), None);
        assert_eq!(a.advance(156), EngineFrame::new(e0, 256));
        let max = EngineFrame::new(e0, u64::MAX);
        assert_eq!(a.checked_advance(u64::MAX - 100), Some(max));
        assert_eq!(max.checked_advance(0), Some(max));
        assert_eq!(max.checked_advance(1), None);
        assert_eq!(max.advance(1), max);
    }

    #[test]
    fn rt_callback_overflow_does_not_consume_pending_commands() {
        let mut s: TransportScheduler<u32> = scheduler(1, 256, DeliveryPolicy::Exact);
        let start = EngineFrame::new(s.epoch(), u64::MAX - 8);
        let id = s.request(TransportCommand::Play, start).unwrap();
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.run_callback(start, 9, &mut sink);
        assert_eq!(sink.spans, 0);
        let faults = s.drain_faults();
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].kind, FaultKind::UnrepresentableBoundary);
        assert_eq!(faults[0].at, start);
        assert_eq!(faults[0].detail, 9);
        assert_eq!(faults[0].correlation, None);
        assert_no_alloc::assert_no_alloc(|| s.run_callback(start, 9, &mut sink));
        assert_eq!(sink.spans, 0);
        assert_eq!(s.drain_faults(), faults);
        assert_eq!(
            receipts_for(&s.drain_receipts(), id),
            [ApplyStatus::Requested, ApplyStatus::Pending]
        );
        s.run_callback(start, 8, &mut sink);
        assert_eq!(sink.spans, 1);
        assert_eq!(
            receipts_for(&s.drain_receipts(), id),
            [ApplyStatus::Applied]
        );
    }

    #[test]
    fn preflight_overflow_respects_epoch_and_exact_end() {
        let s: TransportScheduler<u32> = scheduler(1, 256, DeliveryPolicy::Exact);
        let start = EngineFrame::new(s.epoch(), u64::MAX - 8);
        let stale = EngineFrame::new(ClockEpochId::new(s.epoch().get() + 1), start.frame());
        assert_eq!(
            s.preflight(TransportCommand::Play, start, start, 8),
            Ok(start)
        );
        assert_eq!(
            s.preflight(TransportCommand::Play, start, stale, 9),
            Err(RejectReason::StaleGeneration)
        );
        assert_eq!(
            s.preflight(TransportCommand::Play, start, start, 9),
            Err(RejectReason::PositionUnrepresentable)
        );
    }

    fn limited_deferral(limit: u32) -> TransportScheduler<u32> {
        TransportScheduler::new(
            base(),
            contract(128, 512),
            DeliveryPolicy::Degraded,
            ScheduleBudget {
                max_deferral: limit,
                ..ScheduleBudget::default()
            },
        )
    }

    #[test]
    fn rt_degraded_deferral_includes_exact_distance_and_rejects_one_less() {
        for limit in [0, 27, 28] {
            let mut s = limited_deferral(limit);
            let start = EngineFrame::new(s.epoch(), 0);
            let due = start.advance(100);
            let at = start.advance(128);
            let token = ScheduleCorrelationToken::new(127);
            let cmd = TransportCommand::Play;
            let expected = if limit == 28 {
                Ok(at)
            } else {
                Err(RejectReason::DeferralExceeded)
            };
            assert_eq!(s.preflight(cmd, due, start, 256), expected);
            let id = s.request_scheduled(cmd, due, token).unwrap();
            s.drain_receipts();
            // Reserve outside the RT scope; this plan contains no events.
            let mut sink = Collect {
                spans: Vec::with_capacity(2),
                events: Vec::with_capacity(2),
            };
            assert_no_alloc::assert_no_alloc(|| s.run_callback(start, 256, &mut sink));
            let r = s.pop_receipt().unwrap();
            assert_eq!(s.pop_receipt(), None);
            assert!(sink.spans.iter().all(|span| span.deliverable));
            let lengths: Vec<_> = sink.spans.iter().map(TransportSpan::frames).collect();
            assert_eq!(
                (r.id, r.correlation, r.requested_frame),
                (id, Some(token), due)
            );
            if limit == 28 {
                assert_eq!(lengths, [128, 128]);
                assert_eq!(
                    (r.status, r.reason, r.applied_frame),
                    (ApplyStatus::Applied, None, Some(at))
                );
                assert_eq!(
                    r.degradation,
                    Some(ApplyDegradation::DeferredApply {
                        requested: due,
                        applied: at
                    })
                );
                assert_eq!(s.status(), TransportStatus::Playing);
            } else {
                assert_eq!(lengths, [256]);
                assert_eq!(
                    (r.status, r.degradation, r.applied_frame),
                    (ApplyStatus::Rejected, None, None)
                );
                assert_eq!(r.reason, Some(RejectReason::DeferralExceeded));
                assert_eq!(s.status(), TransportStatus::Stopped);
            }
        }
    }

    #[test]
    fn degraded_deferral_cannot_consume_the_next_queued_boundary() {
        let mut s = limited_deferral(28);
        let start = EngineFrame::new(s.epoch(), 0);
        let due = start.advance(100);
        let next = start.advance(128);
        let queued = s.request(TransportCommand::Play, next).unwrap();
        let cmd = TransportCommand::Seek(t(7));
        assert_eq!(
            s.preflight(cmd, due, start, 256),
            Err(RejectReason::DeferralExceeded)
        );
        let seek = s.request(cmd, due).unwrap();
        s.drain_receipts();
        let mut sink = collect();
        s.run_callback(start, 256, &mut sink);
        let a = s.pop_receipt().unwrap();
        let b = s.pop_receipt().unwrap();
        assert_eq!(s.pop_receipt(), None);
        assert_eq!(
            (a.id, a.status, a.reason, a.applied_frame),
            (
                seek,
                ApplyStatus::Rejected,
                Some(RejectReason::DeferralExceeded),
                None
            )
        );
        assert_eq!(
            (b.id, b.status, b.applied_frame, b.degradation),
            (queued, ApplyStatus::Applied, Some(next), None)
        );
        assert_eq!(sink.spans.len(), 2);
        assert_eq!(sink.spans[1].start, next);
        assert_eq!(sink.spans[1].ctx.position_ticks, 0);
    }

    #[test]
    fn degraded_deferral_cannot_reach_or_wrap_past_the_last_callback_frame() {
        let mut s = limited_deferral(u32::MAX);
        let start = EngineFrame::new(s.epoch(), u64::MAX - 128);
        let due = start.advance(100);
        let cmd = TransportCommand::Play;
        assert_eq!(
            s.preflight(cmd, due, start, 128),
            Err(RejectReason::DeferralExceeded)
        );
        let id = s.request(cmd, due).unwrap();
        s.drain_receipts();
        let mut sink = collect();
        s.run_callback(start, 128, &mut sink);
        assert_eq!(sink.spans.len(), 1);
        assert!(sink.spans[0].deliverable);
        assert_eq!(sink.spans[0].end.frame(), u64::MAX);
        assert_eq!(s.status(), TransportStatus::Stopped);
        let r = s.pop_receipt().unwrap();
        assert_eq!(s.pop_receipt(), None);
        assert_eq!(
            (r.id, r.reason, r.applied_frame),
            (id, Some(RejectReason::DeferralExceeded), None)
        );
    }

    #[test]
    fn degraded_deferral_near_engine_limit_matches_callback() {
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Degraded);
        let start = EngineFrame::new(s.epoch(), u64::MAX - 256);
        let due = start.advance(100);
        let expected = start.advance(128);
        let cmd = TransportCommand::Seek(t(7));
        assert_eq!(s.preflight(cmd, due, start, 256), Ok(expected));
        let id = s.request(cmd, due).unwrap();
        let mut sink = collect();
        s.run_callback(start, 256, &mut sink);
        assert_eq!(sink.spans.len(), 2);
        assert_eq!(sink.spans[1].start, expected);
        assert_eq!(sink.spans[1].end.frame(), u64::MAX);
        assert!(s.drain_receipts().iter().any(|r| r.id == id
            && r.status == ApplyStatus::Applied
            && r.applied_frame == Some(expected)));
    }

    #[test]
    fn mixed_base_loop_preserves_exact_frame_boundaries() {
        let mut s: TransportScheduler<u32> = scheduler(1, 256, DeliveryPolicy::Exact);
        let start = EngineFrame::new(s.epoch(), 0);
        let cmd = TransportCommand::SetLoop(MediaRange::new(
            MediaTime::ZERO,
            MediaDuration::new(64, base()),
        ));
        assert_eq!(s.preflight(cmd, start, start, 128), Ok(start));
        s.request(TransportCommand::Play, start).unwrap();
        s.request(cmd, start).unwrap();
        let mut sink = collect();
        s.run_callback(start, 128, &mut sink);
        assert_eq!(sink.spans.len(), 2);
        assert_eq!(sink.spans[0].end.frame(), 64);
        assert_eq!(sink.spans[1].start.frame(), 64);
        assert_eq!(sink.spans[1].ctx.position_ticks, 0);
        assert_eq!(sink.spans[1].ctx.loop_ticks, Some((0, 64)));
        assert_eq!(sink.spans[1].ctx.occurrence.get(), 1);
    }

    #[test]
    fn loop_does_not_round_or_saturate_the_requested_endpoint() {
        for policy in [DeliveryPolicy::Exact, DeliveryPolicy::Degraded] {
            let mut s: TransportScheduler<u32> = scheduler(1, 256, policy);
            let due = EngineFrame::new(s.epoch(), 0);
            for (start, length) in [
                (
                    t(0),
                    MediaDuration::new(3, TimeBase::sample_rate(96_000).unwrap()),
                ),
                (t(i64::MAX - 1), MediaDuration::new(2, base())),
            ] {
                let cmd = TransportCommand::SetLoop(MediaRange::new(start, length));
                assert_eq!(
                    s.request(cmd, due).unwrap_err().reason,
                    Some(RejectReason::PositionUnrepresentable)
                );
                assert_eq!(
                    s.preflight(cmd, due, due, 128),
                    Err(RejectReason::PositionUnrepresentable)
                );
            }
        }
    }

    #[test]
    fn play_then_seek_receipt_lifecycle() {
        let mut s: TransportScheduler<u32> = scheduler(1, 256, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let id = s
            .request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let seek = s
            .request(TransportCommand::Seek(t(1000)), EngineFrame::new(e0, 200))
            .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        // Play applied at 0, seek boundary at 200 → spans [0,200)+[200,256).
        assert_eq!(sink.spans.len(), 2);
        assert_eq!(sink.spans[0].start.frame(), 0);
        assert_eq!(sink.spans[1].start.frame(), 200);
        assert_eq!(sink.spans[1].ctx.status, TransportStatus::Playing);
        assert_eq!(sink.spans[1].ctx.position_ticks, 1000);
        let r = s.drain_receipts();
        assert_eq!(
            receipts_for(&r, id),
            vec![
                ApplyStatus::Requested,
                ApplyStatus::Pending,
                ApplyStatus::Applied
            ]
        );
        let applied_seek = r
            .iter()
            .find(|x| x.id == seek && x.status == ApplyStatus::Applied)
            .unwrap();
        assert_eq!(applied_seek.applied_frame, Some(EngineFrame::new(e0, 200)));
        assert_ne!(s.transport_generation(), TransportGeneration::new(0));
    }

    #[test]
    fn loop_wrap_splits_at_end() {
        let mut s: TransportScheduler<u32> = scheduler(1, 256, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(64, 164)),
            EngineFrame::new(e0, 0),
        )
        .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        // Position reaches 164 at frame 164 → spans [0,164)+[164,256).
        assert_eq!(sink.spans.len(), 2);
        assert_eq!(sink.spans[0].end.frame(), 164);
        assert_eq!(sink.spans[1].ctx.position_ticks, 64);
        assert_eq!(sink.spans[1].ctx.occurrence, LoopOccurrence::new(1));
        // Next callback: loop len is 100 → wraps at 264, 364, 464.
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 256), 256, &mut sink);
        assert_eq!(sink.spans.len(), 4);
        assert_eq!(sink.spans[0].frames(), 8);
        assert_eq!(sink.spans[0].ctx.occurrence, LoopOccurrence::new(1));
        assert_eq!(sink.spans[1].ctx.occurrence, LoopOccurrence::new(2));
        assert_eq!(sink.spans[3].ctx.occurrence, LoopOccurrence::new(4));
    }

    #[test]
    fn loop_events_fire_once_per_occurrence() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(100, 356)),
            EngineFrame::new(e0, 0),
        )
        .unwrap();
        let mut b = s.plan_builder();
        b.event(t(120), 1, 7).unwrap();
        b.event(t(50), 2, 9).unwrap();
        let plan = Arc::new(b.build());
        s.install_plan(plan, EngineFrame::new(e0, 0)).unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 512, &mut sink);
        let all: Vec<u64> = sink.events.iter().flatten().copied().collect();
        // Event @50 fires once at frame 50 (pre-loop, first pass).
        // Event @120 fires at 120 and again at 376 (occurrence 1).
        assert_eq!(all, vec![50, 120, 376]);
    }

    #[test]
    fn same_frame_events_keep_source_order() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let mut b = s.plan_builder();
        b.event(t(100), 3, 30).unwrap();
        b.event(t(100), 1, 10).unwrap();
        b.event(t(100), 2, 20).unwrap();
        let plan = Arc::new(b.build());
        s.install_plan(plan, EngineFrame::new(e0, 0)).unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        assert_eq!(sink.events[0], vec![100, 100, 100]);
        let seqs: Vec<u64> = s
            .plan
            .as_ref()
            .unwrap()
            .events
            .iter()
            .map(|e| e.source_sequence)
            .collect();
        assert_eq!(seqs, vec![1, 2, 3]);
    }

    #[test]
    fn stale_transport_generation_event_is_faulted_not_delivered() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let tg_now = s.transport_generation();
        let mut b = s.plan_builder();
        // Bound to the current tg — the seek at 100 bumps tg → stale.
        b.bound_event(t(300), 1, tg_now, 5).unwrap();
        let plan = Arc::new(b.build());
        s.install_plan(plan, EngineFrame::new(e0, 0)).unwrap();
        s.request(TransportCommand::Seek(t(0)), EngineFrame::new(e0, 100))
            .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 512, &mut sink);
        let all: Vec<u64> = sink.events.iter().flatten().copied().collect();
        assert_eq!(all, Vec::<u64>::new());
        let faults = s.drain_faults();
        assert!(
            faults
                .iter()
                .any(|f| f.kind == FaultKind::StaleEventGeneration)
        );
    }

    #[test]
    fn min_frames_violation_exact_wrap_undeliverable() {
        // Loop wrap at 100 in a 256-frame window under min_frames=128:
        // span [0,100) is unrepresentable under Exact.
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(0, 100)),
            EngineFrame::new(e0, 0),
        )
        .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        assert!(sink.spans.iter().any(|sp| !sp.deliverable));
        let faults = s.drain_faults();
        assert!(
            faults
                .iter()
                .any(|f| f.kind == FaultKind::UnrepresentableLoopWrap)
        );
    }

    #[test]
    fn min_frames_violation_degraded_defers_first_wrap_then_faults() {
        // Loop [0,100) under min=128 is unrepresentable at *every* wrap —
        // Degraded defers the first wrap to the next legal boundary (128)
        // and records defined faults for the later impossible wraps.
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Degraded);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(0, 100)),
            EngineFrame::new(e0, 0),
        )
        .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        // First wrap deferred to 128 → [0,128) legal; the deferred
        // post-wrap stretch [128,200) is also unrepresentable (72 < 128)
        // so the second wrap is emitted undeliverable with a fault.
        assert_eq!(sink.spans[0].frames(), 128);
        assert!(sink.spans[0].deliverable);
        assert_eq!(sink.spans[1].ctx.occurrence, LoopOccurrence::new(1));
        assert_eq!(sink.spans[1].ctx.position_ticks, 28); // ls + overflow
        let faults = s.drain_faults();
        assert!(
            faults
                .iter()
                .any(|f| f.kind == FaultKind::UnrepresentableLoopWrap)
        );
    }

    #[test]
    fn degraded_apply_records_deferred_receipt() {
        // Seek at frame 100 inside a 256 window under min=128: Exact
        // preflight rejects; Degraded defers the apply to 128 and the
        // receipt records requested vs actual frame.
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Degraded);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let seek = s
            .request(TransportCommand::Seek(t(7)), EngineFrame::new(e0, 100))
            .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        assert_eq!(sink.spans.len(), 2);
        assert!(sink.spans.iter().all(|sp| sp.deliverable));
        assert_eq!(sink.spans[0].end.frame(), 128);
        assert_eq!(sink.spans[1].ctx.position_ticks, 7);
        let r = s.drain_receipts();
        let applied = r
            .iter()
            .find(|x| x.id == seek && x.status == ApplyStatus::Applied)
            .unwrap();
        assert_eq!(applied.applied_frame, Some(EngineFrame::new(e0, 128)));
        assert_eq!(
            applied.degradation,
            Some(ApplyDegradation::DeferredApply {
                requested: EngineFrame::new(e0, 100),
                applied: EngineFrame::new(e0, 128),
            })
        );
    }

    #[test]
    fn preflight_rejects_illegal_apply_under_exact() {
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let r = s.preflight(
            TransportCommand::Seek(t(500)),
            EngineFrame::new(e0, 100),
            EngineFrame::new(e0, 0),
            256,
        );
        assert_eq!(r, Err(RejectReason::UnsupportedExactTransport));
        let mut s2: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Degraded);
        s2.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let r = s2.preflight(
            TransportCommand::Seek(t(500)),
            EngineFrame::new(e0, 100),
            EngineFrame::new(e0, 0),
            256,
        );
        assert_eq!(r, Ok(EngineFrame::new(e0, 128)));
    }

    #[test]
    fn device_restart_vs_seek_distinct_epoch_generation() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let tg0 = s.transport_generation();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let pending = s
            .request(TransportCommand::Seek(t(10)), EngineFrame::new(e0, 500))
            .unwrap();
        let e1 = s.device_restart(0);
        assert_ne!(e0, e1);
        let r = s.drain_receipts();
        assert_eq!(
            receipts_for(&r, pending).last(),
            Some(&ApplyStatus::Rejected)
        );
        assert_eq!(
            r.iter()
                .find(|x| x.id == pending && x.status == ApplyStatus::Rejected)
                .unwrap()
                .reason,
            Some(RejectReason::StaleGeneration)
        );
        s.request(TransportCommand::Seek(t(5)), EngineFrame::new(e1, 10))
            .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e1, 0), 256, &mut sink);
        assert_eq!(s.epoch(), e1);
        assert_ne!(s.transport_generation(), tg0);
        assert_eq!(s.transport_generation(), TransportGeneration::new(1));
    }

    #[test]
    fn pending_budget_rejects_overflow() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        s.budget = ScheduleBudget::new(64, 256, 2, 4096);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(TransportCommand::Pause, EngineFrame::new(e0, 100))
            .unwrap();
        let r = s.request(TransportCommand::Stop, EngineFrame::new(e0, 200));
        assert!(r.is_err());
        assert_eq!(r.unwrap_err().reason, Some(RejectReason::BudgetExceeded));
    }

    /// RT contract: `run_callback` must not allocate — pending/receipt/
    /// fault buffers are pre-allocated and only pushed within capacity,
    /// plan is behind `Arc`, boundary scans are budget-bounded.
    #[test]
    fn rt_run_callback_no_alloc() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(64, 192)),
            EngineFrame::new(e0, 0),
        )
        .unwrap();
        s.request(TransportCommand::Seek(t(0)), EngineFrame::new(e0, 300))
            .unwrap();
        let mut b = s.plan_builder().with_musical_transport(
            tempo_map(150_000),
            TempoMapRevision::new(1),
            Ppqn::new(960).unwrap(),
        );
        for i in 0..8i64 {
            b.event(
                t(50 + i * 10),
                u64::try_from(i).unwrap(),
                u32::try_from(i).unwrap(),
            )
            .unwrap();
        }
        let plan = Arc::new(b.build());
        s.install_plan(plan, EngineFrame::new(e0, 0)).unwrap();
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.drain_receipts();
        s.drain_faults();
        assert_no_alloc::assert_no_alloc(|| {
            for i in 0..4u64 {
                s.run_callback(EngineFrame::new(e0, i * 256), 256, &mut sink);
            }
        });
        assert!(sink.spans > 0);
        let _ = s.drain_receipts();
    }

    #[test]
    fn plan_builder_carries_musical_halves_independently() {
        let ppqn = Ppqn::new(480).unwrap();
        let map_only = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1))
            .with_tempo_map(tempo_map(150_000), TempoMapRevision::new(2))
            .build();
        assert!(map_only.tempo_map.is_some());
        assert_eq!(map_only.musical_ppqn, None);

        let ppqn_only = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1))
            .with_musical_ppqn(ppqn)
            .build();
        assert!(ppqn_only.tempo_map.is_none());
        assert_eq!(ppqn_only.musical_ppqn, Some(ppqn));

        let complete = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1))
            .with_musical_transport(tempo_map(150_000), TempoMapRevision::new(3), ppqn)
            .build();
        assert!(complete.tempo_map.is_some());
        assert_eq!(complete.musical_ppqn, Some(ppqn));
    }

    #[test]
    fn spans_receive_their_own_active_plan_musical_source() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let map_a = tempo_map(120_000);
        let map_b = tempo_map(150_000);
        let ptr_a = Arc::as_ptr(&map_a) as usize;
        let ptr_b = Arc::as_ptr(&map_b) as usize;
        let plan_a = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1))
            .with_musical_transport(map_a, TempoMapRevision::new(1), Ppqn::new(480).unwrap())
            .build();
        let plan_b = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(2))
            .with_musical_transport(map_b, TempoMapRevision::new(2), Ppqn::new(1000).unwrap())
            .build();
        s.install_plan(Arc::new(plan_a), EngineFrame::new(e0, 0))
            .unwrap();
        s.install_plan(Arc::new(plan_b), EngineFrame::new(e0, 128))
            .unwrap();
        let mut sink = MusicalSink { rows: Vec::new() };
        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        assert_eq!(sink.rows.len(), 2);
        assert_eq!(sink.rows[0], (Some(ptr_a), Some(480)));
        assert_eq!(sink.rows[1], (Some(ptr_b), Some(1000)));
    }

    #[test]
    fn install_rejects_same_generation_different_plan() {
        // Plan generation is plan identity: a *different* plan minted
        // under a colliding generation would leave the span-context
        // key unchanged — note state would never be released.
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        let mut a = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1));
        a.event(t(10), 0, 1).unwrap();
        let mut b = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1));
        b.event(t(20), 0, 2).unwrap();
        let id_a = s
            .install_plan(Arc::new(a.build()), EngineFrame::new(e0, 0))
            .unwrap();
        let id_b = s
            .install_plan(Arc::new(b.build()), EngineFrame::new(e0, 0))
            .unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 64, &mut sink);
        let receipts = s.drain_receipts();
        assert!(
            receipts
                .iter()
                .any(|r| r.id == id_a && r.status == ApplyStatus::Applied),
            "first install applies: {receipts:?}"
        );
        assert!(
            receipts.iter().any(|r| r.id == id_b
                && r.status == ApplyStatus::Rejected
                && r.reason == Some(RejectReason::StaleGeneration)),
            "colliding generation must be rejected: {receipts:?}"
        );
        // The surviving plan is A — its event at pos 10 delivered,
        // B's event at pos 20 did not.
        let all: Vec<u64> = sink.events.iter().flatten().copied().collect();
        assert_eq!(all, vec![10]);
    }

    #[test]
    fn identical_plan_reinstall_is_a_noop() {
        // Reinstalling the *same* plan (`Arc`-identical) under its own
        // generation is a benign re-request, not a collision.
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let mut a = TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1));
        a.event(t(10), 0, 1).unwrap();
        let plan = Arc::new(a.build());
        let id_a = s
            .install_plan(Arc::clone(&plan), EngineFrame::new(e0, 0))
            .unwrap();
        let id_b = s.install_plan(plan, EngineFrame::new(e0, 0)).unwrap();
        let mut sink = collect();
        s.run_callback(EngineFrame::new(e0, 0), 64, &mut sink);
        let receipts = s.drain_receipts();
        for id in [id_a, id_b] {
            assert!(
                receipts
                    .iter()
                    .any(|r| r.id == id && r.status == ApplyStatus::Applied),
                "identical reinstall applies: {receipts:?}"
            );
        }
    }

    /// RT contract: `device_restart` is reachable from the audio
    /// callback via node controls — it must not free or allocate the
    /// pending-apply buffer.
    #[test]
    fn rt_device_restart_no_alloc() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 100))
            .unwrap();
        s.request(
            TransportCommand::SetLoop(range(0, 256)),
            EngineFrame::new(e0, 200),
        )
        .unwrap();
        s.drain_receipts();
        assert_no_alloc::assert_no_alloc(|| {
            s.device_restart(64);
        });
        // Pending applies were rejected in place; capacity survives.
        assert!(s.epoch().get() > e0.get());
        let receipts = s.drain_receipts();
        assert!(
            receipts.iter().all(|r| r.status == ApplyStatus::Rejected
                && r.reason == Some(RejectReason::StaleGeneration))
                && receipts.len() == 2,
            "both pending applies rejected: {receipts:?}"
        );
    }

    #[test]
    fn scheduled_group_public_contract_echoes_absolute_frame_and_token() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let apply_at = EngineFrame::new(e0, 256);
        let token = ScheduleCorrelationToken::new(0x1200_0001);
        s.request_scheduled(TransportCommand::Play, apply_at, token)
            .unwrap();
        s.drain_receipts();
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };

        s.run_callback(EngineFrame::new(e0, 0), 128, &mut sink);
        assert!(
            s.drain_receipts()
                .iter()
                .all(|r| r.status != ApplyStatus::Applied),
            "future apply_at must not be reinterpreted relative to the first drain"
        );
        s.run_callback(EngineFrame::new(e0, 128), 128, &mut sink);
        assert!(
            s.drain_receipts()
                .iter()
                .all(|r| r.status != ApplyStatus::Applied),
            "the exact end boundary is exclusive for this callback"
        );

        s.run_callback(apply_at, 128, &mut sink);
        let receipts = s.drain_receipts();
        let applied = receipts
            .iter()
            .find(|r| r.status == ApplyStatus::Applied)
            .expect("scheduled command must apply at its exact absolute frame");
        assert_eq!(applied.requested_frame, apply_at);
        assert_eq!(applied.applied_frame, Some(apply_at));
        assert_eq!(applied.correlation, Some(token));
    }

    #[test]
    fn scheduled_past_apply_at_is_rejected_without_apply() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let zero = EngineFrame::new(e0, 0);
        let mut builder = s.plan_builder();
        builder.event(t(64), 1, 11).unwrap();
        builder.event(t(140), 2, 12).unwrap();
        let plan = Arc::new(builder.build());
        s.install_plan(Arc::clone(&plan), zero).unwrap();
        s.request(TransportCommand::Play, zero).unwrap();
        let mut baseline_sink = collect();
        s.run_callback(zero, 128, &mut baseline_sink);
        assert_eq!(
            baseline_sink.events,
            vec![vec![64]],
            "baseline live plan must observably deliver before the late item"
        );
        s.drain_receipts();
        let status_before = s.status();
        let transport_generation_before = s.transport_generation();
        let plan_generation_before = s.plan_generation();

        let token = ScheduleCorrelationToken::new(0x1200_0002);
        let apply_at = zero;
        s.request_scheduled(TransportCommand::Pause, apply_at, token)
            .unwrap();
        s.drain_receipts();
        let callback_start = EngineFrame::new(e0, 128);
        let mut sink = collect();

        s.run_callback(callback_start, 128, &mut sink);
        let receipts = s.drain_receipts();
        let rejected = receipts
            .iter()
            .find(|r| r.status == ApplyStatus::Rejected)
            .expect("past scheduled item must produce a typed rejection");
        assert_eq!(rejected.reason, Some(RejectReason::ApplyInPast));
        assert_eq!(rejected.requested_frame, apply_at);
        assert_eq!(rejected.applied_frame, None);
        assert_eq!(rejected.correlation, Some(token));
        assert!(
            receipts.iter().all(|r| r.status != ApplyStatus::Applied),
            "fail-closed late rejection must not clamp or apply at callback start"
        );
        assert_eq!(s.status(), status_before);
        assert_eq!(s.transport_generation(), transport_generation_before);
        assert_eq!(s.plan_generation(), plan_generation_before);
        assert!(
            Arc::ptr_eq(s.plan().expect("baseline plan must remain live"), &plan),
            "late rejection must not replace or clear the live plan"
        );
        assert_eq!(
            sink.events,
            vec![vec![140]],
            "the pre-existing live plan must keep its exact event delivery"
        );
    }

    #[test]
    fn scheduled_future_items_apply_exact_frame_in_fifo_order() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let apply_at = EngineFrame::new(e0, 256);
        let plan_a =
            Arc::new(TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1)).build());
        let plan_b =
            Arc::new(TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(2)).build());
        let token_a = ScheduleCorrelationToken::new(0x1200_0003);
        let token_b = ScheduleCorrelationToken::new(0x1200_0004);
        let group = [
            ScheduledApply::InstallPlan {
                plan: &plan_a,
                apply_at,
                correlation: token_a,
            },
            ScheduledApply::InstallPlan {
                plan: &plan_b,
                apply_at,
                correlation: token_b,
            },
        ];
        s.stage_scheduled_group(&group).unwrap();
        s.drain_receipts();
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.run_callback(apply_at, 128, &mut sink);

        let order: Vec<_> = s
            .drain_receipts()
            .iter()
            .filter(|r| r.status == ApplyStatus::Applied)
            .filter_map(|r| r.correlation)
            .collect();
        assert_eq!(
            order,
            vec![token_a, token_b],
            "same-frame scheduled group items must retain stable FIFO order"
        );
    }

    #[test]
    fn scheduled_group_epoch_mismatch_is_atomic_and_typed() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let foreign_epoch = ClockEpochId::new(e0.get().saturating_add(1));
        let valid_at = EngineFrame::new(e0, 256);
        let foreign_at = EngineFrame::new(foreign_epoch, 256);
        let group = [
            ScheduledApply::Transport {
                command: TransportCommand::Play,
                apply_at: valid_at,
                correlation: ScheduleCorrelationToken::new(0x1200_0005),
            },
            ScheduledApply::Transport {
                command: TransportCommand::Play,
                apply_at: foreign_at,
                correlation: ScheduleCorrelationToken::new(0x1200_0006),
            },
        ];

        let rejection = s
            .stage_scheduled_group(&group)
            .expect_err("foreign epoch must reject the group");
        assert_eq!(rejection.item, 1);
        assert_eq!(rejection.receipt.reason, Some(RejectReason::InvalidEpoch));
        assert_eq!(
            rejection.receipt.correlation,
            Some(ScheduleCorrelationToken::new(0x1200_0006))
        );
        assert!(
            s.drain_receipts().is_empty(),
            "atomic validation must not publish success receipts for the valid prefix"
        );
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.run_callback(valid_at, 128, &mut sink);
        assert!(
            s.drain_receipts()
                .iter()
                .all(|r| r.status != ApplyStatus::Applied),
            "the valid prefix must not be partially committed"
        );
    }

    #[test]
    fn scheduled_device_restart_rejects_stale_epoch_without_apply() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let token = ScheduleCorrelationToken::new(0x1200_0007);
        s.request_scheduled(TransportCommand::Play, EngineFrame::new(e0, 256), token)
            .unwrap();
        s.drain_receipts();
        let new_epoch = s.device_restart(0);
        let receipts = s.drain_receipts();
        let rejected = receipts
            .iter()
            .find(|r| r.correlation == Some(token) && r.status == ApplyStatus::Rejected)
            .expect("device restart must reject stale scheduled pending items");
        assert_eq!(rejected.reason, Some(RejectReason::InvalidEpoch));
        assert_eq!(
            rejected.requested_frame,
            EngineFrame::new(e0, 256),
            "restart rejection must preserve the requested frame identity in the old epoch"
        );
        assert_eq!(rejected.clock_epoch, new_epoch);
        assert_ne!(new_epoch, e0);

        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.run_callback(EngineFrame::new(new_epoch, 256), 128, &mut sink);
        assert!(
            s.drain_receipts()
                .iter()
                .all(|r| r.status != ApplyStatus::Applied),
            "an old-epoch frame number must never be silently applied in the new epoch"
        );
    }

    #[test]
    fn legacy_past_pending_applies_at_callback_start() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.drain_receipts();
        let callback_start = EngineFrame::new(e0, 128);
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };
        s.run_callback(callback_start, 128, &mut sink);

        let receipts = s.drain_receipts();
        let applied = receipts
            .iter()
            .find(|r| r.status == ApplyStatus::Applied)
            .expect("legacy callback-relative compatibility must be preserved");
        assert_eq!(applied.applied_frame, Some(callback_start));
        assert_eq!(applied.correlation, None);
    }

    #[test]
    fn scheduled_single_item_boundary_fault_echoes_correlation_token() {
        let mut s: TransportScheduler<u32> = scheduler(128, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let token = ScheduleCorrelationToken::new(0x1200_000a);
        s.request(TransportCommand::Play, EngineFrame::new(e0, 0))
            .unwrap();
        s.request_scheduled(
            TransportCommand::Seek(t(500)),
            EngineFrame::new(e0, 100),
            token,
        )
        .unwrap();
        s.drain_receipts();
        let mut sink = collect();

        s.run_callback(EngineFrame::new(e0, 0), 256, &mut sink);
        let faults = s.drain_faults();
        let fault = faults
            .iter()
            .find(|f| f.kind == FaultKind::UnrepresentableBoundary)
            .expect("the illegal exact apply boundary must produce a typed fault");
        assert_eq!(
            fault.correlation,
            Some(token),
            "a fault attributable to one scheduled item must echo its caller token"
        );
        let receipts = s.drain_receipts();
        let rejected = receipts
            .iter()
            .find(|r| r.status == ApplyStatus::Rejected)
            .expect("the same boundary must reject the scheduled apply");
        assert_eq!(
            rejected.reason,
            Some(RejectReason::UnsupportedExactTransport)
        );
        assert_eq!(rejected.correlation, Some(token));
    }

    #[test]
    fn rt_scheduled_group_stage_and_apply_no_alloc() {
        let mut s: TransportScheduler<u32> = scheduler(1, 512, DeliveryPolicy::Exact);
        let e0 = s.epoch();
        let apply_at = EngineFrame::new(e0, 0);
        let plan =
            Arc::new(TransportPlanBuilder::<u32>::new(base(), PlanGeneration::new(1)).build());
        let group = [
            ScheduledApply::Transport {
                command: TransportCommand::Play,
                apply_at,
                correlation: ScheduleCorrelationToken::new(0x1200_0008),
            },
            ScheduledApply::InstallPlan {
                plan: &plan,
                apply_at,
                correlation: ScheduleCorrelationToken::new(0x1200_0009),
            },
        ];
        let mut sink = CountSink {
            spans: 0,
            events: 0,
        };

        assert_no_alloc::assert_no_alloc(|| {
            s.stage_scheduled_group(&group).unwrap();
            s.run_callback(apply_at, 256, &mut sink);
        });
        let receipts = s.drain_receipts();
        assert!(
            receipts.iter().any(|r| r.status == ApplyStatus::Applied
                && r.correlation == Some(ScheduleCorrelationToken::new(0x1200_0008))),
            "scheduled command receipt must be produced inside the RT window"
        );
        assert!(
            receipts.iter().any(|r| r.status == ApplyStatus::Applied
                && r.correlation == Some(ScheduleCorrelationToken::new(0x1200_0009))),
            "scheduled install receipt must be produced inside the RT window"
        );
    }
}
