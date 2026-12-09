//! Bounded non-finite PCM inspection and policy application.
//!
//! The helpers in this module are mechanism only: they scan planar PCM in
//! frame-major order, classify NaN and signed infinities, and apply the
//! caller-selected [`NonFinitePolicy`]. Product meanings such as validity,
//! provenance, transport state, or xrun handling remain with consumers.

use ruviform_audio_core::{NonFinitePolicy, NonFiniteSampleKind, NonFiniteSampleLocation};
use ruviform_media_core::{Error, Result};

/// Bounded scan result for one planar PCM block.
///
/// `first_sample` is the first non-finite sample in frame-major order
/// (`frame` outer, `channel` inner), not necessarily the first in the planar
/// memory layout.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct NonFiniteScan {
    /// Number of frames in the scanned block.
    pub frames: usize,
    /// Number of channels in the scanned block.
    pub channels: usize,
    /// Number of NaN or signed-infinity samples found.
    pub non_finite_samples: usize,
    /// First affected frame/channel and classification in frame-major order.
    pub first_sample: Option<NonFiniteSampleLocation>,
}

/// Policy application failure.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy`, allocation-free.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NonFiniteApplyError {
    /// The sample count is not a non-empty whole number of frames for the
    /// declared channel count.
    InvalidShape,
    /// The configured replacement value is not finite.
    InvalidReplacement,
    /// The policy variant is not implemented by this version of the mechanism.
    UnsupportedPolicy,
    /// The block was rejected. The scan is included so the caller can report
    /// count and first location without scanning again.
    Rejected {
        /// Bounded scan result that caused the rejection.
        scan: NonFiniteScan,
    },
}

impl core::fmt::Display for NonFiniteApplyError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidShape => f.write_str("PCM samples do not form whole frames"),
            Self::InvalidReplacement => f.write_str("non-finite replacement value"),
            Self::UnsupportedPolicy => f.write_str("unsupported non-finite policy"),
            Self::Rejected { scan } => write!(
                f,
                "PCM block rejected after {} non-finite samples",
                scan.non_finite_samples
            ),
        }
    }
}

impl core::error::Error for NonFiniteApplyError {}

fn validate_shape(len: usize, channels: usize) -> Result<usize> {
    if channels == 0 || len == 0 || !len.is_multiple_of(channels) {
        return Err(Error::InvalidValue("pcm_shape"));
    }
    Ok(len / channels)
}

fn kind32(sample: f32) -> Option<NonFiniteSampleKind> {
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

fn kind64(sample: f64) -> Option<NonFiniteSampleKind> {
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

fn scan_samples(
    len: usize,
    channels: usize,
    sample_kind: impl Fn(usize) -> Option<NonFiniteSampleKind>,
) -> Result<NonFiniteScan> {
    let frames = validate_shape(len, channels)?;
    let mut scan = NonFiniteScan {
        frames,
        channels,
        non_finite_samples: 0,
        first_sample: None,
    };
    for frame in 0..frames {
        for channel in 0..channels {
            let index = channel * frames + frame;
            if let Some(kind) = sample_kind(index) {
                scan.non_finite_samples += 1;
                if scan.first_sample.is_none() {
                    scan.first_sample = Some(NonFiniteSampleLocation {
                        frame,
                        channel,
                        kind,
                    });
                }
            }
        }
    }
    Ok(scan)
}

/// Scans a channel-major planar `f32` block without modifying it.
///
/// # Errors
///
/// [`Error::InvalidValue`] when `channels` is zero, the block is empty, or
/// the sample count is not divisible by `channels`.
///
/// **RT contract:** RT-suitable — bounded by `frames × channels`, no
/// allocation, blocking, I/O, or formatting.
pub fn scan_planar_f32(samples: &[f32], channels: usize) -> Result<NonFiniteScan> {
    scan_samples(samples.len(), channels, |index| kind32(samples[index]))
}

/// Scans a channel-major planar `f64` block without modifying it.
///
/// # Errors
///
/// [`Error::InvalidValue`] when `channels` is zero, the block is empty, or
/// the sample count is not divisible by `channels`.
///
/// **RT contract:** RT-suitable — bounded by `frames × channels`, no
/// allocation, blocking, I/O, or formatting.
pub fn scan_planar_f64(samples: &[f64], channels: usize) -> Result<NonFiniteScan> {
    scan_samples(samples.len(), channels, |index| kind64(samples[index]))
}

/// Applies `policy` to a channel-major planar `f32` block in place.
///
/// `Propagate` leaves the samples unchanged. `Reject` leaves them unchanged
/// and returns [`NonFiniteApplyError::Rejected`] when the scan is non-empty.
/// `Replace` writes `replacement` into every non-finite sample position and
/// requires `replacement` itself to be finite.
///
/// # Errors
///
/// [`NonFiniteApplyError::InvalidShape`], [`NonFiniteApplyError::InvalidReplacement`],
/// or [`NonFiniteApplyError::Rejected`] according to the input and policy.
///
/// **RT contract:** RT-suitable — bounded by `frames × channels`, no
/// allocation, blocking, I/O, or formatting.
pub fn apply_policy_planar_f32(
    samples: &mut [f32],
    channels: usize,
    policy: NonFinitePolicy,
    replacement: f32,
) -> core::result::Result<NonFiniteScan, NonFiniteApplyError> {
    let scan = scan_planar_f32(samples, channels).map_err(|_| NonFiniteApplyError::InvalidShape)?;
    match policy {
        NonFinitePolicy::Propagate => Ok(scan),
        NonFinitePolicy::Reject => {
            if scan.non_finite_samples == 0 {
                Ok(scan)
            } else {
                Err(NonFiniteApplyError::Rejected { scan })
            }
        }
        NonFinitePolicy::Replace => {
            if !replacement.is_finite() {
                return Err(NonFiniteApplyError::InvalidReplacement);
            }
            for sample in samples.iter_mut() {
                if !sample.is_finite() {
                    *sample = replacement;
                }
            }
            Ok(scan)
        }
        _ => Err(NonFiniteApplyError::UnsupportedPolicy),
    }
}

/// Applies `policy` to a channel-major planar `f64` block in place.
///
/// # Errors
///
/// [`NonFiniteApplyError::InvalidShape`], [`NonFiniteApplyError::InvalidReplacement`],
/// or [`NonFiniteApplyError::Rejected`] according to the input and policy.
///
/// **RT contract:** RT-suitable — bounded by `frames × channels`, no
/// allocation, blocking, I/O, or formatting.
pub fn apply_policy_planar_f64(
    samples: &mut [f64],
    channels: usize,
    policy: NonFinitePolicy,
    replacement: f64,
) -> core::result::Result<NonFiniteScan, NonFiniteApplyError> {
    let scan = scan_planar_f64(samples, channels).map_err(|_| NonFiniteApplyError::InvalidShape)?;
    match policy {
        NonFinitePolicy::Propagate => Ok(scan),
        NonFinitePolicy::Reject => {
            if scan.non_finite_samples == 0 {
                Ok(scan)
            } else {
                Err(NonFiniteApplyError::Rejected { scan })
            }
        }
        NonFinitePolicy::Replace => {
            if !replacement.is_finite() {
                return Err(NonFiniteApplyError::InvalidReplacement);
            }
            for sample in samples.iter_mut() {
                if !sample.is_finite() {
                    *sample = replacement;
                }
            }
            Ok(scan)
        }
        _ => Err(NonFiniteApplyError::UnsupportedPolicy),
    }
}

/// Prepared input for one DSP call after non-finite policy inspection.
///
/// `samples` is the input slice to pass to stateful processing. `scan`
/// always describes the original input before substitution. `replaced` is
/// true when the slice refers to prepared scratch containing replacements.
///
/// **RT contract:** RT-suitable — borrowed data, no ownership or allocation.
#[derive(Debug)]
pub struct NonFiniteInput<'a> {
    /// Samples approved for stateful processing under the selected policy.
    pub samples: &'a [f32],
    /// Scan of the original input.
    pub scan: NonFiniteScan,
    /// Whether `samples` is replacement scratch rather than the original input.
    pub replaced: bool,
}

/// Prepared non-finite input boundary for a streaming planar-`f32` DSP stage.
///
/// The boundary owns replacement scratch allocated at prepare time. A stage
/// calls [`inspect`](Self::inspect) before advancing its state. On
/// [`NonFinitePolicy::Reject`], a non-finite block returns an error before the
/// stage is driven, so the stage's output and history are not advanced by that
/// input. On [`NonFinitePolicy::Replace`], stateful processing receives finite
/// substitute samples. On [`NonFinitePolicy::Propagate`], it receives the
/// original samples.
///
/// **RT contract:** [`prepare`](Self::prepare) is non-RT only because it
/// allocates scratch. [`inspect`](Self::inspect) is RT-suitable: bounded by
/// `frames × channels`, allocation-free, non-blocking, and performs no I/O or
/// formatting.
pub struct NonFiniteStageBoundary {
    policy: NonFinitePolicy,
    replacement: f32,
    channels: usize,
    scratch: Vec<f32>,
}

impl NonFiniteStageBoundary {
    /// Prepares a boundary for blocks of at most `max_frames` frames.
    ///
    /// `replacement` is part of the boundary configuration and must be finite
    /// even when the selected policy does not use it. Zero is the conventional
    /// RT substitute; other finite values are caller-selected.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidValue`] when `channels` or `max_frames` is zero, the
    /// scratch size overflows, or `replacement` is not finite.
    pub fn prepare(
        policy: NonFinitePolicy,
        replacement: f32,
        channels: usize,
        max_frames: usize,
    ) -> Result<Self> {
        if channels == 0 {
            return Err(Error::InvalidValue("channels"));
        }
        if max_frames == 0 {
            return Err(Error::InvalidValue("max_frames"));
        }
        if !replacement.is_finite() {
            return Err(Error::InvalidValue("replacement"));
        }
        let len = channels
            .checked_mul(max_frames)
            .ok_or(Error::InvalidValue("scratch_len"))?;
        Ok(Self {
            policy,
            replacement,
            channels,
            scratch: vec![0.0; len],
        })
    }

    /// Inspects one block and returns the samples approved for processing.
    ///
    /// The input must be channel-major planar with this boundary's channel
    /// count and no more frames than `max_frames` passed to
    /// [`prepare`](Self::prepare).
    ///
    /// # Errors
    ///
    /// [`NonFiniteApplyError::InvalidShape`] for an empty, overlong, or
    /// incomplete-frame input; [`NonFiniteApplyError::Rejected`] when the
    /// selected policy rejects a non-finite block. Rejection returns before
    /// any replacement scratch is exposed for processing.
    pub fn inspect<'a>(
        &'a mut self,
        input: &'a [f32],
    ) -> core::result::Result<NonFiniteInput<'a>, NonFiniteApplyError> {
        if input.len() > self.scratch.len() {
            return Err(NonFiniteApplyError::InvalidShape);
        }
        let scan =
            scan_planar_f32(input, self.channels).map_err(|_| NonFiniteApplyError::InvalidShape)?;
        match self.policy {
            NonFinitePolicy::Propagate => Ok(NonFiniteInput {
                samples: input,
                scan,
                replaced: false,
            }),
            NonFinitePolicy::Reject => {
                if scan.non_finite_samples == 0 {
                    Ok(NonFiniteInput {
                        samples: input,
                        scan,
                        replaced: false,
                    })
                } else {
                    Err(NonFiniteApplyError::Rejected { scan })
                }
            }
            NonFinitePolicy::Replace => {
                if scan.non_finite_samples == 0 {
                    return Ok(NonFiniteInput {
                        samples: input,
                        scan,
                        replaced: false,
                    });
                }
                let scratch = &mut self.scratch[..input.len()];
                scratch.copy_from_slice(input);
                for sample in scratch.iter_mut() {
                    if !sample.is_finite() {
                        *sample = self.replacement;
                    }
                }
                Ok(NonFiniteInput {
                    samples: scratch,
                    scan,
                    replaced: true,
                })
            }
            _ => Err(NonFiniteApplyError::UnsupportedPolicy),
        }
    }
}

#[cfg(test)]
mod tests {
    use assert_no_alloc::assert_no_alloc;
    use ruviform_audio_core::NonFiniteSampleKind;

    use super::*;
    use crate::FirFilter;

    #[test]
    fn scan_reports_first_frame_major_position_and_count() {
        // 3 frames, 2 channels. Planar memory order is [ch0 f0..f2, ch1 f0..f2].
        let samples = [1.0, f32::NAN, 0.5, f32::INFINITY, 0.25, f32::NEG_INFINITY];
        let scan = scan_planar_f32(&samples, 2).unwrap();
        assert_eq!(scan.frames, 3);
        assert_eq!(scan.channels, 2);
        assert_eq!(scan.non_finite_samples, 3);
        let first = scan.first_sample.unwrap();
        assert_eq!(first.frame, 0);
        assert_eq!(first.channel, 1);
        assert_eq!(first.kind, NonFiniteSampleKind::PositiveInfinity);
    }

    #[test]
    fn propagate_leaves_input_unchanged() {
        let original = [1.0, f32::NAN, f32::INFINITY, -2.0];
        let mut samples = original;
        let scan =
            apply_policy_planar_f32(&mut samples, 1, NonFinitePolicy::Propagate, 0.0).unwrap();
        assert_eq!(scan.non_finite_samples, 2);
        assert_eq!(samples[1].to_bits(), original[1].to_bits());
        assert_eq!(samples[2].to_bits(), original[2].to_bits());
    }

    #[test]
    fn reject_leaves_input_unchanged_and_reports_scan() {
        let original = [1.0, f32::NAN, 2.0, f32::NEG_INFINITY];
        let mut samples = original;
        let err =
            apply_policy_planar_f32(&mut samples, 1, NonFinitePolicy::Reject, 0.0).unwrap_err();
        let NonFiniteApplyError::Rejected { scan } = err else {
            panic!("expected rejection");
        };
        assert_eq!(scan.non_finite_samples, 2);
        assert_eq!(samples[1].to_bits(), original[1].to_bits());
        assert_eq!(samples[3].to_bits(), original[3].to_bits());
    }

    #[test]
    fn replace_writes_finite_substitute_and_preserves_finite_samples() {
        let mut samples = [1.0, f32::NAN, 2.0, f32::INFINITY];
        let scan = apply_policy_planar_f32(&mut samples, 1, NonFinitePolicy::Replace, 0.0).unwrap();
        assert_eq!(scan.non_finite_samples, 2);
        assert_eq!(samples, [1.0, 0.0, 2.0, 0.0]);
        assert_eq!(samples[1].to_bits(), 0.0f32.to_bits());
    }

    #[test]
    fn reject_boundary_prevents_fir_history_advance() {
        let mut boundary =
            NonFiniteStageBoundary::prepare(NonFinitePolicy::Reject, 0.0, 1, 4).unwrap();
        let mut filter = FirFilter::prepare(&[1.0, 2.0], 4).unwrap();
        let rejected = [0.0, 0.0, f32::INFINITY, 5.0];
        assert!(matches!(
            boundary.inspect(&rejected),
            Err(NonFiniteApplyError::Rejected { .. })
        ));

        // If the rejected block had entered the FIR, its final 5.0 would add
        // 10.0 to the first output of the next block.
        let next = [0.0, 0.0, 0.0, 0.0];
        let input = boundary.inspect(&next).unwrap();
        let mut out = [0.0; 4];
        filter.process(&mut out, input.samples).unwrap();
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn replace_boundary_advances_fir_history_with_substitute() {
        let mut boundary =
            NonFiniteStageBoundary::prepare(NonFinitePolicy::Replace, 0.0, 1, 4).unwrap();
        let mut filter = FirFilter::prepare(&[1.0, 2.0], 4).unwrap();
        let first = [0.0, 0.0, 0.0, f32::NAN];
        let input = boundary.inspect(&first).unwrap();
        assert!(input.replaced);
        let mut out1 = [0.0; 4];
        filter.process(&mut out1, input.samples).unwrap();
        assert_eq!(out1, [0.0; 4]);

        let next = [0.0, 0.0, 0.0, 0.0];
        let input = boundary.inspect(&next).unwrap();
        let mut out2 = [0.0; 4];
        filter.process(&mut out2, input.samples).unwrap();
        assert_eq!(out2, [0.0; 4]);
    }

    #[test]
    fn propagate_boundary_allows_nan_into_fir_history() {
        let mut boundary =
            NonFiniteStageBoundary::prepare(NonFinitePolicy::Propagate, 0.0, 1, 4).unwrap();
        let mut filter = FirFilter::prepare(&[1.0, 2.0], 4).unwrap();
        let first = [0.0, 0.0, 0.0, f32::NAN];
        let input = boundary.inspect(&first).unwrap();
        assert!(!input.replaced);
        let mut out1 = [0.0; 4];
        filter.process(&mut out1, input.samples).unwrap();
        assert!(out1[3].is_nan());

        let next = [0.0, 0.0, 0.0, 0.0];
        let input = boundary.inspect(&next).unwrap();
        let mut out2 = [0.0; 4];
        filter.process(&mut out2, input.samples).unwrap();
        assert!(out2[0].is_nan(), "NaN must affect the next block");
    }

    #[test]
    fn rt_boundary_inspect_does_not_allocate() {
        let mut boundary =
            NonFiniteStageBoundary::prepare(NonFinitePolicy::Replace, 0.0, 2, 4).unwrap();
        let input = [1.0, f32::NAN, 0.5, f32::INFINITY, 0.25, 0.5, 1.0, 2.0];
        assert_no_alloc(|| {
            let inspected = boundary.inspect(&input).unwrap();
            assert_eq!(inspected.scan.non_finite_samples, 2);
            assert!(inspected.samples.iter().all(|s| s.is_finite()));
        });
    }
}
