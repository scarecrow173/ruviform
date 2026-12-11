//! Clock-estimation `PoC` candidates (Issue #315, RF-CLK-F01).
//!
//! Reference (non-RT) implementations of the estimator family the
//! design doc leaves to the consumer/engine: endpoint ratio, batch
//! least squares, windowed least squares and an alpha-beta (g-h)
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
