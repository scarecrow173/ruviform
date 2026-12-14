//! Offline waveform-similarity overlap-add. Input and output use the same sample rate.

#[derive(Clone, Copy, Debug)]
pub struct WsolaSpec {
    pub channels: usize,
    pub input_frames: usize,
    /// Consumption speed = input frames / output frames.
    pub speed_num: u64,
    pub speed_den: u64,
    pub half_window: usize,
    pub radius: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct StretchLimits {
    pub input_frames: usize,
    pub output_frames: usize,
    pub scratch_bytes: usize,
    /// Budget counts sample pairs across all channels, not window starts.
    pub sample_comparisons: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StretchError {
    Invalid(&'static str),
    Budget,
    Overflow,
    Nonfinite(usize),
}

#[derive(Clone, Copy, Debug)]
pub struct StretchReport {
    pub input_frames: usize,
    pub output_frames: usize,
    pub speed_num: u64,
    pub speed_den: u64,
    pub candidates_evaluated: usize,
    pub sample_comparisons: usize,
    pub scratch_bytes: usize,
    /// Unused positions of the last output hop (zero on the identity path).
    pub truncated_frames: usize,
    pub linked_channels: bool,
}

/// Offline, deterministic fixed-speed stretch. All channels share one source position.
pub struct WsolaPlan {
    spec: WsolaSpec,
    frames: usize,
    previous: Vec<f32>,
}

impl WsolaPlan {
    /// Admit input, output, logical scratch and worst-case search sizes.
    pub fn prepare(spec: WsolaSpec, limits: StretchLimits) -> Result<Self, StretchError> {
        let WsolaSpec {
            speed_num,
            speed_den,
            channels,
            input_frames,
            half_window,
            radius,
        } = spec;
        let (num, den) = (u128::from(speed_num), u128::from(speed_den));
        if num == 0 || den == 0 || num > 2 * den || den > 2 * num {
            return Err(StretchError::Invalid("speed"));
        }
        if !(1..=8).contains(&channels)
            || !(16..=4096).contains(&half_window)
            || radius > half_window
            || input_frames < 2 * half_window
        {
            return Err(StretchError::Invalid("dimensions"));
        }
        let frames = usize::try_from(
            (input_frames as u128)
                .checked_mul(den)
                .ok_or(StretchError::Overflow)?
                .div_ceil(num),
        )
        .map_err(|_| StretchError::Overflow)?;
        for size in [frames, input_frames] {
            let bytes = size
                .checked_mul(channels)
                .and_then(|n| n.checked_mul(size_of::<f32>()))
                .ok_or(StretchError::Overflow)?;
            if isize::try_from(bytes).is_err() {
                return Err(StretchError::Overflow);
            }
        }
        let scratch = if num == den {
            0
        } else {
            half_window * channels
        };
        let pairs = (frames.div_ceil(half_window) - 1)
            .checked_mul((2 * radius + 1) * scratch)
            .ok_or(StretchError::Overflow)?;
        if input_frames > limits.input_frames
            || frames > limits.output_frames
            || pairs > limits.sample_comparisons
            || scratch * size_of::<f32>() > limits.scratch_bytes
        {
            return Err(StretchError::Budget);
        }
        Ok(Self {
            spec,
            frames,
            previous: vec![0.; scratch],
        })
    }

    #[must_use]
    pub fn output_frames(&self) -> usize {
        self.frames
    }

    /// Render complete tightly packed channel planes. Errors leave dst intact.
    pub fn render_into(
        &mut self,
        src: &[f32],
        dst: &mut [f32],
    ) -> Result<StretchReport, StretchError> {
        self.render(src, dst, |_| {})
    }

    fn distance(&self, src: &[f32], start: usize) -> f64 {
        let mut error = 0.;
        for (prev, plane) in self
            .previous
            .chunks_exact(self.spec.half_window)
            .zip(src.chunks_exact(self.spec.input_frames))
        {
            for (a, b) in prev.iter().zip(&plane[start..]) {
                let diff = f64::from(*a) - f64::from(*b);
                error += diff * diff;
            }
        }
        error
    }

    fn render(
        &mut self,
        src: &[f32],
        dst: &mut [f32],
        mut position: impl FnMut(usize),
    ) -> Result<StretchReport, StretchError> {
        let WsolaSpec {
            speed_num,
            speed_den,
            channels,
            input_frames,
            half_window: hop,
            radius,
        } = self.spec;
        if src.len() != channels * input_frames || dst.len() != channels * self.frames {
            return Err(StretchError::Invalid("shape"));
        }
        if let Some(index) = src.iter().position(|v| !v.is_finite()) {
            return Err(StretchError::Nonfinite(index));
        }
        let mut report = StretchReport {
            input_frames,
            output_frames: self.frames,
            speed_num,
            speed_den,
            candidates_evaluated: 0,
            sample_comparisons: 0,
            scratch_bytes: self.previous.len() * size_of::<f32>(),
            truncated_frames: 0,
            linked_channels: true,
        };
        if speed_num == speed_den {
            dst.copy_from_slice(src);
            return Ok(report);
        }
        position(0);
        for ((prev, source), out) in self
            .previous
            .chunks_exact_mut(hop)
            .zip(src.chunks_exact(input_frames))
            .zip(dst.chunks_exact_mut(self.frames))
        {
            out[..hop].copy_from_slice(&source[..hop]);
            prev.copy_from_slice(&source[hop..2 * hop]);
        }
        let end = input_frames - 2 * hop;
        for k in (hop..self.frames).step_by(hop) {
            // For k < ceil(N*q/p), floor(k*p/q) < N. No cumulative phase drift.
            let center =
                usize::try_from((k as u128) * u128::from(speed_num) / u128::from(speed_den))
                    .expect("source position fits")
                    .min(end);
            let first = center.saturating_sub(radius);
            let last = (center + radius).min(end);
            let mut best = first;
            let mut score = (f64::INFINITY, usize::MAX);
            for start in first..=last {
                let candidate = (self.distance(src, start), start.abs_diff(center));
                if candidate < score {
                    best = start;
                    score = candidate;
                }
            }
            report.candidates_evaluated += last - first + 1;
            position(best);
            let count = hop.min(self.frames - k);
            report.truncated_frames = hop - count;
            for ((prev, source), out) in self
                .previous
                .chunks_exact_mut(hop)
                .zip(src.chunks_exact(input_frames))
                .zip(dst.chunks_exact_mut(self.frames))
            {
                for i in 0..count {
                    let a = f64::from(prev[i]);
                    let b = f64::from(source[best + i]);
                    #[expect(clippy::cast_precision_loss, reason = "window length bounded at 4096")]
                    let t = (i as f64) / (hop as f64);
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "single conversion back to PCM"
                    )]
                    let sample = ((1. - t) * a + t * b) as f32;
                    out[k + i] = sample;
                }
                prev.copy_from_slice(&source[best + hop..best + 2 * hop]);
            }
        }
        report.sample_comparisons = report.candidates_evaluated * hop * channels;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SPEC: WsolaSpec = WsolaSpec {
        channels: 2,
        input_frames: 48000,
        speed_num: 3,
        speed_den: 2,
        half_window: 256,
        radius: 128,
    };
    const LIMITS: StretchLimits = StretchLimits {
        input_frames: 48000,
        output_frames: 96000,
        scratch_bytes: 2048,
        sample_comparisons: 374 * 257 * 256 * 2,
    };

    #[test]
    fn anti_phase_tone_tracks_the_same_period_and_shift() {
        let cycle = (0u8..128)
            .map(|i| (std::f32::consts::TAU * f32::from(i) / 128.).sin())
            .collect::<Vec<_>>();
        let left = cycle.repeat(375);
        let src = left
            .iter()
            .copied()
            .chain(left.iter().map(|v| -v))
            .collect::<Vec<_>>();
        for (speed_num, speed_den, want) in [
            (1, 2, 96000),
            (1, 1, 48000),
            (3, 2, 32000),
            (7, 5, 34286),
            (2, 1, 24000),
        ] {
            let mut plan = WsolaPlan::prepare(
                WsolaSpec {
                    speed_num,
                    speed_den,
                    ..SPEC
                },
                LIMITS,
            )
            .unwrap();
            let mut positions = vec![];
            let mut dst = vec![0.; want * 2];
            let report = plan
                .render(&src, &mut dst, |start| positions.push(start))
                .unwrap();
            assert_eq!(report.output_frames, want);
            assert!(report.linked_channels);
            assert!(
                report.scratch_bytes <= LIMITS.scratch_bytes
                    && report.sample_comparisons <= LIMITS.sample_comparisons
            );
            eprintln!("{speed_num}/{speed_den}: {report:?}");
            if speed_num == 7 {
                assert_eq!(
                    &positions[..8],
                    &[0, 384, 768, 1024, 1408, 1792, 2176, 2560]
                );
            }
            if speed_num == speed_den {
                assert!(
                    src.iter()
                        .zip(&dst)
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
            }
            for i in 0..want {
                assert!((dst[i] - cycle[i % 128]).abs() < 2e-6);
                assert!((dst[i] + dst[i + want]).abs() < 2e-6);
            }
        }
    }

    #[test]
    fn silence_ties_impulses_and_repeat() {
        let spec = WsolaSpec {
            input_frames: 1024,
            ..SPEC
        };
        let mut plan = WsolaPlan::prepare(spec, LIMITS).unwrap();
        let mut dst = vec![0.; plan.output_frames() * 2];
        let mut positions = vec![];
        let mut src = vec![0.; 2048];
        let report = plan.render(&src, &mut dst, |j| positions.push(j)).unwrap();
        assert_eq!(positions, [0, 384, 512]);
        assert_eq!(report.truncated_frames, 85);
        for i in [255, 256, 257, 511, 512, 513, 1023] {
            src.fill(0.);
            src[i] = 1.;
            plan.render_into(&src, &mut dst).unwrap();
            let first = dst.clone();
            plan.render_into(&src, &mut dst).unwrap();
            assert!(
                first
                    .iter()
                    .zip(&dst)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
            assert!(dst[plan.output_frames()..].iter().all(|&v| v == 0.));
            assert!(dst.iter().all(|v| (0.0..=1.).contains(v)));
        }
        src.fill(0.25);
        plan.render_into(&src, &mut dst).unwrap();
        assert!(dst.iter().all(|v| v.to_bits() == 0.25f32.to_bits()));
        src[2047] = f32::NAN;
        assert!(matches!(
            plan.render_into(&src, &mut dst),
            Err(StretchError::Nonfinite(2047))
        ));
        assert!(plan.render_into(&src, &mut dst[1..]).is_err());
        assert!(dst.iter().all(|v| v.to_bits() == 0.25f32.to_bits()));
    }

    #[test]
    fn charge_before_scratch() {
        let spec = WsolaSpec {
            speed_num: 1,
            ..SPEC
        };
        for limits in [
            StretchLimits {
                input_frames: 47999,
                ..LIMITS
            },
            StretchLimits {
                output_frames: 95999,
                ..LIMITS
            },
            StretchLimits {
                scratch_bytes: 2047,
                ..LIMITS
            },
            StretchLimits {
                sample_comparisons: LIMITS.sample_comparisons - 1,
                ..LIMITS
            },
        ] {
            assert!(matches!(
                WsolaPlan::prepare(spec, limits),
                Err(StretchError::Budget)
            ));
        }
        for bad in [
            WsolaSpec {
                input_frames: 511,
                ..SPEC
            },
            WsolaSpec {
                speed_den: 0,
                ..SPEC
            },
            WsolaSpec {
                radius: 257,
                ..SPEC
            },
            WsolaSpec {
                speed_num: 5,
                ..SPEC
            },
            WsolaSpec {
                input_frames: usize::MAX,
                ..spec
            },
        ] {
            assert!(WsolaPlan::prepare(bad, LIMITS).is_err());
        }
    }
}
