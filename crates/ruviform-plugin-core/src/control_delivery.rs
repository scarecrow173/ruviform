//! Audio-rate / sample-accurate generic control delivery — contract
//! skeleton (Issue #318).
//!
//! This module carries the *representation-independent* contract
//! surface fixed by
//! `docs/designs/issue-318-audio-rate-control-delivery-design.md`
//! (decisions D2–D5): the delivery precision classes, the audio-rate
//! control stream segment contract, the interpolation/quantization
//! vocabulary, and the consumer-side delivery request/policy types.
//! The wire encoding that carries a [`ControlStreamSegment`] to a
//! plugin — Param Ramp / Event Chunks / Per-sample Buffer — is **not**
//! fixed here; the Issue #318 PoC/benchmark slice selects it and a
//! later slice wires the delivery path.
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

use ruviform_media_core::{MediaTime, PlanGeneration};

use crate::param::{ParamId, ParamValue};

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
/// `None`/unknown — the current adapter gap (VST3 `stepCount`, CLAP
/// enum/values are dropped today) is not hidden. The neutral layer
/// never invents a rule; a consumer that knows the rule quantizes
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
    /// Equal-step quantization — `steps` is the *reported* step count
    /// from the standard/parameter provider, not a neutral-layer
    /// invention. `steps >= 2` is the meaningful staircase; use
    /// [`ParamQuantization::stepped`] for the checked construction.
    Stepped {
        /// Reported number of steps.
        steps: u32,
    },
    /// Enumerated values — the legal value list itself travels in the
    /// reporting metadata; this variant names only the kind (payload
    /// shape is fixed by the implementation slice). Legal values are
    /// contractually duplicate-free and ascending.
    Enumerated,
}

impl ParamQuantization {
    /// Creates a [`ParamQuantization::Stepped`] rule, rejecting step
    /// counts below 2 — a one-step "staircase" is not a quantization
    /// rule and must not be reported as one.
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
}
