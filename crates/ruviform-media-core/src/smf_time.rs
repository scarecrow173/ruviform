//! Standard MIDI File division and sample-independent SMPTE ticks.
//! Pure integer operations; allocation-free. Metrical ticks require a tempo map.
use crate::{MediaTime, Ppqn, Rounding, TimeBase};

/// Checked SMF division word. The high-bit discriminator cannot be forged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmfDivision(u16);

/// A non-metrical tick grid with the original signed rate code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmpteDivision {
    code: i8,
    ticks_per_frame: u8,
}

/// Outcome of an explicit tick conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmfTicks {
    /// Nonnegative tick value representable by `MediaTime`.
    pub tick: u64,
    /// True only if no rounding was necessary.
    pub exact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SmfTimeError {
    InvalidDivision,
    Negative,
    Inexact,
    Overflow,
}

impl SmfDivision {
    /// Parse the host-order value of a big-endian SMF word.
    pub fn from_raw(raw: u16) -> Result<Self, SmfTimeError> {
        let [hi, lo] = raw.to_be_bytes();
        if (1..=0x7fff).contains(&raw)
            || (matches!(i8::from_be_bytes([hi]), -24 | -25 | -29 | -30) && lo != 0)
        {
            Ok(Self(raw))
        } else {
            Err(SmfTimeError::InvalidDivision)
        }
    }
    /// PPQN exceeding the SMF 15-bit field is rejected, never truncated.
    pub fn metrical(ppqn: Ppqn) -> Result<Self, SmfTimeError> {
        let raw = ppqn.ticks_per_quarter();
        if raw > 0x7fff {
            return Err(SmfTimeError::InvalidDivision);
        }
        Ok(Self(raw))
    }
    #[must_use]
    pub const fn to_raw(self) -> u16 {
        self.0
    }
    #[must_use]
    pub fn ppqn(self) -> Option<Ppqn> {
        (self.0 <= 0x7fff).then(|| Ppqn::new(self.0).ok()).flatten()
    }
    /// Only SMPTE mode exposes a tempo-independent conversion.
    #[must_use]
    pub fn smpte(self) -> Option<SmpteDivision> {
        let [hi, ticks_per_frame] = self.0.to_be_bytes();
        (hi >= 128).then_some(SmpteDivision {
            code: i8::from_be_bytes([hi]),
            ticks_per_frame,
        })
    }
}

impl SmpteDivision {
    #[must_use]
    pub const fn rate_code(self) -> i8 {
        self.code
    }
    #[must_use]
    pub const fn ticks_per_frame(self) -> u8 {
        self.ticks_per_frame
    }
    /// Seconds per tick. Code -29 uses 30000/1001; no label subtraction.
    ///
    /// # Panics
    /// Only if the private nonzero rate or ticks-per-frame invariant is violated.
    #[must_use]
    pub fn tick_base(self) -> TimeBase {
        let (n, d) = if self.code == -29 {
            (1001, 30000)
        } else {
            (1, u32::from(self.code.unsigned_abs()))
        };
        TimeBase::new(n, d * u32::from(self.ticks_per_frame)).expect("validated SMPTE grid")
    }
    pub fn to_media(self, tick: u64) -> Result<MediaTime, SmfTimeError> {
        Ok(MediaTime::new(
            i64::try_from(tick).map_err(|_| SmfTimeError::Overflow)?,
            self.tick_base(),
        ))
    }
    /// Require exact conversion unless rounding is explicitly requested.
    pub fn from_media(
        self,
        time: MediaTime,
        rounding: Option<Rounding>,
    ) -> Result<SmfTicks, SmfTimeError> {
        if time.value() < 0 {
            return Err(SmfTimeError::Negative);
        }
        let base = self.tick_base();
        if let Some(t) = time.convert_exact(base) {
            return Ok(SmfTicks {
                tick: t.value().unsigned_abs(),
                exact: true,
            });
        }
        // Nonnegative i64 times two u32 factors fits u128. Check the
        // rational range before rounding; never saturate a large input.
        let n = u128::from(time.value().unsigned_abs())
            * u128::from(time.base().numerator())
            * u128::from(base.denominator());
        let d = u128::from(time.base().denominator()) * u128::from(base.numerator());
        if n > i64::MAX as u128 * d {
            return Err(SmfTimeError::Overflow);
        }
        let t = time
            .convert(base, rounding.ok_or(SmfTimeError::Inexact)?)
            .map_err(|_| SmfTimeError::Overflow)?;
        Ok(SmfTicks {
            tick: t.value().unsigned_abs(),
            exact: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_division_word() {
        let mut counts = [0; 3];
        for raw in 0..=u16::MAX {
            let [hi, lo] = raw.to_be_bytes();
            let result = SmfDivision::from_raw(raw);
            if (1..32768).contains(&raw) {
                let div = result.unwrap();
                assert_eq!(div.to_raw(), raw);
                assert_eq!(SmfDivision::metrical(div.ppqn().unwrap()), Ok(div));
                assert!(div.smpte().is_none());
                counts[0] += 1;
            } else if [0xe8, 0xe7, 0xe3, 0xe2].contains(&hi) && lo != 0 {
                let div = result.unwrap();
                assert_eq!(div.to_raw(), raw);
                assert!(div.ppqn().is_none());
                let sd = div.smpte().unwrap();
                let (ticks, seconds) = if hi == 0xe3 {
                    (30000, 1001)
                } else {
                    (256 - u64::from(hi), 1)
                };
                let time = sd.to_media(ticks * u64::from(lo)).unwrap();
                assert_eq!(
                    time.convert_exact(TimeBase::new(1, 1).unwrap())
                        .unwrap()
                        .value(),
                    seconds
                );
                counts[1] += 1;
            } else {
                assert_eq!(result, Err(SmfTimeError::InvalidDivision));
                counts[2] += 1;
            }
        }
        assert_eq!(counts, [32767, 1020, 31749]);
        assert!(SmfDivision::metrical(Ppqn::new(0xe350).unwrap()).is_err());
    }
    #[test]
    fn offsets_and_exactness() {
        let grid = SmfDivision::from_raw(0xe750).unwrap().smpte().unwrap();
        let ms = MediaTime::new(1001, TimeBase::new(1, 1000).unwrap());
        let df = SmfDivision::from_raw(0xe350).unwrap().smpte().unwrap();
        assert_no_alloc::assert_no_alloc(|| {
            assert_eq!(
                df.from_media(ms, None),
                Ok(SmfTicks {
                    tick: 2400,
                    exact: true
                })
            );
            assert_eq!(
                df.to_media(2400).unwrap().convert_exact(ms.base()),
                Some(ms)
            );
            for (n, expected) in [
                (1, [0, 1, 0]),
                (3, [1, 2, 2]),
                (5, [2, 3, 2]),
                (7, [3, 4, 4]),
            ] {
                let t = MediaTime::new(n, TimeBase::new(1, 4000).unwrap());
                assert_eq!(grid.from_media(t, None), Err(SmfTimeError::Inexact));
                for (mode, tick) in [Rounding::Floor, Rounding::Ceil, Rounding::NearestEven]
                    .into_iter()
                    .zip(expected)
                {
                    assert_eq!(
                        grid.from_media(t, Some(mode)),
                        Ok(SmfTicks { tick, exact: false })
                    );
                }
            }
            for tick in [0, i64::MAX as u64] {
                assert_eq!(
                    grid.from_media(grid.to_media(tick).unwrap(), None),
                    Ok(SmfTicks { tick, exact: true })
                );
            }
            assert_eq!(grid.to_media(1 << 63), Err(SmfTimeError::Overflow));
            assert_eq!(
                grid.from_media(MediaTime::new(-1, ms.base()), Some(Rounding::Ceil)),
                Err(SmfTimeError::Negative)
            );
            assert_eq!(
                grid.from_media(
                    MediaTime::new(i64::MAX - 1, TimeBase::new(2, 3).unwrap()),
                    None
                ),
                Err(SmfTimeError::Overflow)
            );
        });
    }
}
