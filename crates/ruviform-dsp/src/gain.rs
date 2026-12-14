//! Absolute-position gain pairs. Both fills validate the whole request
//! before writing and need no allocation or previous block state.
use ruviform_media_core::{Error, Result};

/// Linear amplitude or equal-power crossfade (no peak normalization).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FadeLaw {
    Linear,
    EqualPower,
}

impl FadeLaw {
    fn pair(self, t: f64) -> [f64; 2] {
        let pair = [1.0 - t, t];
        match self {
            Self::Linear => pair,
            Self::EqualPower if t <= 0.0 || t >= 1.0 => pair,
            Self::EqualPower => pair.map(|x| (x * std::f64::consts::FRAC_PI_2).sin()),
        }
    }
}

/// The start is fully outgoing; the end is fully incoming.
#[derive(Clone, Copy, Debug)]
pub struct FadeSpan {
    start: i64,
    end: i64,
    law: FadeLaw,
}

impl FadeSpan {
    /// Reject zero/negative spans and spans beyond exact f64 integer precision.
    pub fn new(start: i64, end: i64, law: FadeLaw) -> Result<Self> {
        if !(1..=1_i128 << 53).contains(&(i128::from(end) - i128::from(start))) {
            return Err(Error::InvalidValue("span"));
        }
        Ok(Self { start, end, law })
    }

    /// Evaluate [outgoing, incoming], clamped at the endpoints.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "interior offsets and length are at most 2^53"
    )]
    pub fn gains_at(&self, frame: i64) -> [f64; 2] {
        if frame <= self.start {
            return [1., 0.];
        }
        if frame >= self.end {
            return [0., 1.];
        }
        self.law
            .pair((frame - self.start) as f64 / (self.end - self.start) as f64)
    }

    /// Fill both coefficient arrays, leaving both intact on size/range errors.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "single rounding to destination sample type"
    )]
    pub fn fill_pair(&self, first: i64, out: &mut [f32], incoming: &mut [f32]) -> Result<()> {
        if out.len() != incoming.len() {
            return Err(Error::InvalidValue("shape"));
        }
        if let Some(last) = out.len().checked_sub(1) {
            let offset = i64::try_from(last).map_err(|_| Error::InvalidValue("overflow"))?;
            first
                .checked_add(offset)
                .ok_or(Error::InvalidValue("overflow"))?;
        }
        for ((a, b), frame) in out.iter_mut().zip(incoming).zip(first..=i64::MAX) {
            let [x, y] = self.gains_at(frame);
            *a = x as f32;
            *b = y as f32;
        }
        Ok(())
    }
}

/// Equal-power mono pan coefficients from -1 (left) to +1 (right).
/// This is not stereo balance. Invalid inputs leave destinations intact.
#[expect(
    clippy::cast_possible_truncation,
    reason = "single rounding to destination sample type"
)]
pub fn fill_mono_pan(pan: &[f32], left: &mut [f32], right: &mut [f32]) -> Result<()> {
    if left.len() != pan.len() || right.len() != pan.len() {
        return Err(Error::InvalidValue("shape"));
    }
    if pan.iter().any(|x| !(-1.0..=1.0).contains(x)) {
        return Err(Error::InvalidValue("pan"));
    }
    for ((a, b), &p) in left.iter_mut().zip(right).zip(pan) {
        let [x, y] = FadeLaw::EqualPower.pair(f64::midpoint(1.0, f64::from(p)));
        *a = x as f32;
        *b = y as f32;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    #[test]
    fn absolute_and_partitioned() {
        for law in [FadeLaw::Linear, FadeLaw::EqualPower] {
            let fade = FadeSpan::new(-4, 4, law).unwrap();
            let mut a = [0.; 9];
            let mut b = [0.; 9];
            assert_no_alloc(|| fade.fill_pair(-4, &mut a, &mut b)).unwrap();
            let mut c = [0.; 9];
            let mut d = [0.; 9];
            let late = FadeSpan::new(i64::MAX - 8, i64::MAX, law).unwrap();
            for range in [0..1, 1..4, 4..8, 8..9] {
                let first = i64::MAX - 8 + i64::try_from(range.start).unwrap();
                assert_no_alloc(|| late.fill_pair(first, &mut c[range.clone()], &mut d[range]))
                    .unwrap();
            }
            assert_eq!(a.map(f32::to_bits), c.map(f32::to_bits));
            assert_eq!(b.map(f32::to_bits), d.map(f32::to_bits));
            assert_eq!(fade.gains_at(-5).map(f64::to_bits), [1.0_f64.to_bits(), 0]);
            for (i, (&l, &r)) in a.iter().zip(&b).enumerate() {
                if law == FadeLaw::Linear {
                    assert_eq!((l + r).to_bits(), 1.0_f32.to_bits());
                    assert_eq!(
                        r.to_bits(),
                        (f32::from(u8::try_from(i).unwrap()) / 8.).to_bits()
                    );
                } else {
                    assert!((l * l + r * r - 1.).abs() < 2e-7);
                    let expected = [
                        0.,
                        0.195_090_32,
                        0.382_683_43,
                        0.555_570_23,
                        std::f64::consts::FRAC_1_SQRT_2,
                        0.831_469_61,
                        0.923_879_53,
                        0.980_785_28,
                        1.,
                    ];
                    assert!((f64::from(r) - expected[i]).abs() < 5e-8);
                }
            }
            assert_eq!((a[4] - b[4]).to_bits(), 0);
            if law == FadeLaw::EqualPower {
                assert!((a[4] + b[4] - std::f32::consts::SQRT_2).abs() < 2e-7);
            }
        }
    }
    #[test]
    fn pan_and_rejections() {
        let mut l = [9.; 3];
        let mut r = [8.; 3];
        for x in [f32::NAN, f32::INFINITY, -1.01, 1.01] {
            assert!(assert_no_alloc(|| fill_mono_pan(&[-1., 0., x], &mut l, &mut r)).is_err());
        }
        assert!(fill_mono_pan(&[1.; 2], &mut l, &mut r).is_err());
        let f = FadeSpan::new(-1, 1, FadeLaw::Linear).unwrap();
        assert!(f.fill_pair(i64::MAX, &mut l, &mut r).is_err());
        assert!(f.fill_pair(0, &mut l, &mut r[..2]).is_err());
        f.fill_pair(i64::MAX, &mut [], &mut []).unwrap();
        for (a, b) in [(0, 0), (1, 0), (i64::MIN, i64::MAX), (0, (1 << 53) + 1)] {
            assert!(FadeSpan::new(a, b, FadeLaw::Linear).is_err());
        }
        assert_eq!(l.map(f32::to_bits), [9.0_f32.to_bits(); 3]);
        assert_eq!(r.map(f32::to_bits), [8.0_f32.to_bits(); 3]);
        assert_no_alloc(|| fill_mono_pan(&[-1., 0., 1.], &mut l, &mut r)).unwrap();
        assert_eq!(
            l.map(f32::to_bits),
            [1., std::f32::consts::FRAC_1_SQRT_2, 0.].map(f32::to_bits)
        );
        assert_eq!(
            r.map(f32::to_bits),
            [0., std::f32::consts::FRAC_1_SQRT_2, 1.].map(f32::to_bits)
        );
    }
}
