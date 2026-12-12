//! Clock-estimation `PoC` candidates (Issue #315, RF-CLK-F01).
//!
//! Reference (non-RT) implementations of the estimator family the
//! design doc leaves to the consumer/engine: endpoint ratio, batch
//! least squares, windowed least squares, an online weighted least
//! squares with optional forgetting, and an alpha-beta (g-h)
//! servo — the streaming PLL analog. [`fit_samples`] measures one
//! domain's [`InputStamp`] series against the shared reference grid
//! and reports slope / intercept / drift / residuals in `f64`;
//! [`relation_from_fit`] converts a fit into the production
//! [`ClockRateModel::Tracked`] + [`ClockRelation::Estimated`] contract
//! types, quantizing the `f64` estimate into exact rationals and
//! deriving an honest `error_budget` from the *rational* model's own
//! residuals — never from the `f64` fit's self-report.
//!
//! These are PoC/reference implementations for the Issue #315
//! comparison — not a production drift estimator. `f64` is used for
//! *measurement* math only (same allowance as
//! `TimingObservation::drift_ppm`); the emitted contract types stay
//! exact-rational.
//!
//! **RT contract:** non-RT only — allocates; `f64` math.

use ruviform_media_core::{
    ClockDomainId, ClockEvidence, ClockRateModel, ClockRelation, InputStamp, TimeBase,
};

use crate::clock_sync::ClockSample;

/// Estimation algorithm candidates compared by the `PoC`.
///
/// **RT contract:** RT-suitable — `Copy` value type (the `f64`
/// parameters are measurement knobs, not stored time).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EstimatorKind {
    /// First/last observation pair only — cheapest, most
    /// jitter/end-point sensitive.
    Endpoint,
    /// Ordinary least squares over all pairs — the batch reference.
    LeastSquares,
    /// Least squares over the trailing `window` pairs — the
    /// block-adaptive middle ground (re-fits a fixed horizon).
    Windowed {
        /// Trailing window size in observation pairs.
        window: usize,
    },
    /// Alpha-beta (g-h) filter — the streaming PLL/servo analog:
    /// position tracks the stamp series, rate adapts from the
    /// residual. `alpha` = position gain, `beta` = rate gain
    /// (per-unit-dt scaled inside the filter).
    AlphaBeta {
        /// Position correction gain `α ∈ [0,1]`.
        alpha: f64,
        /// Rate correction gain `β`.
        beta: f64,
    },
    /// Online least squares over all pairs — the O(1)-state
    /// streaming form of [`EstimatorKind::LeastSquares`] computed by
    /// [`OnlineLeastSquares`]. `lambda = 1.0` reproduces the batch
    /// fit up to `f64` summation order; `0.0 < lambda < 1.0` decays
    /// older pairs' weights per push — an effective memory of
    /// roughly `1 / (1 - lambda)` pairs, the bounded-memory jitter
    /// candidate the uniform-window sweep could not prove. Later
    /// pairs weigh more; `used_range` still spans the whole input.
    Online {
        /// Per-push weight decay in `(0.0, 1.0]` — `1.0` is
        /// cumulative (batch-equivalent); below it forgetting bounds
        /// the effective memory. Non-finite or out-of-range values
        /// yield no fit.
        lambda: f64,
    },
}

/// The measured fit of one domain's stamp series against the
/// reference grid.
///
/// `slope` is device-seconds per reference-second — `1 + drift_ppm/1e6`
/// for a clean clock; `intercept_seconds` is the device-clock reading
/// at reference `t = 0`. Residuals are reported in *reference frames*
/// — the consumer-visible error after mapping ticks → engine frames.
///
/// **RT contract:** non-RT only — produced by the allocating fit path.
#[derive(Clone, Debug, PartialEq)]
pub struct DomainFit {
    /// Observation pairs the residual metrics were evaluated over.
    pub pairs: usize,
    /// Sample-index range `[first, last]` of `samples` the fit used —
    /// the validity window [`relation_from_fit`] may honestly claim.
    pub used_range: (usize, usize),
    /// Fitted slope (device-seconds per reference-second).
    pub slope: f64,
    /// Fitted intercept (device-seconds at reference `t = 0`).
    pub intercept_seconds: f64,
    /// `(slope - 1) · 1e6` — estimated device-clock drift vs the
    /// reference, in ppm.
    pub drift_ppm_est: f64,
    /// Max |mapped − actual| over the fitted window, in reference
    /// frames — the in-sample worst case.
    pub max_residual_frames: f64,
    /// RMSE of the same residuals, in reference frames.
    pub rmse_frames: f64,
}

/// Converts `samples` into `(reference_seconds, device_seconds)`
/// pairs, enforcing stamp/domain/base coherence — `None` on any
/// mismatch (a wrong-base stamp is a contract violation, never
/// silently reinterpreted).
fn observation_pairs(
    samples: &[ClockSample],
    sample_rate: u32,
    domain: ClockDomainId,
    reference_rate: u32,
) -> Option<Vec<(f64, f64)>> {
    let expected_base = TimeBase::sample_rate(sample_rate).ok()?;
    let mut pairs = Vec::with_capacity(samples.len());
    for sample in samples {
        let stamp: &InputStamp = &sample.stamp;
        if stamp.domain != domain || stamp.base != expected_base {
            return None;
        }
        #[allow(clippy::cast_precision_loss)]
        let t = sample.engine_frame as f64 / f64::from(reference_rate);
        #[allow(clippy::cast_precision_loss)]
        let x = stamp.ticks as f64 / f64::from(sample_rate);
        pairs.push((t, x));
    }
    Some(pairs)
}

/// Ordinary least squares `x = intercept + slope·t` over `pairs`.
///
/// The regression is mean-centered (`u = t − t̄`, `v = x − x̄`) so the
/// slope is computed from *deviations*, not raw `t²`/`tx` sums — raw
/// sums lose the slope entirely to `f64` cancellation once `t` is
/// large relative to the window span (a 64-pair window at `t ≈ 5 s`
/// has `Σt² ≈ 1500` against a true `n²·var(t) ≈ 1.4`). Centering is
/// what makes [`EstimatorKind::Windowed`] usable at all.
#[allow(clippy::cast_precision_loss)] // pair counts are small; f64 is the PoC measurement type
fn least_squares(pairs: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = pairs.len() as f64;
    let mean_t = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_x = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let (mut suu, mut suv) = (0.0_f64, 0.0_f64);
    for &(t, x) in pairs {
        let u = t - mean_t;
        let v = x - mean_x;
        suu += u * u;
        suv += u * v;
    }
    if !suu.is_finite() || suu <= f64::EPSILON {
        return None;
    }
    let slope = suv / suu;
    // x = mean_x + slope·(t − mean_t)  ⇒  intercept at t = 0.
    let intercept = mean_x - slope * mean_t;
    if !slope.is_finite() || !intercept.is_finite() || slope <= 0.0 {
        return None;
    }
    Some((slope, intercept))
}

/// Alpha-beta (g-h) servo over `pairs` — streaming PLL analog.
/// Returns `(slope, intercept)` of the final model
/// `x = intercept + slope·t`.
fn alpha_beta(pairs: &[(f64, f64)], alpha: f64, beta: f64) -> Option<(f64, f64)> {
    if pairs.len() < 2 || !(0.0..=1.0).contains(&alpha) || beta < 0.0 {
        return None;
    }
    let (t0, x0) = pairs[0];
    let (t1, x1) = pairs[1];
    let dt0 = t1 - t0;
    if dt0 <= 0.0 {
        return None;
    }
    // State: `pos` = device-seconds estimate at `t_last`, `vel` =
    // device-seconds per reference-second.
    let mut pos = x0;
    let mut vel = (x1 - x0) / dt0;
    let mut t_last = t0;
    for &(t, x) in &pairs[1..] {
        let dt = t - t_last;
        if dt <= 0.0 {
            return None;
        }
        let predicted = pos + vel * dt;
        let residual = x - predicted;
        pos = predicted + alpha * residual;
        vel += beta * residual / dt;
        t_last = t;
    }
    if !vel.is_finite() || vel <= 0.0 {
        return None;
    }
    let intercept = pos - vel * t_last;
    if !intercept.is_finite() {
        return None;
    }
    Some((vel, intercept))
}

/// Online least-squares accumulator — the O(1)-state streaming form
/// of [`EstimatorKind::LeastSquares`], with optional exponential
/// forgetting.
///
/// Maintains weighted sufficient statistics (total weight, weighted
/// means, weighted `t`/`x` covariance terms) through West-style
/// recursions: on each [`Self::push`] every accumulated weight is
/// multiplied by `lambda` and the new pair enters at weight `1`, so
/// a pair's weight decays as `lambda^(age)`. `lambda = 1.0` weights
/// every pair equally and reproduces the batch LSQ slope/intercept
/// up to `f64` summation order; `0.0 < lambda < 1.0` gives an
/// effective memory of roughly `1 / (1 - lambda)` pairs — the
/// bounded-memory counterpart to [`EstimatorKind::Windowed`]'s
/// uniform trailing window, and the "effective averaging" candidate
/// the ADR's jitter-tolerance question names.
///
/// Pairs are `(reference_seconds, device_seconds)` — the same axes
/// [`fit_samples`] derives from [`ClockSample`]s; conversion and
/// domain/base validation stay the caller's job. With `lambda < 1.0`
/// later pushes weigh more, so push order is the recency order;
/// `lambda = 1.0` is order-independent.
///
/// **RT contract:** non-RT only — `f64` accumulation state; a cheap
/// measurement path, not a per-callback primitive.
#[derive(Clone, Debug)]
pub struct OnlineLeastSquares {
    /// Per-push weight decay; `1.0` = cumulative (no forgetting).
    lambda: f64,
    /// Total accumulated weight `W = Σ w_k` — `n` at `lambda = 1`,
    /// steady-state `1 / (1 - lambda)` below it.
    weight: f64,
    /// Weighted mean of `t` over pushed pairs.
    mean_t: f64,
    /// Weighted mean of `x` over pushed pairs.
    mean_x: f64,
    /// `Σ w_k·(t_k − mean_t)²` — weighted time variance · `W`.
    m_tt: f64,
    /// `Σ w_k·(t_k − mean_t)·(x_k − mean_x)`.
    m_tx: f64,
    /// Pairs pushed, poisoned ones included.
    len: usize,
    /// Set when a non-finite pair was pushed — [`Self::finish`] then
    /// reports `None` rather than a fit over silently dropped data.
    poisoned: bool,
}

impl OnlineLeastSquares {
    /// Creates a cumulative accumulator (`lambda = 1.0`) — every
    /// pushed pair weighs equally; [`Self::finish`] then equals the
    /// batch [`EstimatorKind::LeastSquares`] result on the same
    /// pairs.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lambda: 1.0,
            weight: 0.0,
            mean_t: 0.0,
            mean_x: 0.0,
            m_tt: 0.0,
            m_tx: 0.0,
            len: 0,
            poisoned: false,
        }
    }

    /// Creates an accumulator with per-push weight decay `lambda`.
    /// `lambda` must be finite and in `(0.0, 1.0]` — `1.0` is the
    /// cumulative case ([`Self::new`]); below it the effective
    /// memory is roughly `1 / (1 - lambda)` pairs. Returns `None`
    /// for out-of-range or non-finite `lambda` — an invalid decay
    /// is reported, never clamped.
    #[must_use]
    pub fn with_forgetting(lambda: f64) -> Option<Self> {
        if !(lambda > 0.0 && lambda <= 1.0) {
            return None;
        }
        Some(Self {
            lambda,
            ..Self::new()
        })
    }

    /// Folds one `(reference_seconds, device_seconds)` pair into the
    /// accumulator. Non-finite input poisons the state —
    /// [`Self::finish`] then returns `None`. Pairs may arrive in any
    /// order; with `lambda < 1.0` later pushes weigh more.
    pub fn push(&mut self, t: f64, x: f64) {
        self.len += 1;
        if self.poisoned {
            return;
        }
        if !t.is_finite() || !x.is_finite() {
            self.poisoned = true;
            return;
        }
        // Decay all weights by lambda, add the pair at weight 1, then
        // update the means before the covariance terms so each uses
        // the NEW means — the weighted West recursions whose
        // lambda = 1 fixed point is `least_squares`'s `suv / suu`.
        let w = self.lambda * self.weight + 1.0;
        let dt = t - self.mean_t;
        let dx = x - self.mean_x;
        self.mean_t += dt / w;
        self.mean_x += dx / w;
        self.m_tt = self.lambda * self.m_tt + dt * (t - self.mean_t);
        self.m_tx = self.lambda * self.m_tx + dt * (x - self.mean_x);
        self.weight = w;
    }

    /// The current `(slope, intercept)` of `x = intercept + slope·t`
    /// — `slope` is device-seconds per reference-second, the same
    /// convention as [`DomainFit::slope`]. Returns `None` while fewer
    /// than two pairs were pushed, when the pushed `t` values carry
    /// no variance, when a non-finite pair poisoned the state, or
    /// when the result is non-finite / non-positive — an
    /// unmeasurable fit is reported, never fabricated.
    #[must_use]
    pub fn finish(&self) -> Option<(f64, f64)> {
        if self.poisoned || self.len < 2 || self.m_tt <= f64::EPSILON {
            return None;
        }
        let slope = self.m_tx / self.m_tt;
        let intercept = self.mean_x - slope * self.mean_t;
        if !slope.is_finite() || !intercept.is_finite() || slope <= 0.0 {
            return None;
        }
        Some((slope, intercept))
    }

    /// Number of pairs pushed so far (poisoned pushes included).
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no pairs have been pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Discards all accumulated state — the per-interval reset a
    /// gap-driven pipeline issues when a stamp series is cut (see
    /// [`crate::clock_intervals::detect_gaps`]). `lambda` is kept.
    pub fn reset(&mut self) {
        *self = Self {
            lambda: self.lambda,
            ..Self::new()
        };
    }
}

impl Default for OnlineLeastSquares {
    fn default() -> Self {
        Self::new()
    }
}

/// Fits `samples` (one domain's stamp series, reference-frame
/// ordered) against the reference grid at `reference_rate`.
///
/// `sample_rate`/`domain` must match the stamps' `base`/`domain` —
/// a mismatch returns `None` rather than reinterpreting ticks.
/// Fewer than two usable pairs, a degenerate (zero-variance time)
/// window, a non-positive fitted slope or non-finite results all
/// return `None` — an unmeasurable fit is reported, never fabricated.
///
/// **RT contract:** non-RT only — allocates pairs and iterates.
#[must_use]
pub fn fit_samples(
    samples: &[ClockSample],
    sample_rate: u32,
    domain: ClockDomainId,
    reference_rate: u32,
    kind: EstimatorKind,
) -> Option<DomainFit> {
    let pairs = observation_pairs(samples, sample_rate, domain, reference_rate)?;
    if pairs.len() < 2 {
        return None;
    }

    // Endpoint and AlphaBeta consume the series differently — handle
    // them directly; LeastSquares/Windowed share the LSQ path.
    match kind {
        EstimatorKind::Endpoint => {
            let (slope, intercept) = endpoint_fit(pairs.first()?, pairs.last()?)?;
            // The endpoint model claims the whole observed window —
            // residuals over all pairs expose whether that holds.
            return Some(finish_fit(
                &pairs,
                (slope, intercept),
                (0, samples.len() - 1),
                reference_rate,
            ));
        }
        EstimatorKind::AlphaBeta { alpha, beta } => {
            let (slope, intercept) = alpha_beta(&pairs, alpha, beta)?;
            return Some(finish_fit(
                &pairs,
                (slope, intercept),
                (0, samples.len() - 1),
                reference_rate,
            ));
        }
        EstimatorKind::Online { lambda } => {
            let mut acc = OnlineLeastSquares::with_forgetting(lambda)?;
            for &(t, x) in &pairs {
                acc.push(t, x);
            }
            let (slope, intercept) = acc.finish()?;
            return Some(finish_fit(
                &pairs,
                (slope, intercept),
                (0, samples.len() - 1),
                reference_rate,
            ));
        }
        EstimatorKind::LeastSquares | EstimatorKind::Windowed { .. } => {}
    }

    let (fit_pairs, used_range): (&[(f64, f64)], (usize, usize)) = match kind {
        EstimatorKind::Windowed { window } => {
            let w = window.max(2).min(pairs.len());
            (
                &pairs[pairs.len() - w..],
                (samples.len() - w, samples.len() - 1),
            )
        }
        _ => (&pairs[..], (0, samples.len() - 1)),
    };

    let (slope, intercept) = least_squares(fit_pairs)?;
    Some(finish_fit(
        fit_pairs,
        (slope, intercept),
        used_range,
        reference_rate,
    ))
}

fn endpoint_fit(first: &(f64, f64), last: &(f64, f64)) -> Option<(f64, f64)> {
    let (t0, x0) = *first;
    let (t1, x1) = *last;
    let dt = t1 - t0;
    if dt <= 0.0 {
        return None;
    }
    let slope = (x1 - x0) / dt;
    let intercept = x0 - slope * t0;
    if !slope.is_finite() || !intercept.is_finite() || slope <= 0.0 {
        return None;
    }
    Some((slope, intercept))
}

/// Computes the residual metrics for a fitted `(slope, intercept)`
/// over `eval_pairs` and packages the [`DomainFit`].
///
/// `eval_pairs` are the `(t, x)` pairs the residual is measured on —
/// the fitted window for `Windowed`/`LeastSquares`, the full series
/// for `Endpoint`/`AlphaBeta` (documented per-kind in the fit docs).
#[allow(clippy::cast_precision_loss)] // pair counts are small; f64 is the PoC measurement type
fn finish_fit(
    eval_pairs: &[(f64, f64)],
    (slope, intercept): (f64, f64),
    used_range: (usize, usize),
    reference_rate: u32,
) -> DomainFit {
    let ref_rate = f64::from(reference_rate);
    let mut max_residual = 0.0_f64;
    let mut sum_sq = 0.0_f64;
    for &(t, x) in eval_pairs {
        // Consumer-visible error: map the observed device-seconds
        // back through the fitted model to reference frames and
        // compare with the actual reference instant.
        let engine_est = (x - intercept) / slope * ref_rate;
        let actual = t * ref_rate;
        let residual = (engine_est - actual).abs();
        max_residual = max_residual.max(residual);
        sum_sq += residual * residual;
    }
    let rmse = if eval_pairs.is_empty() {
        0.0
    } else {
        (sum_sq / eval_pairs.len() as f64).sqrt()
    };
    DomainFit {
        pairs: eval_pairs.len(),
        used_range,
        slope,
        intercept_seconds: intercept,
        drift_ppm_est: (slope - 1.0) * 1e6,
        max_residual_frames: max_residual,
        rmse_frames: rmse,
    }
}

/// Converts a [`DomainFit`] into the production contract types —
/// [`ClockRateModel::Tracked`] (device ticks → reference frames)
/// wrapped in [`ClockRelation::estimated`] with
/// [`ClockEvidence::Measurement`].
///
/// The `f64` slope/intercept are rationalized: ratio =
/// `reference_rate / sample_rate` (exact, gcd-reduced), drift = the
/// residual `(1/slope − 1)` in ppm at `1e-6` ppm resolution, offset =
/// `−intercept·reference_rate/slope` in reference ticks. The
/// `error_budget` is *measured* — the max residual of the rational
/// `map_ticks` model over the fitted window, plus one tick of rounding
/// slack — so the claimed budget provably covers the model's own
/// error on the observed data. Returns `None` when the rational
/// model cannot be constructed or evaluated.
///
/// **RT contract:** non-RT only — allocates nothing but evaluates
/// rational math per sample.
#[must_use]
pub fn relation_from_fit(
    samples: &[ClockSample],
    sample_rate: u32,
    reference_rate: u32,
    fit: &DomainFit,
) -> Option<ClockRelation> {
    if fit.used_range.0 >= fit.used_range.1 || fit.used_range.1 >= samples.len() {
        return None;
    }
    let window = &samples[fit.used_range.0..=fit.used_range.1];
    if window.len() < 2 {
        return None;
    }

    // ratio = reference_rate / sample_rate, gcd-reduced.
    let g = gcd_u32(reference_rate, sample_rate);
    let ratio_num = u64::from(reference_rate / g);
    let ratio_den = u64::from(sample_rate / g);

    // drift_ppm = (1/slope − 1)·1e6, stored at 1e-6 ppm resolution.
    let slope = fit.slope;
    if !slope.is_finite() || slope <= 0.0 {
        return None;
    }
    let ppm = (1.0 / slope - 1.0) * 1e6;
    let drift_ppm_num = (ppm * 1e6).round();
    if !drift_ppm_num.is_finite() || drift_ppm_num.abs() > 9.0e18 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let drift_ppm_num = drift_ppm_num as i64;

    // offset = −intercept·reference_rate/slope (reference ticks).
    let offset_f = -fit.intercept_seconds * f64::from(reference_rate) / slope;
    if !offset_f.is_finite() || offset_f.abs() > 1.0e18 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let offset_ticks = offset_f.round() as i128;

    let first_tick = window.first()?.stamp.ticks;
    let last_tick = window.last()?.stamp.ticks;
    let model = ClockRateModel::tracked(
        offset_ticks,
        ratio_num,
        ratio_den,
        drift_ppm_num,
        1_000_000,
        first_tick,
        last_tick.saturating_add(1),
    )
    .ok()?;

    // Honest error budget: the rational model's own worst residual
    // over the fitted window + 1 tick rounding slack.
    let mut worst: i128 = 0;
    for sample in window {
        let mapped = model.map_ticks(sample.stamp.ticks)?;
        let actual = i128::from(sample.engine_frame);
        worst = worst.max((mapped - actual).abs());
    }
    let error_budget = u64::try_from(worst).ok()?.saturating_add(1);

    let span_ticks = last_tick.saturating_sub(first_tick);
    ClockRelation::estimated(
        model,
        error_budget,
        ClockEvidence::Measurement {
            observations: window.len() as u64,
            span_ticks,
        },
    )
    .ok()
}

fn gcd_u32(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        let t = a % b;
        a = b;
        b = t;
    }
    a.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::{JitterSpec, VirtualClockConfig};
    use crate::clock_sync::{ClockSyncScenario, DomainClockSpec, run_scenario};
    use ruviform_media_core::ClockDomainId;

    fn cfg(rate: u32, epoch: u64, drift_ppm: i32) -> VirtualClockConfig {
        VirtualClockConfig {
            sample_rate: rate,
            epoch,
            offset_ticks: 0,
            drift_ppm,
            jitter: JitterSpec::DISABLED,
        }
    }

    fn drift_scenario() -> ClockSyncScenario {
        ClockSyncScenario {
            name: "fit_test",
            reference_rate: 48_000,
            step_frames: 48,
            steps: 2_000,
            domains: vec![
                DomainClockSpec {
                    domain: ClockDomainId::new(201),
                    sample_rate: 48_000,
                    clock: cfg(48_000, 1, 120),
                },
                DomainClockSpec {
                    domain: ClockDomainId::new(202),
                    sample_rate: 48_000,
                    clock: cfg(48_000, 2, -80),
                },
            ],
            events: Vec::new(),
        }
    }

    #[test]
    fn least_squares_recovers_drift_within_tolerance() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        let fit = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::LeastSquares,
        )
        .expect("fit must succeed on a clean drift series");
        // Configured +120 ppm — estimate must land close.
        assert!(
            (fit.drift_ppm_est - 120.0).abs() < 1.0,
            "drift_ppm_est={} expected ≈120",
            fit.drift_ppm_est
        );
        assert!(
            fit.max_residual_frames < 2.0,
            "residual {} frames",
            fit.max_residual_frames
        );
    }

    #[test]
    fn relation_from_fit_produces_bounded_estimated_relation() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[1];
        let fit = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::LeastSquares,
        )
        .unwrap();
        let relation = relation_from_fit(
            &series.samples,
            series.sample_rate,
            run.reference_rate,
            &fit,
        )
        .expect("relation must build");
        let ClockRelation::Estimated {
            model,
            error_budget,
            evidence,
            provenance,
        } = relation
        else {
            panic!("expected Estimated, got {relation:?}");
        };
        assert!(
            error_budget <= 8,
            "error_budget {error_budget} unreasonably large"
        );
        assert!(matches!(evidence, ClockEvidence::Measurement { .. }));
        assert_eq!(
            provenance,
            ruviform_media_core::TimestampProvenance::Estimated
        );
        // The rational model maps the window's ticks to engine frames
        // within error_budget — verify a mid-window sample.
        let mid = &series.samples[series.samples.len() / 2];
        let mapped = model
            .map_ticks(mid.stamp.ticks)
            .expect("inside validity window");
        assert!((mapped - i128::from(mid.engine_frame)).abs() <= i128::from(error_budget));
    }

    #[test]
    fn mismatched_stamp_base_is_rejected() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        // Wrong sample_rate → base mismatch → None, never reinterpret.
        assert!(
            fit_samples(
                &series.samples,
                44_100,
                series.domain,
                run.reference_rate,
                EstimatorKind::LeastSquares,
            )
            .is_none()
        );
    }

    /// Small gains keep the servo inside its stable region on the
    /// quantized tick series at this horizon; the steady-state wander
    /// limitation is documented on `windowed_recovers_drift_with_sufficient_window`.
    #[test]
    fn alpha_beta_tracks_drift_at_short_horizon() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        let fit = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::AlphaBeta {
                alpha: 0.1,
                beta: 0.0005,
            },
        )
        .expect("alpha-beta must produce a fit");
        assert!(
            (fit.drift_ppm_est - 120.0).abs() < 3.0,
            "alpha-beta drift_ppm_est={} expected ≈120",
            fit.drift_ppm_est
        );
    }

    /// Windowed LSQ recovers drift on a *clean* series — this test
    /// covers the clean regime only. The jitter regime is measured
    /// separately by `windowed_window_sweep_report`, which showed
    /// windowed error is non-monotonic in window length under periodic
    /// jitter (no threshold rule) — jitter robustness is unresolved.
    #[test]
    fn windowed_recovers_drift_with_sufficient_window() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        let fit = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::Windowed { window: 1024 },
        )
        .expect("windowed fit must succeed");
        assert!(
            (fit.drift_ppm_est - 120.0).abs() < 5.0,
            "windowed drift_ppm_est={} expected ≈120",
            fit.drift_ppm_est
        );
        // The fit only claims the trailing window — earlier samples
        // are outside its validity range by construction.
        assert_eq!(fit.used_range.0, series.samples.len() - 1024);
    }

    /// Endpoint uses only first/last stamps — exact on a clean ramp
    /// but exposed to jitter; least squares averages it away. The
    /// comparison is the `PoC`'s jitter-robustness evidence.
    #[test]
    fn least_squares_beats_endpoint_under_jitter() {
        let run = run_scenario(&crate::clock_sync::jitter_pair());
        let series = &run.series[0];
        let endpoint = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::Endpoint,
        )
        .expect("endpoint fit");
        let lsq = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::LeastSquares,
        )
        .expect("lsq fit");
        // jitter_pair configures +30 ppm drift.
        let endpoint_err = (endpoint.drift_ppm_est - 30.0).abs();
        let lsq_err = (lsq.drift_ppm_est - 30.0).abs();
        assert!(
            lsq_err < endpoint_err,
            "lsq_err={lsq_err} should beat endpoint_err={endpoint_err}"
        );
    }

    /// The cumulative online fit must reproduce batch LSQ on the
    /// same pairs — same estimator, different summation order. This
    /// is the jitter-tolerance evidence: batch LSQ's sub-ppm error
    /// on `jitter_pair` is reachable with O(1) streaming state.
    #[test]
    fn online_lambda_one_matches_batch_lsq() {
        let run = run_scenario(&crate::clock_sync::jitter_pair());
        let series = &run.series[0];
        let batch = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::LeastSquares,
        )
        .expect("batch fit");
        let online = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::Online { lambda: 1.0 },
        )
        .expect("online fit");
        assert!(
            (online.slope - batch.slope).abs() < 1e-9,
            "slope online={} batch={}",
            online.slope,
            batch.slope
        );
        assert!(
            (online.drift_ppm_est - batch.drift_ppm_est).abs() < 0.05,
            "drift online={} batch={}",
            online.drift_ppm_est,
            batch.drift_ppm_est
        );
    }

    /// Forgetting bounds the effective memory but still converges on
    /// a clean high-drift series — at ±2000 ppm the drift signal
    /// dwarfs quantization noise, so ~2000 effective pairs suffice.
    #[test]
    fn online_forgetting_converges_on_clean_drift() {
        let run = run_scenario(&crate::clock_sync::drift_stress());
        let series = &run.series[0];
        let fit = fit_samples(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
            EstimatorKind::Online { lambda: 0.9995 },
        )
        .expect("forgetting fit");
        assert!(
            (fit.drift_ppm_est - 2_000.0).abs() < 0.5,
            "forgetting drift_ppm_est={} expected ≈2000",
            fit.drift_ppm_est
        );
    }

    /// Degenerate inputs report `None`, never a fabricated fit — the
    /// same honesty contract as the batch estimators.
    #[test]
    fn online_degenerate_inputs_return_none() {
        let mut acc = OnlineLeastSquares::new();
        assert!(acc.is_empty());
        assert!(acc.finish().is_none());
        acc.push(0.0, 1.0);
        assert!(acc.finish().is_none()); // single pair
        acc.push(0.0, 2.0);
        assert!(acc.finish().is_none()); // zero t variance
        acc.push(f64::NAN, 3.0);
        assert!(acc.finish().is_none()); // poisoned
        assert_eq!(acc.len(), 3);
        assert!(OnlineLeastSquares::with_forgetting(0.0).is_none());
        assert!(OnlineLeastSquares::with_forgetting(1.5).is_none());
        assert!(OnlineLeastSquares::with_forgetting(f64::NAN).is_none());
        // Invalid lambda through fit_samples → None, never clamped.
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        assert!(
            fit_samples(
                &series.samples,
                series.sample_rate,
                series.domain,
                run.reference_rate,
                EstimatorKind::Online { lambda: f64::NAN },
            )
            .is_none()
        );
    }

    /// At `lambda = 1` push order does not matter — the accumulator
    /// is batch sufficient statistics, so reversed input yields the
    /// same slope and intercept up to `f64` rounding.
    #[test]
    fn online_lambda_one_is_order_independent() {
        let run = run_scenario(&drift_scenario());
        let series = &run.series[0];
        let pairs = observation_pairs(
            &series.samples,
            series.sample_rate,
            series.domain,
            run.reference_rate,
        )
        .expect("pairs");
        let mut fwd = OnlineLeastSquares::new();
        let mut rev = OnlineLeastSquares::new();
        for &(t, x) in &pairs {
            fwd.push(t, x);
        }
        for &(t, x) in pairs.iter().rev() {
            rev.push(t, x);
        }
        let (s_fwd, i_fwd) = fwd.finish().expect("forward fit");
        let (s_rev, i_rev) = rev.finish().expect("reverse fit");
        assert!(
            (s_fwd - s_rev).abs() < 1e-9,
            "slope fwd={s_fwd} rev={s_rev}"
        );
        assert!(
            (i_fwd - i_rev).abs() < 1e-6,
            "intercept fwd={i_fwd} rev={i_rev}"
        );
    }

    /// `reset` returns the accumulator to a fresh state — the
    /// per-interval reuse a gap-driven pipeline needs; `lambda`
    /// survives the reset.
    #[test]
    fn online_reset_discards_accumulated_state() {
        let mut acc = OnlineLeastSquares::with_forgetting(0.9).expect("0.9 is a valid lambda");
        for i in 0..100_u32 {
            acc.push(f64::from(i), f64::from(i) * 2.0);
        }
        assert!(acc.finish().is_some());
        acc.reset();
        assert!(acc.is_empty());
        assert_eq!(acc.len(), 0);
        assert!(acc.finish().is_none());
        acc.push(0.0, 0.0);
        acc.push(1.0, 2.0);
        let (slope, _) = acc.finish().expect("fit after reset");
        assert!((slope - 2.0).abs() < 1e-9, "slope={slope}");
    }

    /// Prints the estimator × scenario measurement table the ADR
    /// records — deterministic output, run with `--nocapture`.
    /// Asserts only that every fit either succeeds with finite
    /// metrics or returns `None` (never panics/NaN).
    #[test]
    fn estimator_catalog_report() {
        let kinds = [
            ("endpoint", EstimatorKind::Endpoint),
            ("lsq", EstimatorKind::LeastSquares),
            ("windowed512", EstimatorKind::Windowed { window: 512 }),
            (
                "alpha_beta",
                EstimatorKind::AlphaBeta {
                    alpha: 0.1,
                    beta: 0.0005,
                },
            ),
            ("online1.0", EstimatorKind::Online { lambda: 1.0 }),
            ("online~500", EstimatorKind::Online { lambda: 0.998 }),
            ("online~2k", EstimatorKind::Online { lambda: 0.9995 }),
        ];
        for scenario in crate::clock_sync::catalog() {
            let run = run_scenario(&scenario);
            for (index, series) in run.series.iter().enumerate() {
                for (name, kind) in &kinds {
                    match fit_samples(
                        &series.samples,
                        series.sample_rate,
                        series.domain,
                        run.reference_rate,
                        *kind,
                    ) {
                        Some(fit) => {
                            assert!(fit.drift_ppm_est.is_finite());
                            assert!(fit.max_residual_frames.is_finite());
                            println!(
                                "{:>16} d{} {:>10} drift_ppm={:>10.2} max_res={:>8.3} rmse={:>8.3} frames",
                                scenario.name,
                                index,
                                name,
                                fit.drift_ppm_est,
                                fit.max_residual_frames,
                                fit.rmse_frames,
                            );
                        }
                        None => println!("{:>16} d{} {:>10} <no fit>", scenario.name, index, name),
                    }
                }
            }
        }
    }

    /// Prints drift-estimate error vs observation count for the
    /// online estimator — cumulative (`lambda = 1.0`) and forgetting
    /// (`lambda = 0.9995`, effective memory ~2000 pairs) both improve
    /// with history on these scenarios but neither is strictly
    /// monotonic (e.g. `jitter_pair` cumulative error dips to 0.41 ppm
    /// at n=4096 then rises to 0.84 ppm at n=4800). This is the budget
    /// evidence behind the ADR's
    /// `max_buffer_frames` deferral: how much stamp history jitter
    /// tolerance actually costs. `err` is measured against the
    /// scenario's configured `drift_ppm` (same sign convention as
    /// `drift_ppm_est`). Deterministic; run with `--nocapture`.
    /// Asserts only finite estimates.
    #[allow(clippy::cast_precision_loss)] // report math is f64 measurement
    #[test]
    fn online_convergence_report() {
        const CHECKPOINTS: [usize; 6] = [256, 512, 1024, 2048, 4096, 4800];
        for scenario in [
            crate::clock_sync::jitter_pair(),
            crate::clock_sync::overload(),
            crate::clock_sync::drift_stress(),
        ] {
            let run = run_scenario(&scenario);
            for (index, series) in run.series.iter().enumerate() {
                let truth = f64::from(scenario.domains[index].clock.drift_ppm);
                let pairs = observation_pairs(
                    &series.samples,
                    series.sample_rate,
                    series.domain,
                    run.reference_rate,
                )
                .expect("observation pairs");
                let mut cum = OnlineLeastSquares::new();
                let mut forget =
                    OnlineLeastSquares::with_forgetting(0.9995).expect("0.9995 is a valid lambda");
                let mut rows: Vec<(usize, f64, f64)> = Vec::new();
                for (i, &(t, x)) in pairs.iter().enumerate() {
                    cum.push(t, x);
                    forget.push(t, x);
                    let n = i + 1;
                    if CHECKPOINTS.contains(&n) || n == pairs.len() {
                        let cum_est = cum.finish().map_or(f64::NAN, |(s, _)| (s - 1.0) * 1e6);
                        let forg_est = forget.finish().map_or(f64::NAN, |(s, _)| (s - 1.0) * 1e6);
                        rows.push((n, cum_est, forg_est));
                    }
                }
                for (n, cum_est, forg_est) in rows {
                    assert!(cum_est.is_finite() && forg_est.is_finite());
                    println!(
                        "{:>16} d{} n={:<5} cum={:>10.2} (err {:>7.2})  forget={:>10.2} (err {:>7.2})",
                        scenario.name,
                        index,
                        n,
                        cum_est,
                        cum_est - truth,
                        forg_est,
                        forg_est - truth,
                    );
                }
            }
        }
    }

    /// Sweeps the online estimator's forgetting factor on the same
    /// scenarios [`windowed_window_sweep_report`] covers — the
    /// bounded-memory counterpart: effective memory is roughly
    /// `1/(1−lambda)` pairs and `lambda = 1.0` is the cumulative
    /// case. Prints the table (`--nocapture`); asserts finite fits.
    #[test]
    fn forgetting_lambda_sweep_report() {
        // Effective windows ≈ 256/512/1024/2048/4096/8192 pairs + cumulative.
        let mut lambdas: Vec<f64> = [256_u32, 512, 1024, 2048, 4096, 8192]
            .iter()
            .map(|&w| 1.0 - 1.0 / f64::from(w))
            .collect();
        lambdas.push(1.0);
        for scenario in [
            crate::clock_sync::jitter_pair(),
            crate::clock_sync::overload(),
            crate::clock_sync::drift_stress(),
            crate::clock_sync::drift_pair(),
        ] {
            let run = run_scenario(&scenario);
            for (index, series) in run.series.iter().enumerate() {
                for &lambda in &lambdas {
                    match fit_samples(
                        &series.samples,
                        series.sample_rate,
                        series.domain,
                        run.reference_rate,
                        EstimatorKind::Online { lambda },
                    ) {
                        Some(fit) => {
                            assert!(fit.drift_ppm_est.is_finite());
                            println!(
                                "{:>16} d{} lambda={:<9.6} drift_ppm={:>10.2} max_res={:>8.3} rmse={:>8.3} frames",
                                scenario.name,
                                index,
                                lambda,
                                fit.drift_ppm_est,
                                fit.max_residual_frames,
                                fit.rmse_frames,
                            );
                        }
                        None => println!(
                            "{:>16} d{} lambda={:<9.6} <no fit>",
                            scenario.name, index, lambda
                        ),
                    }
                }
            }
        }
    }

    /// Window-length sweep for [`EstimatorKind::Windowed`] on the
    /// jittered and stress scenarios — the measurement behind the
    /// ADR's "windowed jitter error is non-monotonic, no threshold"
    /// finding. Prints the table (`--nocapture`); asserts only that
    /// every fit is finite.
    #[test]
    fn windowed_window_sweep_report() {
        let windows = [256_usize, 512, 1024, 2048, 4096];
        for scenario in [
            crate::clock_sync::jitter_pair(),
            crate::clock_sync::overload(),
            crate::clock_sync::drift_stress(),
            crate::clock_sync::drift_pair(),
        ] {
            let run = run_scenario(&scenario);
            for (index, series) in run.series.iter().enumerate() {
                for window in windows {
                    if window >= series.samples.len() {
                        continue;
                    }
                    match fit_samples(
                        &series.samples,
                        series.sample_rate,
                        series.domain,
                        run.reference_rate,
                        EstimatorKind::Windowed { window },
                    ) {
                        Some(fit) => {
                            assert!(fit.drift_ppm_est.is_finite());
                            println!(
                                "{:>16} d{} w{:<5} drift_ppm={:>10.2} max_res={:>8.3} rmse={:>8.3} frames",
                                scenario.name,
                                index,
                                window,
                                fit.drift_ppm_est,
                                fit.max_residual_frames,
                                fit.rmse_frames,
                            );
                        }
                        None => {
                            println!("{:>16} d{} w{:<5} <no fit>", scenario.name, index, window);
                        }
                    }
                }
            }
        }
    }
}
