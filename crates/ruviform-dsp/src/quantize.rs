//! Explicit final-output quantization; never used by the default WAV conversion.
use ruviform_media_core::{Error, Result};

/// Counts are per interleaved sample, not per frame. They may overlap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuantizeCounts {
    pub input_outside_unit: usize,
    pub saturated: usize,
}

/// Deterministic triangular dither before nearest-even S16 quantization.
/// Use the absolute destination frame after trimming/latency compensation,
/// and the same channel order and count for every block of a render.
#[derive(Clone, Copy, Debug)]
pub struct TpdfS16V1(u64);

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "only the top 53 bits enter the conversion"
)]
fn uniform(z: u64) -> f64 {
    (mix(z) >> 11) as f64 * (1. / 9_007_199_254_740_992.)
}

impl TpdfS16V1 {
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Dither once, in integer-LSB units. A successful result is ready to
    /// serialize as i16, not to be passed through another float encoder.
    /// Errors leave the caller's output untouched. No allocation or locking.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "round to an integral value and saturate explicitly"
    )]
    pub fn quantize_into(
        &self,
        first: u64,
        channels: u16,
        interleaved: &[f32],
        out: &mut [i16],
    ) -> Result<QuantizeCounts> {
        let width = usize::from(channels);
        if width == 0 || interleaved.len() != out.len() || !out.len().is_multiple_of(width) {
            return Err(Error::InvalidValue("shape"));
        }
        if let Some(offset) = (out.len() / width).checked_sub(1) {
            let offset = u64::try_from(offset).map_err(|_| Error::InvalidValue("overflow"))?;
            first
                .checked_add(offset)
                .ok_or(Error::InvalidValue("overflow"))?;
        }
        if interleaved.iter().any(|x| !x.is_finite()) {
            return Err(Error::InvalidValue("nonfinite"));
        }
        let mut counts = QuantizeCounts::default();
        for (index, (src, dst)) in (first..=u64::MAX).zip(
            interleaved
                .chunks_exact(width)
                .zip(out.chunks_exact_mut(width)),
        ) {
            for (channel, (&x, y)) in (1..=u64::from(channels)).zip(src.iter().zip(dst)) {
                let key = mix(self
                    .0
                    .wrapping_add(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(channel)));
                let a = mix(index ^ key);
                let noise = uniform(a ^ 0x243f_6a88_85a3_08d3) - uniform(a ^ 0x1319_8a2e_0370_7344);
                let raw = (f64::from(x) * 32_768.0 + noise).round_ties_even();
                counts.input_outside_unit += usize::from(x.abs() > 1.);
                counts.saturated += usize::from(!(-32_768.0..=32_767.0).contains(&raw));
                *y = raw.clamp(-32_768., 32_767.) as i16;
            }
        }
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;

    #[test]
    fn tpdf_reference_and_partition() {
        let pcm = vec![0.; 131_072];
        for (seed, expected, different) in [
            (0, [16_287, 98_447, 16_338], 26_523),
            (1, [16_448, 98_266, 16_358], 26_752),
        ] {
            let q = TpdfS16V1::new(seed);
            let mut out = vec![0; pcm.len()];
            assert_eq!(
                assert_no_alloc(|| q.quantize_into(0, 2, &pcm, &mut out)).unwrap(),
                QuantizeCounts::default()
            );
            if seed == 0 {
                assert_eq!(
                    &out[..16],
                    &[0, 1, 0, 0, 0, 0, -1, 0, 0, 0, 0, 0, -1, -1, 0, 0]
                );
            }
            assert_eq!(
                [-1, 0, 1].map(|v| out.iter().filter(|&&s| s == v).count()),
                expected
            );
            assert_eq!(
                out.as_chunks::<2>()
                    .0
                    .iter()
                    .filter(|v| v[0] != v[1])
                    .count(),
                different
            );
            for frames in [1, 257, 2048] {
                let mut split = vec![9; out.len()];
                for start in (0..65_536).step_by(frames).rev() {
                    let region = 2 * start..2 * (start + frames).min(65_536);
                    assert_no_alloc(|| {
                        q.quantize_into(start as u64, 2, &pcm[region.clone()], &mut split[region])
                    })
                    .unwrap();
                }
                assert_eq!(split, out);
            }
        }
    }
    #[test]
    fn atomic_limits_and_saturation() {
        let q = TpdfS16V1::new(u64::MAX);
        for (first, width, src) in [
            (0, 0, [0.; 2]),
            (0, 3, [0.; 2]),
            (u64::MAX, 1, [0.; 2]),
            (0, 2, [0., f32::NAN]),
            (0, 2, [0., f32::INFINITY]),
            (0, 2, [0., f32::NEG_INFINITY]),
        ] {
            let mut out = [123; 2];
            assert!(assert_no_alloc(|| q.quantize_into(first, width, &src, &mut out)).is_err());
            assert_eq!(out, [123; 2]);
        }
        assert!(q.quantize_into(0, 2, &[0.], &mut [0; 2]).is_err());
        assert_eq!(
            q.quantize_into(u64::MAX, 1, &[], &mut []).unwrap(),
            QuantizeCounts::default()
        );
        let mut out = [0; 4];
        let counts = q
            .quantize_into(u64::MAX, 4, &[f32::MAX, f32::MIN, 1., -1.], &mut out)
            .unwrap();
        assert_eq!(&out[..3], &[i16::MAX, i16::MIN, i16::MAX]);
        assert!(matches!(out[3], i16::MIN | -32_767));
        assert_eq!(counts.input_outside_unit, 2);
        assert!((2..=4).contains(&counts.saturated));
    }
}
