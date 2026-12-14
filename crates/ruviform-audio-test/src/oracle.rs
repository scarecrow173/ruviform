//! Independent oracles (Issue #628).
//!
//! Expected values are produced by code paths **independent** of the
//! generators under test: the PCM oracle re-implements each
//! [`PcmPattern`](crate::pcm::PcmPattern) spec in its own code (using
//! libm `f64::sin` for the transcendental patterns, compared with
//! tolerance), and the MIDI oracle sorts cues and maps positions to
//! engine frames without touching `TransportPlanBuilder`,
//! `TransportScheduler` or `SpanSink`.
//!
//! Fixed literal vectors live in `tests/` — they pin both the
//! generators and these oracle implementations against known values.

pub mod loopback;

use ruviform_audio_core::{NonFinitePolicy, NonFiniteSampleKind, NonFiniteSampleLocation};
use ruviform_media_core::{
    ClockEpochId, EngineFrame, LoopOccurrence, MediaTime, MidiEvent, TimeBase,
};

use crate::midi::{MidiCue, MidiTraceEntry};
use crate::pcm::{PcmFixture, PcmPattern};

/// PCM comparison mode.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PcmCompare {
    /// Bit-exact comparison (`f32::to_bits`) — for integer-domain
    /// patterns and noise where both implementations are exact.
    Exact,
    /// Absolute-difference tolerance — for sine/sweep where the oracle
    /// uses libm `f64::sin` against the generator's polynomial.
    AbsEpsilon(f32),
}

/// Maximum absolute difference between two equally-sized PCM buffers.
#[must_use]
pub fn pcm_max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return f32::INFINITY;
    }
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f32, f32::max)
}

/// Bit-exact equality of two PCM buffers (`f32::to_bits`).
#[must_use]
pub fn pcm_bits_eq(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .all(|(x, y)| x.to_bits() == y.to_bits())
}

/// Asserts `got` matches `want` under `mode`; returns the observed
/// max abs diff (or `f32::INFINITY` on length mismatch / Exact failure).
///
/// # Errors
///
/// [`String`] describing the mismatch — test-helper style, not part of
/// the RT surface.
pub fn pcm_assert_eq(got: &[f32], want: &[f32], mode: PcmCompare) -> Result<f32, String> {
    if got.len() != want.len() {
        return Err(format!(
            "length mismatch: got {} samples, want {}",
            got.len(),
            want.len()
        ));
    }
    match mode {
        PcmCompare::Exact => {
            if pcm_bits_eq(got, want) {
                Ok(0.0)
            } else {
                Err(format!(
                    "bit mismatch: max_abs_diff={}",
                    pcm_max_abs_diff(got, want)
                ))
            }
        }
        PcmCompare::AbsEpsilon(eps) => {
            let diff = pcm_max_abs_diff(got, want);
            if diff <= eps {
                Ok(diff)
            } else {
                Err(format!("abs diff {diff} exceeds epsilon {eps}"))
            }
        }
    }
}

/// Width of an IEEE 754 floating-point PCM sample word.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PcmWordWidth {
    /// IEEE 754 binary32.
    F32,
    /// IEEE 754 binary64.
    F64,
}

/// Byte order shared by both buffers at a transparent transfer boundary.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PcmByteOrder {
    /// Least significant byte first.
    Little,
    /// Most significant byte first.
    Big,
}

/// Checks same-format, frame-major interleaved PCM transfer.
///
/// Both buffers use the specified width, byte order, and channel count.
/// Equality of the ordered integer words in this shared encoding also
/// guarantees byte-for-byte equality. Supply the original bytes before
/// any float materialization. Endian repacking is a separate operation.
///
/// # Errors
///
/// Returns the first differing frame/channel and words, or an error for
/// incomplete frames or different lengths.
pub fn pcm_assert_transparent_transfer(
    source: &[u8],
    observed: &[u8],
    width: PcmWordWidth,
    order: PcmByteOrder,
    channels: std::num::NonZeroU16,
) -> Result<(), String> {
    let word_bytes = pcm_word_bytes(width);
    validate_pcm_byte_shape(source, observed, word_bytes, channels)?;
    compare_pcm_words(source, observed, word_bytes, channels, order, order)
}

/// Checks frame-major interleaved PCM after endian repacking.
///
/// The source and observed sides declare their widths and byte orders
/// independently. Endian repacking preserves width, so different width
/// declarations fail before byte comparison. Otherwise each byte sequence is
/// decoded into ordered integer words using its own declared byte order, and
/// every word must match exactly at the same frame/channel position. This
/// accepts correct little-endian ↔ big-endian repacking while rejecting any
/// quiet-bit, sign, payload, or ordering change.
///
/// # Errors
///
/// Returns a width-declaration, length, frame-shape, or first differing
/// frame/channel diagnostic.
pub fn pcm_assert_endian_repacking(
    source: &[u8],
    observed: &[u8],
    source_width: PcmWordWidth,
    observed_width: PcmWordWidth,
    source_order: PcmByteOrder,
    observed_order: PcmByteOrder,
    channels: std::num::NonZeroU16,
) -> Result<(), String> {
    if source_width != observed_width {
        return Err(format!(
            "width declaration mismatch: observed {observed_width:?}, source {source_width:?}"
        ));
    }
    let word_bytes = pcm_word_bytes(source_width);
    validate_pcm_byte_shape(source, observed, word_bytes, channels)?;
    compare_pcm_words(
        source,
        observed,
        word_bytes,
        channels,
        source_order,
        observed_order,
    )
}

fn pcm_word_bytes(width: PcmWordWidth) -> usize {
    match width {
        PcmWordWidth::F32 => 4,
        PcmWordWidth::F64 => 8,
    }
}

fn validate_pcm_byte_shape(
    source: &[u8],
    observed: &[u8],
    word_bytes: usize,
    channels: std::num::NonZeroU16,
) -> Result<(), String> {
    if source.len() != observed.len() {
        return Err(format!(
            "byte length mismatch: observed {}, source {}",
            observed.len(),
            source.len()
        ));
    }
    if !source
        .len()
        .is_multiple_of(word_bytes * usize::from(channels.get()))
    {
        return Err("PCM buffer ends with an incomplete interleaved frame".into());
    }
    Ok(())
}

fn compare_pcm_words(
    source: &[u8],
    observed: &[u8],
    word_bytes: usize,
    channels: std::num::NonZeroU16,
    source_order: PcmByteOrder,
    observed_order: PcmByteOrder,
) -> Result<(), String> {
    let channels = usize::from(channels.get());
    for (sample, (want, got)) in source
        .chunks_exact(word_bytes)
        .zip(observed.chunks_exact(word_bytes))
        .enumerate()
    {
        let want = pcm_word(want, source_order);
        let got = pcm_word(got, observed_order);
        if got != want {
            return Err(format!(
                "frame {}, channel {}: observed {got:#x}, source {want:#x}",
                sample / channels,
                sample % channels
            ));
        }
    }
    Ok(())
}

fn pcm_word(bytes: &[u8], order: PcmByteOrder) -> u64 {
    let append_byte = |word, &byte| (word << 8) | u64::from(byte);
    match order {
        PcmByteOrder::Little => bytes.iter().rev().fold(0, append_byte),
        PcmByteOrder::Big => bytes.iter().fold(0, append_byte),
    }
}

/// Independent scan expectation for one planar PCM block.
///
/// This oracle scans in conceptual frame-major order directly from the test
/// input. It does not call the production scan implementation.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PcmNonFiniteScanExpectation {
    /// Frames in the block.
    pub frames: usize,
    /// Channels in the block.
    pub channels: usize,
    /// Number of NaN or signed-infinity samples.
    pub affected_samples: usize,
    /// First affected sample in frame-major order.
    pub first_sample: Option<NonFiniteSampleLocation>,
}

/// Independent detailed scan expectation for one planar PCM block.
///
/// The locations are ordered conceptually frame-major and include counts by
/// classification. This oracle does not call the production detailed scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcmNonFiniteDetailedScanExpectation {
    /// Bounded scan expectation.
    pub scan: PcmNonFiniteScanExpectation,
    /// Number of NaN samples.
    pub nan_samples: usize,
    /// Number of positive-infinity samples.
    pub positive_infinity_samples: usize,
    /// Number of negative-infinity samples.
    pub negative_infinity_samples: usize,
    /// Every affected frame/channel/kind in frame-major order.
    pub locations: Vec<NonFiniteSampleLocation>,
}

fn pcm_nonfinite_kind32(sample: f32) -> Option<NonFiniteSampleKind> {
    if sample.is_nan() {
        Some(NonFiniteSampleKind::Nan)
    } else if sample == f32::INFINITY {
        Some(NonFiniteSampleKind::PositiveInfinity)
    } else if sample == f32::NEG_INFINITY {
        Some(NonFiniteSampleKind::NegativeInfinity)
    } else {
        None
    }
}

fn pcm_nonfinite_kind64(sample: f64) -> Option<NonFiniteSampleKind> {
    if sample.is_nan() {
        Some(NonFiniteSampleKind::Nan)
    } else if sample == f64::INFINITY {
        Some(NonFiniteSampleKind::PositiveInfinity)
    } else if sample == f64::NEG_INFINITY {
        Some(NonFiniteSampleKind::NegativeInfinity)
    } else {
        None
    }
}

fn pcm_scan_nonfinite_oracle(
    len: usize,
    channels: usize,
    sample_kind: impl Fn(usize) -> Option<NonFiniteSampleKind>,
) -> Result<PcmNonFiniteDetailedScanExpectation, String> {
    if channels == 0 {
        return Err("channel count must be non-zero".into());
    }
    if len == 0 || !len.is_multiple_of(channels) {
        return Err("non-finite oracle input does not form whole frames".into());
    }
    let frames = len / channels;
    let mut scan = PcmNonFiniteScanExpectation {
        frames,
        channels,
        affected_samples: 0,
        first_sample: None,
    };
    let mut nan_samples = 0usize;
    let mut positive_infinity_samples = 0usize;
    let mut negative_infinity_samples = 0usize;
    let mut locations = Vec::new();
    for frame in 0..frames {
        for channel in 0..channels {
            let index = channel * frames + frame;
            if let Some(kind) = sample_kind(index) {
                scan.affected_samples += 1;
                if kind == NonFiniteSampleKind::Nan {
                    nan_samples += 1;
                } else if kind == NonFiniteSampleKind::PositiveInfinity {
                    positive_infinity_samples += 1;
                } else if kind == NonFiniteSampleKind::NegativeInfinity {
                    negative_infinity_samples += 1;
                } else {
                    return Err("unsupported non-finite sample kind".into());
                }
                let location = NonFiniteSampleLocation {
                    frame,
                    channel,
                    kind,
                };
                if scan.first_sample.is_none() {
                    scan.first_sample = Some(location);
                }
                locations.push(location);
            }
        }
    }
    Ok(PcmNonFiniteDetailedScanExpectation {
        scan,
        nan_samples,
        positive_infinity_samples,
        negative_infinity_samples,
        locations,
    })
}

/// Computes the independent non-finite scan expectation for channel-major
/// planar `f32` input.
///
/// # Errors
///
/// Returns a diagnostic for empty input, zero channels, or incomplete frames.
pub fn pcm_expect_nonfinite_scan(
    samples: &[f32],
    channels: usize,
) -> Result<PcmNonFiniteScanExpectation, String> {
    Ok(pcm_scan_nonfinite_oracle(samples.len(), channels, |index| {
        pcm_nonfinite_kind32(samples[index])
    })?
    .scan)
}

/// Computes the independent detailed non-finite scan expectation for
/// channel-major planar `f32` input.
///
/// # Errors
///
/// Returns a diagnostic for empty input, zero channels, or incomplete frames.
pub fn pcm_expect_nonfinite_detailed_scan_f32(
    samples: &[f32],
    channels: usize,
) -> Result<PcmNonFiniteDetailedScanExpectation, String> {
    pcm_scan_nonfinite_oracle(samples.len(), channels, |index| {
        pcm_nonfinite_kind32(samples[index])
    })
}

/// Computes the independent detailed non-finite scan expectation for
/// channel-major planar `f64` input.
///
/// # Errors
///
/// Returns a diagnostic for empty input, zero channels, or incomplete frames.
pub fn pcm_expect_nonfinite_detailed_scan_f64(
    samples: &[f64],
    channels: usize,
) -> Result<PcmNonFiniteDetailedScanExpectation, String> {
    pcm_scan_nonfinite_oracle(samples.len(), channels, |index| {
        pcm_nonfinite_kind64(samples[index])
    })
}

/// Independent expectation for a pre-DSP non-finite input boundary.
///
/// `samples` is `None` when `reject` suppresses the processing unit. When it
/// is `Some`, those are the input samples a stateful DSP kernel may consume.
#[derive(Clone, Debug)]
pub struct PcmNonFiniteInputExpectation {
    /// Independent scan of the original input.
    pub scan: PcmNonFiniteScanExpectation,
    /// Samples approved for stateful processing, or `None` for a rejected
    /// non-finite block.
    pub samples: Option<Vec<f32>>,
}

/// Computes the independent input-boundary expectation without using the
/// production boundary implementation.
///
/// # Errors
///
/// Returns a diagnostic for invalid shape, invalid replacement, or a policy
/// variant this oracle slice does not model.
pub fn pcm_expect_nonfinite_input(
    input: &[f32],
    channels: usize,
    policy: NonFinitePolicy,
    replacement: f32,
) -> Result<PcmNonFiniteInputExpectation, String> {
    let scan = pcm_expect_nonfinite_scan(input, channels)?;
    let samples = match policy {
        NonFinitePolicy::Propagate => Some(input.to_vec()),
        NonFinitePolicy::Reject => {
            if scan.affected_samples == 0 {
                Some(input.to_vec())
            } else {
                None
            }
        }
        NonFinitePolicy::Replace => {
            if !replacement.is_finite() {
                return Err("replacement must be finite".into());
            }
            Some(
                input
                    .iter()
                    .map(|sample| {
                        if sample.is_finite() {
                            *sample
                        } else {
                            replacement
                        }
                    })
                    .collect(),
            )
        }
        _ => return Err("unsupported non-finite policy".into()),
    };
    Ok(PcmNonFiniteInputExpectation { scan, samples })
}

/// Computes the independent terminal device-output expectation.
///
/// Unlike the pre-DSP input boundary, device output must always occupy the
/// callback frame count. A rejected affected block is therefore predetermined
/// positive-zero silence.
///
/// # Errors
///
/// Returns a diagnostic for invalid shape, invalid replacement, or a policy
/// variant this oracle slice does not model.
pub fn pcm_expect_nonfinite_device_output(
    input: &[f32],
    channels: usize,
    policy: NonFinitePolicy,
    replacement: f32,
) -> Result<Vec<f32>, String> {
    let scan = pcm_expect_nonfinite_scan(input, channels)?;
    if scan.affected_samples == 0 {
        return Ok(input.to_vec());
    }
    match policy {
        NonFinitePolicy::Propagate => Ok(input.to_vec()),
        NonFinitePolicy::Reject => Ok(vec![0.0; input.len()]),
        NonFinitePolicy::Replace => {
            if !replacement.is_finite() {
                return Err("replacement must be finite".into());
            }
            Ok(input
                .iter()
                .map(|sample| {
                    if sample.is_finite() {
                        *sample
                    } else {
                        replacement
                    }
                })
                .collect())
        }
        _ => Err("unsupported non-finite policy".into()),
    }
}

/// Scalar streaming-FIR reference for one block.
///
/// `history` is ordered oldest-to-newest and must have `taps.len() - 1`
/// entries. The returned history is the input tail that the next block must
/// use. This direct convolution is intentionally separate from the dispatched
/// production kernel.
///
/// # Errors
///
/// Returns a diagnostic for empty taps or a mismatched history length.
pub fn pcm_reference_fir_block(
    taps: &[f32],
    history: &[f32],
    input: &[f32],
) -> Result<(Vec<f32>, Vec<f32>), String> {
    if taps.is_empty() {
        return Err("FIR taps must be non-empty".into());
    }
    let delay = taps.len() - 1;
    if history.len() != delay {
        return Err(format!(
            "FIR history length mismatch: got {}, want {delay}",
            history.len()
        ));
    }
    let mut output = Vec::with_capacity(input.len());
    for n in 0..input.len() {
        let mut acc = 0.0f32;
        for (k, tap) in taps.iter().enumerate() {
            let x = if n >= k {
                input[n - k]
            } else {
                let back = k - n;
                if back <= history.len() {
                    history[history.len() - back]
                } else {
                    0.0
                }
            };
            acc += tap * x;
        }
        output.push(acc);
    }
    let mut next_history = history.to_vec();
    next_history.extend_from_slice(input);
    if next_history.len() > delay {
        next_history.drain(..next_history.len() - delay);
    }
    Ok((output, next_history))
}

/// Compares finite values bit-exactly while comparing NaN and infinities by
/// IEEE class rather than NaN payload.
///
/// # Errors
///
/// Returns the first mismatching index and values.
pub fn pcm_assert_f32_value_classes(observed: &[f32], expected: &[f32]) -> Result<(), String> {
    if observed.len() != expected.len() {
        return Err(format!(
            "length mismatch: observed {}, expected {}",
            observed.len(),
            expected.len()
        ));
    }
    for (index, (&got, &want)) in observed.iter().zip(expected).enumerate() {
        let matches = if got.is_nan() || want.is_nan() {
            got.is_nan() && want.is_nan()
        } else if got.is_infinite() || want.is_infinite() {
            got.is_infinite()
                && want.is_infinite()
                && got.is_sign_positive() == want.is_sign_positive()
        } else {
            got.to_bits() == want.to_bits()
        };
        if !matches {
            return Err(format!(
                "sample {index}: observed {got:?} ({:#x}), expected {want:?} ({:#x})",
                got.to_bits(),
                want.to_bits()
            ));
        }
    }
    Ok(())
}

/// Witness vocabulary for the fixed float-to-integer conversion policy.
///
/// This slice deliberately fixes the deterministic policy selected by the
/// existing WAV ADR. It is metadata for witnesses, not a caller-selectable
/// conversion-policy API.
pub const PCM_FLOAT_TO_INTEGER_POLICY: &str = "wav-adr-deterministic-v1:nan-to-positive-zero-amplitude;inf-and-out-of-range-saturate;round-half-away;no-dither";

/// Integer PCM destination format for fixed-policy conversion.
///
/// The output is the container-independent integer code. In particular,
/// `S24` is the signed 24-bit numeric range, not a packed three-byte wire
/// encoding. `U8` uses the WAV zero-amplitude code 128.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PcmIntegerFormat {
    /// Unsigned 8-bit integer code (`0..=255`, zero amplitude 128), rounded
    /// as the ADR's final `(x+1)*128` code.
    U8,
    /// Signed 16-bit integer code (`-32768..=32767`).
    S16,
    /// Signed 24-bit integer code (`-8388608..=8388607`).
    S24,
    /// Signed 32-bit integer code (`-2147483648..=2147483647`).
    S32,
}

/// Checks ordered binary32 → integer PCM conversion under the fixed WAV ADR policy.
///
/// `source` contains the original binary32 bit words and `observed` contains
/// the integer codes produced by the implementation under test. Both sequences
/// use frame-major interleaved order with `channels` channels per frame. The
/// independent reference decodes the IEEE fields as integers and applies
/// NaN→+0 amplitude, saturation, scaling, and target rounding without
/// executing the floating-point conversion under test. Signed targets round
/// the scaled amplitude half away from zero. U8 rounds the ADR's final
/// `(x+1)*128` code, so a negative half U8 quantum reaches zero amplitude.
///
/// # Errors
///
/// Returns a diagnostic on length mismatch, incomplete frames, or the first
/// differing frame/channel position.
pub fn pcm_assert_f32_to_integer(
    source: &[u32],
    observed: &[i32],
    target: PcmIntegerFormat,
    channels: std::num::NonZeroU16,
) -> Result<(), String> {
    assert_float_to_integer(source, observed, target, channels, |bits| {
        integer_reference32(bits, target)
    })
}

/// Checks ordered binary64 → integer PCM conversion under the fixed WAV ADR policy.
///
/// This applies the same mathematical conversion policy as
/// [`pcm_assert_f32_to_integer`] to binary64 input bit words.
///
/// # Errors
///
/// Returns a diagnostic on length mismatch, incomplete frames, or the first
/// differing frame/channel position.
pub fn pcm_assert_f64_to_integer(
    source: &[u64],
    observed: &[i32],
    target: PcmIntegerFormat,
    channels: std::num::NonZeroU16,
) -> Result<(), String> {
    assert_float_to_integer(source, observed, target, channels, |bits| {
        integer_reference64(bits, target)
    })
}

fn assert_float_to_integer<Source: Copy + std::fmt::LowerHex>(
    source: &[Source],
    observed: &[i32],
    target: PcmIntegerFormat,
    channels: std::num::NonZeroU16,
    reference: impl Fn(Source) -> i32,
) -> Result<(), String> {
    if source.len() != observed.len() {
        return Err(format!(
            "sample length mismatch: observed {}, source {}",
            observed.len(),
            source.len()
        ));
    }
    if !source.len().is_multiple_of(usize::from(channels.get())) {
        return Err("PCM integer conversion ends with an incomplete interleaved frame".into());
    }
    let channels = usize::from(channels.get());
    for (sample, (&input, &got)) in source.iter().zip(observed).enumerate() {
        let want = reference(input);
        if got != want {
            return Err(format!(
                "frame {}, channel {}: input {input:#x}, target {target:?}, observed {got}, expected {want}",
                sample / channels,
                sample % channels
            ));
        }
    }
    Ok(())
}

#[derive(Copy, Clone)]
struct FloatLayout {
    sign_bit: u64,
    fraction_bits: u32,
    exponent_bits: u32,
    exponent_bias: i32,
    one_bits: u64,
}

const F32_LAYOUT: FloatLayout = FloatLayout {
    sign_bit: 0x8000_0000,
    fraction_bits: 23,
    exponent_bits: 8,
    exponent_bias: 127,
    one_bits: 0x3f80_0000,
};

const F64_LAYOUT: FloatLayout = FloatLayout {
    sign_bit: 0x8000_0000_0000_0000,
    fraction_bits: 52,
    exponent_bits: 11,
    exponent_bias: 1023,
    one_bits: 0x3ff0_0000_0000_0000,
};

fn integer_reference32(bits: u32, target: PcmIntegerFormat) -> i32 {
    integer_reference(u64::from(bits), F32_LAYOUT, target)
}

fn integer_reference64(bits: u64, target: PcmIntegerFormat) -> i32 {
    integer_reference(bits, F64_LAYOUT, target)
}

fn integer_reference(bits: u64, layout: FloatLayout, target: PcmIntegerFormat) -> i32 {
    let negative = bits & layout.sign_bit != 0;
    let exponent_mask = (1_u64 << layout.exponent_bits) - 1;
    let fraction_mask = (1_u64 << layout.fraction_bits) - 1;
    let exponent = (bits >> layout.fraction_bits) & exponent_mask;
    let fraction = bits & fraction_mask;

    if exponent == exponent_mask {
        return if fraction == 0 {
            full_scale_code(target, negative)
        } else {
            zero_amplitude_code(target)
        };
    }
    let abs_bits = bits & !layout.sign_bit;
    if abs_bits >= layout.one_bits {
        return full_scale_code(target, negative);
    }
    if abs_bits == 0 {
        return zero_amplitude_code(target);
    }

    let fraction_bits = layout.fraction_bits;
    let (significand, exponent2) = if exponent == 0 {
        (
            fraction,
            1 - layout.exponent_bias
                - i32::try_from(fraction_bits).expect("fraction width fits i32"),
        )
    } else {
        (
            (1_u64 << fraction_bits) | fraction,
            i32::try_from(exponent).expect("exponent fits i32")
                - layout.exponent_bias
                - i32::try_from(fraction_bits).expect("fraction width fits i32"),
        )
    };
    let scale_exponent = scale_exponent(target);
    if target == PcmIntegerFormat::U8 {
        let rounded =
            rounded_scaled_signed_half_up(significand, exponent2, scale_exponent, negative);
        return i32::try_from((rounded + 128).clamp(0, 255)).expect("clamped code fits i32");
    }
    let magnitude = rounded_scaled_magnitude(significand, exponent2, scale_exponent);
    integer_code(target, negative, magnitude)
}

fn rounded_scaled_magnitude(significand: u64, exponent2: i32, scale_exponent: u32) -> u64 {
    let shift = exponent2 + i32::try_from(scale_exponent).expect("scale exponent fits i32");
    if shift >= 0 {
        // Inputs were clipped below one before this calculation. For the
        // widths supported here this shift is at most 7, so the shift is exact.
        return significand << shift;
    }
    let denominator_shift = u32::try_from(-shift).expect("positive shift magnitude fits u32");
    if denominator_shift >= 64 {
        return 0;
    }
    let truncated = significand >> denominator_shift;
    let remainder = significand & ((1_u64 << denominator_shift) - 1);
    let halfway = 1_u64 << (denominator_shift - 1);
    truncated + u64::from(remainder >= halfway)
}

fn rounded_scaled_signed_half_up(
    significand: u64,
    exponent2: i32,
    scale_exponent: u32,
    negative: bool,
) -> i64 {
    let shift = exponent2 + i32::try_from(scale_exponent).expect("scale exponent fits i32");
    if shift >= 0 {
        let magnitude = i64::try_from(significand << shift).expect("quantized magnitude fits i64");
        return if negative { -magnitude } else { magnitude };
    }
    let denominator_shift = u32::try_from(-shift).expect("positive shift magnitude fits u32");
    if denominator_shift >= 64 {
        return 0;
    }
    let signed = if negative {
        -i128::from(significand)
    } else {
        i128::from(significand)
    };
    let halfway = 1_i128 << (denominator_shift - 1);
    let rounded = (signed + halfway) >> denominator_shift;
    i64::try_from(rounded).expect("quantized code fits i64")
}

fn integer_code(target: PcmIntegerFormat, negative: bool, magnitude: u64) -> i32 {
    let magnitude = i64::try_from(magnitude).expect("quantized magnitude fits i64");
    let signed = if negative { -magnitude } else { magnitude };
    let (minimum, maximum) = match target {
        PcmIntegerFormat::S16 => (-32_768, 32_767),
        PcmIntegerFormat::S24 => (-8_388_608, 8_388_607),
        PcmIntegerFormat::S32 => (-2_147_483_648, 2_147_483_647),
        PcmIntegerFormat::U8 => unreachable!("U8 applies final-code rounding before this function"),
    };
    i32::try_from(signed.clamp(minimum, maximum)).expect("clamped code fits i32")
}

fn scale_exponent(target: PcmIntegerFormat) -> u32 {
    match target {
        PcmIntegerFormat::U8 => 7,
        PcmIntegerFormat::S16 => 15,
        PcmIntegerFormat::S24 => 23,
        PcmIntegerFormat::S32 => 31,
    }
}

fn zero_amplitude_code(target: PcmIntegerFormat) -> i32 {
    match target {
        PcmIntegerFormat::U8 => 128,
        PcmIntegerFormat::S16 | PcmIntegerFormat::S24 | PcmIntegerFormat::S32 => 0,
    }
}

fn full_scale_code(target: PcmIntegerFormat, negative: bool) -> i32 {
    match (target, negative) {
        (PcmIntegerFormat::U8, true) => 0,
        (PcmIntegerFormat::U8, false) => 255,
        (PcmIntegerFormat::S16, true) => -32_768,
        (PcmIntegerFormat::S16, false) => 32_767,
        (PcmIntegerFormat::S24, true) => -8_388_608,
        (PcmIntegerFormat::S24, false) => 8_388_607,
        (PcmIntegerFormat::S32, true) => -2_147_483_648,
        (PcmIntegerFormat::S32, false) => 2_147_483_647,
    }
}

/// Checks ordered binary32 → binary64 numeric conversion.
///
/// NaN inputs require a NaN output. Every other input must widen exactly,
/// including signed zeros, subnormals, and infinities.
///
/// # Errors
///
/// Returns a diagnostic on length mismatch or the first differing sample.
pub fn pcm_assert_f32_to_f64(source: &[u32], observed: &[u64]) -> Result<(), String> {
    assert_precision(source, observed, widen_f32_bits, is_nan64)
}

/// Checks ordered binary64 → binary32 numeric conversion.
///
/// NaN inputs require a NaN output. All other values follow IEEE 754
/// round-to-nearest, ties-to-even, including gradual underflow, signed
/// zero, and overflow to signed infinity.
///
/// # Errors
///
/// Returns a diagnostic on length mismatch or the first differing sample.
pub fn pcm_assert_f64_to_f32(source: &[u64], observed: &[u32]) -> Result<(), String> {
    assert_precision(source, observed, narrow_f64_bits, is_nan32)
}

fn assert_precision<Source: Copy + std::fmt::LowerHex, Target: Copy + Eq + std::fmt::LowerHex>(
    source: &[Source],
    observed: &[Target],
    expected: impl Fn(Source) -> Option<Target>,
    is_nan: impl Fn(Target) -> bool,
) -> Result<(), String> {
    if source.len() != observed.len() {
        return Err(format!(
            "sample length mismatch: observed {}, source {}",
            observed.len(),
            source.len()
        ));
    }
    for (sample, (&source, &got)) in source.iter().zip(observed).enumerate() {
        match expected(source) {
            Some(want) if got == want => {}
            None if is_nan(got) => {}
            Some(want) => {
                return Err(format!(
                    "sample {sample} ({source:#x}): observed {got:#x}, expected {want:#x}"
                ));
            }
            None => {
                return Err(format!(
                    "sample {sample} ({source:#x}): observed {got:#x}, expected NaN"
                ));
            }
        }
    }
    Ok(())
}

/// Describes one binary32 bit word for PCM witness output.
///
/// The classification inspects the integer exponent and fraction fields
/// directly, so witness formatting never depends on a floating-point
/// operation. The zero class does not distinguish the sign bit; the bits
/// printed beside it carry that information.
#[must_use]
pub fn pcm_describe_f32_bits(bits: u32) -> String {
    let class = classify_float_bits(
        u64::from((bits >> 23) & 0xff),
        u64::from(bits & 0x007f_ffff),
        0xff,
        22,
    );
    format!("f32 {bits:#010x} {class}")
}

/// Describes one binary64 bit word for PCM witness output.
///
/// The classification inspects integer fields directly for the same
/// reason as [`pcm_describe_f32_bits`].
#[must_use]
pub fn pcm_describe_f64_bits(bits: u64) -> String {
    let class = classify_float_bits(
        (bits >> 52) & 0x7ff,
        bits & 0x000f_ffff_ffff_ffff,
        0x7ff,
        51,
    );
    format!("f64 {bits:#018x} {class}")
}

fn classify_float_bits(
    exponent: u64,
    fraction: u64,
    max_exponent: u64,
    quiet_bit: u32,
) -> &'static str {
    match (exponent, fraction) {
        (0, 0) => "zero",
        (0, _) => "subnormal",
        (e, 0) if e == max_exponent => "infinity",
        (e, f) if e == max_exponent && f & (1 << quiet_bit) == 0 => "sNaN",
        (e, _) if e == max_exponent => "qNaN",
        _ => "normal",
    }
}

const F32_INFINITY: u32 = 0x7f80_0000;
const F64_INFINITY: u64 = 0x7ff0_0000_0000_0000;
const F32_FRACTION_MASK: u32 = 0x007f_ffff;
const F64_FRACTION_MASK: u64 = 0x000f_ffff_ffff_ffff;

fn is_nan32(bits: u32) -> bool {
    bits & 0x7fff_ffff > F32_INFINITY
}

fn is_nan64(bits: u64) -> bool {
    bits & 0x7fff_ffff_ffff_ffff > F64_INFINITY
}

// None represents a NaN class expectation. Finite expectations are computed
// with integer fields so the reference never executes the conversion under test.
fn widen_f32_bits(bits: u32) -> Option<u64> {
    let sign = u64::from(bits & 0x8000_0000) << 32;
    let exponent = u64::from((bits >> 23) & 0xff);
    let fraction = bits & F32_FRACTION_MASK;
    match exponent {
        255 => (fraction == 0).then_some(sign | F64_INFINITY),
        0 if fraction == 0 => Some(sign),
        0 => {
            // Move the subnormal's leading one to the implicit-bit position.
            let shift = fraction.leading_zeros() - 8;
            let normalized = (fraction << shift) & F32_FRACTION_MASK;
            let exponent = 1023 - 126 - u64::from(shift);
            Some(sign | (exponent << 52) | (u64::from(normalized) << 29))
        }
        _ => Some(sign | ((exponent + (1023 - 127)) << 52) | (u64::from(fraction) << 29)),
    }
}

fn narrow_f64_bits(bits: u64) -> Option<u32> {
    let sign = if bits >> 63 == 0 { 0 } else { 0x8000_0000 };
    let exponent = i32::try_from((bits >> 52) & 0x7ff).expect("11-bit exponent fits i32");
    let fraction = bits & F64_FRACTION_MASK;
    let unbiased = exponent - 1023;
    let magnitude = match exponent {
        2047 if fraction != 0 => return None,
        2047 => F32_INFINITY,
        // Binary64 zeros and subnormals are all below half a binary32 ulp at zero.
        0 => 0,
        _ if unbiased > 127 => F32_INFINITY,
        _ if unbiased < -150 => 0,
        _ => {
            // For subnormal destinations, round once on the 2^-149 grid.
            let significand = (1 << 52) | fraction;
            let subnormal_shift = (-126 - unbiased).max(0);
            let shift = 29 + subnormal_shift;
            let truncated = significand >> shift;
            let halfway = 1_u64 << (shift - 1);
            let remainder = significand & ((halfway << 1) - 1);
            let round_up = remainder > halfway || (remainder == halfway && truncated & 1 != 0);
            // The rounded significand includes the hidden bit for normals.
            // Adding it propagates a carry into the exponent (even to infinity).
            let exponent_base = (unbiased + 126).max(0).unsigned_abs() << 23;
            let rounded = u32::try_from(truncated + u64::from(round_up))
                .expect("rounded binary32 significand fits u32");
            exponent_base + rounded
        }
    };
    Some(sign | magnitude)
}

/// Independent reference PCM block generated directly from the fixture
/// spec — does **not** call [`PcmFixture::fill`] or
/// [`PcmFixture::sample_at`].
///
/// Transcendental patterns (`Sine`/`Sweep`) use libm `f64::sin` and
/// must be compared with [`PcmCompare::AbsEpsilon`]; all other
/// patterns are exact and may use [`PcmCompare::Exact`].
///
/// # Panics
///
/// Never for validated fixtures; unvalidated `period_frames == 0`
/// yields `0.0` (mirroring the generator's guard).
#[must_use]
pub fn pcm_reference_block(
    fixture: &PcmFixture,
    start_frame: u64,
    frames: u32,
    channel: u16,
) -> Vec<f32> {
    let rate = f64::from(fixture.sample_rate.get());
    (0..frames)
        .map(|i| {
            let frame = start_frame.wrapping_add(u64::from(i));
            ref_sample(&fixture.pattern, rate, channel, frame)
        })
        .collect()
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "independent IEEE-754 reference implementation; same narrowing spec"
)]
fn ref_sample(pattern: &PcmPattern, rate: f64, channel: u16, frame: u64) -> f32 {
    match *pattern {
        PcmPattern::Silence => 0.0,
        PcmPattern::Constant { value } => value,
        PcmPattern::Impulse {
            period_frames,
            amplitude,
        } => {
            let p = u64::from(period_frames);
            if p != 0 && frame.is_multiple_of(p) {
                amplitude
            } else {
                0.0
            }
        }
        PcmPattern::Ramp {
            amplitude,
            period_frames,
        } => {
            let p = u64::from(period_frames);
            if p == 0 {
                return 0.0;
            }
            let phase = (frame % p) as f64 / p as f64;
            (f64::from(amplitude) * (phase * 2.0 - 1.0)) as f32
        }
        PcmPattern::Square {
            amplitude,
            period_frames,
        } => {
            let p = u64::from(period_frames);
            if p == 0 {
                return 0.0;
            }
            let phase = (frame % p) as f64 / p as f64;
            if phase < 0.5 { amplitude } else { -amplitude }
        }
        PcmPattern::Sine { freq_hz, amplitude } => {
            // Independent path: direct f64 phase + libm sin.
            let turns = frame as f64 * freq_hz / rate + f64::from(channel) / 16.0;
            let phase = turns - turns.floor();
            let x = phase * std::f64::consts::TAU - std::f64::consts::PI;
            (x.sin() * f64::from(amplitude)) as f32
        }
        PcmPattern::Sweep {
            f0_hz,
            f1_hz,
            duration_frames,
            amplitude,
        } => {
            let d = duration_frames as f64;
            let t = frame as f64;
            let turns = if duration_frames == 0 || t <= d {
                let k = if duration_frames == 0 {
                    0.0
                } else {
                    (f1_hz - f0_hz) / (2.0 * d)
                };
                (f0_hz * t + k * t * t) / rate
            } else {
                let sweep_turns = (f0_hz * d + (f1_hz - f0_hz) * d / 2.0) / rate;
                sweep_turns + f1_hz * (t - d) / rate
            } + f64::from(channel) / 16.0;
            let phase = turns - turns.floor();
            let x = phase * std::f64::consts::TAU - std::f64::consts::PI;
            (x.sin() * f64::from(amplitude)) as f32
        }
        PcmPattern::Noise { seed, amplitude } => {
            // Independent re-implementation of the same spec: a
            // different mixer (FNV-1a-style fold) is NOT equivalent, so
            // the oracle re-implements the documented splitmix64 spec
            // in separate code — catching generator bugs, not spec drift.
            let h = oracle_mix(seed, channel, frame);
            let unit = ((h >> 40) as f64) * (1.0 / 8_388_608.0) - 1.0;
            (unit * f64::from(amplitude)) as f32
        }
    }
}

/// Oracle-side re-implementation of the noise hash spec — same
/// splitmix64 rounds, independently written.
fn oracle_mix(seed: u64, channel: u16, frame: u64) -> u64 {
    let mut x = seed
        ^ frame.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ u64::from(channel).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Expected play-through MIDI trace, computed independently: cues are
/// sorted by `(position_ticks, source_sequence)` with the oracle's own
/// position→tick conversion, then each event inside
/// `[0, total_frames)` is expected at engine frame `position_ticks`
/// (play-from-0, one tick per frame, no commands).
///
/// Does **not** call `TransportPlanBuilder`, `TransportScheduler` or
/// `SpanSink`. Only valid for scenarios run with `Play` at frame 0 and
/// no transport commands — command scripts are covered by receipt/fault
/// assertions and [`midi_trace_invariants_hold`].
///
/// `total_frames` bounds delivery: events at or beyond it are not
/// expected; negative positions never fire.
#[must_use]
pub fn midi_expected_playthrough(
    frame_base: TimeBase,
    cues: &[MidiCue],
    total_frames: u64,
) -> Vec<MidiTraceEntry> {
    let mut keyed: Vec<(i64, u64, MidiEvent)> = cues
        .iter()
        .filter_map(|cue| {
            cue.position
                .convert_exact(frame_base)
                .map(|t| (t.value(), cue.source_sequence, cue.event))
        })
        .collect();
    keyed.sort_by_key(|(ticks, seq, _)| (*ticks, *seq));
    keyed
        .into_iter()
        .filter_map(|(ticks, seq, event)| {
            let frame = u64::try_from(ticks).ok()?;
            (frame < total_frames).then_some((ticks, frame, seq, event))
        })
        .map(|(ticks, frame, seq, event)| MidiTraceEntry {
            frame: EngineFrame::new(ClockEpochId::new(0), frame),
            position_ticks: ticks,
            occurrence: LoopOccurrence::new(0),
            source_sequence: seq,
            event,
        })
        .collect()
}

/// Structural invariants every recorded [`crate::midi::MidiTrace`]
/// must satisfy, independent of scenario specifics:
///
/// - entries are ordered by non-decreasing `(frame, source_sequence)`
///   within the same occurrence (delivery is span-ordered);
/// - `position_ticks` equals the event's plan position (checked by the
///   caller against the plan — not repeated here);
/// - frames never decrease across entries.
#[must_use]
pub fn midi_trace_frames_monotonic(entries: &[MidiTraceEntry]) -> bool {
    entries.windows(2).all(|w| {
        w[0].frame.frame() < w[1].frame.frame()
            || (w[0].frame.frame() == w[1].frame.frame()
                && w[0].source_sequence <= w[1].source_sequence)
    })
}

/// Returns true when `trace.entries()` equals `expected` entry-for-entry
/// on `(frame, position_ticks, occurrence, source_sequence, event)`.
#[must_use]
pub fn midi_trace_eq(trace_entries: &[MidiTraceEntry], expected: &[MidiTraceEntry]) -> bool {
    trace_entries.len() == expected.len()
        && trace_entries.iter().zip(expected.iter()).all(|(a, b)| {
            a.frame == b.frame
                && a.position_ticks == b.position_ticks
                && a.occurrence == b.occurrence
                && a.source_sequence == b.source_sequence
                && a.event == b.event
        })
}

/// A `MediaTime` helper kept for oracle callers constructing cue
/// positions without importing media-core directly.
#[must_use]
pub fn media_time(value: i64, base: TimeBase) -> MediaTime {
    MediaTime::new(value, base)
}

/// Convenience re-export of the MIDI payload type for oracle callers.
pub type OracleMidiEvent = MidiEvent;
