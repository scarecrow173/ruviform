//! Clock-domain relation contract skeleton (Issue #315,
//! RF-CLK-F01 multi-device audio clock / drift / resampling).
//!
//! This module holds the *product-neutral* vocabulary for relating two
//! streams that live on different clock domains: the
//! [`ClockRelation`] verdict (`Aligned` / `Estimated` /
//! `Incomparable`), the [`ClockRateModel`] used by `Estimated`, the
//! [`ClockEvidence`] that justifies it, the capability/budget/consent
//! vocabulary ([`ClockSyncCapability`], [`SyncResourceBudget`],
//! [`ClockSyncRequest`], [`SyncDegradationPolicy`]) and the decision
//! function [`evaluate_sync`] that turns a relation + request into a
//! [`SyncVerdict`]. The non-RT observation snapshot
//! ([`ClockSyncStatus`]) carries the epoch / gap / confidence /
//! latency queries the issue asks for.
//!
//! Design contract (merged design doc
//! `f0fccbd03243:docs/designs/issue-315-multi-device-clock-drift-resampling-design.md`,
//! revised Issue #315 body):
//!
//! - **Honest unmeasurable states.** Every "cannot prove / not
//!   reported" state is an explicit variant (`Incomparable{reason}`,
//!   `CapabilityState::Unknown`, `Option::None`) — never `Ok(0)` or a
//!   silent fill.
//! - **Evidence-bounded claims.** An `Estimated` relation always
//!   carries the [`ClockRateModel`], an `error_budget` (target ticks),
//!   the [`ClockEvidence`] that justifies it and the folded
//!   [`TimestampProvenance`] — the weaker of the model ceiling and the
//!   evidence ceiling. `Tracked` models additionally require
//!   measurement-class evidence; the constructors enforce this.
//! - **Fail-stop by default.** [`evaluate_sync`] only continues below
//!   the requested [`RelationFloor`] when the request carries
//!   [`SyncDegradationPolicy::DegradeWithExplicitConsent`] and the
//!   [`DegradationConsent`] covers every needed [`DegradationKind`].
//!   The returned [`SyncVerdict::Degraded`] lists the degradations the
//!   consumer MUST record into the derived stream's provenance /
//!   diagnostics — degraded delivery is never silent.
//! - **Additive only.** These are new types; no existing timestamp,
//!   stamp, frame or device contract changes meaning.
//!
//! What this module deliberately does NOT do: it does not measure
//! clocks (that is the consumer/engine's non-RT job — `observe_timing`
//! and friends supply the raw material), does not resample, does not
//! pick a backend, and does not claim real-hardware drift numbers —
//! the budgets it can express are validated by the deterministic
//! virtual-clock scenarios in `ruviform-audio-test` (Issue #315 `PoC`).

use crate::observe::TimestampProvenance;
use crate::time::{MediaDuration, Rounding, TimeBase};
use crate::timed_input::{ClockAnchor, ClockDomainId, weaker_provenance};
use crate::transport_schedule::ClockEpochId;
use crate::{Error, Result};

/// The relation between two streams' clock domains.
///
/// - [`Aligned`](Self::Aligned) — both stamps live in the *same*
///   domain (the `same_clock_domain` rule: equal and non-`UNKNOWN`).
///   Timestamps compare directly; no conversion error exists.
/// - [`Estimated`](Self::Estimated) — different domains related by a
///   declared rate ratio or a measured [`ClockRateModel`], bounded by
///   `error_budget` target ticks and backed by `evidence`.
/// - [`Incomparable`](Self::Incomparable) — no honest relation can be
///   claimed; `reason` says why.
///
/// **RT contract:** RT-suitable — `Copy` value type; construction and
/// inspection are allocation-free.
///
/// # Examples
///
/// ```
/// use ruviform_media_core::{ClockDomainId, ClockRelation};
///
/// let domain = ClockDomainId::new(42);
/// let relation = ClockRelation::try_aligned(domain, domain);
/// assert!(matches!(relation, ClockRelation::Aligned { .. }));
/// ```
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockRelation {
    /// Both streams share one clock domain — stamps are directly
    /// comparable.
    Aligned {
        /// The shared clock domain.
        domain: ClockDomainId,
    },
    /// Different domains related by `model`, usable within
    /// `error_budget` target ticks.
    Estimated {
        /// The rate/drift model backing the relation.
        model: ClockRateModel,
        /// Worst-case mapping error the relation claims, in target
        /// ticks. Consumers must treat exceeding it as a contract
        /// violation of the relation, not as noise.
        error_budget: u64,
        /// The evidence class justifying the relation.
        evidence: ClockEvidence,
        /// Provenance of the whole relation claim — the weaker of the
        /// model's and the evidence's ceilings (computed by
        /// [`ClockRelation::estimated`], never caller-supplied).
        provenance: TimestampProvenance,
    },
    /// No honest relation exists — `reason` classifies why.
    Incomparable {
        /// Why the relation cannot be claimed.
        reason: ClockIncomparableReason,
    },
}

/// Why two clock domains cannot be related.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockIncomparableReason {
    /// Either domain is [`ClockDomainId::UNKNOWN`] — identity cannot be
    /// proven, so no relation may be claimed (the `same_clock_domain`
    /// rule extended to cross-domain claims).
    UnknownDomain,
    /// The domains are known to differ but no rate/drift model or
    /// measurement evidence supports a relation.
    NoEvidence,
    /// Anchor epochs differ — the calibration snapshots belong to
    /// different discontinuity windows and cannot be composed.
    EpochMismatch,
    /// The measurement window expired or was invalidated (clock
    /// discontinuity, gap, device restart) before the relation was
    /// consumed.
    MeasurementExpired,
    /// The declared rates cannot be expressed as an exact rational
    /// relation the model supports.
    UnsupportedRate,
    /// Timestamps required for the relation are not reported by the
    /// backend at all.
    TimestampUnavailable,
}

/// The rate/drift model inside an [`ClockRelation::Estimated`].
///
/// `DeclaredRatio` claims only the declared nominal rates (e.g.
/// 48 kHz ↔ 44.1 kHz); `Tracked` additionally claims a measured
/// offset/ratio/drift valid inside `valid_from..valid_until` *source*
/// ticks. Both are honest claims with different evidence ceilings —
/// see [`ClockRelation::estimated`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockRateModel {
    /// Nominal declared rates only — no drift claim. `source`/`target`
    /// are the *tick time bases* of each domain (e.g.
    /// [`TimeBase::sample_rate`] of each stream's rate).
    DeclaredRatio {
        /// Tick time base of the source domain.
        source: TimeBase,
        /// Tick time base of the target domain.
        target: TimeBase,
    },
    /// A measured source→target mapping:
    ///
    /// ```text
    /// target_ticks = offset_ticks
    ///     + round_nearest_even( source_ticks
    ///         · ratio_num / ratio_den
    ///         · (1 + drift_ppm_num / (drift_ppm_den · 1_000_000)) )
    /// ```
    ///
    /// evaluated in one exact-rational step ([`ClockRateModel::map_ticks`])
    /// and valid only for `source_ticks ∈ [valid_from, valid_until)`.
    /// `drift_ppm` is the *mapping* correction — positive means target
    /// ticks accumulate faster per source tick; its sign is decided by
    /// the estimator that produced the model, not by either clock.
    Tracked {
        /// Target-tick offset at `source_ticks == 0` (may be negative —
        /// pre-anchor positions are representable).
        offset_ticks: i128,
        /// Ratio numerator (source→target nominal tick ratio).
        ratio_num: u64,
        /// Ratio denominator — nonzero (enforced by
        /// [`ClockRateModel::tracked`]).
        ratio_den: u64,
        /// Drift numerator in parts-per-million of the ratio.
        drift_ppm_num: i64,
        /// Drift denominator — nonzero (enforced by
        /// [`ClockRateModel::tracked`]).
        drift_ppm_den: u64,
        /// First valid source tick (inclusive).
        valid_from: u64,
        /// One past the last valid source tick (exclusive).
        valid_until: u64,
    },
}

/// The evidence class justifying a [`ClockRelation`].
///
/// Each variant implies a provenance ceiling
/// ([`ClockEvidence::provenance_ceiling`]): `SameDomain` is a carried
/// fact, `AnchorCorrespondence` inherits the weaker anchor
/// calibration, `BackendDeclaration` caps at `Derived` (declared, not
/// measured) and `Measurement` caps at `Estimated` (a fit is an
/// estimate, never a stored fact).
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockEvidence {
    /// Both streams report the same [`ClockDomainId`] — identity is a
    /// backend-carried fact.
    SameDomain {
        /// The shared domain.
        domain: ClockDomainId,
    },
    /// Both domains hold [`ClockAnchor`]s that reference a common
    /// engine frame — the correspondence was measured or declared by
    /// the calibrating side. `source` calibrates the source domain,
    /// `target` the target domain; the ceiling is the weaker of the
    /// two `calibration` provenances.
    AnchorCorrespondence {
        /// Anchor calibrating the source domain.
        source: ClockAnchor,
        /// Anchor calibrating the target domain.
        target: ClockAnchor,
    },
    /// The backend/container *declares* the cross-clock relation
    /// (e.g. "these two devices share a word clock") without
    /// measurement. Ceiling: `Derived`.
    BackendDeclaration,
    /// A measurement over observed timestamp pairs — `observations`
    /// pairs covering `span_ticks` source ticks. Ceiling:
    /// `Estimated`.
    Measurement {
        /// Number of observation pairs the fit consumed.
        observations: u64,
        /// Source-tick span the observations covered.
        span_ticks: u64,
    },
}

impl ClockRelation {
    /// The `Aligned`/`Incomparable` verdict for two domains — the
    /// cross-domain generalisation of the `same_clock_domain` rule
    /// (equal and non-`UNKNOWN` ⇒ aligned; `UNKNOWN` involved ⇒
    /// [`ClockIncomparableReason::UnknownDomain`]; distinct known
    /// domains ⇒ [`ClockIncomparableReason::NoEvidence`], since this
    /// constructor supplies no model).
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub const fn try_aligned(a: ClockDomainId, b: ClockDomainId) -> Self {
        // `ClockDomainId`'s `PartialEq` is not const — compare raw ids.
        let unknown =
            a.get() == ClockDomainId::UNKNOWN.get() || b.get() == ClockDomainId::UNKNOWN.get();
        if a.get() == b.get() && !unknown {
            Self::Aligned { domain: a }
        } else if unknown {
            Self::Incomparable {
                reason: ClockIncomparableReason::UnknownDomain,
            }
        } else {
            Self::Incomparable {
                reason: ClockIncomparableReason::NoEvidence,
            }
        }
    }

    /// An `Incomparable` relation — the honest "cannot relate" claim.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub const fn incomparable(reason: ClockIncomparableReason) -> Self {
        Self::Incomparable { reason }
    }

    /// An `Estimated` relation — validates the model/evidence pairing
    /// and *computes* the folded provenance (weaker of the model
    /// ceiling and the evidence ceiling); callers cannot inflate it.
    ///
    /// Fails with [`Error::InvalidValue`] when a [`ClockRateModel::Tracked`]
    /// model is paired with non-measurement evidence — a tracked
    /// (drift-claiming) model is only honest when backed by
    /// [`ClockEvidence::Measurement`] or
    /// [`ClockEvidence::AnchorCorrespondence`].
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    pub fn estimated(
        model: ClockRateModel,
        error_budget: u64,
        evidence: ClockEvidence,
    ) -> Result<Self> {
        if matches!(model, ClockRateModel::Tracked { .. })
            && !matches!(
                evidence,
                ClockEvidence::Measurement { .. } | ClockEvidence::AnchorCorrespondence { .. }
            )
        {
            return Err(Error::InvalidValue("clock_evidence"));
        }
        let provenance =
            weaker_provenance(model.provenance_ceiling(), evidence.provenance_ceiling());
        Ok(Self::Estimated {
            model,
            error_budget,
            evidence,
            provenance,
        })
    }
}

impl ClockRateModel {
    /// A declared-rate-ratio model — nominal rates only, no drift
    /// claim. Provenance ceiling: `Derived`.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub const fn declared_ratio(source: TimeBase, target: TimeBase) -> Self {
        Self::DeclaredRatio { source, target }
    }

    /// A measured `Tracked` model. Fails with
    /// [`Error::InvalidValue`] when `ratio_den` or `drift_ppm_den` is
    /// zero, or when `valid_from >= valid_until`.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    pub fn tracked(
        offset_ticks: i128,
        ratio_num: u64,
        ratio_den: u64,
        drift_ppm_num: i64,
        drift_ppm_den: u64,
        valid_from: u64,
        valid_until: u64,
    ) -> Result<Self> {
        if ratio_den == 0 {
            return Err(Error::InvalidValue("ratio_den"));
        }
        if drift_ppm_den == 0 {
            return Err(Error::InvalidValue("drift_ppm_den"));
        }
        if valid_from >= valid_until {
            return Err(Error::InvalidValue("valid_until"));
        }
        Ok(Self::Tracked {
            offset_ticks,
            ratio_num,
            ratio_den,
            drift_ppm_num,
            drift_ppm_den,
            valid_from,
            valid_until,
        })
    }

    /// The provenance ceiling this model imposes on a relation:
    /// `DeclaredRatio` caps at `Derived` (a declaration is structured
    /// fact, not a measurement); `Tracked` imposes no additional cap —
    /// its honesty comes from the required measurement evidence.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub const fn provenance_ceiling(&self) -> TimestampProvenance {
        match self {
            Self::DeclaredRatio { .. } => TimestampProvenance::Derived,
            Self::Tracked { .. } => TimestampProvenance::Carried,
        }
    }

    /// Whether `source_ticks` lies inside the model's validity window.
    /// `DeclaredRatio` is valid everywhere.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub const fn valid_at(&self, source_ticks: u64) -> bool {
        match self {
            Self::DeclaredRatio { .. } => true,
            Self::Tracked {
                valid_from,
                valid_until,
                ..
            } => source_ticks >= *valid_from && source_ticks < *valid_until,
        }
    }

    /// Maps `source_ticks` into target ticks under this model —
    /// `None` outside the validity window, on `i64` range overflow
    /// ([`DeclaredRatio`](Self::DeclaredRatio) only) or on `i128`
    /// intermediate overflow ([`Tracked`](Self::Tracked) only). Never
    /// panics, never wraps.
    ///
    /// `DeclaredRatio` converts the tick *durations* via
    /// [`MediaDuration::convert`] with a single `NearestEven` rounding.
    /// `Tracked` evaluates the documented rational formula with one
    /// `NearestEven` rounding and returns the signed `i128` result so
    /// pre-anchor (negative) positions stay representable.
    ///
    /// **RT contract:** RT-suitable — pure integer math,
    /// allocation-free.
    #[must_use]
    pub fn map_ticks(&self, source_ticks: u64) -> Option<i128> {
        match *self {
            Self::DeclaredRatio { source, target } => {
                let ticks = i64::try_from(source_ticks).ok()?;
                let duration = MediaDuration::new(ticks, source);
                Some(i128::from(
                    duration
                        .convert(target, Rounding::NearestEven)
                        .ok()?
                        .value(),
                ))
            }
            Self::Tracked {
                offset_ticks,
                ratio_num,
                ratio_den,
                drift_ppm_num,
                drift_ppm_den,
                valid_from,
                valid_until,
            } => {
                if source_ticks < valid_from || source_ticks >= valid_until {
                    return None;
                }
                // target = offset + src·num/den·(1 + ppm_num/(ppm_den·1e6))
                //       = offset + src·num·(1e6·ppm_den + ppm_num)
                //                     / (den·1e6·ppm_den)
                let src = i128::from(source_ticks);
                let drift_den = i128::from(drift_ppm_den).checked_mul(1_000_000)?;
                let drift_num = drift_den.checked_add(i128::from(drift_ppm_num))?;
                let num = src
                    .checked_mul(i128::from(ratio_num))?
                    .checked_mul(drift_num)?;
                let den = i128::from(ratio_den).checked_mul(drift_den)?;
                let mapped = div_round_nearest_even(num, den)?;
                offset_ticks.checked_add(mapped)
            }
        }
    }
}

/// `num / den` rounded to the nearest integer, ties to even — `den`
/// must be positive. `None` only on `i128` overflow of the final
/// `±1` step (the division itself cannot fail for positive `den`).
fn div_round_nearest_even(num: i128, den: i128) -> Option<i128> {
    debug_assert!(den > 0);
    let q = num / den;
    let r = num % den;
    // |2r| vs den decides rounding; r·2 can overflow i128 for huge den —
    // that case honestly reports `None` instead of wrapping.
    let twice = r.checked_mul(2)?;
    if twice > den {
        q.checked_add(1)
    } else if twice < -den {
        q.checked_sub(1)
    } else if twice == den || twice == -den {
        // Exactly halfway — round to even. For negative `num` the
        // truncation direction flips, so the even neighbour is `q-1`.
        if q % 2 == 0 {
            Some(q)
        } else {
            q.checked_add(num.signum())
        }
    } else {
        Some(q)
    }
}

impl ClockEvidence {
    /// The provenance ceiling this evidence class imposes — see the
    /// enum docs. `AnchorCorrespondence` folds the two anchor
    /// calibrations with [`weaker_provenance`].
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free.
    #[must_use]
    pub fn provenance_ceiling(&self) -> TimestampProvenance {
        match *self {
            Self::SameDomain { .. } => TimestampProvenance::Carried,
            Self::AnchorCorrespondence { source, target } => {
                weaker_provenance(source.calibration, target.calibration)
            }
            Self::BackendDeclaration => TimestampProvenance::Derived,
            Self::Measurement { .. } => TimestampProvenance::Estimated,
        }
    }
}

/// How much of a stream's clock-sync capability a backend reports.
///
/// `Unknown` is the honest default — a backend that cannot classify a
/// capability reports `Unknown`, never `Unsupported`-by-omission or a
/// fabricated `Supported`.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum CapabilityState {
    /// The capability is implemented and usable.
    Supported,
    /// The capability is definitively absent on this backend/device.
    Unsupported,
    /// The backend cannot determine the capability — the honest
    /// "unreported" state.
    #[default]
    Unknown,
}

/// A backend's reported clock-sync capability — the additive query
/// surface on `InputStream`/`OutputStream` (`ruviform-audio-core`).
///
/// Defaults are honest: `domain_identification` reflects whether the
/// stream's clock domain is reported (non-`UNKNOWN` ⇒ `Supported`),
/// everything else `Unknown` until a backend measures or declares it.
///
/// **RT contract:** RT-suitable — `Copy` value type; the trait query
/// that produces it is non-RT (may call into the backend).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ClockSyncCapability {
    /// Whether the stream's [`ClockDomainId`] identity is meaningful.
    pub domain_identification: CapabilityState,
    /// Whether per-callback/per-block timestamps are reported with
    /// usable provenance.
    pub timestamp_reporting: CapabilityState,
    /// Whether clock drift/discontinuity is observable on this stream.
    pub drift_observability: CapabilityState,
    /// Whether the backend can supply cross-clock evidence (shared
    /// word clock, measured correspondence, …).
    pub cross_clock_evidence: CapabilityState,
}

impl ClockSyncCapability {
    /// The fully-unreported capability — every field `Unknown`.
    ///
    /// **RT contract:** RT-suitable — `const`.
    pub const UNREPORTED: Self = Self {
        domain_identification: CapabilityState::Unknown,
        timestamp_reporting: CapabilityState::Unknown,
        drift_observability: CapabilityState::Unknown,
        cross_clock_evidence: CapabilityState::Unknown,
    };

    /// The honest default for a stream that reports `domain` via
    /// `clock_domain()`: identification is `Supported` iff the domain
    /// is not `UNKNOWN`; all measured capabilities stay `Unknown`.
    ///
    /// **RT contract:** RT-suitable — `const`.
    #[must_use]
    pub const fn unreported_for_domain(domain: ClockDomainId) -> Self {
        Self {
            domain_identification: if domain.get() == ClockDomainId::UNKNOWN.get() {
                CapabilityState::Unknown
            } else {
                CapabilityState::Supported
            },
            timestamp_reporting: CapabilityState::Unknown,
            drift_observability: CapabilityState::Unknown,
            cross_clock_evidence: CapabilityState::Unknown,
        }
    }
}

/// The resource envelope a consumer declares for clock sync.
///
/// Every field is a *declared tolerance*, not a measured value —
/// exceeding any of them turns a clean [`SyncVerdict::Satisfied`]
/// into the degrade/refuse path of [`evaluate_sync`].
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SyncResourceBudget {
    /// Maximum tolerated |drift| of a [`ClockRateModel::Tracked`]
    /// model, in parts per million.
    pub max_drift_ppm: u32,
    /// Maximum sync-path latency the consumer can absorb, in target
    /// ticks.
    pub max_latency_frames: u64,
    /// Maximum jitter-buffer depth the consumer reserved, in target
    /// ticks.
    pub max_buffer_frames: u64,
    /// Maximum claimed `error_budget` an `Estimated` relation may
    /// carry and still count as satisfying the request.
    pub max_error_frames: u64,
}

/// A way sync quality can degrade below the requested floor — each
/// kind must be explicitly consented to before degraded delivery is
/// allowed, and must be recorded into provenance/diagnostics.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DegradationKind {
    /// The [`ClockRelation`] is below the requested [`RelationFloor`]
    /// — includes `Estimated` under `AlignedOnly`, `error_budget`
    /// beyond the floor/budget bounds, and tracked drift beyond
    /// [`SyncResourceBudget::max_drift_ppm`].
    RelationDowngrade,
    /// Measured sync latency exceeds
    /// [`SyncResourceBudget::max_latency_frames`]. Produced by stream
    /// monitoring, not by [`evaluate_sync`] (which sees only the
    /// relation + request).
    LatencyBoundExceeded,
    /// Timestamp coverage has a gap — missing stamps, overload or
    /// discontinuity windows where no relation claim is valid.
    /// Produced by stream monitoring, not by [`evaluate_sync`].
    CoverageGap,
}

/// Explicit consent to continue below the requested floor.
///
/// `allowed` lists every [`DegradationKind`] the consumer accepts;
/// `max_error_frames` bounds the `error_budget` a degraded
/// `Estimated` relation may carry. An `Incomparable` relation has no
/// error bound — coverage of [`DegradationKind::RelationDowngrade`]
/// alone decides its degraded path.
///
/// **RT contract:** non-RT only — owns a `Vec`; construct and consult
/// on control/non-RT paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DegradationConsent {
    /// Degradation kinds the consumer explicitly accepts.
    pub allowed: Vec<DegradationKind>,
    /// Maximum `error_budget` tolerated on the degraded path.
    pub max_error_frames: u64,
}

impl DegradationConsent {
    /// Builds a consent.
    ///
    /// **RT contract:** non-RT only — allocates.
    #[must_use]
    pub fn new(allowed: Vec<DegradationKind>, max_error_frames: u64) -> Self {
        Self {
            allowed,
            max_error_frames,
        }
    }

    /// Whether `kind` is covered by this consent.
    ///
    /// **RT contract:** RT-suitable — allocation-free scan of a small
    /// fixed-purpose list; kept non-allocating so it *may* be called
    /// near RT boundaries, though the owning type is non-RT.
    #[must_use]
    pub fn allows(&self, kind: DegradationKind) -> bool {
        self.allowed.contains(&kind)
    }
}

/// The minimum relation quality a [`ClockSyncRequest`] accepts.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum RelationFloor {
    /// Only [`ClockRelation::Aligned`] satisfies without degradation.
    AlignedOnly,
    /// `Aligned`, or `Estimated` whose `error_budget` does not exceed
    /// `max_error_frames` (target ticks), satisfy without degradation.
    EstimatedWithin {
        /// Error budget ceiling for clean satisfaction.
        max_error_frames: u64,
    },
    /// Every relation is accepted — but only for *native-only*
    /// delivery: no alignment claim is made and the relation is not
    /// consulted. This is the explicit "no sync needed" floor.
    NativeOnly,
}

/// What a consumer does when the relation falls below its floor.
///
/// **RT contract:** RT-suitable — `Copy`-shaped value type; the
/// consent arm owns a `Vec` so the enum is `Clone`, not `Copy`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncDegradationPolicy {
    /// Any below-floor relation stops the sync attempt — the default
    /// honest behaviour.
    FailStop,
    /// Below-floor relations may continue degraded, but only for the
    /// [`DegradationKind`]s the consent lists, within its error
    /// ceiling. The resulting [`SyncVerdict::Degraded`] MUST be
    /// recorded into the derived stream's provenance.
    DegradeWithExplicitConsent(DegradationConsent),
}

/// A consumer's clock-sync request — the "受理形" the device boundary
/// reports capability against and [`evaluate_sync`] decides on.
///
/// **RT contract:** non-RT only — owns the consent `Vec` via
/// [`SyncDegradationPolicy`]; evaluate on control/non-RT paths.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockSyncRequest {
    /// Minimum acceptable relation quality.
    pub required_relation: RelationFloor,
    /// Declared resource envelope.
    pub budget: SyncResourceBudget,
    /// Below-floor policy — fail-stop unless explicit consent exists.
    pub on_degrade: SyncDegradationPolicy,
}

/// Why [`evaluate_sync`] refused a sync attempt.
///
/// **RT contract:** non-RT only — `needed` owns a `Vec`.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SyncRefusal {
    /// The request's policy is [`SyncDegradationPolicy::FailStop`] —
    /// below-floor relations stop unconditionally.
    FailStop,
    /// [`SyncDegradationPolicy::DegradeWithExplicitConsent`] was
    /// declared but the consent does not cover every needed
    /// degradation — `needed` lists them all (a kind absent from
    /// `consent.allowed`, or an `error_budget` beyond
    /// `consent.max_error_frames`).
    ConsentInsufficient {
        /// Every degradation the relation requires.
        needed: Vec<DegradationKind>,
    },
}

/// The verdict of [`evaluate_sync`].
///
/// **RT contract:** non-RT only — `Degraded`/`Refused` own `Vec`s.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SyncVerdict {
    /// The relation meets the floor within budget — proceed at the
    /// relation's stated quality.
    Satisfied,
    /// Below-floor, but explicit consent covers every needed
    /// degradation — proceed at reduced quality. `degradations` MUST
    /// be recorded into the derived stream's provenance/diagnostics;
    /// degraded delivery is never silent.
    Degraded {
        /// Every degradation applied — non-empty by construction.
        degradations: Vec<DegradationKind>,
    },
    /// Stop — typed reason.
    Refused(SyncRefusal),
}

/// Evaluates `relation` against `request` — the single authority for
/// the fail-stop/consent decision (design D5/D6).
///
/// Rules:
///
/// - [`RelationFloor::NativeOnly`] short-circuits: every relation is
///   `Satisfied` for native-only delivery (the relation is not
///   consulted for alignment).
/// - [`ClockRelation::Aligned`] is always `Satisfied` — a shared
///   clock has no sync error to budget.
/// - `Estimated` is clean only when it meets the floor
///   (`EstimatedWithin` bound) AND its `error_budget` does not exceed
///   [`SyncResourceBudget::max_error_frames`] AND — for `Tracked`
///   models — |drift| does not exceed
///   [`SyncResourceBudget::max_drift_ppm`]. Any violation adds
///   [`DegradationKind::RelationDowngrade`] to the needed set.
/// - `Incomparable` always needs [`DegradationKind::RelationDowngrade`]
///   under a non-`NativeOnly` floor.
/// - Needed degradations resolve to `Degraded` only under
///   [`SyncDegradationPolicy::DegradeWithExplicitConsent`] with full
///   coverage — every needed kind in `consent.allowed` and, for
///   `Estimated`, `error_budget <= consent.max_error_frames`.
///   Otherwise `Refused`.
///
/// `LatencyBoundExceeded`/`CoverageGap` are *not* produced here —
/// they come from stream monitoring which [`evaluate_sync`] cannot
/// see.
///
/// **RT contract:** non-RT only — allocates the degradation list.
#[must_use]
pub fn evaluate_sync(relation: &ClockRelation, request: &ClockSyncRequest) -> SyncVerdict {
    if matches!(request.required_relation, RelationFloor::NativeOnly) {
        return SyncVerdict::Satisfied;
    }
    if matches!(relation, ClockRelation::Aligned { .. }) {
        return SyncVerdict::Satisfied;
    }

    let mut needs_downgrade = false;
    let error_budget = match *relation {
        ClockRelation::Estimated {
            model,
            error_budget,
            ..
        } => {
            let floor_ok = match request.required_relation {
                RelationFloor::EstimatedWithin { max_error_frames } => {
                    error_budget <= max_error_frames
                }
                _ => false,
            };
            if !floor_ok || error_budget > request.budget.max_error_frames {
                needs_downgrade = true;
            }
            if let ClockRateModel::Tracked {
                drift_ppm_num,
                drift_ppm_den,
                ..
            } = model
            {
                // |ppm_num|/ppm_den > max_drift_ppm  ⇔  |num| > max·den
                if u128::from(drift_ppm_num.unsigned_abs())
                    > u128::from(request.budget.max_drift_ppm) * u128::from(drift_ppm_den)
                {
                    needs_downgrade = true;
                }
            }
            Some(error_budget)
        }
        ClockRelation::Incomparable { .. } => {
            needs_downgrade = true;
            None
        }
        ClockRelation::Aligned { .. } => return SyncVerdict::Satisfied,
    };

    if !needs_downgrade {
        return SyncVerdict::Satisfied;
    }
    let needed = vec![DegradationKind::RelationDowngrade];
    match &request.on_degrade {
        SyncDegradationPolicy::FailStop => SyncVerdict::Refused(SyncRefusal::FailStop),
        SyncDegradationPolicy::DegradeWithExplicitConsent(consent) => {
            let kinds_covered = needed.iter().all(|kind| consent.allows(*kind));
            let error_covered = error_budget.is_none_or(|b| b <= consent.max_error_frames);
            if kinds_covered && error_covered {
                SyncVerdict::Degraded {
                    degradations: needed,
                }
            } else {
                SyncVerdict::Refused(SyncRefusal::ConsentInsufficient { needed })
            }
        }
    }
}

/// What kind of discontinuity a [`ClockGap`] records.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClockGapKind {
    /// Timestamp/frame-position reporting stopped — callback
    /// starvation or dropped blocks.
    MissingTimestamps,
    /// The backend reported a clock discontinuity
    /// (`DeviceError::ClockDiscontinuity` class).
    ClockDiscontinuity,
    /// The device clock reset its epoch (restart, re-open).
    EpochReset,
    /// Callback overload — frames delivered late or dropped under
    /// load.
    Overload,
}

/// One observed gap in a stream's clock/timestamp coverage.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct ClockGap {
    /// Source-domain tick position where coverage last held before
    /// the gap — `u64::MAX` when the position is unknown (never
    /// fabricated).
    pub at_source_ticks: u64,
    /// Gap length in source ticks — `u64::MAX` when unbounded/unknown.
    pub ticks: u64,
    /// What was observed.
    pub kind: ClockGapKind,
}

/// Coarse confidence band for a [`ClockSyncStatus`] — derived from
/// the relation's evidence class, never a fabricated probability.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SyncConfidence {
    /// Same-domain identity or carried-calibration correspondence.
    Established,
    /// Measurement/anchor-backed estimate bounded by its
    /// `error_budget`.
    Bounded,
    /// Backend declaration only — unmeasured.
    Declared,
    /// No usable relation.
    Unavailable,
}

/// Non-RT snapshot of one stream pair's clock-sync state — the query
/// surface for epoch / gap / confidence / latency.
///
/// Produced by the consumer/engine's non-RT relation monitor; never
/// constructed or read on RT paths (`gaps` owns a `Vec`).
///
/// **RT contract:** non-RT only.
#[derive(Clone, Debug, PartialEq)]
pub struct ClockSyncStatus {
    /// The relation currently held between the two domains.
    pub relation: ClockRelation,
    /// The clock epoch the relation is valid in — `None` when the
    /// backend exposes no epoch identity (never fabricated).
    pub epoch: Option<ClockEpochId>,
    /// Coverage gaps observed since the relation was minted — each
    /// one invalidates forward use of the relation until re-measured
    /// (`MeasurementExpired` semantics).
    pub gaps: Vec<ClockGap>,
    /// Sync-path latency estimate in target ticks — `None` when
    /// unmeasured/undeclared (never `Some(0)` by default).
    pub latency_frames: Option<u64>,
    /// Provenance of the whole snapshot — the weakest evidence
    /// involved.
    pub provenance: TimestampProvenance,
}

impl ClockSyncStatus {
    /// The coarse confidence band — a projection of `relation`, not
    /// an independent measurement.
    ///
    /// **RT contract:** RT-suitable — pure, allocation-free (the
    /// owning type is non-RT).
    #[must_use]
    pub fn confidence(&self) -> SyncConfidence {
        match self.relation {
            ClockRelation::Incomparable { .. } => SyncConfidence::Unavailable,
            ClockRelation::Aligned { .. } => SyncConfidence::Established,
            ClockRelation::Estimated { evidence, .. } => match evidence {
                ClockEvidence::BackendDeclaration => SyncConfidence::Declared,
                _ => SyncConfidence::Bounded,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(id: u64) -> ClockDomainId {
        ClockDomainId::new(id)
    }

    fn tb(rate: u32) -> TimeBase {
        TimeBase::sample_rate(rate).unwrap()
    }

    #[test]
    fn try_aligned_follows_same_domain_rule() {
        assert_eq!(
            ClockRelation::try_aligned(domain(7), domain(7)),
            ClockRelation::Aligned { domain: domain(7) }
        );
        assert_eq!(
            ClockRelation::try_aligned(ClockDomainId::UNKNOWN, ClockDomainId::UNKNOWN),
            ClockRelation::Incomparable {
                reason: ClockIncomparableReason::UnknownDomain
            }
        );
        assert_eq!(
            ClockRelation::try_aligned(domain(1), ClockDomainId::UNKNOWN),
            ClockRelation::Incomparable {
                reason: ClockIncomparableReason::UnknownDomain
            }
        );
        assert_eq!(
            ClockRelation::try_aligned(domain(1), domain(2)),
            ClockRelation::Incomparable {
                reason: ClockIncomparableReason::NoEvidence
            }
        );
    }

    #[test]
    fn estimated_folds_provenance_and_enforces_evidence() {
        // DeclaredRatio + BackendDeclaration → capped at Derived.
        let rel = ClockRelation::estimated(
            ClockRateModel::declared_ratio(tb(48_000), tb(44_100)),
            4,
            ClockEvidence::BackendDeclaration,
        )
        .unwrap();
        assert_eq!(
            rel,
            ClockRelation::Estimated {
                model: ClockRateModel::DeclaredRatio {
                    source: tb(48_000),
                    target: tb(44_100),
                },
                error_budget: 4,
                evidence: ClockEvidence::BackendDeclaration,
                provenance: TimestampProvenance::Derived,
            }
        );

        // Tracked + Measurement → capped at Estimated (fit is an estimate).
        let model = ClockRateModel::tracked(100, 147, 160, 0, 1, 0, 1_000).unwrap();
        let rel = ClockRelation::estimated(
            model,
            8,
            ClockEvidence::Measurement {
                observations: 64,
                span_ticks: 1_000,
            },
        )
        .unwrap();
        assert_eq!(rel.provenance(), TimestampProvenance::Estimated);

        // Tracked + BackendDeclaration → rejected: a drift claim needs
        // measurement evidence.
        assert!(matches!(
            ClockRelation::estimated(model, 8, ClockEvidence::BackendDeclaration),
            Err(Error::InvalidValue("clock_evidence"))
        ));
    }

    impl ClockRelation {
        fn provenance(&self) -> TimestampProvenance {
            match *self {
                Self::Estimated { provenance, .. } => provenance,
                _ => TimestampProvenance::Carried,
            }
        }
    }

    #[test]
    fn tracked_model_validates_and_maps() {
        assert!(matches!(
            ClockRateModel::tracked(0, 1, 0, 0, 1, 0, 10),
            Err(Error::InvalidValue("ratio_den"))
        ));
        assert!(matches!(
            ClockRateModel::tracked(0, 1, 1, 0, 0, 0, 10),
            Err(Error::InvalidValue("drift_ppm_den"))
        ));
        assert!(matches!(
            ClockRateModel::tracked(0, 1, 1, 0, 1, 5, 5),
            Err(Error::InvalidValue("valid_until"))
        ));

        // Identity-ish model: ratio 1/1, zero drift, offset 7.
        let model = ClockRateModel::tracked(7, 1, 1, 0, 1, 0, 100).unwrap();
        assert_eq!(model.map_ticks(0), Some(7));
        assert_eq!(model.map_ticks(10), Some(17));
        assert_eq!(model.map_ticks(100), None, "outside validity window");

        // Ratio 2/1: src 10 → 20 + offset.
        let model = ClockRateModel::tracked(3, 2, 1, 0, 1, 0, 100).unwrap();
        assert_eq!(model.map_ticks(10), Some(23));

        // Drift +1_000_000 ppm (×2): src 10 → 10·1·2 = 20.
        let model = ClockRateModel::tracked(0, 1, 1, 1_000_000, 1, 0, 100).unwrap();
        assert_eq!(model.map_ticks(10), Some(20));

        // Half-way rounding (ties to even): ratio 1/2.
        let model = ClockRateModel::tracked(0, 1, 2, 0, 1, 0, 100).unwrap();
        assert_eq!(model.map_ticks(1), Some(0)); // 0.5 → 0 (even)
        assert_eq!(model.map_ticks(3), Some(2)); // 1.5 → 2 (even)
        assert_eq!(model.map_ticks(5), Some(2)); // 2.5 → 2 (even)
        assert_eq!(model.map_ticks(7), Some(4)); // 3.5 → 4 (even)
    }

    #[test]
    fn declared_ratio_maps_tick_durations() {
        // 48k ticks → 44.1k ticks: n·48000/44100 = n·160/147.
        let model = ClockRateModel::declared_ratio(tb(48_000), tb(44_100));
        // 147 source ticks = 3 target ticks exactly (147·160/147 = 160? no:
        // duration = 147/48000 s = 147·44100/48000 target ticks = 135.0375…)
        // Use exact case: 147/48000 s → target ticks = 147·44100/48000 = 135.0375
        // Pick source = 480 → 480·44100/48000 = 441 exactly.
        assert_eq!(model.map_ticks(480), Some(441));
    }

    #[test]
    fn capability_defaults_are_honest() {
        assert_eq!(
            ClockSyncCapability::UNREPORTED.domain_identification,
            CapabilityState::Unknown
        );
        let known = ClockSyncCapability::unreported_for_domain(domain(9));
        assert_eq!(known.domain_identification, CapabilityState::Supported);
        assert_eq!(known.timestamp_reporting, CapabilityState::Unknown);
        assert_eq!(known.drift_observability, CapabilityState::Unknown);
        assert_eq!(known.cross_clock_evidence, CapabilityState::Unknown);
        let unknown = ClockSyncCapability::unreported_for_domain(ClockDomainId::UNKNOWN);
        assert_eq!(unknown.domain_identification, CapabilityState::Unknown);
    }

    fn request(
        floor: RelationFloor,
        budget: SyncResourceBudget,
        policy: SyncDegradationPolicy,
    ) -> ClockSyncRequest {
        ClockSyncRequest {
            required_relation: floor,
            budget,
            on_degrade: policy,
        }
    }

    fn budget() -> SyncResourceBudget {
        SyncResourceBudget {
            max_drift_ppm: 100,
            max_latency_frames: 256,
            max_buffer_frames: 1_024,
            max_error_frames: 8,
        }
    }

    #[test]
    fn evaluate_sync_native_only_and_aligned_short_circuit() {
        let native = request(
            RelationFloor::NativeOnly,
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        // Even Incomparable is accepted for native-only delivery.
        assert_eq!(
            evaluate_sync(
                &ClockRelation::incomparable(ClockIncomparableReason::NoEvidence),
                &native
            ),
            SyncVerdict::Satisfied
        );

        let aligned_only = request(
            RelationFloor::AlignedOnly,
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(
            evaluate_sync(&ClockRelation::Aligned { domain: domain(1) }, &aligned_only),
            SyncVerdict::Satisfied
        );
    }

    #[test]
    fn evaluate_sync_estimated_matrix() {
        let model = ClockRateModel::tracked(0, 1, 1, 0, 1, 0, 1_000).unwrap();
        let estimated = ClockRelation::estimated(
            model,
            4,
            ClockEvidence::Measurement {
                observations: 32,
                span_ticks: 500,
            },
        )
        .unwrap();

        // AlignedOnly + FailStop → refused.
        let fail_stop = request(
            RelationFloor::AlignedOnly,
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(
            evaluate_sync(&estimated, &fail_stop),
            SyncVerdict::Refused(SyncRefusal::FailStop)
        );

        // AlignedOnly + consent covering RelationDowngrade, error 4 ≤ 64 → degraded.
        let consent = request(
            RelationFloor::AlignedOnly,
            budget(),
            SyncDegradationPolicy::DegradeWithExplicitConsent(DegradationConsent::new(
                vec![DegradationKind::RelationDowngrade],
                64,
            )),
        );
        assert_eq!(
            evaluate_sync(&estimated, &consent),
            SyncVerdict::Degraded {
                degradations: vec![DegradationKind::RelationDowngrade]
            }
        );

        // Same but consent.max_error_frames = 2 < error_budget 4 → insufficient.
        let tight = request(
            RelationFloor::AlignedOnly,
            budget(),
            SyncDegradationPolicy::DegradeWithExplicitConsent(DegradationConsent::new(
                vec![DegradationKind::RelationDowngrade],
                2,
            )),
        );
        assert_eq!(
            evaluate_sync(&estimated, &tight),
            SyncVerdict::Refused(SyncRefusal::ConsentInsufficient {
                needed: vec![DegradationKind::RelationDowngrade]
            })
        );

        // EstimatedWithin{max:4} + error_budget 4 → clean satisfied.
        let within = request(
            RelationFloor::EstimatedWithin {
                max_error_frames: 4,
            },
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(evaluate_sync(&estimated, &within), SyncVerdict::Satisfied);

        // EstimatedWithin{max:3} → floor missed → degrade path.
        let narrow = request(
            RelationFloor::EstimatedWithin {
                max_error_frames: 3,
            },
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(
            evaluate_sync(&estimated, &narrow),
            SyncVerdict::Refused(SyncRefusal::FailStop)
        );
    }

    #[test]
    fn evaluate_sync_budget_and_drift_exceed() {
        // error_budget 16 > budget.max_error_frames 8 but floor met
        // (EstimatedWithin max 32) → degrade needed.
        let model = ClockRateModel::tracked(0, 1, 1, 0, 1, 0, 1_000).unwrap();
        let estimated = ClockRelation::estimated(
            model,
            16,
            ClockEvidence::Measurement {
                observations: 32,
                span_ticks: 500,
            },
        )
        .unwrap();
        let req = request(
            RelationFloor::EstimatedWithin {
                max_error_frames: 32,
            },
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(
            evaluate_sync(&estimated, &req),
            SyncVerdict::Refused(SyncRefusal::FailStop)
        );

        // Tracked drift +500ppm > max_drift_ppm 100 → degrade needed even
        // when floor and error budget pass.
        let drifting = ClockRateModel::tracked(0, 1, 1, 500, 1, 0, 1_000).unwrap();
        let estimated = ClockRelation::estimated(
            drifting,
            4,
            ClockEvidence::Measurement {
                observations: 32,
                span_ticks: 500,
            },
        )
        .unwrap();
        let req = request(
            RelationFloor::EstimatedWithin {
                max_error_frames: 8,
            },
            budget(),
            SyncDegradationPolicy::FailStop,
        );
        assert_eq!(
            evaluate_sync(&estimated, &req),
            SyncVerdict::Refused(SyncRefusal::FailStop)
        );
    }

    #[test]
    fn evaluate_sync_incomparable_needs_consent() {
        let incomp = ClockRelation::incomparable(ClockIncomparableReason::TimestampUnavailable);
        let req = request(
            RelationFloor::EstimatedWithin {
                max_error_frames: 8,
            },
            budget(),
            SyncDegradationPolicy::DegradeWithExplicitConsent(DegradationConsent::new(
                vec![DegradationKind::RelationDowngrade],
                0,
            )),
        );
        // Incomparable has no error bound — kind coverage alone decides.
        assert_eq!(
            evaluate_sync(&incomp, &req),
            SyncVerdict::Degraded {
                degradations: vec![DegradationKind::RelationDowngrade]
            }
        );
    }

    #[test]
    fn status_confidence_projection() {
        let status = ClockSyncStatus {
            relation: ClockRelation::incomparable(ClockIncomparableReason::NoEvidence),
            epoch: None,
            gaps: vec![],
            latency_frames: None,
            provenance: TimestampProvenance::Estimated,
        };
        assert_eq!(status.confidence(), SyncConfidence::Unavailable);

        let status = ClockSyncStatus {
            relation: ClockRelation::Aligned { domain: domain(1) },
            epoch: Some(ClockEpochId::new(3)),
            gaps: vec![],
            latency_frames: Some(64),
            provenance: TimestampProvenance::Carried,
        };
        assert_eq!(status.confidence(), SyncConfidence::Established);
    }
}
