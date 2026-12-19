//! Public API, independent numerical expectations and absolute-time invariants.

use ruviform_dsp::{AdsrError, AdsrGate, AdsrV1};

fn golden(shape: AdsrV1, gate: AdsrGate, expected: &[(i64, f64)]) {
    for &(frame, value) in expected {
        assert_eq!(
            shape.sample_at(gate, frame).to_bits(),
            value.to_bits(),
            "frame {frame}"
        );
    }
}

#[test]
fn fixed_boundaries_and_release_before_attack_or_decay_finishes() {
    let shape = AdsrV1::new(4, 2, 0.5, 2).unwrap();
    golden(
        shape,
        AdsrGate::released(0, 6).unwrap(),
        &[
            (-1, 0.0),
            (0, 0.0),
            (1, 0.25),
            (2, 0.5),
            (3, 0.75),
            (4, 1.0),
            (5, 0.75),
            (6, 0.5),
            (7, 0.25),
            (8, 0.0),
            (9, 0.0),
        ],
    );
    golden(
        shape,
        AdsrGate::released(0, 2).unwrap(),
        &[(1, 0.25), (2, 0.5), (3, 0.25), (4, 0.0)],
    );
    golden(
        shape,
        AdsrGate::released(0, 5).unwrap(),
        &[(4, 1.0), (5, 0.75), (6, 0.375), (7, 0.0)],
    );
    golden(shape, AdsrGate::held(0), &[(6, 0.5), (i64::MAX, 0.5)]);
}

#[test]
fn coincident_gates_and_zero_durations_have_one_priority() {
    let same_frame = AdsrGate::released(-4, -4).unwrap();
    let settled = [
        (4, 2, 2, [0.0, 0.0, 0.0, 0.0]),
        (0, 2, 2, [0.0, 1.0, 0.5, 0.0]),
        (0, 0, 2, [0.0, 0.5, 0.25, 0.0]),
        // An instantaneous release overrides even instantaneous A/D.
        (0, 0, 0, [0.0, 0.0, 0.0, 0.0]),
    ];
    for (attack, decay, release, [before, on_off, after, done]) in settled {
        golden(
            AdsrV1::new(attack, decay, 0.5, release).unwrap(),
            same_frame,
            &[(-5, before), (-4, on_off), (-3, after), (-2, done)],
        );
    }
    golden(
        AdsrV1::new(4, 0, 0.5, 0).unwrap(),
        AdsrGate::released(-4, 1).unwrap(),
        &[(-1, 0.75), (0, 0.5), (1, 0.0)],
    );
    golden(
        AdsrV1::new(0, 2, 0.5, 2).unwrap(),
        AdsrGate::held(-4),
        &[(-5, 0.0), (-4, 1.0), (-3, 0.75), (-2, 0.5)],
    );
}

#[test]
fn invalid_gates_and_sustain_are_refused_without_coercion() {
    for sustain in [-0.25, 1.25, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
        assert_eq!(
            AdsrV1::new(4, 2, sustain, 2),
            Err(AdsrError::InvalidSustain)
        );
    }
    assert_eq!(
        AdsrGate::released(i64::MAX, i64::MIN),
        Err(AdsrError::OffBeforeOn)
    );
    golden(
        AdsrV1::new(0, 0, -0.0, 13).unwrap(),
        AdsrGate::released(-1, 0).unwrap(),
        &[(-2, 0.0), (-1, 0.0), (0, 0.0), (12, 0.0), (13, 0.0)],
    );
    golden(
        AdsrV1::new(0, 0, 1.0, 4).unwrap(),
        AdsrGate::released(0, 4).unwrap(),
        &[(0, 1.0), (4, 1.0), (6, 0.5), (8, 0.0)],
    );
}

#[test]
fn full_signed_grid_has_no_overflow_or_float_rounded_stage_selection() {
    // A + D exceeds u64, but age = u64::MAX at the last grid point
    // lands exactly two of eight frames into decay, not at sustain.
    golden(
        AdsrV1::new(u64::MAX - 2, 8, 0.5, 1).unwrap(),
        AdsrGate::held(i64::MIN),
        &[
            (i64::MIN, 0.0),
            (i64::MAX - 2, 1.0),
            (i64::MAX - 1, 0.9375),
            (i64::MAX, 0.875),
        ],
    );
    golden(
        AdsrV1::new(0, 0, 0.5, u64::MAX).unwrap(),
        AdsrGate::released(i64::MIN, i64::MIN).unwrap(),
        &[
            (i64::MIN, 0.5),
            // One frame remains. Computing 1 - (age / duration) would
            // incorrectly round that remaining contribution to zero.
            (i64::MAX - 1, f64::from_bits(0x3be0_0000_0000_0000)),
            (i64::MAX, 0.0),
        ],
    );
    golden(
        AdsrV1::new(0, 0, 0.5, u64::MAX).unwrap(),
        AdsrGate::released(i64::MAX - 1, i64::MAX).unwrap(),
        &[(i64::MIN, 0.0), (i64::MAX - 1, 0.5), (i64::MAX, 0.5)],
    );
}

#[test]
fn non_dyadic_points_match_independent_ratios() {
    let shape = AdsrV1::new(3, 5, 0.25, 5).unwrap();
    let gate = AdsrGate::released(0, 4).unwrap();
    // Attack = [1/3, 2/3]; held at Off = 17/20. The fractions here
    // multiply that release start by independently derived fifths.
    for (frame, expected) in [
        (1, 1.0 / 3.0),
        (2, 2.0 / 3.0),
        (4, 17.0 / 20.0),
        (5, 17.0 / 25.0),
        (6, 51.0 / 100.0),
        (7, 17.0 / 50.0),
        (8, 17.0 / 100.0),
        (9, 0.0),
    ] {
        let value = shape.sample_at(gate, frame);
        assert!(value.is_finite() && (0.0..=1.0).contains(&value));
        assert!((value - expected).abs() <= f64::EPSILON, "frame {frame}");
    }
}

#[test]
fn partitions_permutations_and_independent_retrigger_preserve_bits() {
    let law = AdsrV1::new(4, 2, 0.5, 2).unwrap();
    let original = AdsrGate::released(-3, 3).unwrap();
    let retrigger = AdsrGate::released(0, 2).unwrap();
    golden(law, original, &[(0, 0.75), (2, 0.75), (4, 0.25)]);
    golden(law, retrigger, &[(0, 0.0), (2, 0.5), (4, 0.0)]);

    let frames: [i64; 13] = core::array::from_fn(|i| i64::try_from(i).unwrap() - 5);
    let sample = |frame| law.sample_at(original, frame).to_bits();
    let contiguous = frames.map(sample);
    let mut partitioned = vec![];
    for block in [&frames[..3], &frames[3..8], &frames[8..9], &frames[9..]] {
        partitioned.extend(block.iter().copied().map(sample));
    }
    assert_eq!(partitioned, contiguous);

    for i in (0..frames.len()).rev() {
        let _other_voice = law.sample_at(retrigger, frames[i]);
        assert_eq!(sample(frames[i]), contiguous[i]);
        let shuffled = i * 7 % frames.len();
        assert_eq!(sample(frames[shuffled]), contiguous[shuffled]);
    }
}
