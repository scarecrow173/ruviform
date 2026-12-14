//! Audio-rate / sample-accurate generic control delivery — contract
//! skeleton (Issue #318).
//!
//! This module carries the *representation-independent* contract
//! surface fixed by
//! `f0fccbd03243:docs/designs/issue-318-audio-rate-control-delivery-design.md`
//! (decisions D2–D5) plus the wire materialization contract fixed by
//! `f0fccbd03243:docs/adr/issue-318-audio-rate-control-chunk-wire.md`: the delivery
//! precision classes, the audio-rate control stream segment contract,
//! the interpolation/quantization vocabulary, the consumer-side
//! delivery request/policy types, and the **Event Chunks** wire —
//! segments sampled onto a declared absolute control-tick grid and
//! carried as ordinary [`EventKind::ParamValue`] events (zero new wire
//! types). Param Ramp / Per-sample Buffer remain non-canonical
//! alternatives for cooperative backends; the ADR records why they
//! are not the V1 wire.
//!
//! Chunk events are wire-indistinguishable from authored
//! `ParamValue` events, so the [`ControlDeliveryClass`] a chunk
//! delivery achieves is a property of the *declared grid*, not of
//! the events: [`ControlChunkGrid::delivered_class`] is the single
//! authority — per-sample stride (`1`) reaches
//! [`ControlDeliveryClass::AudioRateStream`], every coarser stride is
//! honestly [`ControlDeliveryClass::FrameAccurateEvent`].
//!
//! [`materialize_control_chunk_priming`] is the wire's held-value
//! half: after a seek/loop/activation discontinuity it re-emits, at
//! offset 0, the zero-order-hold value continuous delivery would
//! carry into the call — bitwise identical to the chunk stream's own
//! evaluation at the last *emitting* grid point.
//!
//! [`ControlChunkPlan`] is the non-RT plan-side product — a frozen
//! segment set with its `frame_base` and declared grid whose position
//! invariants are enforced at build — and
//! [`materialize_control_chunk_call`] is the per-call composition:
//! resolve → priming → chunks in contract order, returning the
//! ordered sources [`crate::merge_call_events`] consumes (priming
//! first, so a same-offset chunk wins the last-wins tie).
//!
//! ## Honesty rules (design D8)
//!
//! - Precision claims are `Verified`-only. `Declared` / `Unknown` /
//!   `Unavailable` / `Unsupported` capability levels are never
//!   treated as supported; this module's types carry no capability
//!   verdicts — negotiation lives in
//!   `ruviform-audio-plugin-bridge::control_delivery`.
//! - No implicit degradation: a request below the delivered class is
//!   either a typed rejection or an explicitly consented, recorded
//!   downgrade — never a silent block-precision fallback.
//! - "sample-accurate" is never used unqualified: every precision
//!   claim names its [`ControlDeliveryClass`]. The existing
//!   `EventList`/`ParamEvent` path is [`ControlDeliveryClass::FrameAccurateEvent`]
//!   — frame-grid quantized, integer `frame_offset`, no sub-frame
//!   exactness — and is *not* evidence for
//!   [`ControlDeliveryClass::AudioRateStream`].
//! - `Event::reserved` is never repurposed for provenance or
//!   high-precision payloads (rf#1225 rule).
//!
//! ## Additive-only boundary
//!
//! Nothing here changes the meaning, signature or wire shape of the
//! existing `Event`/`EventKind`/`EventList`/`ParamValue`/
//! `ParamWriteMeans`/`check_param_write` contracts or the
//! `TransportPlan`/`DeliveryPolicy`/`BlockContract` machinery. The
//! only edit to an existing type is the additive
//! [`ParamWriteMeans::AudioRateStream`] variant, which
//! [`check_param_write`] treats at the flags level exactly like
//! [`ParamWriteMeans::TimedEvent`]: the precision floor is enforced
//! by consumer/bridge capability composition, not by the per-param
//! flags check.
//!
//! [`Event`]: crate::Event
//! [`EventKind`]: crate::EventKind
//! [`EventList`]: crate::EventList
//! [`ParamValue`]: crate::ParamValue
//! [`ParamWriteMeans`]: crate::ParamWriteMeans
//! [`check_param_write`]: crate::check_param_write
//! [`ParamWriteMeans::TimedEvent`]: crate::ParamWriteMeans::TimedEvent
//! [`ParamWriteMeans::AudioRateStream`]: crate::ParamWriteMeans::AudioRateStream

use ruviform_media_core::{MediaTime, PlanGeneration, TimeBase, media_time_ticks};

use crate::param::{ParamId, ParamValue};
use crate::{Event, EventKind, EventList, ParamEvent};

/// The precision class a control value reaches the plugin at —
/// product-neutral vocabulary (design D2).
///
/// "sample-accurate" is a *qualified* term: any contract, capability
/// row or receipt that claims it must name the [`ControlDeliveryClass`]
/// it refers to. [`ControlDeliveryClass::FrameAccurateEvent`] is what
/// plugin standards usually call "sample-accurate"; it is *not*
/// audio-rate and carries no sub-frame exactness.
///
/// Variant declaration order is the precision order:
/// `BlockRate < FrameAccurateEvent < AudioRateStream`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ControlDeliveryClass {
    /// Block-start-only updates — the existing
    /// [`ParamWriteMeans::BlockBoundary`] path (offset always `0`).
    /// No automation guarantee is implied.
    ///
    /// [`ParamWriteMeans::BlockBoundary`]: crate::ParamWriteMeans::BlockBoundary
    BlockRate,
    /// `EventList` integer `frame_offset` delivery — the existing
    /// [`ParamWriteMeans::TimedEvent`] /
    /// [`EventKind::ParamValue`] path. Frame-grid quantized
    /// sample-accurate events; the bridge's
    /// `AdapterCapability::param_event_precision` row certifies *this*
    /// class only.
    ///
    /// [`ParamWriteMeans::TimedEvent`]: crate::ParamWriteMeans::TimedEvent
    /// [`EventKind::ParamValue`]: crate::EventKind::ParamValue
    FrameAccurateEvent,
    /// Per-sample / sub-frame continuous control delivery — the
    /// audio-rate control stream of this Issue. Requires a `Verified`
    /// capability; requests are either typed-rejected or continued
    /// only through an explicitly consented, recorded downgrade.
    AudioRateStream,
}

/// The rate/time domain a control stream's ticks live in (design D3).
///
/// A stream position is always resolved through the existing
/// `MediaTime` → `position_ticks` → `event_engine_frame` conversion —
/// this enum names *which* coordinate the segment endpoints and
/// per-tick evaluation are expressed in, never a second time
/// authority.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ControlRateDomain {
    /// Transport frame domain — ticks coincide with `EngineFrame` /
    /// `MediaTime` ticks. Aligns with the existing plan machinery and
    /// is the honest default candidate.
    TransportFrame,
    /// Audio sample domain — the process callback's per-sample index
    /// coordinate. Per-sample evaluation; consistency with
    /// `BlockContract` call splitting is measurement-dependent
    /// (design Deferred Design Concerns).
    AudioSample,
    /// A consumer-declared control tick rate. Unit and conversion
    /// rules are unmeasured; conversion must go through the rational
    /// `MediaTime`/`TimeBase` path only — no `f64` seconds
    /// intermediates (same rule as rf#1225).
    DeclaredControlTick,
}

/// The interpolation law a [`ControlShape`] declares (design D4).
///
/// The law is *authored on the segment* — it is the single authority.
/// A plugin/adapter that does not support the declared law must not
/// approximate it with another law or silently fall back; unsupported
/// laws surface as a defined rejection (design D4/D5 consent path).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ControlInterpolation {
    /// Zero-order hold — the segment start value is held. Same
    /// "discrete application" class as `EventList` same-offset
    /// last-wins semantics; the cheapest honest default candidate.
    Step,
    /// Linear interpolation between the segment's endpoint values —
    /// the representative ramp shape. Evaluation cost is unmeasured.
    Linear,
    // Spline/exponential laws are additive-only additions after demand
    // and measurement; adding a law must not break wire compatibility.
}

/// The quantization rule reported for a parameter (design D4).
///
/// This is *reported* metadata, not a guessed rule: when a backend or
/// parameter provider does not report a rule the honest value is
/// `None`/unknown — the neutral layer never invents one. Adapters
/// surface what their ABI reports (VST3 `stepCount`/`kIsList`, CLAP
/// `IS_STEPPED`/`IS_ENUM`); an ABI that reports the kind but not the
/// count (CLAP `IS_STEPPED` alone) stays `None` with the coarse kind
/// on `ParamFlags::STEPPED`. The rule travels on `ParamInfoOwned` —
/// the post-attach snapshot row — into the parameter snapshot wire
/// (v18) so the write path sees it; the static `ParamInfo` table does
/// not carry it. A consumer that knows the rule quantizes
/// before writing (existing `STEPPED` policy, issue-186 detailed §1),
/// and a plugin-side silent quantization is only allowed when the
/// rounding law itself is declared as capability/provenance.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ParamQuantization {
    /// Continuous values — no quantization (the default).
    Continuous,
    /// Equal-step quantization — `steps` is the reported *level*
    /// count: the number of uniformly spaced values over the
    /// normalized `[0.0, 1.0]` domain with inclusive endpoints
    /// (denominator `steps - 1`), as reported by the
    /// standard/parameter provider — not a neutral-layer invention
    /// and not an interval count (VST3 `stepCount` intervals map to
    /// `stepCount + 1` levels). `steps >= 2` is the meaningful
    /// staircase; use [`ParamQuantization::stepped`] for the checked
    /// construction.
    Stepped {
        /// Reported number of levels.
        steps: u32,
    },
    /// Enumerated values — the legal value list itself travels in the
    /// reporting metadata; this variant names only the kind (payload
    /// shape is fixed by the implementation slice). Legal values are
    /// contractually duplicate-free and ascending.
    Enumerated,
}

impl ParamQuantization {
    /// Creates a [`ParamQuantization::Stepped`] rule, rejecting level
    /// counts below 2 — a single-level "staircase" is not a
    /// quantization rule and must not be reported as one.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn stepped(steps: u32) -> Option<Self> {
        if steps >= 2 {
            Some(Self::Stepped { steps })
        } else {
            None
        }
    }
}

/// The value function of one [`ControlStreamSegment`] interval
/// (design D3): endpoint normalized values plus the declared
/// interpolation law and optional quantization rule.
///
/// Endpoint values reuse [`ParamValue`]'s finite `f64 ∈ [0.0, 1.0]`
/// convention — no second value representation is created.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ControlShape {
    /// Normalized value at the segment start.
    pub start_value: ParamValue,
    /// Normalized value at the segment end.
    pub end_value: ParamValue,
    /// The interpolation law applied inside the segment — the single
    /// authority (design D4).
    pub interpolation: ControlInterpolation,
    /// The quantization rule applied to delivered values, or `None`
    /// for continuous delivery.
    pub quantization: Option<ParamQuantization>,
}

/// One interval of an audio-rate control stream — the representation-
/// independent contract unit binding target, absolute position range,
/// rate domain, value function and plan generation (design D3).
///
/// Positions reuse the `ScheduledEvent` identity machinery:
/// [`MediaTime`] endpoints plus the plan's `frame_base`, resolved
/// through `position_ticks`/`event_engine_frame`. `plan_generation`
/// binds the segment to the same stale-generation rules as scheduled
/// events (`StaleGeneration`/`PlanReplaced`/`InvalidEpoch`/
/// `ApplyInPast`/`FrameBaseMismatch` — no parallel audio-rate
/// vocabulary).
///
/// Contract invariants (enforced by the plan-build path, not by this
/// value type):
///
/// - `start`/`end` share one [`TimeBase`] and `start < end`.
/// - Per-block stream value/chunk counts are bounded by
///   `BlockContract::max_frames` and the activation-time stream
///   limit; capacity is preallocated at activation and never grows on
///   the RT path.
/// - Same segment + same evaluation mode ⇒ identical value sequence
///   (design D3 determinism rule).
///
/// [`TimeBase`]: ruviform_media_core::TimeBase
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ControlStreamSegment {
    /// The controlled parameter — existing `ParamId`/`TargetId`
    /// binding applies.
    pub target: ParamId,
    /// Absolute media position where the segment starts.
    pub start: MediaTime,
    /// Absolute media position where the segment ends.
    pub end: MediaTime,
    /// The rate domain the segment's ticks live in.
    pub domain: ControlRateDomain,
    /// The interval's value function (endpoints + law + quantization).
    pub shape: ControlShape,
    /// Plan generation binding — the existing stale-generation rules
    /// apply unchanged.
    pub plan_generation: PlanGeneration,
}

// ---------------------------------------------------------------------------
// Event Chunks wire materialization (ADR-20261211-rf318-control-chunk-wire)
// ---------------------------------------------------------------------------

/// The declared absolute control-tick grid the Event Chunks wire
/// samples segments on.
///
/// One chunk boundary lands on every `stride_frames` frame ticks of
/// the plan's `frame_base` coordinate (`tick.rem_euclid(stride) ==
/// 0`), anchored at absolute tick 0 — the
/// [`ControlRateDomain::TransportFrame`] grid. The absolute anchor is
/// what keeps chunk positions stable across seek/loop/tempo-plan
/// changes: the same tick always yields the same grid point.
///
/// `stride_frames == 1` is the dense limit (one chunk per frame) —
/// the only stride that can carry the
/// [`ControlDeliveryClass::AudioRateStream`] claim (see
/// [`Self::delivered_class`]). Coarser strides deliver
/// [`ControlDeliveryClass::FrameAccurateEvent`] precision and must
/// never be reported as audio-rate.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ControlChunkGrid {
    stride_frames: u32,
}

impl ControlChunkGrid {
    /// Creates a grid with the given `stride_frames`; `None` for a
    /// zero stride — a zero stride is not a grid.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(stride_frames: u32) -> Option<Self> {
        if stride_frames == 0 {
            None
        } else {
            Some(Self { stride_frames })
        }
    }

    /// The declared stride in frame ticks.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn stride_frames(self) -> u32 {
        self.stride_frames
    }

    /// Upper bound on grid points inside *any* half-open window of
    /// `call_frames` frames — `ceil(call_frames / stride)` for
    /// nonzero windows, `0` for an empty one. The bound is exact: a
    /// window can always be positioned to contain that many points.
    ///
    /// **RT contract:** RT-suitable — `const`, pure integer math.
    #[must_use]
    pub const fn max_grid_points(self, call_frames: u32) -> usize {
        if call_frames == 0 {
            0
        } else {
            ((call_frames - 1) / self.stride_frames) as usize + 1
        }
    }

    /// Conservative per-call chunk count bound — every grid point
    /// covered by every supplied segment emits one event. This is the
    /// activation-time scratch sizing figure (design D6): capacity is
    /// `max_events_per_call(call max, stream limit)` events, allocated
    /// once and never grown on the RT path.
    ///
    /// **RT contract:** RT-suitable — `const`, pure integer math.
    #[must_use]
    pub const fn max_events_per_call(self, call_frames: u32, segment_count: usize) -> usize {
        self.max_grid_points(call_frames)
            .saturating_mul(segment_count)
    }

    /// Whether the grid samples at per-sample density —
    /// `stride_frames == 1`, one chunk per frame tick.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn per_sample(self) -> bool {
        self.stride_frames == 1
    }

    /// The [`ControlDeliveryClass`] chunk delivery on this grid
    /// honestly achieves — the executable form of the ADR's
    /// class-attribution rule:
    ///
    /// - `stride_frames == 1` ([`Self::per_sample`]): every frame
    ///   offset receives the law-evaluated `f64` value, so the
    ///   delivered signal is per-sample continuous-law delivery —
    ///   [`ControlDeliveryClass::AudioRateStream`]. Frame ticks *are*
    ///   audio-sample indices at the transport rate, so `frame_offset`
    ///   positioning is already sample-exact; the residual deviation
    ///   from the ideal continuous law is bounded by `max_slope × 1
    ///   frame`, the irreducible sample-grid quantization every
    ///   digital delivery carries (reported via the consumer's
    ///   `ErrorBudget`). The class's sub-frame branch stays
    ///   unexpressed — no supported plugin ABI carries sub-sample
    ///   parameter timing — but its "または per-sample" branch is
    ///   satisfied.
    /// - `stride_frames > 1`: updates arrive every `stride` frames —
    ///   [`ControlDeliveryClass::FrameAccurateEvent`] precision, the
    ///   same mechanics as `TimedEvent` delivery (integer frame
    ///   offsets, `f64` values) with stream provenance and the
    ///   `max_slope × stride` deviation bound carried by the
    ///   segment/request contract. This is also the wire image of the
    ///   design D5 `AudioRateStream → FrameAccurateEvent` consented
    ///   degradation — honest labeling, never an audio-rate claim.
    ///
    /// Chunk events are wire-indistinguishable from authored
    /// `ParamValue` events, so this label comes from the *declared
    /// grid*, never from inspecting delivered events — and the
    /// `AudioRateStream` claim still requires the capability row's
    /// `Verified` certification (design D8).
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn delivered_class(self) -> ControlDeliveryClass {
        if self.per_sample() {
            ControlDeliveryClass::AudioRateStream
        } else {
            ControlDeliveryClass::FrameAccurateEvent
        }
    }
}

/// A [`ControlStreamSegment`] resolved into the plan's frame-tick
/// domain — the input [`materialize_control_chunks`] consumes.
///
/// Resolution happens once per call (or once at plan build) through
/// the single position authority [`media_time_ticks`]; this type
/// carries only what emission needs: the absolute tick range
/// (`end` exclusive), the target and the declared value function.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ResolvedControlSegment {
    /// The controlled parameter.
    pub target: ParamId,
    /// Absolute frame-tick position where the segment starts.
    pub start_tick: i64,
    /// Absolute frame-tick position where the segment ends
    /// (exclusive — the last emitted grid point is `< end_tick`).
    pub end_tick: i64,
    /// The interval's declared value function.
    pub shape: ControlShape,
}

/// The defined outcome of [`resolve_control_segments`]: how many
/// segments were written plus one counter per skip reason. Nothing
/// is silently dropped — every input segment lands in exactly one
/// counter (the `ChaseStats`/`MergeOutcome` "show the loss" rule).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ControlResolveStats {
    /// Segments written to the output slice.
    pub resolved: usize,
    /// `plan_generation` did not match the live plan — the existing
    /// stale-generation vocabulary applies unchanged.
    pub stale_segments: usize,
    /// `domain` is not [`ControlRateDomain::TransportFrame`] — the V1
    /// chunk grid cannot express `AudioSample`/`DeclaredControlTick`
    /// positions and they are not silently reinterpreted.
    pub unsupported_domain_segments: usize,
    /// The declared interpolation law is not one this revision can
    /// materialize (`Step`/`Linear` only) — never approximated with
    /// another law (design D4).
    pub unsupported_law_segments: usize,
    /// An endpoint did not convert exactly into `frame_base` ticks
    /// through [`media_time_ticks`] — no `f64` seconds fallback.
    pub unrepresentable_segments: usize,
    /// `start >= end` after resolution — an empty interval emits no
    /// chunks.
    pub degenerate_segments: usize,
    /// The declared quantization rule has no defined materialization
    /// (`Enumerated`'s legal-value payload is not yet fixed) — never
    /// approximated (design D8).
    pub unmaterializable_segments: usize,
    /// Segments that resolved cleanly but did not fit the output
    /// slice — the activation-time capacity bound was undersized.
    pub capacity_dropped: usize,
}

/// Resolves `segments` into `frame_base` ticks and filters them to
/// what the Event Chunks wire can materialize.
///
/// Each segment is classified exactly once, in this order:
///
/// 1. `plan_generation != live_plan_generation` →
///    [`ControlResolveStats::stale_segments`].
/// 2. `domain != TransportFrame` →
///    [`ControlResolveStats::unsupported_domain_segments`].
/// 3. Interpolation law outside `Step`/`Linear` →
///    [`ControlResolveStats::unsupported_law_segments`].
/// 4. `Enumerated` quantization →
///    [`ControlResolveStats::unmaterializable_segments`].
/// 5. Either endpoint fails exact [`media_time_ticks`] conversion →
///    [`ControlResolveStats::unrepresentable_segments`].
/// 6. `start_tick >= end_tick` →
///    [`ControlResolveStats::degenerate_segments`].
/// 7. Otherwise written to `out` (or counted in
///    [`ControlResolveStats::capacity_dropped`] when `out` is full).
///
/// Pure, allocation-free, deterministic — same inputs produce the
/// same output and the same counters (design D7).
///
/// **RT contract:** RT-suitable — bounded scan, allocation-free.
#[must_use]
pub fn resolve_control_segments(
    segments: &[ControlStreamSegment],
    frame_base: TimeBase,
    live_plan_generation: PlanGeneration,
    out: &mut [ResolvedControlSegment],
) -> ControlResolveStats {
    let mut stats = ControlResolveStats::default();
    for segment in segments {
        if segment.plan_generation != live_plan_generation {
            stats.stale_segments += 1;
            continue;
        }
        if segment.domain != ControlRateDomain::TransportFrame {
            stats.unsupported_domain_segments += 1;
            continue;
        }
        if !matches!(
            segment.shape.interpolation,
            ControlInterpolation::Step | ControlInterpolation::Linear
        ) {
            stats.unsupported_law_segments += 1;
            continue;
        }
        if matches!(
            segment.shape.quantization,
            Some(ParamQuantization::Enumerated)
        ) {
            stats.unmaterializable_segments += 1;
            continue;
        }
        let (Some(start_tick), Some(end_tick)) = (
            media_time_ticks(segment.start, frame_base),
            media_time_ticks(segment.end, frame_base),
        ) else {
            stats.unrepresentable_segments += 1;
            continue;
        };
        if start_tick >= end_tick {
            stats.degenerate_segments += 1;
            continue;
        }
        let resolved = ResolvedControlSegment {
            target: segment.target,
            start_tick,
            end_tick,
            shape: segment.shape,
        };
        match out.get_mut(stats.resolved) {
            Some(slot) => {
                *slot = resolved;
                stats.resolved += 1;
            }
            None => stats.capacity_dropped += 1,
        }
    }
    stats
}

/// The emitted chunk stream for one physical call — an
/// [`EventList`]-legal event slice plus the count of values that
/// could not be materialized.
///
/// **RT contract:** RT-suitable — borrows caller scratch, `Copy`
/// fields only.
#[derive(Debug)]
pub struct ControlChunkDelivery<'a> {
    /// Process-start-relative events — sorted, `offset <
    /// call_frames`, zero new wire types (ordinary
    /// [`EventKind::ParamValue`] events).
    pub events: EventList<'a>,
    /// Grid points where the evaluated value could not be emitted —
    /// unreachable for segments produced by
    /// [`resolve_control_segments`] (its filters guarantee a
    /// materializable law and quantization), counted defensively so
    /// a hand-built `ResolvedControlSegment` cannot fail silently.
    pub skipped_values: usize,
}

/// The [`ParamValue`] `segment`'s declared law produces at absolute
/// grid `tick` — law evaluation, declared quantization and
/// [`ParamValue`]'s finite `[0,1]` clamp, in that order. `None` when
/// any step is unmaterializable. This is the single evaluation rule
/// shared by [`materialize_control_chunks`] and
/// [`materialize_control_chunk_priming`], so a primed value is
/// bitwise identical to the chunk the same segment emitted at the
/// same grid point. `tick` must be a covered grid point of `segment`
/// (`start_tick <= tick < end_tick`).
///
/// Materializability is shape-constant for the current vocabulary:
/// both [`ControlInterpolation`] laws always evaluate, every
/// [`ParamQuantization`] rule's [`ParamQuantization::apply`] is
/// progress-independent (`Enumerated` and `Stepped { steps < 2 }`
/// fail at every point), and law outputs stay inside `ParamValue`'s
/// domain — so one evaluation at a covered point decides every
/// covered point. A future law or quantization rule that makes
/// materializability progress-dependent must revisit the priming
/// reference scan (the exhaustive matches already force that
/// decision).
///
/// **RT contract:** RT-suitable — pure `f64` math.
#[expect(
    clippy::cast_precision_loss,
    reason = "frame ticks are i64; progress ratios are computed in i128 then narrowed to f64, which is exact to f64 precision for any representable media duration"
)]
fn materialized_value_at(segment: &ResolvedControlSegment, tick: i64) -> Option<ParamValue> {
    // Coverage implies start_tick <= tick < end_tick, hence
    // end_tick > start_tick — the i128 span is always >= 1.
    let span = (i128::from(segment.end_tick) - i128::from(segment.start_tick)) as f64;
    let progress = (i128::from(tick) - i128::from(segment.start_tick)) as f64 / span;
    let mut value = segment.shape.law_value(progress)?;
    if let Some(quantization) = segment.shape.quantization {
        value = quantization.apply(value)?;
    }
    ParamValue::new(value).ok()
}

/// Samples `segments` onto `grid` inside the call window
/// `[call_start_tick, call_start_tick + call_frames)` and writes the
/// resulting [`EventKind::ParamValue`] events into `scratch`.
///
/// For every grid point `tick` (`tick.rem_euclid(stride) == 0`,
/// anchored at absolute tick 0) and every segment covering `tick`
/// (`start_tick <= tick < end_tick`, end-exclusive), one event is
/// emitted at `frame_offset = tick - call_start_tick` carrying the
/// declared law evaluated at segment-relative `progress`, with the
/// declared quantization applied and [`ParamValue`]'s finite
/// `[0,1]` clamp as the last step. Events come out in non-decreasing
/// offset order because grid points ascend and segments are scanned
/// in input order at each point — `EventList::new`'s sorted/offset
/// contract is satisfied by construction.
///
/// The value a plugin holds *between* chunk points is the previous
/// event's value — zero-order hold, the same semantics the existing
/// `EventList` path already defines. The staircase deviation from
/// the declared law is bounded by `max_slope × stride` and reported
/// through the grid's [`ControlChunkGrid::delivered_class`] and the
/// consumer's `ErrorBudget`, never hidden.
///
/// Returns `None` — a defined rejection, never a partial list —
/// when:
///
/// - `call_start_tick + call_frames` overflows `i64`, or
/// - `scratch` is smaller than the chunk count the window produces
///   (the caller under-sized the activation-time capacity bound), or
/// - the emitted slice somehow violates `EventList`'s invariants
///   (unreachable by construction; checked, not assumed).
///
/// A window whose first grid point would land beyond `i64::MAX`
/// (i.e. `call_start_tick` sits within `stride` of the top of the
/// tick range) contains no representable grid point and yields an
/// empty [`EventList`] — not an error. All tick arithmetic is
/// overflow-safe: window ends and grid advancement use
/// `checked_add`, and law `progress` is computed in `i128` so
/// hand-built segments spanning the full `i64` range cannot wrap.
///
/// Pure, allocation-free, deterministic — same segments, window,
/// grid and scratch length produce the same event sequence (design
/// D6/D7).
///
/// **RT contract:** RT-suitable — bounded grid × segment scan,
/// caller-scratch writes only, no allocation.
pub fn materialize_control_chunks<'a>(
    segments: &[ResolvedControlSegment],
    call_start_tick: i64,
    call_frames: u32,
    grid: ControlChunkGrid,
    scratch: &'a mut [Event],
) -> Option<ControlChunkDelivery<'a>> {
    let call_end = call_start_tick.checked_add(i64::from(call_frames))?;
    let stride = i64::from(grid.stride_frames());
    let rem = call_start_tick.rem_euclid(stride);
    // First grid point >= call_start_tick. `stride - rem` is always
    // in `1..=stride` here (rem_euclid of a positive stride), so the
    // add can only overflow when call_start sits within `stride` of
    // i64::MAX — in which case no grid point exists inside the
    // representable range and the window is empty of chunks.
    let first_tick = if rem == 0 {
        Some(call_start_tick)
    } else {
        call_start_tick.checked_add(stride - rem)
    };
    let Some(mut tick) = first_tick else {
        let events = EventList::new(&[], call_frames).ok()?;
        return Some(ControlChunkDelivery {
            events,
            skipped_values: 0,
        });
    };
    let mut written = 0_usize;
    let mut skipped_values = 0_usize;
    while tick < call_end {
        let Ok(offset) = u32::try_from(tick - call_start_tick) else {
            break;
        };
        for segment in segments {
            if tick < segment.start_tick || tick >= segment.end_tick {
                continue;
            }
            let Some(param_value) = materialized_value_at(segment, tick) else {
                skipped_values += 1;
                continue;
            };
            let slot = scratch.get_mut(written)?;
            *slot = Event::new(
                offset,
                EventKind::ParamValue(ParamEvent {
                    param_id: segment.target,
                    value: param_value,
                }),
            );
            written += 1;
        }
        let Some(next) = tick.checked_add(stride) else {
            break;
        };
        tick = next;
    }
    let events = EventList::new(&scratch[..written], call_frames).ok()?;
    Some(ControlChunkDelivery {
        events,
        skipped_values,
    })
}

/// The largest absolute grid point strictly below `bound`, or `None`
/// when no representable grid point exists there (`bound ==
/// i64::MIN`, or the grid point below `bound - 1` would itself leave
/// the `i64` range). Overflow-safe: the probe is `checked_sub` and
/// the residue is `rem_euclid` against the positive stride, so
/// negative ticks anchor to the same absolute grid as
/// [`materialize_control_chunks`].
fn grid_point_below(bound: i64, stride: i64) -> Option<i64> {
    let last = bound.checked_sub(1)?;
    last.checked_sub(last.rem_euclid(stride))
}

/// The covered grid point `segment` last emitted strictly before
/// `call_start_tick` — `None` when the segment covers no grid point
/// below the call start.
///
/// Covered grid points are `start_tick <= g < end_tick` on the stride
/// grid with `g < call_start_tick`; the newest candidate is the
/// largest grid point below `min(call_start_tick, end_tick)`, and it
/// is covered exactly when it reaches `start_tick` (it is `< end_tick`
/// by construction).
fn priming_reference_tick(
    segment: &ResolvedControlSegment,
    call_start_tick: i64,
    stride: i64,
) -> Option<i64> {
    let bound = call_start_tick.min(segment.end_tick);
    let tick = grid_point_below(bound, stride)?;
    (tick >= segment.start_tick).then_some(tick)
}

/// The emitted held-value priming stream for one physical call —
/// offset-0 [`EventKind::ParamValue`] events restoring each target's
/// zero-order-hold state as of the call start.
///
/// **RT contract:** RT-suitable — borrows caller scratch, `Copy`
/// fields only.
#[derive(Debug)]
pub struct ControlChunkPriming<'a> {
    /// Process-start-relative events — every event sits at
    /// `frame_offset == 0`, at most one per target. Ordinary
    /// [`EventKind::ParamValue`] events; zero new wire types.
    pub events: EventList<'a>,
    /// Covering-segment evaluations at the reference grid point that
    /// could not be materialized — counted per segment exactly like
    /// [`ControlChunkDelivery::skipped_values`] counts per grid
    /// point. Reachable through resolver-produced input (e.g. a
    /// `Stepped { steps < 2 }` quantization passes
    /// [`resolve_control_segments`] but cannot materialize), so a
    /// hand-built or resolver-admitted `ResolvedControlSegment`
    /// cannot fail silently.
    pub skipped_values: usize,
}

/// Restores each target's zero-order-hold state at `call_start_tick`
/// — the held-value priming the Event Chunks wire needs after any
/// delivery discontinuity (seek, loop wrap, plan activation or
/// re-activation mid-stream; design D3/D7, ADR
/// `issue-318-audio-rate-control-chunk-wire` "held-value priming").
///
/// Under continuous sequential delivery a plugin holds the value of
/// the last chunk event it received. A seek/loop/activation jumps the
/// call position without replaying those events, so the held value
/// would stay stale until the next in-window grid point — the
/// priming events close that gap: for every target with chunk history
/// strictly before `call_start_tick`, one offset-0
/// [`EventKind::ParamValue`] event carries the value continuous
/// delivery would hold on entry.
///
/// The reference point is the newest absolute grid point
/// (`tick.rem_euclid(stride) == 0`) **strictly below**
/// `call_start_tick` at which continuous delivery emitted a chunk for
/// the target — strictly, because a grid point *at* `call_start_tick`
/// belongs to this call's chunk stream (and a zero-frame flush call
/// emits no chunks at all): priming reproduces the state *entering*
/// the call, never a value the chunk stream has not reached. A grid
/// point only counts when at least one *materializable* segment
/// covers it — an unmaterializable segment never emits a chunk, so
/// its covered points leave the held value at the previous emitting
/// point. Materializability is shape-constant for the current
/// vocabulary (see [`materialized_value_at`]), which is what lets the
/// reference scan stay bounded.
///
/// At that point the held value is resolved exactly as
/// [`materialize_control_chunks`] resolves it: every covering
/// segment is evaluated in resolved order through the shared
/// [`materialized_value_at`] rule, failures are counted in
/// [`ControlChunkPriming::skipped_values`] per segment, and the last
/// successful evaluation wins — so a primed value is bitwise
/// identical to the value continuous delivery produced, including
/// when the newest covering segment is unmaterializable and an
/// earlier one carries the held value.
///
/// Merge contract: priming events are ordinary offset-0
/// `ParamValue` events and MUST be merged *before* this call's chunk
/// events (earlier source in [`merge_call_events`] ordering) so a
/// same-offset chunk — the newer value — wins the last-wins tie.
/// Their ordering against unrelated sources (plan/live events) is
/// the caller's defined choice.
///
/// A target with no emitting grid point strictly before
/// `call_start_tick` emits nothing: the chunk wire has no authority
/// there and the parameter keeps whatever non-chunk state it holds —
/// never a fabricated value. `call_frames` only sets the
/// [`EventList`] block bound; offset `0` is legal for every call
/// length, including zero-frame flush calls.
///
/// Returns `None` — a defined rejection, never a partial list — when
/// `scratch` is smaller than the number of targets with history
/// (bounded by `segments.len()`; the caller under-sized the
/// activation-time capacity bound).
///
/// Pure, allocation-free, deterministic — same segments, call start,
/// grid and scratch length produce the same event sequence (design
/// D6/D7). Cost is `O(segment_count²)` worst case — the per-target
/// reference and winner scans revisit the segment list, whose count
/// is activation-bounded (design D6 stream limit).
///
/// [`merge_call_events`]: crate::merge_call_events
///
/// **RT contract:** RT-suitable — bounded segment scan,
/// caller-scratch writes only, no allocation.
pub fn materialize_control_chunk_priming<'a>(
    segments: &[ResolvedControlSegment],
    call_start_tick: i64,
    call_frames: u32,
    grid: ControlChunkGrid,
    scratch: &'a mut [Event],
) -> Option<ControlChunkPriming<'a>> {
    let stride = i64::from(grid.stride_frames());
    let mut written = 0_usize;
    let mut skipped_values = 0_usize;
    for (index, segment) in segments.iter().enumerate() {
        let target = segment.target;
        // Each target primes once, at its first segment in resolved
        // order — deterministic output independent of segment layout.
        if segments[..index].iter().any(|s| s.target == target) {
            continue;
        }
        // The reference point is the newest grid point any of the
        // target's *materializable* segments emitted strictly before
        // this call — the held value continuous delivery would carry
        // in. Materializability is shape-constant, so evaluating each
        // segment at its own last covered point decides whether it
        // ever emitted.
        let mut reference: Option<i64> = None;
        for candidate in segments.iter().filter(|s| s.target == target) {
            let Some(tick) = priming_reference_tick(candidate, call_start_tick, stride) else {
                continue;
            };
            if materialized_value_at(candidate, tick).is_none() {
                continue;
            }
            reference = Some(reference.map_or(tick, |held| held.max(tick)));
        }
        let Some(tick) = reference else {
            continue;
        };
        // At the reference point, continuous delivery emitted one
        // event per materializable covering segment in resolved
        // order and the last one won — mirror that exactly through
        // the shared evaluation rule.
        let mut held_value: Option<ParamValue> = None;
        for candidate in segments.iter().filter(|s| s.target == target) {
            if tick < candidate.start_tick || tick >= candidate.end_tick {
                continue;
            }
            match materialized_value_at(candidate, tick) {
                Some(value) => held_value = Some(value),
                None => skipped_values += 1,
            }
        }
        let Some(param_value) = held_value else {
            continue;
        };
        let slot = scratch.get_mut(written)?;
        *slot = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: target,
                value: param_value,
            }),
        );
        written += 1;
    }
    let events = EventList::new(&scratch[..written], call_frames).ok()?;
    Some(ControlChunkPriming {
        events,
        skipped_values,
    })
}

// ---------------------------------------------------------------------------
// ControlChunkPlan — the non-RT segment-generation product (design D6)
// ---------------------------------------------------------------------------

/// Why [`ControlChunkPlan::new`] rejected a segment set.
///
/// The first failing segment wins and its index in caller order is
/// carried so the consumer can locate the offending
/// [`ControlStreamSegment`]. Per-segment *delivery* semantics —
/// unsupported domain/law/quantization, stale generation — are not
/// build errors: [`resolve_control_segments`] counts them per call
/// as designed. Only the segment contract's structural position
/// invariants are enforced here, at the plan-build path the
/// [`ControlStreamSegment`] docs assign them to.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ControlChunkPlanError {
    /// `start`/`end` do not share one [`TimeBase`] — the segment
    /// contract's interval invariant.
    MismatchedEndpointBases {
        /// Index of the offending segment in caller order.
        segment: usize,
    },
    /// `start >= end` under exact cross-base comparison — an empty
    /// or inverted interval.
    UnorderedInterval {
        /// Index of the offending segment in caller order.
        segment: usize,
    },
    /// An endpoint does not convert exactly into the plan's
    /// `frame_base` ticks through [`media_time_ticks`] — the segment
    /// can never emit a chunk on this plan's grid.
    UnrepresentableEndpoint {
        /// Index of the offending segment in caller order.
        segment: usize,
    },
}

impl core::fmt::Display for ControlChunkPlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::MismatchedEndpointBases { segment } => write!(
                f,
                "control chunk plan segment {segment} endpoints do not share one TimeBase"
            ),
            Self::UnorderedInterval { segment } => {
                write!(f, "control chunk plan segment {segment} has start >= end")
            }
            Self::UnrepresentableEndpoint { segment } => write!(
                f,
                "control chunk plan segment {segment} endpoint is not exactly representable in frame_base ticks"
            ),
        }
    }
}

impl core::error::Error for ControlChunkPlanError {}

/// A frozen, plan-bound set of [`ControlStreamSegment`]s plus the
/// declared chunk grid — the non-RT product a consumer prepares once
/// and installs alongside its transport plan (design D6: segment
/// construction is non-RT; the RT path only reads).
///
/// `frame_base` is the single position authority for the whole set:
/// every endpoint must convert exactly into its ticks at build time,
/// so a built plan can never carry a segment the wire cannot express.
/// `plan_generation` deliberately stays *runtime* state — each
/// segment keeps its own field and [`resolve_control_segments`]
/// compares it against the live generation per call (mismatch ⇒
/// counted stale, never delivered), which is what makes install-order
/// races fail closed without requiring an atomic install.
///
/// Fields are private; construction goes through [`Self::new`],
/// which enforces the [`ControlStreamSegment`] contract's position
/// invariants — shared endpoint [`TimeBase`], `start < end`, exact
/// `frame_base` representability.
///
/// **RT contract:** RT-suitable — frozen aggregate of `Copy` fields;
/// reads are pure field access.
#[derive(Debug)]
pub struct ControlChunkPlan {
    frame_base: TimeBase,
    grid: ControlChunkGrid,
    segments: Box<[ControlStreamSegment]>,
}

impl ControlChunkPlan {
    /// Freezes `segments` into a plan on `frame_base`/`grid`.
    ///
    /// # Errors
    ///
    /// [`ControlChunkPlanError`] on the first segment violating the
    /// position invariants — see the enum for the per-variant rule.
    /// Delivery-semantics skips (domain/law/quantization/staleness)
    /// are *not* errors; they are counted per call by
    /// [`resolve_control_segments`].
    ///
    /// **RT contract:** non-RT — plan construction is the
    /// activation-time step (design D6); the result is then read-only.
    pub fn new(
        frame_base: TimeBase,
        grid: ControlChunkGrid,
        segments: Vec<ControlStreamSegment>,
    ) -> Result<Self, ControlChunkPlanError> {
        for (index, segment) in segments.iter().enumerate() {
            if segment.start.base() != segment.end.base() {
                return Err(ControlChunkPlanError::MismatchedEndpointBases { segment: index });
            }
            if segment.start >= segment.end {
                return Err(ControlChunkPlanError::UnorderedInterval { segment: index });
            }
            if media_time_ticks(segment.start, frame_base).is_none()
                || media_time_ticks(segment.end, frame_base).is_none()
            {
                return Err(ControlChunkPlanError::UnrepresentableEndpoint { segment: index });
            }
        }
        Ok(Self {
            frame_base,
            grid,
            segments: segments.into_boxed_slice(),
        })
    }

    /// The plan's frame-tick coordinate authority — the `frame_base`
    /// [`resolve_control_segments`] resolves against and the tick
    /// domain [`materialize_control_chunk_call`] expects
    /// `call_start_tick` in.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn frame_base(&self) -> TimeBase {
        self.frame_base
    }

    /// The declared chunk grid every segment is sampled on.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn grid(&self) -> ControlChunkGrid {
        self.grid
    }

    /// The frozen segment set in caller order — resolved per call by
    /// [`materialize_control_chunk_call`].
    ///
    /// **RT contract:** RT-suitable — `const` borrow, pure.
    #[must_use]
    pub fn segments(&self) -> &[ControlStreamSegment] {
        &self.segments
    }

    /// Scratch capacities [`materialize_control_chunk_call`] needs
    /// for calls of at most `call_frames` frames — compute once at
    /// activation with the block contract's maximum call length
    /// (design D6: capacity is preallocated at activation and never
    /// grows on the RT path).
    ///
    /// **RT contract:** RT-suitable — pure integer math on frozen
    /// fields, no allocation.
    #[must_use]
    pub fn call_scratch_bounds(&self, call_frames: u32) -> ControlChunkCallBounds {
        ControlChunkCallBounds {
            resolved: self.segments.len(),
            priming: self.segments.len(),
            chunks: self
                .grid
                .max_events_per_call(call_frames, self.segments.len()),
        }
    }
}

/// Activation-time scratch capacities for
/// [`materialize_control_chunk_call`], derived once from the plan
/// and the largest legal `call_frames`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ControlChunkCallBounds {
    /// `ResolvedControlSegment` slots — exactly the plan's segment
    /// count.
    pub resolved: usize,
    /// Priming `Event` slots — the segment count (one offset-0 event
    /// per distinct target, bounded by the segment count).
    pub priming: usize,
    /// Chunk `Event` slots —
    /// `grid.max_events_per_call(call_frames, segment_count)`, the
    /// conservative bound that every grid point covered by every
    /// segment emits one event.
    pub chunks: usize,
}

/// Caller scratch for [`materialize_control_chunk_call`], sized at
/// activation from [`ControlChunkPlan::call_scratch_bounds`].
///
/// An undersized `priming`/`chunks` slice makes the call a defined
/// rejection (`None`); an undersized `resolved` slice is *not* a
/// rejection — resolve counts the overflow in
/// [`ControlResolveStats::capacity_dropped`] and delivery proceeds
/// with the resolved subset, matching [`resolve_control_segments`]'s
/// contract.
///
/// **RT contract:** RT-suitable — borrowed slices, `Copy` fields.
pub struct ControlChunkCallScratch<'a> {
    /// `>= bounds.resolved` — resolved segment output.
    pub resolved: &'a mut [ResolvedControlSegment],
    /// `>= bounds.priming` — offset-0 held-value events.
    pub priming: &'a mut [Event],
    /// `>= bounds.chunks` — in-window chunk events.
    pub chunks: &'a mut [Event],
}

/// One physical call's Event Chunks delivery — the per-call resolve
/// outcome plus the two ordered sources [`crate::merge_call_events`]
/// consumes.
///
/// Merge order is part of the contract: `priming` MUST precede
/// `chunks` as merge sources so a same-offset chunk — the newer
/// value — wins the last-wins tie (the ordering
/// [`materialize_control_chunk_priming`] documents, made structural
/// here). Ordering against unrelated sources (plan events, live
/// input) remains the caller's defined choice.
///
/// **RT contract:** RT-suitable — borrows caller scratch, `Copy`
/// fields only.
#[derive(Debug)]
pub struct ControlChunkCallDelivery<'a> {
    /// Per-call resolution outcome — every non-resolved segment is
    /// counted exactly once; `capacity_dropped > 0` means the
    /// resolved scratch was undersized and delivery covers only the
    /// resolved subset.
    pub resolve: ControlResolveStats,
    /// Held-value priming — merge BEFORE `chunks`.
    pub priming: ControlChunkPriming<'a>,
    /// In-window chunk events — merge AFTER `priming`.
    pub chunks: ControlChunkDelivery<'a>,
}

impl<'a> ControlChunkCallDelivery<'a> {
    /// The two chunk-wire sources in required merge order — priming
    /// first, chunks second — ready for [`crate::merge_call_events`]
    /// as `[priming, chunks]` adjacent entries. Ordering them any
    /// other way is a contract violation the type cannot express.
    ///
    /// **RT contract:** RT-suitable — `const`-equivalent borrows of
    /// caller scratch.
    #[must_use]
    pub fn merge_sources(&self) -> [&'a [Event]; 2] {
        [
            self.priming.events.as_slice(),
            self.chunks.events.as_slice(),
        ]
    }
}

/// Materializes one physical call's Event Chunks delivery for `plan`
/// — the consumer-side composition of
/// [`resolve_control_segments`], [`materialize_control_chunk_priming`]
/// and [`materialize_control_chunks`] in their contract order.
///
/// `call_start_tick` is the call's absolute position in
/// `plan.frame_base()` ticks — the same coordinate authority the
/// transport plan's positions and event windows already use (e.g.
/// `ctx.position_ticks + rel` while `Playing`; whether a stopped
/// call delivers chunks at all is the caller's transport policy,
/// identical to `event_engine_frame`'s gate). `call_frames` is the
/// physical call length; `live_plan_generation` is the generation
/// the live transport plan reports — segments bound to any other
/// generation are counted stale and never delivered.
///
/// Returns `None` — a defined rejection, never a partial delivery —
/// when `scratch.priming` or `scratch.chunks` is undersized (the
/// activation-time bound was mis-sized). An undersized
/// `scratch.resolved` is *not* a rejection: resolve counts the
/// overflow in [`ControlChunkCallDelivery::resolve`]'s
/// `capacity_dropped` and delivery proceeds with the resolved
/// subset, matching [`resolve_control_segments`]'s contract.
///
/// This function carries no capability verdicts: whether the
/// negotiated [`ControlDeliveryClass`] may be claimed is the
/// bridge's `check_param_write_delivery` gate, applied at install
/// time — this module only produces wire-legal events.
///
/// Pure, allocation-free, deterministic — same plan, call window,
/// live generation and scratch produce the same event sequence
/// (design D6/D7). Cost is `O(segment_count²)` worst case from the
/// priming reference scan plus `O(grid_points × segment_count)` for
/// chunks — both bounded by the activation-time stream limit.
///
/// **RT contract:** RT-suitable — bounded scans, caller-scratch
/// writes only, no allocation.
#[must_use]
pub fn materialize_control_chunk_call<'a>(
    plan: &ControlChunkPlan,
    call_start_tick: i64,
    call_frames: u32,
    live_plan_generation: PlanGeneration,
    scratch: ControlChunkCallScratch<'a>,
) -> Option<ControlChunkCallDelivery<'a>> {
    let ControlChunkCallScratch {
        resolved,
        priming,
        chunks,
    } = scratch;
    let stats = resolve_control_segments(
        plan.segments(),
        plan.frame_base(),
        live_plan_generation,
        resolved,
    );
    let resolved_segments = &resolved[..stats.resolved];
    let priming_delivery = materialize_control_chunk_priming(
        resolved_segments,
        call_start_tick,
        call_frames,
        plan.grid(),
        priming,
    )?;
    let chunk_delivery = materialize_control_chunks(
        resolved_segments,
        call_start_tick,
        call_frames,
        plan.grid(),
        chunks,
    )?;
    Some(ControlChunkCallDelivery {
        resolve: stats,
        priming: priming_delivery,
        chunks: chunk_delivery,
    })
}

impl ControlShape {
    /// Evaluates the declared interpolation law at segment-relative
    /// `progress` — `0.0` at the segment start, approaching `1.0` at
    /// the (exclusive) end. `Step` ignores `progress` and holds
    /// `start_value` (zero-order hold); `Linear` lerps the endpoint
    /// values.
    ///
    /// Returns `None` for interpolation laws this revision does not
    /// define — callers must treat that as unmaterializable and never
    /// approximate with another law (design D4/D8). The match stays
    /// exhaustive on purpose: adding a [`ControlInterpolation`] law
    /// is a compile error here until its materialization semantics are
    /// decided — a new law can never silently fall into a catch-all.
    /// Quantization is *not* applied here; [`ParamQuantization::apply`]
    /// is the separate, explicit step.
    ///
    /// **RT contract:** RT-suitable — pure `f64` math.
    #[must_use]
    pub fn law_value(&self, progress: f64) -> Option<f64> {
        match self.interpolation {
            ControlInterpolation::Step => Some(self.start_value.get()),
            ControlInterpolation::Linear => Some(
                self.start_value.get() + (self.end_value.get() - self.start_value.get()) * progress,
            ),
        }
    }
}

impl ParamQuantization {
    /// Applies the reported quantization rule to a delivered `value`.
    ///
    /// `Continuous` is the identity. `Stepped { steps }` snaps `value`
    /// to the `steps` uniformly spaced levels over `[0.0, 1.0]`
    /// inclusive — denominator `steps - 1`, endpoints included. A
    /// `steps < 2` payload (constructible because the variant fields
    /// are public) is unmaterializable, not clamped into a fake rule.
    /// `Enumerated` returns `None` — the legal-value payload is not
    /// yet defined and the rule must not be approximated (design
    /// D8). The match stays exhaustive on purpose: adding a
    /// [`ParamQuantization`] rule is a compile error here until its
    /// materialization semantics are decided.
    ///
    /// **RT contract:** RT-suitable — pure `f64` math.
    #[must_use]
    pub fn apply(&self, value: f64) -> Option<f64> {
        match self {
            Self::Continuous => Some(value),
            Self::Stepped { steps } => {
                if *steps < 2 {
                    return None;
                }
                let levels = f64::from(*steps - 1);
                Some(((value * levels).round() / levels).clamp(0.0, 1.0))
            }
            Self::Enumerated => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_core::TimeBase;

    fn shape() -> ControlShape {
        ControlShape {
            start_value: ParamValue::new(0.25).unwrap(),
            end_value: ParamValue::new(0.75).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        }
    }

    #[test]
    fn delivery_class_orders_block_rate_below_frame_event_below_audio_rate() {
        assert!(ControlDeliveryClass::BlockRate < ControlDeliveryClass::FrameAccurateEvent);
        assert!(ControlDeliveryClass::FrameAccurateEvent < ControlDeliveryClass::AudioRateStream);
        assert!(ControlDeliveryClass::AudioRateStream > ControlDeliveryClass::BlockRate);
    }

    #[test]
    fn quantization_stepped_requires_meaningful_step_count() {
        assert_eq!(ParamQuantization::stepped(0), None);
        assert_eq!(ParamQuantization::stepped(1), None);
        assert_eq!(
            ParamQuantization::stepped(2),
            Some(ParamQuantization::Stepped { steps: 2 })
        );
        assert_eq!(ParamQuantization::Continuous, ParamQuantization::Continuous);
        assert!(matches!(
            ParamQuantization::Enumerated,
            ParamQuantization::Enumerated
        ));
    }

    #[test]
    fn segment_carries_identity_fields() {
        let base = TimeBase::sample_rate(48_000).unwrap();
        let segment = ControlStreamSegment {
            target: ParamId(7),
            start: MediaTime::new(0, base),
            end: MediaTime::new(4_800, base),
            domain: ControlRateDomain::TransportFrame,
            shape: shape(),
            plan_generation: PlanGeneration::new(3),
        };
        assert_eq!(segment.target, ParamId(7));
        assert_eq!(segment.domain, ControlRateDomain::TransportFrame);
        assert_eq!(segment.shape.start_value.get(), 0.25);
        assert_eq!(segment.plan_generation, PlanGeneration::new(3));
    }

    #[test]
    fn enums_are_non_exhaustive_friendly_copies() {
        // Copy/Clone round-trips keep the RT-suitable value semantics.
        let class = ControlDeliveryClass::AudioRateStream;
        let copied = class;
        assert_eq!(class, copied);
        let domain = ControlRateDomain::AudioSample;
        assert_eq!(domain, ControlRateDomain::AudioSample);
        let law = ControlInterpolation::Step;
        assert_eq!(law, ControlInterpolation::Step);
    }

    // ---- Event Chunks wire materialization ----

    fn base() -> TimeBase {
        TimeBase::sample_rate(48_000).unwrap()
    }

    fn shape_with(
        interpolation: ControlInterpolation,
        quantization: Option<ParamQuantization>,
    ) -> ControlShape {
        ControlShape {
            start_value: ParamValue::new(0.25).unwrap(),
            end_value: ParamValue::new(0.75).unwrap(),
            interpolation,
            quantization,
        }
    }

    fn segment(target: u32, start: i64, end: i64, shape: ControlShape) -> ControlStreamSegment {
        ControlStreamSegment {
            target: ParamId(target),
            start: MediaTime::new(start, base()),
            end: MediaTime::new(end, base()),
            domain: ControlRateDomain::TransportFrame,
            shape,
            plan_generation: PlanGeneration::new(1),
        }
    }

    fn resolved(
        target: u32,
        start_tick: i64,
        end_tick: i64,
        shape: ControlShape,
    ) -> ResolvedControlSegment {
        ResolvedControlSegment {
            target: ParamId(target),
            start_tick,
            end_tick,
            shape,
        }
    }

    fn param_value_of(event: Event) -> ParamValue {
        match event.kind() {
            EventKind::ParamValue(param) => param.value,
            _ => panic!("chunk events are always ParamValue"),
        }
    }

    #[test]
    fn chunk_grid_bounds_match_worst_case_windows() {
        let grid = ControlChunkGrid::new(32).unwrap();
        assert_eq!(grid.stride_frames(), 32);
        assert_eq!(grid.max_grid_points(0), 0);
        assert_eq!(grid.max_grid_points(1), 1);
        assert_eq!(grid.max_grid_points(32), 1);
        assert_eq!(grid.max_grid_points(33), 2);
        assert_eq!(grid.max_grid_points(512), 16);
        assert_eq!(grid.max_grid_points(513), 17);
        assert_eq!(grid.max_events_per_call(512, 4), 64);
        assert_eq!(ControlChunkGrid::new(0), None);
        // Stride == window length: at most one grid point fits.
        assert_eq!(
            ControlChunkGrid::new(u32::MAX)
                .unwrap()
                .max_grid_points(u32::MAX),
            1
        );
        // Dense limit: every frame is a grid point.
        assert_eq!(
            ControlChunkGrid::new(1).unwrap().max_grid_points(u32::MAX),
            usize::try_from(u32::MAX).unwrap()
        );
    }

    #[test]
    fn resolve_classifies_every_segment_exactly_once() {
        let other_base = TimeBase::sample_rate(44_100).unwrap();
        let good = segment(1, 0, 480, shape_with(ControlInterpolation::Step, None));
        let stale = ControlStreamSegment {
            plan_generation: PlanGeneration::new(2),
            ..segment(2, 0, 480, shape_with(ControlInterpolation::Step, None))
        };
        let audio_domain = ControlStreamSegment {
            domain: ControlRateDomain::AudioSample,
            ..segment(3, 0, 480, shape_with(ControlInterpolation::Step, None))
        };
        let enumerated = segment(
            4,
            0,
            480,
            shape_with(
                ControlInterpolation::Step,
                Some(ParamQuantization::Enumerated),
            ),
        );
        let unrepresentable = ControlStreamSegment {
            start: MediaTime::new(1, other_base),
            end: MediaTime::new(480, other_base),
            ..segment(5, 0, 480, shape_with(ControlInterpolation::Step, None))
        };
        let degenerate = segment(6, 100, 100, shape_with(ControlInterpolation::Step, None));
        let inverted = segment(7, 200, 100, shape_with(ControlInterpolation::Step, None));
        let segments = [
            good,
            stale,
            audio_domain,
            enumerated,
            unrepresentable,
            degenerate,
            inverted,
        ];
        let mut out = [ResolvedControlSegment {
            target: ParamId(0),
            start_tick: 0,
            end_tick: 0,
            shape: shape(),
        }; 8];
        let stats = resolve_control_segments(&segments, base(), PlanGeneration::new(1), &mut out);
        assert_eq!(stats.resolved, 1);
        assert_eq!(stats.stale_segments, 1);
        assert_eq!(stats.unsupported_domain_segments, 1);
        assert_eq!(stats.unmaterializable_segments, 1);
        assert_eq!(stats.unrepresentable_segments, 1);
        assert_eq!(stats.degenerate_segments, 2);
        assert_eq!(stats.unsupported_law_segments, 0);
        assert_eq!(stats.capacity_dropped, 0);
        assert_eq!(out[0].target, ParamId(1));
        assert_eq!(out[0].start_tick, 0);
        assert_eq!(out[0].end_tick, 480);
    }

    #[test]
    fn resolve_reports_capacity_drops_instead_of_writing_past_end() {
        let segments = [
            segment(1, 0, 480, shape_with(ControlInterpolation::Step, None)),
            segment(2, 0, 480, shape_with(ControlInterpolation::Step, None)),
        ];
        let mut out = [ResolvedControlSegment {
            target: ParamId(0),
            start_tick: 0,
            end_tick: 0,
            shape: shape(),
        }; 1];
        let stats = resolve_control_segments(&segments, base(), PlanGeneration::new(1), &mut out);
        assert_eq!(stats.resolved, 1);
        assert_eq!(stats.capacity_dropped, 1);
    }

    #[test]
    fn materialize_emits_chunks_on_absolute_grid_within_call_window() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [resolved(9, 0, 512, shape())];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 64];
        let delivery = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch)
            .expect("scratch is sized above the bound");
        let events = delivery.events.as_slice();
        assert_eq!(events.len(), 16);
        assert_eq!(delivery.skipped_values, 0);
        for (event, index) in events.iter().copied().zip(0..16_u32) {
            assert_eq!(event.frame_offset(), index * 32);
            assert_eq!(
                param_value_of(event).get(),
                0.25 + 0.5 * (f64::from(index * 32) / 512.0)
            );
        }
        // Absolute anchor: a non-grid-aligned call start still lands on
        // absolute multiples of the stride, expressed call-relative.
        // The segment ends at tick 512, so the grid point at 512 is
        // excluded and only 15 of the window's 16 grid points emit.
        let delivery = materialize_control_chunks(&segments, 10, 512, grid, &mut scratch)
            .expect("scratch is sized above the bound");
        let events = delivery.events.as_slice();
        assert_eq!(events.len(), 15);
        assert_eq!(events[0].frame_offset(), 22); // tick 32 - call start 10
        assert_eq!(events[14].frame_offset(), 470); // tick 480 - call start 10
    }

    #[test]
    fn materialize_respects_half_open_segment_boundaries() {
        let grid = ControlChunkGrid::new(32).unwrap();
        // Segment covers [0, 256): grid points 0..=224 emit, 256 does not.
        let segments = [resolved(
            1,
            0,
            256,
            shape_with(ControlInterpolation::Step, None),
        )];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 32];
        let delivery = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch).unwrap();
        let events = delivery.events.as_slice();
        assert_eq!(events.len(), 8);
        assert_eq!(events.last().unwrap().frame_offset(), 224);
        // A segment starting mid-window contributes only from its start.
        let segments = [resolved(
            1,
            64,
            512,
            shape_with(ControlInterpolation::Step, None),
        )];
        let delivery = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch).unwrap();
        let events = delivery.events.as_slice();
        assert_eq!(events.len(), 14);
        assert_eq!(events[0].frame_offset(), 64);
    }

    #[test]
    fn materialize_step_law_holds_start_value_at_every_chunk() {
        let grid = ControlChunkGrid::new(64).unwrap();
        let segments = [resolved(
            3,
            0,
            512,
            shape_with(ControlInterpolation::Step, None),
        )];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 16];
        let delivery = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch).unwrap();
        for event in delivery.events.iter() {
            assert_eq!(param_value_of(event).get(), 0.25);
        }
    }

    #[test]
    fn materialize_applies_declared_quantization() {
        let grid = ControlChunkGrid::new(8).unwrap();
        // Linear 0.25 -> 0.75 is impossible to express with these
        // endpoints; use a dedicated 0 -> 1 ramp for clean levels.
        let ramp = ControlShape {
            start_value: ParamValue::new(0.0).unwrap(),
            end_value: ParamValue::new(1.0).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: ParamQuantization::stepped(2),
        };
        let segments = [resolved(5, 0, 64, ramp)];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 16];
        let delivery = materialize_control_chunks(&segments, 0, 64, grid, &mut scratch).unwrap();
        let values: Vec<f64> = delivery
            .events
            .iter()
            .map(|event| param_value_of(event).get())
            .collect();
        // progress = tick/64 at ticks 0,8,...,56 -> 0,.125,...,.875;
        // two levels {0,1} snap at the 0.5 midpoint.
        assert_eq!(values, vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn materialize_counts_unmaterializable_values_instead_of_failing() {
        let grid = ControlChunkGrid::new(8).unwrap();
        // A hand-built segment can carry a quantization the resolver
        // would have filtered; the emitter counts, never approximates.
        let segments = [resolved(
            5,
            0,
            64,
            shape_with(
                ControlInterpolation::Step,
                Some(ParamQuantization::Enumerated),
            ),
        )];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 16];
        let delivery = materialize_control_chunks(&segments, 0, 64, grid, &mut scratch).unwrap();
        assert!(delivery.events.is_empty());
        assert_eq!(delivery.skipped_values, 8);
    }

    #[test]
    fn materialize_rejects_undersized_scratch_and_empty_windows() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [resolved(9, 0, 512, shape())];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 4];
        assert!(
            materialize_control_chunks(&segments, 0, 512, grid, &mut scratch).is_none(),
            "16 chunks cannot fit in 4 slots"
        );
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 16];
        let delivery = materialize_control_chunks(&segments, 0, 0, grid, &mut scratch)
            .expect("an empty window emits an empty list");
        assert!(delivery.events.is_empty());
        assert_eq!(delivery.skipped_values, 0);
    }

    #[test]
    fn materialize_is_deterministic_for_identical_inputs() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [
            resolved(1, 0, 300, shape_with(ControlInterpolation::Linear, None)),
            resolved(2, 128, 512, shape_with(ControlInterpolation::Step, None)),
        ];
        let mut scratch_a = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 64];
        let mut scratch_b = scratch_a;
        let a = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch_a).unwrap();
        let b = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch_b).unwrap();
        assert_eq!(a.events.as_slice(), b.events.as_slice());
        assert_eq!(a.skipped_values, b.skipped_values);
    }

    #[test]
    fn chunked_linear_delivery_stays_within_slope_times_stride() {
        // The staircase bound from the PoC report: a held chunk value
        // deviates from the ideal law by at most slope * stride.
        let grid = ControlChunkGrid::new(32).unwrap();
        let ramp = ControlShape {
            start_value: ParamValue::new(0.0).unwrap(),
            end_value: ParamValue::new(1.0).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        };
        let segments = [resolved(4, 0, 512, ramp)];
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 64];
        let delivery = materialize_control_chunks(&segments, 0, 512, grid, &mut scratch).unwrap();
        let events = delivery.events.as_slice();
        assert_eq!(events.len(), 16);
        // Simulate zero-order hold over every frame and compare with
        // the ideal law value = frame / 512.
        let mut max_error = 0.0_f64;
        let mut next_event = 0_usize;
        let mut held = 0.0_f64;
        for frame in 0..512_u32 {
            if next_event < events.len() && events[next_event].frame_offset() == frame {
                held = param_value_of(events[next_event]).get();
                next_event += 1;
            }
            let ideal = f64::from(frame) / 512.0;
            max_error = max_error.max((held - ideal).abs());
        }
        let bound = 32.0 / 512.0;
        assert!(max_error < bound, "max error {max_error} exceeds {bound}");
        assert!(max_error > 0.0, "the staircase is nonzero by construction");
    }

    #[test]
    fn law_value_and_quantization_apply_cover_the_declared_vocabulary() {
        let step = shape_with(ControlInterpolation::Step, None);
        assert_eq!(step.law_value(0.0), Some(0.25));
        assert_eq!(step.law_value(0.9), Some(0.25));
        let linear = shape_with(ControlInterpolation::Linear, None);
        assert_eq!(linear.law_value(0.0), Some(0.25));
        assert_eq!(linear.law_value(0.5), Some(0.5));
        assert_eq!(linear.law_value(1.0), Some(0.75));

        assert_eq!(ParamQuantization::Continuous.apply(0.3), Some(0.3));
        assert_eq!(
            ParamQuantization::stepped(2).unwrap().apply(0.49),
            Some(0.0)
        );
        assert_eq!(ParamQuantization::stepped(2).unwrap().apply(0.5), Some(1.0));
        assert_eq!(ParamQuantization::stepped(3).unwrap().apply(0.3), Some(0.5));
        assert_eq!(
            ParamQuantization::stepped(3).unwrap().apply(-0.2),
            Some(0.0)
        );
        assert_eq!(ParamQuantization::stepped(3).unwrap().apply(1.4), Some(1.0));
        assert_eq!(ParamQuantization::Stepped { steps: 0 }.apply(0.5), None);
        assert_eq!(ParamQuantization::Enumerated.apply(0.5), None);
    }

    #[test]
    fn chunk_grid_delivered_class_follows_declared_stride() {
        // Per-sample density is the only stride that can carry the
        // AudioRateStream claim; every coarser stride is honestly
        // FrameAccurateEvent — the D5 degradation image, not a
        // silent audio-rate label.
        let dense = ControlChunkGrid::new(1).unwrap();
        assert!(dense.per_sample());
        assert_eq!(
            dense.delivered_class(),
            ControlDeliveryClass::AudioRateStream
        );
        for stride in [2, 32, 512, u32::MAX] {
            let grid = ControlChunkGrid::new(stride).unwrap();
            assert!(!grid.per_sample());
            assert_eq!(
                grid.delivered_class(),
                ControlDeliveryClass::FrameAccurateEvent
            );
        }
    }

    #[test]
    fn materialize_is_overflow_safe_at_i64_tick_edges() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let step = shape_with(ControlInterpolation::Step, None);
        let mut scratch = [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); 8];

        // Window end itself overflows i64 -> defined rejection.
        assert!(
            materialize_control_chunks(
                &[resolved(1, i64::MIN, i64::MAX, step)],
                i64::MAX - 4,
                8,
                grid,
                &mut scratch,
            )
            .is_none()
        );

        // First grid point would land beyond i64::MAX -> the window
        // holds no representable grid point: empty delivery, not panic.
        let delivery = materialize_control_chunks(
            &[resolved(1, i64::MIN, i64::MAX, step)],
            i64::MAX - 10,
            8,
            grid,
            &mut scratch,
        )
        .expect("an unrepresentable grid point is an empty window");
        assert!(delivery.events.is_empty());

        // call_end fits but advancing the grid overflows -> the loop
        // stops instead of wrapping.
        let delivery = materialize_control_chunks(
            &[resolved(1, i64::MAX - 100, i64::MAX, step)],
            i64::MAX - 40,
            32,
            grid,
            &mut scratch,
        )
        .unwrap();
        // Only tick i64::MAX - 31 is a grid point inside
        // [MAX-40, MAX-8): offset 9, then checked_add breaks.
        assert_eq!(delivery.events.len(), 1);
        assert_eq!(delivery.events.as_slice()[0].frame_offset(), 9);

        // A segment spanning the full i64 range: progress is computed
        // in i128, so the endpoint subtraction cannot wrap.
        let ramp = ControlShape {
            start_value: ParamValue::new(0.0).unwrap(),
            end_value: ParamValue::new(1.0).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        };
        let delivery = materialize_control_chunks(
            &[resolved(2, i64::MIN, i64::MAX, ramp)],
            0,
            4,
            ControlChunkGrid::new(4).unwrap(),
            &mut scratch,
        )
        .unwrap();
        // tick 0 -> progress = 2^63 / (2^64 - 1) ~= 0.5.
        let value = param_value_of(delivery.events.as_slice()[0]).get();
        assert!((value - 0.5).abs() < 1e-6, "value {value}");

        // Negative call start: the euclidean grid anchor still lands
        // on absolute multiples of the stride.
        let delivery = materialize_control_chunks(
            &[resolved(3, i64::MIN, i64::MIN + 100, step)],
            i64::MIN + 10,
            32,
            grid,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(delivery.events.len(), 1);
        assert_eq!(delivery.events.as_slice()[0].frame_offset(), 22);
    }

    // ---- held-value priming ----

    fn priming_scratch<const N: usize>() -> [Event; N] {
        [Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        ); N]
    }

    fn priming_value_of(event: Event) -> (ParamId, f64) {
        match event.kind() {
            EventKind::ParamValue(param) => (param.param_id, param.value.get()),
            _ => panic!("priming events are always ParamValue"),
        }
    }

    #[test]
    fn priming_restores_last_covered_value_strictly_before_call_start() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [resolved(9, 0, 512, shape())];
        let mut scratch = priming_scratch::<4>();

        // Grid-aligned call start: the reference is the grid point
        // *strictly* below it (224), not the point at the call start
        // (256) — that one belongs to this call's chunk stream.
        // law(224) = 0.25 + 0.5 * (224 / 512) = 0.46875.
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(priming.skipped_values, 0);
        let events = priming.events.as_slice();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].frame_offset(), 0);
        let aligned = priming_value_of(events[0]);
        assert_eq!(aligned, (ParamId(9), 0.25 + 0.5 * (224.0 / 512.0)));

        // A non-aligned call start resolves to the same absolute
        // reference point — the grid anchor is absolute, not
        // call-relative.
        let priming = materialize_control_chunk_priming(&segments, 250, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(priming.events.as_slice().len(), 1);
        assert_eq!(priming_value_of(priming.events.as_slice()[0]), aligned);

        // Earlier call start -> earlier reference point.
        let priming = materialize_control_chunk_priming(&segments, 224, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(
            priming_value_of(priming.events.as_slice()[0]).1,
            0.25 + 0.5 * (192.0 / 512.0)
        );

        // No covered grid point strictly before tick 0 -> no event:
        // the chunk wire has no authority before the stream starts.
        let priming = materialize_control_chunk_priming(&segments, 0, 512, grid, &mut scratch)
            .expect("empty history is an empty list, not an error");
        assert!(priming.events.is_empty());
        assert_eq!(priming.skipped_values, 0);

        // Past the segment end the held value persists: the reference
        // is the segment's last covered grid point (480 < 512).
        let priming = materialize_control_chunk_priming(&segments, 512, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(
            priming_value_of(priming.events.as_slice()[0]).1,
            0.25 + 0.5 * (480.0 / 512.0)
        );
    }

    #[test]
    fn priming_emits_one_offset_zero_event_per_target_in_first_seen_order() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let step_a = shape_with(ControlInterpolation::Step, None); // holds 0.25
        let step_b = ControlShape {
            start_value: ParamValue::new(0.6).unwrap(),
            end_value: ParamValue::new(0.6).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: None,
        };
        let segments = [
            resolved(2, 0, 512, step_b),
            resolved(1, 0, 512, step_a),
            resolved(2, 512, 1024, step_b), // same target later: no second event
        ];
        let mut scratch = priming_scratch::<4>();
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers two targets");
        let events = priming.events.as_slice();
        assert_eq!(events.len(), 2);
        assert!(events.iter().all(|e| e.frame_offset() == 0));
        // First-seen target order: param 2 (segment index 0) then 1.
        assert_eq!(priming_value_of(events[0]).0, ParamId(2));
        assert_eq!(priming_value_of(events[0]).1, 0.6);
        assert_eq!(priming_value_of(events[1]).0, ParamId(1));
        assert_eq!(priming_value_of(events[1]).1, 0.25);
    }

    #[test]
    fn priming_resolves_overlapping_segments_with_last_wins() {
        let grid = ControlChunkGrid::new(32).unwrap();
        // Both segments cover the reference point 224; the later one
        // in resolved order is the held value — the same rule
        // materialize applies at each grid point.
        let under = ControlShape {
            start_value: ParamValue::new(0.1).unwrap(),
            end_value: ParamValue::new(1.0).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        };
        let over = shape_with(ControlInterpolation::Step, None); // holds 0.25
        let segments = [resolved(5, 0, 300, under), resolved(5, 100, 512, over)];
        let mut scratch = priming_scratch::<4>();
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(priming.events.as_slice().len(), 1);
        // Step law holds start_value 0.25 regardless of progress.
        assert_eq!(priming_value_of(priming.events.as_slice()[0]).1, 0.25);

        // Reversed order flips the winner to the linear segment:
        // law(224) = 0.1 + 0.9 * (224 / 300).
        let segments = [resolved(5, 100, 512, over), resolved(5, 0, 300, under)];
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(
            priming_value_of(priming.events.as_slice()[0]).1,
            0.1 + 0.9 * (224.0 / 300.0)
        );
    }

    #[test]
    fn priming_skips_targets_without_covered_history() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let step = shape_with(ControlInterpolation::Step, None);
        let segments = [
            resolved(1, 0, 512, step),
            // Starts at 300: at call start 256 its first covered grid
            // point (320) is still in the future — no history.
            resolved(2, 300, 512, step),
        ];
        let mut scratch = priming_scratch::<4>();
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        let events = priming.events.as_slice();
        assert_eq!(events.len(), 1);
        assert_eq!(priming_value_of(events[0]).0, ParamId(1));

        // A segment starting exactly at a grid-aligned call start
        // does not prime itself: its first chunk arrives at offset 0
        // of this call. Only the *previous* segment's history primes.
        let old = shape_with(ControlInterpolation::Step, None); // 0.25
        let new = ControlShape {
            start_value: ParamValue::new(0.8).unwrap(),
            end_value: ParamValue::new(0.8).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: None,
        };
        let segments = [resolved(4, 0, 256, old), resolved(4, 256, 512, new)];
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        assert_eq!(priming.events.as_slice().len(), 1);
        // Entry state is the old segment's held value; the new
        // segment's law(256) = 0.8 arrives via the offset-0 chunk.
        assert_eq!(priming_value_of(priming.events.as_slice()[0]).1, 0.25);
    }

    #[test]
    fn priming_rejects_undersized_scratch() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let step = shape_with(ControlInterpolation::Step, None);
        let segments = [resolved(1, 0, 512, step), resolved(2, 0, 512, step)];
        let mut scratch = priming_scratch::<1>();
        assert!(
            materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch).is_none(),
            "two targets cannot prime into one slot"
        );
    }

    #[test]
    fn priming_skips_unmaterializable_covering_segments_like_materialize() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let good = shape_with(ControlInterpolation::Step, None); // holds 0.25
        // `Stepped { steps: 1 }` passes `resolve_control_segments`
        // (it filters `Enumerated` only) yet cannot materialize —
        // resolver-produced input, not just hand-built segments.
        let bad = ControlShape {
            start_value: ParamValue::new(0.8).unwrap(),
            end_value: ParamValue::new(0.8).unwrap(),
            interpolation: ControlInterpolation::Step,
            quantization: Some(ParamQuantization::Stepped { steps: 1 }),
        };
        let mut scratch = priming_scratch::<4>();

        // The overlap case: A materializes, B (later in resolved
        // order, covering the same reference point 224) does not.
        // Continuous delivery emits A=0.25 and skips B -> held 0.25;
        // priming must emit the same value and count B's failed
        // evaluation, not drop the target.
        let segments = [resolved(7, 0, 512, good), resolved(7, 100, 300, bad)];
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        let events = priming.events.as_slice();
        assert_eq!(events.len(), 1);
        assert_eq!(priming_value_of(events[0]), (ParamId(7), 0.25));
        assert_eq!(priming.skipped_values, 1);

        // A target whose only history is unmaterializable has no
        // emitting reference point — nothing to restore and nothing
        // counted (no evaluation happens at a reference point).
        let segments = [resolved(8, 0, 512, bad)];
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("empty history is an empty list, not an error");
        assert!(priming.events.is_empty());
        assert_eq!(priming.skipped_values, 0);

        // The newest *covered* point has only unmaterializable
        // coverage: the reference falls back to the last *emitting*
        // point — A's last covered grid (96), not B's newer covered
        // points which never produced a chunk.
        let ramp = ControlShape {
            start_value: ParamValue::new(0.0).unwrap(),
            end_value: ParamValue::new(1.0).unwrap(),
            interpolation: ControlInterpolation::Linear,
            quantization: None,
        };
        let segments = [resolved(9, 0, 128, ramp), resolved(9, 100, 512, bad)];
        let priming = materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch)
            .expect("scratch covers one target");
        let events = priming.events.as_slice();
        assert_eq!(events.len(), 1);
        // law(96) = 96 / 128 = 0.75 — proof the reference is 96.
        assert_eq!(priming_value_of(events[0]).1, 0.75);
        assert_eq!(priming.skipped_values, 0);
    }

    #[test]
    fn priming_is_legal_on_zero_frame_flush_calls() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [resolved(9, 0, 512, shape())];
        let mut scratch = priming_scratch::<4>();
        let priming = materialize_control_chunk_priming(&segments, 256, 0, grid, &mut scratch)
            .expect("offset 0 is the only legal offset on a flush call");
        assert_eq!(priming.events.as_slice().len(), 1);
        assert_eq!(priming.events.block_frames(), 0);
    }

    #[test]
    fn priming_is_deterministic_for_identical_inputs() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let segments = [
            resolved(1, 0, 300, shape_with(ControlInterpolation::Linear, None)),
            resolved(2, 128, 512, shape_with(ControlInterpolation::Step, None)),
        ];
        let mut scratch_a = priming_scratch::<8>();
        let mut scratch_b = priming_scratch::<8>();
        let a =
            materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch_a).unwrap();
        let b =
            materialize_control_chunk_priming(&segments, 256, 512, grid, &mut scratch_b).unwrap();
        assert_eq!(a.events.as_slice(), b.events.as_slice());
        assert_eq!(a.skipped_values, b.skipped_values);
    }

    #[test]
    fn priming_is_overflow_safe_at_i64_tick_edges() {
        let grid = ControlChunkGrid::new(32).unwrap();
        let step = shape_with(ControlInterpolation::Step, None);
        let mut scratch = priming_scratch::<4>();

        // call_start at i64::MIN: no representable grid point exists
        // below it — empty priming, not a panic.
        let priming = materialize_control_chunk_priming(
            &[resolved(1, i64::MIN, i64::MAX, step)],
            i64::MIN,
            8,
            grid,
            &mut scratch,
        )
        .unwrap();
        assert!(priming.events.is_empty());

        // Near the top of the range the reference still resolves on
        // the absolute grid.
        let priming = materialize_control_chunk_priming(
            &[resolved(1, i64::MIN, i64::MAX, step)],
            i64::MAX,
            8,
            grid,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(priming.events.as_slice().len(), 1);

        // A stride that does not divide i64::MIN leaves no
        // representable grid point just above MIN either — the
        // checked subtraction rejects instead of wrapping.
        let priming = materialize_control_chunk_priming(
            &[resolved(1, i64::MIN, i64::MAX, step)],
            i64::MIN + 1,
            8,
            ControlChunkGrid::new(3).unwrap(),
            &mut scratch,
        )
        .unwrap();
        assert!(priming.events.is_empty());
    }

    // ---- ControlChunkPlan + per-call composition ----

    fn chunk_plan(segments: Vec<ControlStreamSegment>) -> ControlChunkPlan {
        ControlChunkPlan::new(base(), ControlChunkGrid::new(32).unwrap(), segments)
            .expect("test segments satisfy the plan invariants")
    }

    #[test]
    fn chunk_plan_freezes_frame_base_grid_and_segments() {
        let segments = vec![
            segment(1, 0, 512, shape_with(ControlInterpolation::Linear, None)),
            segment(2, 256, 768, shape_with(ControlInterpolation::Step, None)),
        ];
        let plan = chunk_plan(segments);
        assert_eq!(plan.frame_base(), base());
        assert_eq!(plan.grid().stride_frames(), 32);
        assert_eq!(plan.segments().len(), 2);
        assert_eq!(plan.segments()[0].target, ParamId(1));
        assert_eq!(plan.segments()[1].start.value(), 256);
        // An empty segment set is a legal (if inert) plan.
        let empty = ControlChunkPlan::new(base(), ControlChunkGrid::new(1).unwrap(), Vec::new())
            .expect("empty plans are legal");
        assert_eq!(empty.segments(), []);
    }

    #[test]
    fn chunk_plan_rejects_violations_of_the_segment_position_contract() {
        let step = shape_with(ControlInterpolation::Step, None);
        let grid = ControlChunkGrid::new(32).unwrap();
        let other_base = TimeBase::sample_rate(44_100).unwrap();

        // start/end must share one TimeBase.
        let mismatched = ControlStreamSegment {
            end: MediaTime::new(512, other_base),
            ..segment(1, 0, 512, step)
        };
        assert_eq!(
            ControlChunkPlan::new(base(), grid, vec![mismatched]).unwrap_err(),
            ControlChunkPlanError::MismatchedEndpointBases { segment: 0 }
        );

        // start must be strictly before end under exact comparison.
        for (start, end) in [(100, 100), (200, 100)] {
            assert_eq!(
                ControlChunkPlan::new(base(), grid, vec![segment(1, start, end, step)])
                    .unwrap_err(),
                ControlChunkPlanError::UnorderedInterval { segment: 0 }
            );
        }

        // Both endpoints must convert exactly into frame_base ticks:
        // 1 tick at 44.1k is not representable at 48k.
        let unrepresentable = ControlStreamSegment {
            start: MediaTime::new(1, other_base),
            end: MediaTime::new(480, other_base),
            ..segment(1, 0, 512, step)
        };
        assert_eq!(
            ControlChunkPlan::new(base(), grid, vec![unrepresentable]).unwrap_err(),
            ControlChunkPlanError::UnrepresentableEndpoint { segment: 0 }
        );

        // The reported index is the offending segment's position in
        // caller order.
        assert_eq!(
            ControlChunkPlan::new(
                base(),
                grid,
                vec![segment(1, 0, 512, step), segment(2, 512, 512, step),],
            )
            .unwrap_err(),
            ControlChunkPlanError::UnorderedInterval { segment: 1 }
        );

        // Delivery-semantics skips are NOT build errors — a stale
        // generation, an unsupported domain and an unmaterializable
        // quantization all build fine and are counted per call.
        let mut stale = segment(1, 0, 512, step);
        stale.plan_generation = PlanGeneration::new(2);
        let mut audio_domain = segment(2, 0, 512, step);
        audio_domain.domain = ControlRateDomain::AudioSample;
        let enumerated = segment(
            3,
            0,
            512,
            shape_with(
                ControlInterpolation::Step,
                Some(ParamQuantization::Enumerated),
            ),
        );
        chunk_plan(vec![stale, audio_domain, enumerated]);
    }

    #[test]
    fn chunk_call_scratch_bounds_cover_worst_case_emission() {
        let plan = chunk_plan(vec![
            segment(1, 0, 8192, shape_with(ControlInterpolation::Linear, None)),
            segment(2, 0, 8192, shape_with(ControlInterpolation::Step, None)),
        ]);
        // Stride 32 over a 512-frame call: 16 grid points x 2 segments.
        let bounds = plan.call_scratch_bounds(512);
        assert_eq!(bounds.resolved, 2);
        assert_eq!(bounds.priming, 2);
        assert_eq!(bounds.chunks, 32);
        // A zero-frame flush call still primes (offset 0 is legal)
        // but emits no chunks.
        let flush = plan.call_scratch_bounds(0);
        assert_eq!(flush.chunks, 0);
        assert_eq!(flush.priming, 2);
    }

    #[test]
    fn every_partition_holds_the_same_transport_grid_value() {
        // All eleven possible cuts inside a twelve-frame window. Neither
        // the interpolation nor the signed floor oracle calls production code.
        let mut compared = 0;
        let mut order = vec![0; crate::MERGE_ORDER_SCRATCH_U16_LEN];
        for (start, t) in [(0_i64, 13_i64), (-32, -3)] {
            for stride in [1_u32, 8] {
                for law in [ControlInterpolation::Linear, ControlInterpolation::Step] {
                    let curve = ControlShape {
                        start_value: ParamValue::new(0.0).unwrap(),
                        end_value: ParamValue::new(1.0).unwrap(),
                        interpolation: law,
                        quantization: None,
                    };
                    let mut stale = segment(10, start, start + 64, curve);
                    stale.plan_generation = PlanGeneration::new(2);
                    stale.domain = ControlRateDomain::AudioSample;
                    let plan = ControlChunkPlan::new(
                        base(),
                        ControlChunkGrid::new(stride).unwrap(),
                        vec![
                            segment(9, start, start + 64, curve),
                            stale,
                            ControlStreamSegment {
                                plan_generation: PlanGeneration::new(1),
                                ..stale
                            },
                        ],
                    )
                    .unwrap();
                    for mask in 0..2048 {
                        let mut begin = 0_u32;
                        for end in 1..=12_u32 {
                            if end < 12 && mask & (1 << (end - 1)) == 0 {
                                continue;
                            }
                            let mut resolved_out = [resolved(0, 0, 0, shape()); 3];
                            let mut priming = priming_scratch::<3>();
                            let mut chunks = priming_scratch::<36>();
                            let d = materialize_control_chunk_call(
                                &plan,
                                t + i64::from(begin),
                                end - begin,
                                PlanGeneration::new(1),
                                ControlChunkCallScratch {
                                    resolved: &mut resolved_out,
                                    priming: &mut priming,
                                    chunks: &mut chunks,
                                },
                            )
                            .unwrap();
                            assert_eq!(
                                (
                                    d.resolve.resolved,
                                    d.resolve.stale_segments,
                                    d.resolve.unsupported_domain_segments
                                ),
                                (1, 1, 1)
                            );
                            let mut out = priming_scratch::<16>();
                            let mut src = [0_u8; 16];
                            let merged = crate::merge_call_events(
                                &d.merge_sources(),
                                &mut out,
                                &mut src,
                                &mut order,
                            )
                            .unwrap();
                            assert_eq!(merged.truncated, 0);
                            let mut iter = merged.events.iter().peekable();
                            let mut held = None;
                            for j in begin..end {
                                while let Some(ev) = iter.next_if(|e| e.frame_offset() <= j - begin)
                                {
                                    held = Some(param_value_of(*ev).get());
                                }
                                let step = i64::from(stride);
                                let grid = (t + i64::from(j)).div_euclid(step) * step;
                                let expected = if law == ControlInterpolation::Step {
                                    0.0
                                } else {
                                    f64::from(i32::try_from(grid - start).unwrap()) / 64.0
                                };
                                assert_eq!(held, Some(expected));
                                compared += 1;
                            }
                            assert!(iter.next().is_none());
                            begin = end;
                        }
                    }
                }
            }
        }
        assert_eq!(compared, 196_608);
    }

    #[test]
    fn chunk_call_composes_resolve_priming_and_chunks_in_merge_order() {
        let plan = chunk_plan(vec![segment(9, 0, 512, shape())]);
        let mut resolved_out = [resolved(0, 0, 0, shape()); 2];
        let mut priming = priming_scratch::<2>();
        let mut chunks = priming_scratch::<32>();
        let delivery = materialize_control_chunk_call(
            &plan,
            256,
            256,
            PlanGeneration::new(1),
            ControlChunkCallScratch {
                resolved: &mut resolved_out,
                priming: &mut priming,
                chunks: &mut chunks,
            },
        )
        .expect("bounds-sized scratches");
        assert_eq!(delivery.resolve.resolved, 1);
        assert_eq!(delivery.resolve.stale_segments, 0);
        // Window [256, 512): grid points 256..480 step 32 -> 8 chunks.
        assert_eq!(delivery.chunks.events.len(), 8);
        // Priming restores the value at grid point 224 (strictly
        // below the aligned call start).
        assert_eq!(delivery.priming.events.len(), 1);
        assert_eq!(delivery.priming.events.as_slice()[0].frame_offset(), 0);

        // merge_sources yields priming-then-chunks; feeding them to
        // merge_call_events puts the offset-0 chunk last in the run,
        // so the newer value wins the consumer's last-wins tie.
        let sources = delivery.merge_sources();
        let mut merge_out = priming_scratch::<16>();
        let mut src_scratch = [0_u8; 16];
        let mut order_scratch = vec![0u16; crate::MERGE_ORDER_SCRATCH_U16_LEN];
        let outcome = crate::merge_call_events(
            &sources,
            &mut merge_out,
            &mut src_scratch,
            &mut order_scratch,
        )
        .expect("two bounded sources");
        assert_eq!(outcome.truncated, 0);
        let offset_zero: Vec<Event> = outcome
            .events
            .iter()
            .copied()
            .take_while(|event| event.frame_offset() == 0)
            .collect();
        assert_eq!(offset_zero.len(), 2);
        // Priming value: law(224) = 0.25 + 0.5 * (224 / 512).
        assert_eq!(
            param_value_of(offset_zero[0]).get(),
            0.25 + 0.5 * (224.0 / 512.0)
        );
        // Chunk value at tick 256: law(256) = 0.5 — emitted last.
        assert_eq!(param_value_of(offset_zero[1]).get(), 0.5);
    }

    #[test]
    fn chunk_call_surfaces_resolve_counters_for_stale_segments() {
        let mut stale = segment(9, 0, 512, shape());
        stale.plan_generation = PlanGeneration::new(2);
        let plan = chunk_plan(vec![stale]);
        let mut resolved_out = [resolved(0, 0, 0, shape()); 2];
        let mut priming = priming_scratch::<2>();
        let mut chunks = priming_scratch::<32>();
        let delivery = materialize_control_chunk_call(
            &plan,
            256,
            256,
            PlanGeneration::new(1),
            ControlChunkCallScratch {
                resolved: &mut resolved_out,
                priming: &mut priming,
                chunks: &mut chunks,
            },
        )
        .expect("an empty resolution is still a delivery");
        assert_eq!(delivery.resolve.stale_segments, 1);
        assert_eq!(delivery.resolve.resolved, 0);
        assert!(delivery.priming.events.is_empty());
        assert!(delivery.chunks.events.is_empty());
    }

    #[test]
    fn chunk_call_rejects_only_on_undersized_event_scratch() {
        let plan = chunk_plan(vec![segment(9, 0, 512, shape())]);

        // chunks scratch too small: the window emits 8 chunks.
        let mut resolved_out = [resolved(0, 0, 0, shape()); 2];
        let mut priming = priming_scratch::<2>();
        let mut chunks = priming_scratch::<4>();
        assert!(
            materialize_control_chunk_call(
                &plan,
                256,
                256,
                PlanGeneration::new(1),
                ControlChunkCallScratch {
                    resolved: &mut resolved_out,
                    priming: &mut priming,
                    chunks: &mut chunks,
                },
            )
            .is_none(),
            "8 chunks cannot fit in 4 slots"
        );

        // priming scratch too small: one target needs one slot.
        let mut priming_empty = priming_scratch::<0>();
        let mut chunks = priming_scratch::<32>();
        assert!(
            materialize_control_chunk_call(
                &plan,
                256,
                256,
                PlanGeneration::new(1),
                ControlChunkCallScratch {
                    resolved: &mut resolved_out,
                    priming: &mut priming_empty,
                    chunks: &mut chunks,
                },
            )
            .is_none(),
            "one priming event cannot fit in zero slots"
        );

        // resolved scratch too small is NOT a rejection — resolve
        // counts the loss and delivery proceeds with the subset.
        let mut resolved_empty: [ResolvedControlSegment; 0] = [];
        let mut priming = priming_scratch::<2>();
        let mut chunks = priming_scratch::<32>();
        let delivery = materialize_control_chunk_call(
            &plan,
            256,
            256,
            PlanGeneration::new(1),
            ControlChunkCallScratch {
                resolved: &mut resolved_empty,
                priming: &mut priming,
                chunks: &mut chunks,
            },
        )
        .expect("resolve capacity loss is counted, not rejected");
        assert_eq!(delivery.resolve.capacity_dropped, 1);
        assert_eq!(delivery.resolve.resolved, 0);
        assert!(delivery.chunks.events.is_empty());
    }

    #[test]
    fn chunk_call_on_zero_frame_flush_still_primes() {
        let plan = chunk_plan(vec![segment(9, 0, 512, shape())]);
        let mut resolved_out = [resolved(0, 0, 0, shape()); 2];
        let mut priming = priming_scratch::<2>();
        let mut chunks = priming_scratch::<32>();
        let delivery = materialize_control_chunk_call(
            &plan,
            256,
            0,
            PlanGeneration::new(1),
            ControlChunkCallScratch {
                resolved: &mut resolved_out,
                priming: &mut priming,
                chunks: &mut chunks,
            },
        )
        .expect("offset 0 is the only legal offset on a flush call");
        assert_eq!(delivery.priming.events.len(), 1);
        assert_eq!(delivery.chunks.events.block_frames(), 0);
        assert!(delivery.chunks.events.is_empty());
    }
}
