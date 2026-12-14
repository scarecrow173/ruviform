//! Resampler-candidate `PoC` for Issue #315 (RF-CLK-F01).
//!
//! Compares the two production resampler candidates on identical
//! deterministic signals and records the numbers the ADR needs:
//!
//! - [`dsp::resample::LinearResampler`] — f32, streaming, ~zero
//!   latency, linear interpolation (the cheap RT path);
//! - [`numeric::resample::ResamplePlan`] — f64 polyphase sinc,
//!   `resample_into` is RT-suitable/alloc-free but block-wise
//!   (zero-padded edges), coefficient table sized by
//!   [`ResamplePlan::memory_bytes`].
//!
//! These tests are *measurements*, not correctness gates — they print
//! a comparison table (`--nocapture`) and assert only the ordering
//! the design already assumes (polyphase ≫ linear on quality;
//!
//! arbitrary-ppm drift is infeasible for table-based polyphase).
//!
//! **RT contract:** non-RT test path — allocates freely.

// Measurement PoC: sample indices/counts are `usize` and the f64→f32
// narrowing is *the property under test* (LinearResampler is f32) —
// precision/truncation casts are intentional here.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]

use ruviform_dsp::resample::LinearResampler;
use ruviform_numeric::resample::ResamplePlan;

const SOURCE_RATE: u32 = 44_100;
const TARGET_RATE: u32 = 48_000;
const SECONDS: usize = 1;

/// Deterministic multi-sine probe: content across the band so
/// interpolation ripple *and* imaging both show up in the error.
fn probe_signal() -> Vec<f64> {
    let n = SOURCE_RATE as usize * SECONDS;
    (0..n)
        .map(|i| {
            let t = i as f64 / f64::from(SOURCE_RATE);
            0.3 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()
                + 0.2 * (2.0 * std::f64::consts::PI * 5_000.0 * t).sin()
                + 0.1 * (2.0 * std::f64::consts::PI * 15_000.0 * t).sin()
        })
        .collect()
}

/// Ideal output sample `n` of the probe at `TARGET_RATE`.
fn ideal_at(n: usize) -> f64 {
    let t = n as f64 / f64::from(TARGET_RATE);
    0.3 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()
        + 0.2 * (2.0 * std::f64::consts::PI * 5_000.0 * t).sin()
        + 0.1 * (2.0 * std::f64::consts::PI * 15_000.0 * t).sin()
}

/// RMSE / max-abs error of `out` vs the ideal probe over the interior
/// (edge transients trimmed on both sides).
fn error_vs_ideal(out: &[f64], trim: usize) -> (f64, f64) {
    let end = out.len().saturating_sub(trim);
    let mut sum_sq = 0.0_f64;
    let mut max_abs = 0.0_f64;
    for (i, &y) in out.iter().enumerate().take(end).skip(trim) {
        let e = (y - ideal_at(i)).abs();
        sum_sq += e * e;
        max_abs = max_abs.max(e);
    }
    let count = end.saturating_sub(trim).max(1) as f64;
    ((sum_sq / count).sqrt(), max_abs)
}

/// Runs `LinearResampler` block-wise (512-frame chunks — the shape a
/// real consumer would drive it in) and collects f32 output as f64.
fn run_linear(input: &[f64], step: f64) -> Vec<f64> {
    let mut resampler = LinearResampler::new(step).expect("valid step");
    let input_f32: Vec<f32> = input.iter().map(|&v| v as f32).collect();
    let mut out = Vec::with_capacity(input.len() + 1024);
    let mut in_pos = 0;
    let mut pending: Vec<f32> = Vec::new(); // unconsumed tail + next chunk
    let mut scratch_in = [0.0_f32; 512];
    let mut scratch_out = [0.0_f32; 512];
    while in_pos < input_f32.len() {
        let take = (input_f32.len() - in_pos).min(512);
        scratch_in[..take].copy_from_slice(&input_f32[in_pos..in_pos + take]);
        in_pos += take;
        // Prepend previously unconsumed samples.
        pending.extend_from_slice(&scratch_in[..take]);
        let (consumed, produced) = resampler.process(&pending, &mut scratch_out);
        out.extend(scratch_out[..produced].iter().map(|&v| f64::from(v)));
        pending.drain(..consumed);
    }
    // Flush: feed a tail of repeated last sample so trailing outputs
    // can be produced (linear interp needs one lookahead tap).
    let last = *input_f32.last().unwrap_or(&0.0);
    for _ in 0..8 {
        pending.push(last);
        let (consumed, produced) = resampler.process(&pending, &mut scratch_out);
        out.extend(scratch_out[..produced].iter().map(|&v| f64::from(v)));
        pending.drain(..consumed);
    }
    out
}

fn run_polyphase(input: &[f64], source: u32, target: u32) -> (Vec<f64>, ResamplePlan) {
    let plan = ResamplePlan::new(source, target).expect("valid rates");
    let expected = plan.output_len(input.len()).expect("output len");
    let mut out = vec![0.0; expected];
    plan.resample_into(input, &mut out).expect("resample_into");
    (out, plan)
}

fn dbfs(rmse: f64) -> f64 {
    // dB relative to full scale (|sample| ≤ ~0.6 for the probe).
    20.0 * rmse.log10()
}

#[test]
fn polyphase_beats_linear_on_static_rate_mismatch() {
    let input = probe_signal();
    let step = f64::from(SOURCE_RATE) / f64::from(TARGET_RATE);
    let linear = run_linear(&input, step);
    let (poly, plan) = run_polyphase(&input, SOURCE_RATE, TARGET_RATE);

    // Trim: polyphase zero-pads `radius` input frames at both edges;
    // 512 outputs ≈ 470 input frames ≫ radius(~32) — safe for both.
    let trim = 512;
    let lin_len = linear.len().min(poly.len());
    let (lin_rmse, lin_max) = error_vs_ideal(&linear[..lin_len], trim);
    let (poly_rmse, poly_max) = error_vs_ideal(&poly[..lin_len], trim);

    println!(
        "resample_compare 44.1k->48k: linear rmse={lin_rmse:.3e} ({:.1} dBFS) max={lin_max:.3e} | \
         polyphase rmse={poly_rmse:.3e} ({:.1} dBFS) max={poly_max:.3e} | \
         plan taps={} radius={} mem={}B out_len={}",
        dbfs(lin_rmse),
        dbfs(poly_rmse),
        plan.taps(),
        plan.radius(),
        plan.memory_bytes(),
        poly.len(),
    );

    assert!(
        poly_rmse * 4.0 < lin_rmse,
        "polyphase rmse {poly_rmse} should beat linear {lin_rmse} by >12 dB"
    );
}

/// The drift case: a +120 ppm clock needs ratio 1.00012 — not
/// expressible as integer `u32` rates at audio rates. The workaround
/// (both rates scaled to ~25 MHz so the ratio lands on integers)
/// makes the phase table explode — this is why drift resampling
/// cannot reuse the static [`ResamplePlan`] path directly.
#[test]
fn arbitrary_ppm_drift_makes_polyphase_table_infeasible() {
    // 25_000_000 -> 25_003_000 is exactly +120 ppm.
    let plan = ResamplePlan::new(25_000_000, 25_003_000).expect("rates fit u32");
    let mem = plan.memory_bytes();
    println!(
        "drift-120ppm plan: up={} down={} taps={} phases* taps coeffs, memory={mem} B",
        plan.up(),
        plan.down(),
        plan.taps(),
    );
    // 25_003 phases × ~65 taps × 8 B ≈ 13 MB — vs a few hundred bytes
    // of state for a variable-step resampler. Assert the blow-up is
    // real so a future "just use ResamplePlan" proposal fails loudly.
    assert!(
        mem > 8 * 1024 * 1024,
        "expected >8 MiB coefficient table, got {mem}"
    );

    // And the naive integer-rate approximation is *wrong*: 48000 ->
    // 48006 is +125 ppm, not +120.
    let approx = ResamplePlan::new(48_000, 48_006).expect("valid rates");
    let ppm = (f64::from(approx.target_rate()) / f64::from(approx.source_rate()) - 1.0) * 1e6;
    println!("48000->48006 integer approx = {ppm:.1} ppm (wanted 120.0)");
    assert!(
        (ppm - 120.0).abs() > 1.0,
        "integer-rate approx should miss 120 ppm"
    );
}

/// Group delay / latency accounting for the ADR: linear interpolation
/// reads one lookahead tap (~0.5–1 input sample); the polyphase FIR
/// spans `2·radius+1` taps centered on the output position.
#[test]
fn resampler_latency_characteristics() {
    let plan = ResamplePlan::new(SOURCE_RATE, TARGET_RATE).expect("valid rates");
    let linear_state_bytes = 2 * size_of::<f64>(); // step + pos
    println!(
        "latency: linear ≈1 input sample ({} B state) | polyphase radius={} taps={} → \
         group delay ≈{} input samples ≈{:.2} ms @{} Hz, coeff table {} B",
        linear_state_bytes,
        plan.radius(),
        plan.taps(),
        plan.radius(),
        plan.radius() as f64 / f64::from(SOURCE_RATE) * 1000.0,
        SOURCE_RATE,
        plan.memory_bytes(),
    );
    // Sanity anchors for the budget table — not gates on quality.
    assert_eq!(plan.taps(), 2 * plan.radius() + 1);
    assert!(plan.memory_bytes() > 0);
}

#[path = "resample_compare/variable.rs"]
mod variable;
