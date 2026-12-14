//! Capability negotiation skeleton for audio-rate / sample-accurate
//! generic control delivery (Issue #318, design D5).
//!
//! This module implements the consumer-side half of the Issue #318
//! contract skeleton: the [`ControlDeliveryCapability`] a
//! backend/adapter reports from a non-RT query, the
//! [`ControlDeliveryRequest`] a consumer declares once at
//! preparation, and the pure [`evaluate_control_delivery`] verdict
//! that binds them — including the `FailStop` / explicit-consent
//! degradation policy that makes silent block-precision fallback
//! structurally impossible.
//!
//! ## Honesty contract
//!
//! - Every numeric field is `Option` until measured: unmeasured
//!   values are never filled with `Ok(0)` or estimates. `None` means
//!   *not reported* — and an unreported limit cannot satisfy a
//!   declared requirement.
//! - Precision claims are `Verified`-only (design D8):
//!   [`CapabilityLevel::Declared`], `Unknown`, `Unavailable` and
//!   `Unsupported` never count as supported. [`ControlDeliveryCapability::precision`]
//!   is the *Verified* ceiling — the highest [`ControlDeliveryClass`]
//!   whose level is `Verified`.
//! - `frame_accurate_events` re-uses the existing
//!   `AdapterCapability::param_event_precision` row — it is never
//!   re-declared or re-interpreted, and it certifies
//!   [`ControlDeliveryClass::FrameAccurateEvent`] only, never
//!   [`ControlDeliveryClass::AudioRateStream`].
//! - `frame_base` names the [`TimeBase`] a capability row was verified
//!   against; the attach-time `check_frame_base` /
//!   `FrameBaseMismatch` mechanism (#307/#1200) remains the
//!   enforcement point regardless of this row.
//!
//! No backend currently reports audio-rate delivery: every row of
//! [`control_delivery_capability_for`] is `Unsupported` with empty
//! domains and zero budgets — the honest answer until a delivery path
//! exists and is measured.
//!
//! [`certify_chunk_delivery`] is the delivery-side complement: where
//! [`evaluate_control_delivery`] negotiates a consumer *request* and
//! [`check_param_write_delivery`] gates a `ParamWriteMeans`
//! declaration, certification grades what an installed
//! [`ControlChunkPlan`]'s declared grid honestly delivers — the
//! mechanism [`ControlDeliveryClass`] from
//! [`ControlChunkGrid::delivered_class`] bound to the capability
//! row's [`CapabilityLevel`], never to inspection of the delivered
//! events (the Issue #318 ADR's class-attribution rule).
//!
//! [`ControlChunkPlan`]: ruviform_plugin_core::ControlChunkPlan
//! [`ControlChunkGrid::delivered_class`]:
//!     ruviform_plugin_core::ControlChunkGrid::delivered_class
//!
//! **RT contract:** non-RT only — capability queries and negotiation
//! run at attach/plan-build time, never inside the process callback.

use ruviform_media_core::TimeBase;
use ruviform_plugin_core::{
    ControlChunkGrid, ControlDeliveryClass, ControlInterpolation, ControlRateDomain, ParamInfo,
    ParamWriteMeans, ParamWriteRejection, check_param_write,
};

use crate::cap::{Backend, CapabilityLevel, capability_for};

/// The set of [`ControlRateDomain`]s a capability row supports — a
/// fixed bitset over the currently known domains. Unknown future
/// variants are never representable here; adding a domain extends the
/// bit layout additively.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct DomainSupport(u8);

impl DomainSupport {
    /// No domains supported.
    pub const EMPTY: Self = Self(0);

    const fn bit(domain: ControlRateDomain) -> Option<u8> {
        match domain {
            ControlRateDomain::TransportFrame => Some(1 << 0),
            ControlRateDomain::AudioSample => Some(1 << 1),
            ControlRateDomain::DeclaredControlTick => Some(1 << 2),
            _ => None,
        }
    }

    /// A set containing exactly `domain` — empty when `domain` is a
    /// variant this revision does not know.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn single(domain: ControlRateDomain) -> Self {
        match Self::bit(domain) {
            Some(bit) => Self(bit),
            None => Self::EMPTY,
        }
    }

    /// Whether `domain` is in the set — `false` for variants this
    /// revision does not know.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn contains(self, domain: ControlRateDomain) -> bool {
        match Self::bit(domain) {
            Some(bit) => self.0 & bit != 0,
            None => false,
        }
    }

    /// The union of two sets.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether the set is empty.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// An update-rate bound expressed in a [`ControlRateDomain`] —
/// `updates_per_second` counts control-value updates per second in
/// that domain. `0` is not a meaningful rate; the field stays `u64`
/// because the honest "unreported" state is carried by the enclosing
/// `Option`, not by a sentinel value.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct RateBudget {
    /// The domain `updates_per_second` is counted in.
    pub domain: ControlRateDomain,
    /// Maximum control updates per second in `domain`.
    pub updates_per_second: u64,
}

/// Per-block resource bounds for control-stream delivery — the
/// `resource_budget` field of both [`ControlDeliveryCapability`]
/// (what a backend offers) and [`ControlDeliveryRequest`] (what a
/// consumer declares it needs). Comparison is field-wise `>=`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ControlResourceBudget {
    /// Maximum simultaneously live control streams per process block.
    pub max_streams_per_block: u32,
    /// Maximum control values (chunks / per-sample entries /
    /// evaluated segment points, per the selected wire
    /// representation) deliverable per process block.
    pub max_values_per_block: u32,
}

impl ControlResourceBudget {
    /// Whether `self` covers every bound of `required`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn covers(self, required: Self) -> bool {
        self.max_streams_per_block >= required.max_streams_per_block
            && self.max_values_per_block >= required.max_values_per_block
    }
}

/// What a backend/adapter reports from a non-RT capability query —
/// the structured form of the Issue's
/// `Capability{sample_accuracy, max_rate, framebase, latency,
/// precision, resource_budget, supported_domains}` (design D5).
///
/// `sample_accuracy` is carried by the honesty-level rows
/// (`audio_rate_delivery` / `frame_accurate_events`) plus the
/// `precision` ceiling; `framebase` is `frame_base`; the remaining
/// Issue fields map one-to-one.
///
/// **RT contract:** non-RT only — declarative metadata produced at
/// attach/plan-build time.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ControlDeliveryCapability {
    /// Per-sample / sub-frame continuous delivery
    /// ([`ControlDeliveryClass::AudioRateStream`]). `Unsupported` on
    /// every backend until a delivery path exists and is measured.
    pub audio_rate_delivery: CapabilityLevel,
    /// Frame-accurate event delivery — the same row as
    /// `AdapterCapability::param_event_precision`, referenced not
    /// re-declared.
    pub frame_accurate_events: CapabilityLevel,
    /// The [`TimeBase`] this row's precision claims were verified
    /// against. `None` = no verified frame base — the honest default;
    /// the attach-time `check_frame_base` enforcement is unaffected.
    pub frame_base: Option<TimeBase>,
    /// Rate domains the audio-rate stream path supports.
    pub supported_domains: DomainSupport,
    /// Upper bound on stream update rate — `None` while unmeasured.
    pub max_rate: Option<RateBudget>,
    /// Additional control-delivery latency in frames — `None` while
    /// unreported (same honesty as the unconnected VST3
    /// `getLatencySamples`).
    pub latency_frames: Option<u64>,
    /// Highest [`ControlDeliveryClass`] reachable at `Verified`
    /// level — the precision ceiling, clamped by the level rows.
    pub precision: ControlDeliveryClass,
    /// Per-block stream/value bounds the backend can deliver.
    pub resource_budget: ControlResourceBudget,
}

impl ControlDeliveryCapability {
    /// The highest [`ControlDeliveryClass`] this row supports at
    /// `Verified` level — `BlockRate` is always reachable (the
    /// baseline path), higher classes require their level row to be
    /// `Verified` *and* `precision` to reach them.
    ///
    /// **RT contract:** RT-suitable — pure comparison, allocation-free.
    #[must_use]
    pub fn supported_class(&self) -> ControlDeliveryClass {
        if self.precision >= ControlDeliveryClass::AudioRateStream
            && matches!(self.audio_rate_delivery, CapabilityLevel::Verified)
        {
            ControlDeliveryClass::AudioRateStream
        } else if self.precision >= ControlDeliveryClass::FrameAccurateEvent
            && matches!(self.frame_accurate_events, CapabilityLevel::Verified)
        {
            ControlDeliveryClass::FrameAccurateEvent
        } else {
            ControlDeliveryClass::BlockRate
        }
    }
}

/// The error ceiling a [`ControlConsent`] declares for a downgrade —
/// value error in the normalized `[0.0, 1.0]` domain, position error
/// in frames (fractional values express sub-frame error).
///
/// Fields are a *declaration*, not a computed bound: consumers compare
/// them against their own tolerance. Non-finite or negative values
/// are meaningless and fail every `<=` comparison — fail-closed by
/// construction.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ErrorBudget {
    /// Maximum tolerated normalized-value error.
    pub max_value_error: f64,
    /// Maximum tolerated position error, in frames.
    pub max_position_error_frames: f64,
}

/// The set of [`ControlDeliveryClass`]es a [`ControlConsent`] permits
/// as downgrade targets — a fixed bitset over the known classes. The
/// top class ([`ControlDeliveryClass::AudioRateStream`]) is never a
/// meaningful downgrade target; its bit exists only for symmetry.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct DowngradeSet(u8);

impl DowngradeSet {
    /// No downgrade permitted.
    pub const EMPTY: Self = Self(0);

    /// Every known class permitted as a downgrade target.
    pub const ALL: Self = Self(0b111);

    const fn bit(class: ControlDeliveryClass) -> Option<u8> {
        match class {
            ControlDeliveryClass::BlockRate => Some(1 << 0),
            ControlDeliveryClass::FrameAccurateEvent => Some(1 << 1),
            ControlDeliveryClass::AudioRateStream => Some(1 << 2),
            _ => None,
        }
    }

    /// A set containing exactly `class` — empty contribution for
    /// variants this revision does not know.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn single(class: ControlDeliveryClass) -> Self {
        match Self::bit(class) {
            Some(bit) => Self(bit),
            None => Self::EMPTY,
        }
    }

    /// The union of two sets.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether delivery may degrade *to* `class`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn allows(self, class: ControlDeliveryClass) -> bool {
        match Self::bit(class) {
            Some(bit) => self.0 & bit != 0,
            None => false,
        }
    }
}

/// Explicit consent to continue at a lower [`ControlDeliveryClass`]
/// than requested — the only legal downgrade path (design D5).
///
/// The consent names *which* lower classes are acceptable and the
/// error ceiling the consumer tolerates; both are recorded with the
/// verdict so the degradation is never silent.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ControlConsent {
    /// Downgrade targets this consumer accepts.
    pub allowed_downgrades: DowngradeSet,
    /// Tolerated value/position error — `None` declares acceptance
    /// without an error ceiling (documented, not hidden).
    pub max_error: Option<ErrorBudget>,
}

/// What a consumer requires when a capability row cannot satisfy the
/// request as-is (design D5).
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ControlDegradationPolicy {
    /// Requirements unmet ⇒ typed rejection. No implicit
    /// block-precision fallback exists.
    FailStop,
    /// Continue only through the explicitly consented, recorded
    /// downgrade carried by the [`ControlConsent`].
    DegradeWithExplicitConsent(ControlConsent),
}

/// The delivery requirements a consumer declares once during
/// non-RT preparation (design D5).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ControlDeliveryRequest {
    /// Minimum required precision class —
    /// `AudioRateStream > FrameAccurateEvent > BlockRate`.
    pub required_class: ControlDeliveryClass,
    /// The [`ControlRateDomain`] the stream's ticks live in.
    pub required_domain: ControlRateDomain,
    /// The interpolation law the consumer needs — recorded for
    /// provenance; per-law support is enforced per segment (design
    /// D4 defined rejection), not by this negotiation.
    pub required_interpolation: ControlInterpolation,
    /// A nonzero rate in `required_domain`; `None` means no rate requirement.
    pub required_rate: Option<RateBudget>,
    /// Tolerated additional delivery latency in frames —
    /// `None` = latency not a requirement.
    pub max_latency_frames: Option<u64>,
    /// Declared per-block resource need.
    pub budget: ControlResourceBudget,
    /// Policy when requirements are unmet.
    pub on_degrade: ControlDegradationPolicy,
}

/// Why a [`ControlDeliveryRequest`] was rejected — a defined
/// rejection, never a silent misdelivery.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ControlDeliveryRejection {
    /// The required [`ControlDeliveryClass`] is not reachable at
    /// `Verified` level on this backend (and no consented downgrade
    /// applies).
    PrecisionUnsupported {
        /// The class that was required.
        required: ControlDeliveryClass,
    },
    /// The required [`ControlRateDomain`] cannot be honored at the
    /// delivered class — e.g. `AudioSample`/`DeclaredControlTick`
    /// domains need `AudioRateStream`; no class downgrade can express
    /// them.
    DomainUnsupported {
        /// The domain that was required.
        domain: ControlRateDomain,
    },
    /// Rate is zero, unreported, in a different domain, or below `required_rate`.
    RateUnsupported,
    /// `latency_frames` is unreported or above `max_latency_frames`.
    LatencyUnsupported,
    /// `resource_budget` does not cover the declared `budget`.
    BudgetExceeded,
}

impl core::fmt::Display for ControlDeliveryRejection {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::PrecisionUnsupported { .. } => f.write_str("control_precision_unsupported"),
            Self::DomainUnsupported { .. } => f.write_str("control_domain_unsupported"),
            Self::RateUnsupported => f.write_str("control_rate_unsupported"),
            Self::LatencyUnsupported => f.write_str("control_latency_unsupported"),
            Self::BudgetExceeded => f.write_str("control_budget_exceeded"),
        }
    }
}

/// The outcome of [`evaluate_control_delivery`].
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ControlDeliveryVerdict {
    /// Every declared requirement is met at the requested class.
    Accepted,
    /// Requirements are met only at a lower class through explicit
    /// consent — `delivered_class < required_class`, recorded for
    /// provenance.
    Degraded {
        /// The class delivery actually proceeds at.
        delivered_class: ControlDeliveryClass,
    },
    /// Typed rejection — see [`ControlDeliveryRejection`].
    Rejected(ControlDeliveryRejection),
}

/// Whether `domain` can be honored when delivering at `class`:
/// `AudioRateStream` consults `supported_domains`; the frame-granular
/// classes express `TransportFrame` natively — any other domain would
/// need a lossy conversion and is therefore unsupported *at that
/// class* (requesting it is a precision/domain rejection, not a
/// silent quantization).
fn domain_supported(
    cap: &ControlDeliveryCapability,
    class: ControlDeliveryClass,
    domain: ControlRateDomain,
) -> bool {
    match class {
        ControlDeliveryClass::AudioRateStream => cap.supported_domains.contains(domain),
        _ => domain == ControlRateDomain::TransportFrame,
    }
}

/// Dimension checks independent of precision class — domain, rate,
/// latency and per-block budget. Returns the first failing
/// [`ControlDeliveryRejection`].
fn check_dimensions(
    cap: &ControlDeliveryCapability,
    req: &ControlDeliveryRequest,
    class: ControlDeliveryClass,
) -> Result<(), ControlDeliveryRejection> {
    if !domain_supported(cap, class, req.required_domain) {
        return Err(ControlDeliveryRejection::DomainUnsupported {
            domain: req.required_domain,
        });
    }
    if let Some(required_rate) = req.required_rate {
        let satisfied = cap.max_rate.is_some_and(|cap_rate| {
            required_rate.updates_per_second != 0
                && required_rate.domain == req.required_domain
                && cap_rate.domain == required_rate.domain
                && cap_rate.updates_per_second >= required_rate.updates_per_second
        });
        if !satisfied {
            return Err(ControlDeliveryRejection::RateUnsupported);
        }
    }
    if let Some(max_latency) = req.max_latency_frames {
        let satisfied = cap
            .latency_frames
            .is_some_and(|latency| latency <= max_latency);
        if !satisfied {
            return Err(ControlDeliveryRejection::LatencyUnsupported);
        }
    }
    if !cap.resource_budget.covers(req.budget) {
        return Err(ControlDeliveryRejection::BudgetExceeded);
    }
    Ok(())
}

/// Evaluates `req` against `cap` — the non-RT negotiation entry point
/// (design D5).
///
/// Order of evaluation:
///
/// 1. Highest `Verified` class the capability supports
///    ([`ControlDeliveryCapability::supported_class`]).
/// 2. If it reaches `required_class`, dimension checks decide
///    `Accepted` vs `Rejected`.
/// 3. Otherwise the degradation policy decides: `FailStop` rejects
///    with [`ControlDeliveryRejection::PrecisionUnsupported`];
///    `DegradeWithExplicitConsent` continues at the supported class
///    only when the consent's [`DowngradeSet`] permits that class —
///    dimensions are then re-checked *for the delivered class* (a
///    domain the lower class cannot express still rejects).
///
/// `required_interpolation` is carried for provenance only — per-law
/// support is a per-segment defined rejection (design D4), not a
/// negotiation dimension.
///
/// **RT contract:** non-RT only — pure comparison, allocation-free.
#[must_use]
pub fn evaluate_control_delivery(
    cap: &ControlDeliveryCapability,
    req: &ControlDeliveryRequest,
) -> ControlDeliveryVerdict {
    let supported = cap.supported_class();
    if supported >= req.required_class {
        return match check_dimensions(cap, req, req.required_class) {
            Ok(()) => ControlDeliveryVerdict::Accepted,
            Err(reason) => ControlDeliveryVerdict::Rejected(reason),
        };
    }
    match req.on_degrade {
        ControlDegradationPolicy::FailStop => {
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::PrecisionUnsupported {
                required: req.required_class,
            })
        }
        ControlDegradationPolicy::DegradeWithExplicitConsent(consent) => {
            if !consent.allowed_downgrades.allows(supported) {
                return ControlDeliveryVerdict::Rejected(
                    ControlDeliveryRejection::PrecisionUnsupported {
                        required: req.required_class,
                    },
                );
            }
            match check_dimensions(cap, req, supported) {
                Ok(()) => ControlDeliveryVerdict::Degraded {
                    delivered_class: supported,
                },
                Err(reason) => ControlDeliveryVerdict::Rejected(reason),
            }
        }
    }
}

/// Composes the means×flags check with the delivery-capability
/// floor — the authoritative gate for [`ParamWriteMeans`]
/// declarations (Issue #318, the design's means-versus-capability
/// split).
///
/// [`check_param_write`] answers only "does this parameter accept
/// this means" — it cannot see backend capability, so a caller
/// passing [`ParamWriteMeans::AudioRateStream`] to it directly would
/// get `Ok` even on a backend that cannot deliver it. This function
/// is the composition point the variant's doc delegates to: the
/// flags check runs first (its defined rejections are unchanged),
/// then `AudioRateStream` additionally requires the capability row
/// to reach [`ControlDeliveryClass::AudioRateStream`] at `Verified`
/// level — [`ControlDeliveryCapability::supported_class`] must
/// return `AudioRateStream` — otherwise
/// [`ParamWriteRejection::UnsupportedPrecision`], the variant
/// reserved for exactly this composition.
///
/// `BlockBoundary`/`TimedEvent` pass through unchanged: their
/// delivery paths predate this negotiation and remain gated by the
/// attach/plan machinery, not this row — flooring them here would
/// newly reject writes that work today. Future [`ParamWriteMeans`]
/// variants join the floor only when their delivery-class
/// requirement is defined; until then they get the flags check
/// alone, same as today.
///
/// **RT contract:** RT-suitable — pure comparison, allocation-free.
///
/// # Errors
///
/// The [`check_param_write`] result, or
/// [`ParamWriteRejection::UnsupportedPrecision`] when `means` is
/// [`ParamWriteMeans::AudioRateStream`] and `capability` does not
/// reach [`ControlDeliveryClass::AudioRateStream`] at `Verified`
/// level.
pub fn check_param_write_delivery(
    capability: &ControlDeliveryCapability,
    info: &ParamInfo,
    means: ParamWriteMeans,
) -> Result<(), ParamWriteRejection> {
    check_param_write(info, means)?;
    if means == ParamWriteMeans::AudioRateStream
        && capability.supported_class() != ControlDeliveryClass::AudioRateStream
    {
        return Err(ParamWriteRejection::UnsupportedPrecision);
    }
    Ok(())
}

/// The [`ControlDeliveryCapability`] row for `backend` — the matrix's
/// single authority for audio-rate control delivery.
///
/// `frame_accurate_events` mirrors `param_event_precision` exactly;
/// `audio_rate_delivery` is `Unsupported` on every backend (no
/// delivery path exists yet); `precision` is the `Verified` ceiling —
/// `FrameAccurateEvent` where timed events are proven (L0/L1),
/// `BlockRate` where they are only `Declared` (CLAP/VST3). All
/// numeric fields stay `None`/zero until measured.
///
/// **RT contract:** non-RT only — declarative metadata.
#[must_use]
pub const fn control_delivery_capability_for(backend: Backend) -> ControlDeliveryCapability {
    let frame_accurate = capability_for(backend).param_event_precision;
    let precision = match frame_accurate {
        CapabilityLevel::Verified => ControlDeliveryClass::FrameAccurateEvent,
        _ => ControlDeliveryClass::BlockRate,
    };
    ControlDeliveryCapability {
        audio_rate_delivery: CapabilityLevel::Unsupported,
        frame_accurate_events: frame_accurate,
        frame_base: None,
        supported_domains: DomainSupport::EMPTY,
        max_rate: None,
        latency_frames: None,
        precision,
        resource_budget: ControlResourceBudget {
            max_streams_per_block: 0,
            max_values_per_block: 0,
        },
    }
}

/// The honest grading of a [`ControlChunkGrid`]'s delivery against a
/// backend [`ControlDeliveryCapability`] — the delivery-side
/// class-attribution certificate of Issue #318.
///
/// Chunk events are wire-indistinguishable from authored
/// `ParamValue` events, so the class a chunk delivery achieves is a
/// property of the *declared grid*
/// ([`ControlChunkGrid::delivered_class`]) graded by the capability
/// row — never by inspecting delivered events (the ADR's
/// class-attribution rule). This type is the consumer-side answer to
/// "what does this grid honestly deliver, and at what honesty level":
/// the mechanism class the grid produces, the [`CapabilityLevel`]
/// certifying that class on the backend, and the highest class
/// claimable at `Verified` level.
///
/// [`ControlChunkGrid::delivered_class`]:
///     ruviform_plugin_core::ControlChunkGrid::delivered_class
///
/// **RT contract:** non-RT only — declarative metadata produced at
/// attach/plan-build time.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ChunkDeliveryCertification {
    /// The class the declared grid's mechanism delivers —
    /// [`ControlChunkGrid::delivered_class`]: `AudioRateStream` for a
    /// per-sample (stride-1) grid, `FrameAccurateEvent` for every
    /// coarser stride.
    ///
    /// [`ControlChunkGrid::delivered_class`]:
    ///     ruviform_plugin_core::ControlChunkGrid::delivered_class
    pub mechanism_class: ControlDeliveryClass,
    /// The honesty level certifying `mechanism_class` on this backend —
    /// `audio_rate_delivery` for `AudioRateStream`,
    /// `frame_accurate_events` for `FrameAccurateEvent`. Only
    /// [`CapabilityLevel::Verified`] backs a precision *claim* (design
    /// D8); `Declared`/`Unknown`/`Unavailable`/`Unsupported` report the
    /// grade without licensing the claim.
    pub level: CapabilityLevel,
    /// The highest [`ControlDeliveryClass`] this delivery may claim at
    /// `Verified` level — `min(mechanism_class,
    /// capability.supported_class())`. A per-sample grid on a backend
    /// without a `Verified` audio-rate row honestly claims only
    /// `FrameAccurateEvent` (or `BlockRate`); a coarse grid never
    /// claims `AudioRateStream` even on a fully verified backend.
    pub claimable_class: ControlDeliveryClass,
}

/// The [`CapabilityLevel`] certifying `class` on `capability` — the
/// honesty grade of the delivery mechanism, not a support verdict.
/// `BlockRate` is the always-reachable baseline path; classes this
/// revision does not know report `Unknown` (not established) rather
/// than a fabricated grade.
fn class_certification_level(
    capability: &ControlDeliveryCapability,
    class: ControlDeliveryClass,
) -> CapabilityLevel {
    match class {
        ControlDeliveryClass::AudioRateStream => capability.audio_rate_delivery,
        ControlDeliveryClass::FrameAccurateEvent => capability.frame_accurate_events,
        ControlDeliveryClass::BlockRate => CapabilityLevel::Verified,
        _ => CapabilityLevel::Unknown,
    }
}

/// Certifies what `grid`'s Event Chunks delivery honestly achieves on
/// the backend `capability` describes — the delivery-side complement
/// to [`evaluate_control_delivery`]'s request-side negotiation and
/// [`check_param_write_delivery`]'s write gate (Issue #318).
///
/// The result binds the declared grid's mechanism class
/// ([`ControlChunkGrid::delivered_class`]) to the capability row's
/// honesty level: `mechanism_class` is what the wire shape delivers,
/// `level` is how well that class is certified on the backend, and
/// `claimable_class` is the precision label the delivery may honestly
/// carry at `Verified` level (design D8 — precision claims are
/// `Verified`-only). Installing the plan remains the consumer's
/// `PluginNodeControl::install_chunk_plan` call; this function only
/// produces the certification — it does not gate or mutate delivery.
///
/// [`ControlChunkGrid::delivered_class`]:
///     ruviform_plugin_core::ControlChunkGrid::delivered_class
///
/// **RT contract:** non-RT only — pure comparison, allocation-free.
#[must_use]
pub fn certify_chunk_delivery(
    capability: &ControlDeliveryCapability,
    grid: ControlChunkGrid,
) -> ChunkDeliveryCertification {
    let mechanism_class = grid.delivered_class();
    ChunkDeliveryCertification {
        mechanism_class,
        level: class_certification_level(capability, mechanism_class),
        claimable_class: mechanism_class.min(capability.supported_class()),
    }
}

#[cfg(test)]
mod tests {
    use ruviform_plugin_core::{ParamFlags, ParamId};

    use super::*;

    fn capable() -> ControlDeliveryCapability {
        ControlDeliveryCapability {
            audio_rate_delivery: CapabilityLevel::Verified,
            frame_accurate_events: CapabilityLevel::Verified,
            frame_base: None,
            supported_domains: DomainSupport::single(ControlRateDomain::TransportFrame)
                .union(DomainSupport::single(ControlRateDomain::AudioSample)),
            max_rate: Some(RateBudget {
                domain: ControlRateDomain::AudioSample,
                updates_per_second: 48_000,
            }),
            latency_frames: Some(0),
            precision: ControlDeliveryClass::AudioRateStream,
            resource_budget: ControlResourceBudget {
                max_streams_per_block: 8,
                max_values_per_block: 65_536,
            },
        }
    }

    fn request(class: ControlDeliveryClass) -> ControlDeliveryRequest {
        ControlDeliveryRequest {
            required_class: class,
            required_domain: ControlRateDomain::TransportFrame,
            required_interpolation: ControlInterpolation::Linear,
            required_rate: None,
            max_latency_frames: None,
            budget: ControlResourceBudget {
                max_streams_per_block: 4,
                max_values_per_block: 32_768,
            },
            on_degrade: ControlDegradationPolicy::FailStop,
        }
    }

    #[test]
    fn matrix_rows_are_honest() {
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            let row = control_delivery_capability_for(backend);
            assert_eq!(
                row.audio_rate_delivery,
                CapabilityLevel::Unsupported,
                "no backend may claim audio-rate delivery"
            );
            assert!(row.supported_domains.is_empty());
            assert_eq!(row.max_rate, None);
            assert_eq!(row.latency_frames, None);
            assert_eq!(row.frame_base, None);
            assert_eq!(row.resource_budget.max_streams_per_block, 0);
            assert_eq!(row.resource_budget.max_values_per_block, 0);
            assert_eq!(row.supported_class(), row.precision);
        }
        assert_eq!(
            control_delivery_capability_for(Backend::L0).precision,
            ControlDeliveryClass::FrameAccurateEvent
        );
        assert_eq!(
            control_delivery_capability_for(Backend::L1).frame_accurate_events,
            CapabilityLevel::Verified
        );
        assert_eq!(
            control_delivery_capability_for(Backend::Clap).precision,
            ControlDeliveryClass::BlockRate,
            "Declared frame-event precision must not raise the Verified ceiling"
        );
    }

    #[test]
    fn frame_accurate_events_mirrors_param_event_precision() {
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            assert_eq!(
                control_delivery_capability_for(backend).frame_accurate_events,
                capability_for(backend).param_event_precision,
            );
        }
    }

    #[test]
    fn full_capability_accepts_audio_rate_request() {
        let cap = capable();
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        req.required_domain = ControlRateDomain::AudioSample;
        req.required_rate = Some(RateBudget {
            domain: ControlRateDomain::AudioSample,
            updates_per_second: 24_000,
        });
        req.max_latency_frames = Some(0);
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Accepted
        );
    }

    #[test]
    fn rate_must_be_nonzero_and_measured_in_the_delivered_domain() {
        let mut cap = capable();
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        // AudioSample support cannot certify a TransportFrame stream,
        // even if the request copies the backend's advertised RateBudget.
        req.required_rate = cap.max_rate;
        let rejected = ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::RateUnsupported);
        assert_eq!(evaluate_control_delivery(&cap, &req), rejected);
        cap.audio_rate_delivery = CapabilityLevel::Unsupported;
        cap.precision = ControlDeliveryClass::FrameAccurateEvent;
        req.on_degrade = ControlDegradationPolicy::DegradeWithExplicitConsent(ControlConsent {
            allowed_downgrades: DowngradeSet::single(ControlDeliveryClass::FrameAccurateEvent),
            max_error: None,
        });
        assert_eq!(evaluate_control_delivery(&cap, &req), rejected);
        for rate in [0, 1] {
            cap.max_rate = Some(RateBudget {
                domain: ControlRateDomain::TransportFrame,
                updates_per_second: rate,
            });
            req.required_rate = cap.max_rate;
            let expected = if rate == 0 {
                rejected
            } else {
                ControlDeliveryVerdict::Degraded {
                    delivered_class: ControlDeliveryClass::FrameAccurateEvent,
                }
            };
            assert_eq!(evaluate_control_delivery(&cap, &req), expected);
        }
    }

    #[test]
    fn verified_audio_sample_limits_are_inclusive_and_reject_in_dimension_order() {
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        req.required_domain = ControlRateDomain::AudioSample;
        req.max_latency_frames = Some(0);
        let mut cases = 0;
        for domain in [false, true] {
            for rate in [47_999, 48_000, 48_001] {
                for latency in [None, Some(0), Some(1)] {
                    let mut cap = capable();
                    if !domain {
                        cap.supported_domains =
                            DomainSupport::single(ControlRateDomain::TransportFrame);
                    }
                    cap.latency_frames = latency;
                    req.required_rate = Some(RateBudget {
                        domain: ControlRateDomain::AudioSample,
                        updates_per_second: rate,
                    });
                    for streams in 7..=9 {
                        for values in 65_535..=65_537 {
                            req.budget = ControlResourceBudget {
                                max_streams_per_block: streams,
                                max_values_per_block: values,
                            };
                            let expected = if !domain {
                                Some(ControlDeliveryRejection::DomainUnsupported {
                                    domain: ControlRateDomain::AudioSample,
                                })
                            } else if rate > 48_000 {
                                Some(ControlDeliveryRejection::RateUnsupported)
                            } else if latency != Some(0) {
                                Some(ControlDeliveryRejection::LatencyUnsupported)
                            } else if streams > 8 || values > 65_536 {
                                Some(ControlDeliveryRejection::BudgetExceeded)
                            } else {
                                None
                            };
                            assert_eq!(
                                evaluate_control_delivery(&cap, &req),
                                expected.map_or(
                                    ControlDeliveryVerdict::Accepted,
                                    ControlDeliveryVerdict::Rejected
                                )
                            );
                            cases += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(cases, 162);
    }

    #[test]
    fn unverified_precision_rejects_under_fail_stop() {
        let cap = control_delivery_capability_for(Backend::L0);
        let req = request(ControlDeliveryClass::AudioRateStream);
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::PrecisionUnsupported {
                required: ControlDeliveryClass::AudioRateStream,
            })
        );
    }

    #[test]
    fn consent_degrades_to_highest_supported_class() {
        let cap = control_delivery_capability_for(Backend::L0);
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        // The honest backend row reports a zero resource budget —
        // declare no budget need so the precision/consent path is
        // what decides the verdict.
        req.budget = ControlResourceBudget::default();
        req.on_degrade = ControlDegradationPolicy::DegradeWithExplicitConsent(ControlConsent {
            allowed_downgrades: DowngradeSet::single(ControlDeliveryClass::FrameAccurateEvent),
            max_error: Some(ErrorBudget {
                max_value_error: 0.01,
                max_position_error_frames: 1.0,
            }),
        });
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Degraded {
                delivered_class: ControlDeliveryClass::FrameAccurateEvent,
            }
        );
    }

    #[test]
    fn consent_cannot_degrade_to_unlisted_class() {
        let cap = control_delivery_capability_for(Backend::L0);
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        req.on_degrade = ControlDegradationPolicy::DegradeWithExplicitConsent(ControlConsent {
            allowed_downgrades: DowngradeSet::single(ControlDeliveryClass::BlockRate),
            max_error: None,
        });
        // Supported class is FrameAccurateEvent, which consent does not allow.
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::PrecisionUnsupported {
                required: ControlDeliveryClass::AudioRateStream,
            })
        );
    }

    #[test]
    fn domain_outside_supported_set_rejects() {
        let mut cap = capable();
        cap.supported_domains = DomainSupport::single(ControlRateDomain::TransportFrame);
        let mut req = request(ControlDeliveryClass::AudioRateStream);
        req.required_domain = ControlRateDomain::AudioSample;
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::DomainUnsupported {
                domain: ControlRateDomain::AudioSample,
            })
        );
    }

    #[test]
    fn non_transport_domain_rejects_at_frame_granular_class() {
        let cap = capable();
        let mut req = request(ControlDeliveryClass::FrameAccurateEvent);
        req.required_domain = ControlRateDomain::DeclaredControlTick;
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::DomainUnsupported {
                domain: ControlRateDomain::DeclaredControlTick,
            })
        );
    }

    #[test]
    fn unreported_rate_and_latency_fail_closed() {
        let cap = control_delivery_capability_for(Backend::L0);
        let mut req = request(ControlDeliveryClass::FrameAccurateEvent);
        req.required_rate = Some(RateBudget {
            domain: ControlRateDomain::TransportFrame,
            updates_per_second: 1,
        });
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::RateUnsupported)
        );
        let mut req = request(ControlDeliveryClass::FrameAccurateEvent);
        req.max_latency_frames = Some(0);
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::LatencyUnsupported)
        );
    }

    #[test]
    fn budget_must_be_covered() {
        let mut cap = capable();
        cap.resource_budget.max_values_per_block = 1;
        let req = request(ControlDeliveryClass::AudioRateStream);
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Rejected(ControlDeliveryRejection::BudgetExceeded)
        );
    }

    #[test]
    fn block_rate_always_accepted_on_transport_frame() {
        let cap = control_delivery_capability_for(Backend::Clap);
        let mut req = request(ControlDeliveryClass::BlockRate);
        req.budget = ControlResourceBudget::default();
        assert_eq!(
            evaluate_control_delivery(&cap, &req),
            ControlDeliveryVerdict::Accepted
        );
    }

    fn param_info(flags: ParamFlags) -> ParamInfo {
        ParamInfo {
            id: ParamId(0),
            name: "Gain",
            unit: "",
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
            flags,
        }
    }

    #[test]
    fn audio_rate_stream_write_requires_verified_capability() {
        // Every real backend row is Unsupported → the composed gate
        // rejects with the reserved UnsupportedPrecision variant even
        // though the flags-level check alone would pass.
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            let cap = control_delivery_capability_for(backend);
            assert_eq!(
                check_param_write_delivery(
                    &cap,
                    &param_info(ParamFlags::AUTOMATABLE),
                    ParamWriteMeans::AudioRateStream,
                ),
                Err(ParamWriteRejection::UnsupportedPrecision),
                "{backend:?} must not accept AudioRateStream writes"
            );
        }
        // A Verified audio-rate row accepts.
        let cap = capable();
        assert!(
            check_param_write_delivery(
                &cap,
                &param_info(ParamFlags::AUTOMATABLE),
                ParamWriteMeans::AudioRateStream,
            )
            .is_ok()
        );
    }

    #[test]
    fn audio_rate_stream_write_keeps_flags_rejections_first() {
        let cap = capable();
        assert_eq!(
            check_param_write_delivery(
                &cap,
                &param_info(ParamFlags::AUTOMATABLE.union(ParamFlags::READONLY)),
                ParamWriteMeans::AudioRateStream,
            ),
            Err(ParamWriteRejection::ReadOnly)
        );
        assert_eq!(
            check_param_write_delivery(
                &cap,
                &param_info(ParamFlags::empty()),
                ParamWriteMeans::AudioRateStream,
            ),
            Err(ParamWriteRejection::NotAutomatable)
        );
    }

    #[test]
    fn pre_existing_means_ignore_the_delivery_floor() {
        // TimedEvent/BlockBoundary keep their flags-level result on
        // the honest Unsupported row — the floor only covers
        // AudioRateStream (their paths predate this negotiation).
        let cap = control_delivery_capability_for(Backend::Clap);
        let info = param_info(ParamFlags::AUTOMATABLE);
        assert!(check_param_write_delivery(&cap, &info, ParamWriteMeans::TimedEvent).is_ok());
        assert!(check_param_write_delivery(&cap, &info, ParamWriteMeans::BlockBoundary).is_ok());
    }

    #[test]
    fn chunk_certification_grades_per_sample_grid_on_every_backend() {
        let per_sample = ControlChunkGrid::new(1).unwrap();
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            let cap = control_delivery_capability_for(backend);
            let cert = certify_chunk_delivery(&cap, per_sample);
            assert_eq!(
                cert.mechanism_class,
                ControlDeliveryClass::AudioRateStream,
                "{backend:?}: stride-1 grid delivers the audio-rate mechanism"
            );
            assert_eq!(
                cert.level,
                CapabilityLevel::Unsupported,
                "{backend:?}: no backend certifies audio-rate delivery yet"
            );
            assert_eq!(
                cert.claimable_class,
                cap.supported_class(),
                "{backend:?}: per-sample delivery claims only the Verified ceiling"
            );
            assert_ne!(
                cert.claimable_class,
                ControlDeliveryClass::AudioRateStream,
                "{backend:?}: an uncertified per-sample grid must not claim audio-rate"
            );
        }
    }

    #[test]
    fn chunk_certification_grades_coarse_grid_by_frame_accurate_row() {
        let coarse = ControlChunkGrid::new(8).unwrap();
        for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
            let cap = control_delivery_capability_for(backend);
            let cert = certify_chunk_delivery(&cap, coarse);
            assert_eq!(
                cert.mechanism_class,
                ControlDeliveryClass::FrameAccurateEvent
            );
            assert_eq!(
                cert.level, cap.frame_accurate_events,
                "{backend:?}: coarse chunk delivery is graded by the frame-accurate row"
            );
            assert_eq!(
                cert.claimable_class,
                ControlDeliveryClass::FrameAccurateEvent.min(cap.supported_class()),
                "{backend:?}: claimable is bounded by mechanism and Verified ceiling"
            );
            assert_ne!(
                cert.claimable_class,
                ControlDeliveryClass::AudioRateStream,
                "{backend:?}: a coarse grid never claims audio-rate"
            );
        }
        // L0/L1 prove frame-accurate events → coarse chunk delivery
        // claims FrameAccurateEvent at Verified; CLAP/VST3 are only
        // Declared → the honest Verified claim drops to BlockRate.
        assert_eq!(
            certify_chunk_delivery(&control_delivery_capability_for(Backend::L0), coarse)
                .claimable_class,
            ControlDeliveryClass::FrameAccurateEvent
        );
        assert_eq!(
            certify_chunk_delivery(&control_delivery_capability_for(Backend::Clap), coarse)
                .claimable_class,
            ControlDeliveryClass::BlockRate
        );
    }

    #[test]
    fn chunk_certification_on_fully_capable_backend() {
        let cap = capable();
        assert_eq!(cap.supported_class(), ControlDeliveryClass::AudioRateStream);
        let per_sample = ControlChunkGrid::new(1).unwrap();
        let cert = certify_chunk_delivery(&cap, per_sample);
        assert_eq!(cert.mechanism_class, ControlDeliveryClass::AudioRateStream);
        assert_eq!(cert.level, CapabilityLevel::Verified);
        assert_eq!(cert.claimable_class, ControlDeliveryClass::AudioRateStream);
        // A coarse grid on the same verified backend still cannot
        // claim audio-rate — the mechanism, not the capability, bounds it.
        let coarse = ControlChunkGrid::new(4).unwrap();
        let cert = certify_chunk_delivery(&cap, coarse);
        assert_eq!(
            cert.mechanism_class,
            ControlDeliveryClass::FrameAccurateEvent
        );
        assert_eq!(
            cert.claimable_class,
            ControlDeliveryClass::FrameAccurateEvent
        );
    }
}
