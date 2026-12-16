//! Deterministic uniform sample-and-hold over a caller-owned integer clock.
//! No entropy, mutable cursor, clock reads, allocation or locks.

use core::num::NonZeroU64;

use crate::counter_mix::{mix64, unit_f64};

// Versioned domains for the mixer. These are part of the V1 bit law.
const HOLD_V1: u64 = 0x5256_4648_4f4c_4431;
const STREAM_V1: u64 = 0x9129_77a5_b4cd_e811;
const EPOCH_V1: u64 = 0xd7a3_8fcd_1b20_594f;

/// Explicit sample-and-hold coordinate. The caller chooses a clock
/// unit and resolves it before calling the DSP law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HoldCoordinate {
    /// Signed coordinate in the same units as the hold length.
    pub tick: i64,
    /// Explicit reset/continuity identity supplied by the caller.
    /// Replaying an old epoch reproduces its original samples.
    pub epoch: u64,
}

/// Stream separation for a sample-and-hold point. This is not a
/// stochastic independence or cryptographic guarantee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HoldStream {
    /// Consumers using the same seed, epoch, and cell share the value.
    Shared,
    /// Stable, nonzero caller-assigned key. Zero is reserved for Shared.
    Independent(NonZeroU64),
}

/// V1 of the uniform 53-bit sample-and-hold law.
///
/// Holds cover half-open Euclidean cells even at negative preroll:
/// with length 7, ticks -7 through -1 are cell -1. Same seed, epoch,
/// stream, and cell always map to the same binary64 result in [0, 1).
/// This law does not decide beat/frame conversion, transport restart,
/// seek/loop policy, entropy, or modulation ownership. A caller must
/// persist the relevant identity and select the epoch explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UniformHoldV1 {
    seed: u64,
    hold_ticks: NonZeroU64,
}

impl UniformHoldV1 {
    /// Construct the deterministic law. Zero is a valid seed; hold
    /// length cannot be zero.
    #[must_use]
    pub const fn new(seed: u64, hold_ticks: NonZeroU64) -> Self {
        Self { seed, hold_ticks }
    }

    /// Sample on demand, without allocation or state. Order,
    /// partitioning, and prior queries cannot change the result.
    #[must_use]
    pub fn sample_at(self, position: HoldCoordinate, stream: HoldStream) -> f64 {
        let cell = cell_index(position.tick, self.hold_ticks);
        let bits = u64::from_le_bytes(cell.to_le_bytes());
        let stream_id = match stream {
            HoldStream::Shared => 0,
            HoldStream::Independent(id) => id.get(),
        };
        let stream_key = mix64(stream_id ^ STREAM_V1);
        let seed_stream = mix64(mix64(self.seed ^ HOLD_V1) ^ stream_key);
        let epoch_key = mix64(seed_stream ^ mix64(position.epoch ^ EPOCH_V1));
        unit_f64(epoch_key ^ bits)
    }
}

fn cell_index(tick: i64, hold_ticks: NonZeroU64) -> i64 {
    if let Ok(width) = i64::try_from(hold_ticks.get()) {
        tick.div_euclid(width)
    } else {
        // Width >= 2^63: the entire signed domain meets just cells
        // -1 and 0, including i64::MIN when width equals 2^63.
        if tick < 0 { -1 } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use core::hint::black_box;

    use assert_no_alloc::assert_no_alloc;

    use super::{HoldCoordinate, HoldStream, UniformHoldV1, cell_index};
    use HoldStream::{Independent, Shared};
    use core::num::NonZeroU64;

    fn width(value: u64) -> NonZeroU64 {
        NonZeroU64::new(value).unwrap()
    }

    #[test]
    fn fixed_counter_vectors_and_negative_boundaries() {
        // Binary64 bit oracles derived independently from the integer
        // V1 law and the exact power-of-two denominator.
        let cases = [
            (0, 7, -8, 0, Shared, 0x3fee_3679_2ce4_5bc4),
            (0, 7, -7, 0, Shared, 0x3fe3_baef_7e99_170f),
            (0, 7, -1, 0, Shared, 0x3fe3_baef_7e99_170f),
            (0, 7, 0, 0, Shared, 0x3fd4_50b3_9b93_839e),
            (0, 7, 6, 0, Shared, 0x3fd4_50b3_9b93_839e),
            (0, 7, 7, 0, Shared, 0x3fd3_56f9_4c0a_ce30),
            (0, 7, 0, 1, Shared, 0x3fdd_775b_9643_607c),
            (0, 7, 0, 0, Independent(width(1)), 0x3fe5_e324_fa75_30eb),
            (1, 7, 0, 0, Shared, 0x3fd1_66bc_de79_72c0),
            (u64::MAX, 1, i64::MIN, 0, Shared, 0x3fdf_e233_bb3b_1ea0),
            (
                u64::MAX,
                1,
                i64::MAX,
                u64::MAX,
                Independent(width(u64::MAX)),
                0x3fe2_d002_ac53_93be,
            ),
            (0, u64::MAX, i64::MIN, 0, Shared, 0x3fe3_baef_7e99_170f),
            (0, u64::MAX, i64::MAX, 0, Shared, 0x3fd4_50b3_9b93_839e),
        ];
        for (seed, size, tick, epoch, lane, bits) in cases {
            let law = UniformHoldV1::new(seed, width(size));
            let sample = law.sample_at(HoldCoordinate { tick, epoch }, lane);
            assert_eq!(
                sample.to_bits(),
                bits,
                "{seed}:{size}:{tick}:{epoch}:{lane:?}"
            );
            assert!((0.0..1.0).contains(&sample));
        }
    }

    #[test]
    fn integer_cell_does_not_round_large_ticks_or_overflow() {
        for (tick, width_ticks, expected) in [
            (-8, 7, -2),
            (-7, 7, -1),
            (-1, 7, -1),
            (0, 7, 0),
            (7, 7, 1),
            (i64::MIN, 1, i64::MIN),
            (i64::MAX, 1, i64::MAX),
            (i64::MIN, 2, i64::MIN / 2),
            (9_007_199_254_740_993, 3, 3_002_399_751_580_331),
            (i64::MIN, 1_u64 << 63, -1),
            (i64::MAX, 1_u64 << 63, 0),
            (i64::MIN, u64::MAX, -1),
            (i64::MAX, u64::MAX, 0),
        ] {
            assert_eq!(cell_index(tick, width(width_ticks)), expected);
        }
    }

    #[test]
    fn partition_seek_and_repeat_are_bit_identical() {
        let hold = UniformHoldV1::new(2026, width(13));
        let ticks = [-65, -14, -13, -12, -1, 0, 12, 13, 14, i64::MAX];
        let eval = |tick| {
            hold.sample_at(HoldCoordinate { tick, epoch: 15 }, Independent(width(90)))
                .to_bits()
        };
        let reference = ticks.map(eval);
        let mut split = [0; 10];
        for (i, tick) in ticks.iter().copied().enumerate().rev() {
            let _ = hold.sample_at(HoldCoordinate { tick, epoch: 16 }, Shared);
            split[i] = eval(tick);
        }
        assert_eq!(split, reference);
        assert_eq!(reference[2], reference[4]);
        assert_eq!(reference[5], reference[6]);
        assert_ne!(reference[4], reference[5]);
    }

    #[test]
    fn hot_queries_do_not_allocate() {
        let law = UniformHoldV1::new(u64::MAX, width(3));
        assert_no_alloc(|| {
            for tick in -1000..1000 {
                let position = black_box(HoldCoordinate { tick, epoch: 3 });
                let sample = black_box(law.sample_at(position, Independent(width(17))));
                assert!((0.0..1.0).contains(&sample));
            }
        });
    }
}
