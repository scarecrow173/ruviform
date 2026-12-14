//! Linked peak compression with a preselected main or external detector.

/// Detector input, fixed at preparation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Detector {
    Main,
    Sidechain { channels: usize },
}

/// Attack and release specify the time to halve the envelope error.
/// Zero is instantaneous. Threshold is a linear amplitude.
#[derive(Clone, Copy, Debug)]
pub struct CompressorSpec {
    pub main_channels: usize,
    pub detector: Detector,
    pub max_frames: usize,
    pub threshold: f64,
    pub ratio: f64,
    pub attack_half_frames: u32,
    pub release_half_frames: u32,
}

/// Invalid specification, buffer extent, or channel-major sample index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CompressorError {
    Invalid(&'static str),
    Nonfinite { input: &'static str, index: usize },
}

/// Zero lookahead, hard knee, no makeup gain or clipping.
pub struct LinkedCompressor {
    spec: CompressorSpec,
    attack: f64,
    release: f64,
    exponent: f64,
    envelope: f64,
}

fn smoothing(half: u32) -> f64 {
    if half == 0 {
        0.
    } else {
        (-1. / f64::from(half)).exp2()
    }
}

fn validate(input: &'static str, samples: &[f32]) -> Result<(), CompressorError> {
    if let Some(index) = samples.iter().position(|v| !v.is_finite()) {
        return Err(CompressorError::Nonfinite { input, index });
    }
    Ok(())
}

impl LinkedCompressor {
    /// Prepare off the callback thread.
    ///
    /// # Errors
    /// Rejects unsupported detector widths, frame bounds or gain curves.
    pub fn prepare(spec: CompressorSpec) -> Result<Self, CompressorError> {
        let channels_ok =
            |n: usize| (1..=64).contains(&n) && n.checked_mul(spec.max_frames).is_some();
        if spec.max_frames == 0 {
            return Err(CompressorError::Invalid("max_frames"));
        }
        if !channels_ok(spec.main_channels) {
            return Err(CompressorError::Invalid("main_channels"));
        }
        if let Detector::Sidechain { channels } = spec.detector
            && !channels_ok(channels)
        {
            return Err(CompressorError::Invalid("channels"));
        }
        if !(1. / 16_777_216.0..=1.).contains(&spec.threshold) {
            return Err(CompressorError::Invalid("threshold"));
        }
        if !(1.0..=100.).contains(&spec.ratio) {
            return Err(CompressorError::Invalid("ratio"));
        }
        Ok(Self {
            spec,
            attack: smoothing(spec.attack_half_frames),
            release: smoothing(spec.release_half_frames),
            exponent: spec.ratio.recip() - 1.,
            envelope: 0.,
        })
    }

    /// Reset detector history.
    pub fn reset(&mut self) {
        self.envelope = 0.;
    }

    /// Process tightly packed channel planes. No per-block allocation.
    ///
    /// # Errors
    /// Rejects missing/extra key, invalid lengths and non-finite PCM
    /// before modifying history or writing any output sample.
    pub fn process(
        &mut self,
        main: &[f32],
        key: Option<&[f32]>,
        out: &mut [f32],
    ) -> Result<(), CompressorError> {
        let channels = self.spec.main_channels;
        let frames = main.len() / channels;
        if frames == 0 || frames > self.spec.max_frames || main.len() != frames * channels {
            return Err(CompressorError::Invalid("main"));
        }
        if out.len() != main.len() {
            return Err(CompressorError::Invalid("out"));
        }
        let detector = match (self.spec.detector, key) {
            (Detector::Main, None) => main,
            (Detector::Sidechain { channels }, Some(k)) if k.len() == channels * frames => k,
            _ => return Err(CompressorError::Invalid("key")),
        };
        validate("main", main)?;
        if let Some(k) = key {
            validate("key", k)?;
        }
        for t in 0..frames {
            let peak = detector
                .chunks_exact(frames)
                .map(|plane| f64::from(plane[t]).abs())
                .fold(0., f64::max);
            let a = if peak > self.envelope {
                self.attack
            } else {
                self.release
            };
            self.envelope = a * self.envelope + (1. - a) * peak;
            let gain = if self.envelope <= self.spec.threshold || self.exponent == 0. {
                1.
            } else {
                (self.envelope / self.spec.threshold).powf(self.exponent)
            };
            for i in (t..main.len()).step_by(frames) {
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "PCM output is f32; linked gain cannot exceed one"
                )]
                let sample = if gain < 1. {
                    (f64::from(main[i]) * gain) as f32
                } else {
                    main[i]
                };
                out[i] = sample;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    const SPEC: CompressorSpec = CompressorSpec {
        main_channels: 2,
        detector: Detector::Sidechain { channels: 2 },
        max_frames: 5,
        threshold: 0.25,
        ratio: 2.,
        attack_half_frames: 1,
        release_half_frames: 1,
    };

    #[test]
    fn linked_sidechain_split_and_reset() {
        let mut c = LinkedCompressor::prepare(SPEC).unwrap();
        let x = [1., 1., 1., 1., 1., -0.5, -0.5, -0.5, -0.5, -0.5];
        let key = [0., 1., 0., 0., 0., 0., 0., 1., 0., 0.];
        let mut y = [0.; 10];
        assert_no_alloc(|| c.process(&x, Some(&key), &mut y)).unwrap();
        for (i, want) in [
            1.,
            std::f64::consts::FRAC_1_SQRT_2,
            0.577_350_27,
            0.816_496_58,
            1.,
        ]
        .into_iter()
        .enumerate()
        {
            assert!((f64::from(y[i]) - want).abs() < 2e-6);
            assert_eq!(y[i + 5].to_bits(), (-0.5 * y[i]).to_bits());
        }
        c.reset();
        for (i, n) in [(0, 2), (2, 1), (3, 2)] {
            let planar = |data: &[f32]| [&data[i..i + n], &data[5 + i..5 + i + n]].concat();
            let mut z = vec![0.; 2 * n];
            let (main_block, key_block) = (planar(&x), planar(&key));
            assert_no_alloc(|| c.process(&main_block, Some(&key_block), &mut z)).unwrap();
            assert!(
                z.iter()
                    .zip(planar(&y))
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }

    #[test]
    fn distinct_half_times_main_and_unity() {
        let spec = CompressorSpec {
            attack_half_frames: 0,
            detector: Detector::Main,
            ..SPEC
        };
        let mut c = LinkedCompressor::prepare(spec).unwrap();
        let mut y = [0.; 2];
        c.process(&[1., -0.5], None, &mut y).unwrap();
        assert_eq!(y.map(f32::to_bits), [0.5f32, -0.25].map(f32::to_bits));
        c.process(&[0.; 2], None, &mut y).unwrap();
        assert_eq!(c.envelope.to_bits(), 0.5f64.to_bits());
        c.process(&[0.; 2], None, &mut y).unwrap();
        assert_eq!(c.envelope.to_bits(), 0.25f64.to_bits());
        c.process(&[0.25, -0.], None, &mut y).unwrap();
        assert_eq!(y.map(f32::to_bits), [0.25f32, -0.].map(f32::to_bits));
        assert!(c.process(&[1.; 2], Some(&[0.]), &mut y).is_err());
        let mut unity = LinkedCompressor::prepare(CompressorSpec { ratio: 1., ..spec }).unwrap();
        unity.process(&[4., -0.], None, &mut y).unwrap();
        assert_eq!(y.map(f32::to_bits), [4f32, -0.].map(f32::to_bits));
    }

    #[test]
    fn transactional_rejections() {
        let spec = CompressorSpec {
            detector: Detector::Sidechain { channels: 1 },
            ..SPEC
        };
        let mut c = LinkedCompressor::prepare(spec).unwrap();
        let mut control = LinkedCompressor::prepare(spec).unwrap();
        let probe = |d: &mut LinkedCompressor, key: f32| {
            let mut y = [0.; 2];
            d.process(&[4., -2.], Some(&[key]), &mut y).unwrap();
            y.map(f32::to_bits)
        };
        assert_eq!(probe(&mut c, 1.), probe(&mut control, 1.));
        let history = c.envelope.to_bits();
        let key = Some([0., 0.].as_slice());
        for (main, k) in [
            ([].as_slice(), key),
            (&[1.; 4], None),
            (&[1.; 4], Some([1.].as_slice())),
            (&[1., 2., 3., f32::NAN], key),
            (&[1.; 4], Some([1., f32::INFINITY].as_slice())),
            (&[1.; 12], key),
        ] {
            let mut y = [7.; 4];
            assert!(assert_no_alloc(|| c.process(main, k, &mut y)).is_err());
            assert_eq!(history, c.envelope.to_bits());
            assert_eq!(y.map(f32::to_bits), [7f32.to_bits(); 4]);
        }
        let result = probe(&mut c, 0.);
        assert_eq!(result, probe(&mut control, 0.));
        assert!(f32::from_bits(result[0]) > 1.);
        for bad in [
            CompressorSpec {
                main_channels: 65,
                ..SPEC
            },
            CompressorSpec {
                threshold: f64::NAN,
                ..SPEC
            },
            CompressorSpec {
                ratio: f64::INFINITY,
                ..SPEC
            },
            CompressorSpec {
                max_frames: usize::MAX,
                ..SPEC
            },
            CompressorSpec {
                detector: Detector::Sidechain { channels: 0 },
                ..SPEC
            },
        ] {
            assert!(LinkedCompressor::prepare(bad).is_err());
        }
    }
}
