//! Native PCM witnesses and deliberate contract violations for Issue #1171.

use std::hint::black_box;
use std::io::{self, Write};
use std::num::NonZeroU16;

use ruviform_audio_test::oracle::{
    PCM_FLOAT_TO_INTEGER_POLICY, PcmByteOrder, PcmIntegerFormat, PcmWordWidth,
    pcm_assert_endian_repacking, pcm_assert_f32_to_f64, pcm_assert_f32_to_integer,
    pcm_assert_f64_to_f32, pcm_assert_f64_to_integer, pcm_assert_transparent_transfer,
};
use ruviform_audio_test::pcm::{
    PCM_FLOAT_TO_INT_WITNESS_F32, PCM_FLOAT_TO_INT_WITNESS_F64, PCM_WITNESS_F32, PCM_WITNESS_F64,
};

const STEREO: NonZeroU16 = NonZeroU16::new(2).unwrap();
const MONO: NonZeroU16 = NonZeroU16::new(1).unwrap();
const INTEGER_FORMATS: [PcmIntegerFormat; 4] = [
    PcmIntegerFormat::U8,
    PcmIntegerFormat::S16,
    PcmIntegerFormat::S24,
    PcmIntegerFormat::S32,
];

#[test]
fn transparent_transfer_preserves_words_and_rejects_mutations() {
    for order in [PcmByteOrder::Little, PcmByteOrder::Big] {
        let source32: Vec<_> = PCM_WITNESS_F32
            .into_iter()
            .flat_map(|word| match order {
                PcmByteOrder::Little => word.to_le_bytes(),
                _ => word.to_be_bytes(),
            })
            .collect();
        let source64: Vec<_> = PCM_WITNESS_F64
            .into_iter()
            .flat_map(|word| match order {
                PcmByteOrder::Little => word.to_le_bytes(),
                _ => word.to_be_bytes(),
            })
            .collect();
        assert_transfer_and_mutations(&source32, PcmWordWidth::F32, order, 4);
        assert_transfer_and_mutations(&source64, PcmWordWidth::F64, order, 8);
    }
}

fn assert_transfer_and_mutations(
    source: &[u8],
    width: PcmWordWidth,
    order: PcmByteOrder,
    word_bytes: usize,
) {
    // Exercise a native byte path with an integer-encoded input buffer.
    let mut observed = Vec::new();
    io::copy(&mut black_box(source), &mut observed).unwrap();
    pcm_assert_transparent_transfer(source, &observed, width, order, STEREO).unwrap();

    let mut mutations = [
        ("quiet bit", observed.clone()),
        ("sign", observed.clone()),
        ("payload", observed.clone()),
        ("channels", observed.clone()),
        ("frames", observed),
    ];
    let (high, low) = match order {
        PcmByteOrder::Little => (word_bytes - 1, 0),
        _ => (0, word_bytes - 1),
    };
    let (quiet_byte, quiet_mask) = match (width, order) {
        (PcmWordWidth::F32, PcmByteOrder::Little) => (2, 0x40),
        (PcmWordWidth::F32, _) => (1, 0x40),
        (PcmWordWidth::F64, PcmByteOrder::Little) => (6, 0x08),
        _ => (1, 0x08),
    };
    mutations[0].1[quiet_byte] ^= quiet_mask;
    mutations[1].1[high] ^= 0x80;
    mutations[2].1[low] ^= 0x02;
    mutations[3].1[..2 * word_bytes].rotate_left(word_bytes);
    mutations[4].1[..4 * word_bytes].rotate_left(2 * word_bytes);
    for (name, mutated) in mutations {
        let err =
            pcm_assert_transparent_transfer(source, &mutated, width, order, STEREO).unwrap_err();
        assert!(err.starts_with("frame 0, channel 0:"), "{name}: {err}");
    }
}

#[test]
fn transparent_transfer_checks_frame_shape_and_shared_byte_order() {
    let little = [0x01, 0x00, 0x80, 0x7f, 0x00, 0x00, 0x00, 0x80];
    let big = [0x7f, 0x80, 0x00, 0x01, 0x80, 0x00, 0x00, 0x00];
    for (source, repacked, order) in [
        (&little, &big, PcmByteOrder::Little),
        (&big, &little, PcmByteOrder::Big),
    ] {
        let check = |source, observed| {
            pcm_assert_transparent_transfer(source, observed, PcmWordWidth::F32, order, STEREO)
        };
        check(source.as_slice(), source.as_slice()).unwrap();
        assert_eq!(
            check(source.as_slice(), repacked.as_slice()).unwrap_err(),
            "frame 0, channel 0: observed 0x100807f, source 0x7f800001"
        );
        let mut changed = *source;
        changed[7] ^= 0x01;
        assert!(
            check(source.as_slice(), changed.as_slice())
                .unwrap_err()
                .starts_with("frame 0, channel 1:")
        );
        assert!(check(&source[..4], &source[..4]).is_err());
        assert!(check(source.as_slice(), &source[..4]).is_err());
    }
}

fn encode32(words: &[u32], order: PcmByteOrder) -> Vec<u8> {
    words
        .iter()
        .flat_map(|word| match order {
            PcmByteOrder::Little => word.to_le_bytes(),
            _ => word.to_be_bytes(),
        })
        .collect()
}

fn encode64(words: &[u64], order: PcmByteOrder) -> Vec<u8> {
    words
        .iter()
        .flat_map(|word| match order {
            PcmByteOrder::Little => word.to_le_bytes(),
            _ => word.to_be_bytes(),
        })
        .collect()
}

fn opposite_order(order: PcmByteOrder) -> PcmByteOrder {
    match order {
        PcmByteOrder::Little => PcmByteOrder::Big,
        _ => PcmByteOrder::Little,
    }
}

#[test]
fn endian_repacking_accepts_correctly_repacked_words() {
    for source_order in [PcmByteOrder::Little, PcmByteOrder::Big] {
        for observed_order in [PcmByteOrder::Little, PcmByteOrder::Big] {
            let source32 = encode32(&PCM_WITNESS_F32, source_order);
            let observed32 = encode32(&PCM_WITNESS_F32, observed_order);
            pcm_assert_endian_repacking(
                &source32,
                &observed32,
                PcmWordWidth::F32,
                PcmWordWidth::F32,
                source_order,
                observed_order,
                STEREO,
            )
            .unwrap();

            let source64 = encode64(&PCM_WITNESS_F64, source_order);
            let observed64 = encode64(&PCM_WITNESS_F64, observed_order);
            pcm_assert_endian_repacking(
                &source64,
                &observed64,
                PcmWordWidth::F64,
                PcmWordWidth::F64,
                source_order,
                observed_order,
                STEREO,
            )
            .unwrap();
        }
    }
}

#[test]
fn endian_repacking_rejects_bit_and_order_mutations() {
    for source_order in [PcmByteOrder::Little, PcmByteOrder::Big] {
        let observed_order = opposite_order(source_order);
        let source32 = encode32(&PCM_WITNESS_F32, source_order);
        let observed32 = encode32(&PCM_WITNESS_F32, observed_order);
        assert_endian_repacking_mutations(
            &source32,
            &observed32,
            PcmWordWidth::F32,
            source_order,
            observed_order,
            4,
        );

        let source64 = encode64(&PCM_WITNESS_F64, source_order);
        let observed64 = encode64(&PCM_WITNESS_F64, observed_order);
        assert_endian_repacking_mutations(
            &source64,
            &observed64,
            PcmWordWidth::F64,
            source_order,
            observed_order,
            8,
        );
    }
}

fn assert_endian_repacking_mutations(
    source: &[u8],
    observed: &[u8],
    width: PcmWordWidth,
    source_order: PcmByteOrder,
    observed_order: PcmByteOrder,
    word_bytes: usize,
) {
    pcm_assert_endian_repacking(
        source,
        observed,
        width,
        width,
        source_order,
        observed_order,
        STEREO,
    )
    .unwrap();

    let mut mutations = [
        ("broken repacking", observed.to_vec()),
        ("quiet bit", observed.to_vec()),
        ("sign", observed.to_vec()),
        ("payload", observed.to_vec()),
        ("channels", observed.to_vec()),
        ("frames", observed.to_vec()),
    ];
    mutations[0].1[..word_bytes].swap(0, 1);
    let (high, low) = match observed_order {
        PcmByteOrder::Little => (word_bytes - 1, 0),
        _ => (0, word_bytes - 1),
    };
    let (quiet_byte, quiet_mask) = match (width, observed_order) {
        (PcmWordWidth::F32, PcmByteOrder::Little) => (2, 0x40),
        (PcmWordWidth::F32, _) => (1, 0x40),
        (PcmWordWidth::F64, PcmByteOrder::Little) => (6, 0x08),
        _ => (1, 0x08),
    };
    mutations[1].1[quiet_byte] ^= quiet_mask;
    mutations[2].1[high] ^= 0x80;
    mutations[3].1[low] ^= 0x02;
    mutations[4].1[..2 * word_bytes].rotate_left(word_bytes);
    mutations[5].1[..4 * word_bytes].rotate_left(2 * word_bytes);
    for (name, mutated) in mutations {
        let err = pcm_assert_endian_repacking(
            source,
            &mutated,
            width,
            width,
            source_order,
            observed_order,
            STEREO,
        )
        .unwrap_err();
        assert!(err.starts_with("frame 0, channel 0:"), "{name}: {err}");
    }
}

#[test]
fn endian_repacking_checks_format_declarations_and_frame_shape() {
    let source_order = PcmByteOrder::Little;
    let observed_order = PcmByteOrder::Big;
    let source = encode32(&PCM_WITNESS_F32, source_order);
    let observed = encode32(&PCM_WITNESS_F32, observed_order);

    let err = pcm_assert_endian_repacking(
        &source,
        &observed,
        PcmWordWidth::F32,
        PcmWordWidth::F64,
        source_order,
        observed_order,
        STEREO,
    )
    .unwrap_err();
    assert_eq!(err, "width declaration mismatch: observed F64, source F32");

    for (declared_source, declared_observed) in [
        (PcmByteOrder::Little, PcmByteOrder::Little),
        (PcmByteOrder::Big, PcmByteOrder::Big),
    ] {
        assert!(
            pcm_assert_endian_repacking(
                &source,
                &observed,
                PcmWordWidth::F32,
                PcmWordWidth::F32,
                declared_source,
                declared_observed,
                STEREO,
            )
            .is_err(),
            "declared {declared_source:?} -> {declared_observed:?}"
        );
    }

    assert!(
        pcm_assert_endian_repacking(
            &source,
            &observed[..4],
            PcmWordWidth::F32,
            PcmWordWidth::F32,
            source_order,
            observed_order,
            STEREO,
        )
        .is_err()
    );
    assert_eq!(
        pcm_assert_endian_repacking(
            &source[..60],
            &observed[..60],
            PcmWordWidth::F32,
            PcmWordWidth::F32,
            source_order,
            observed_order,
            STEREO,
        )
        .unwrap_err(),
        "PCM buffer ends with an incomplete interleaved frame"
    );
}

#[test]
fn precision_conversion_accepts_nan_representation_changes_and_rejects_non_nan() {
    for input in [0x7f80_0001, 0xff80_0123, 0x7fc1_2345, 0xffc0_0001] {
        for nan in [
            0x7ff0_0000_2000_0000, // sNaN
            0x7ff8_0000_2000_0000, // quiet-bit change
            0xfff8_0000_2000_0000, // sign change
            0xfff8_0000_2000_0001, // payload change
        ] {
            pcm_assert_f32_to_f64(&[input], &[nan]).unwrap();
        }
        for non_nan in [0, 0x7ff0_0000_0000_0000, 0x3ff0_0000_0000_0000] {
            assert!(pcm_assert_f32_to_f64(&[input], &[non_nan]).is_err());
        }
    }
    for input in [
        0x7ff0_0000_0000_0001,
        0xfff0_0000_0000_0123,
        0x7ff8_0000_2000_0000,
        0xfff8_0000_0000_0001,
    ] {
        for nan in [0x7f80_0001, 0x7fc0_0001, 0xffc0_0001, 0xffc0_0002] {
            pcm_assert_f64_to_f32(&[input], &[nan]).unwrap();
        }
        for non_nan in [0, 0x7f80_0000, 0x3f80_0000] {
            assert!(pcm_assert_f64_to_f32(&[input], &[non_nan]).is_err());
        }
    }
    assert!(pcm_assert_f32_to_f64(&[0], &[]).is_err());
    assert!(pcm_assert_f64_to_f32(&[0], &[]).is_err());
}

#[test]
fn precision_conversion_matches_fixed_ieee_boundaries() {
    // Independent literal pairs derived from binary32 spacing at each boundary.
    let narrow = [
        (0x3ff0_0000_0fff_ffff, 0x3f80_0000), // below halfway at 1
        (0x3ff0_0000_1000_0000, 0x3f80_0000), // even lower neighbor
        (0x3ff0_0000_1000_0001, 0x3f80_0001), // above halfway
        (0x3ff0_0000_3000_0000, 0x3f80_0002), // even upper neighbor
        (0x3fff_ffff_f000_0000, 0x4000_0000), // significand carry
        (0x3690_0000_0000_0000, 0x0000_0000), // half min subnormal
        (0x3690_0000_0000_0001, 0x0000_0001), // above half min subnormal
        (0x36a8_0000_0000_0000, 0x0000_0002), // even subnormal tie
        (0x380f_ffff_dfff_ffff, 0x007f_ffff), // below min normal midpoint
        (0x380f_ffff_e000_0000, 0x0080_0000), // rounds to min normal
        (0x47ef_ffff_e000_0000, 0x7f7f_ffff), // exact max finite
        (0x47ef_ffff_efff_ffff, 0x7f7f_ffff), // just below overflow midpoint
        (0x47ef_ffff_f000_0000, 0x7f80_0000), // overflow midpoint
        (0x7ff0_0000_0000_0000, 0x7f80_0000), // infinity
    ];
    for (source, expected) in narrow {
        for (src_sign, dst_sign) in [(0, 0), (1 << 63, 1 << 31)] {
            let source = source | src_sign;
            let expected = expected | dst_sign;
            let observed = native_narrow(source);
            assert_eq!(observed, expected, "binary64 input {source:#018x}");
            pcm_assert_f64_to_f32(&[source], &[observed]).unwrap();
            assert!(pcm_assert_f64_to_f32(&[source], &[expected ^ 1]).is_err());
            assert!(pcm_assert_f64_to_f32(&[source], &[expected ^ (1 << 31)]).is_err());
        }
    }
    for (source, expected) in [
        (0x8000_0000, 0x8000_0000_0000_0000),
        (0x0000_0001, 0x36a0_0000_0000_0000),
        (0x0080_0000, 0x3810_0000_0000_0000),
        (0x7f7f_ffff, 0x47ef_ffff_e000_0000),
        (0xff80_0000, 0xfff0_0000_0000_0000),
    ] {
        let observed = native_widen(source);
        assert_eq!(observed, expected, "binary32 input {source:#010x}");
        pcm_assert_f32_to_f64(&[source], &[observed]).unwrap();
        assert!(pcm_assert_f32_to_f64(&[source], &[expected ^ 1]).is_err());
        assert!(pcm_assert_f32_to_f64(&[source], &[expected ^ (1 << 63)]).is_err());
    }
}

// Expected order is U8, S16, S24, S32. Signed half-way cases pin
// round-half-away at the target scale. U8 follows the ADR's final-code
// `(x+1)*128` rounding, so its negative half tie rounds toward code 128.
const FLOAT_TO_INTEGER_CASES32: &[(&str, u32, [i32; 4])] = &[
    ("sNaN payload", 0x7f80_0001, [128, 0, 0, 0]),
    ("negative qNaN payload", 0xffc0_0042, [128, 0, 0, 0]),
    ("positive zero", 0x0000_0000, [128, 0, 0, 0]),
    ("negative zero", 0x8000_0000, [128, 0, 0, 0]),
    ("minimum subnormal", 0x0000_0001, [128, 0, 0, 0]),
    ("negative maximum subnormal", 0x807f_ffff, [128, 0, 0, 0]),
    (
        "half U8 quantum",
        0x3b80_0000,
        [129, 128, 32_768, 8_388_608],
    ),
    (
        "negative half U8 quantum",
        0xbb80_0000,
        [128, -128, -32_768, -8_388_608],
    ),
    (
        "below half U8 quantum",
        0x3b7f_ffff,
        [128, 128, 32_768, 8_388_608],
    ),
    (
        "above half U8 quantum",
        0x3b80_0001,
        [129, 128, 32_768, 8_388_609],
    ),
    ("half S16 quantum", 0x3780_0000, [128, 1, 128, 32_768]),
    (
        "negative half S16 quantum",
        0xb780_0000,
        [128, -1, -128, -32_768],
    ),
    ("below half S16 quantum", 0x377f_ffff, [128, 0, 128, 32_768]),
    ("above half S16 quantum", 0x3780_0001, [128, 1, 128, 32_768]),
    ("half S24 quantum", 0x3380_0000, [128, 0, 1, 128]),
    ("negative half S24 quantum", 0xb380_0000, [128, 0, -1, -128]),
    ("below half S24 quantum", 0x337f_ffff, [128, 0, 0, 128]),
    ("above half S24 quantum", 0x3380_0001, [128, 0, 1, 128]),
    ("half S32 quantum", 0x2f80_0000, [128, 0, 0, 1]),
    ("negative half S32 quantum", 0xaf80_0000, [128, 0, 0, -1]),
    ("below half S32 quantum", 0x2f7f_ffff, [128, 0, 0, 0]),
    ("above half S32 quantum", 0x2f80_0001, [128, 0, 0, 1]),
    (
        "positive full scale",
        0x3f80_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative full scale",
        0xbf80_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "positive finite overflow",
        0x3fa0_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative finite overflow",
        0xc060_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "positive infinity",
        0x7f80_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative infinity",
        0xff80_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "one quarter",
        0x3e80_0000,
        [160, 8_192, 2_097_152, 536_870_912],
    ),
    (
        "negative one half",
        0xbf00_0000,
        [64, -16_384, -4_194_304, -1_073_741_824],
    ),
];
const FLOAT_TO_INTEGER_CASES64: &[(&str, u64, [i32; 4])] = &[
    ("sNaN payload", 0x7ff0_0000_0000_0001, [128, 0, 0, 0]),
    (
        "negative qNaN payload",
        0xfff8_0000_0000_0042,
        [128, 0, 0, 0],
    ),
    ("positive zero", 0x0000_0000_0000_0000, [128, 0, 0, 0]),
    ("negative zero", 0x8000_0000_0000_0000, [128, 0, 0, 0]),
    ("minimum subnormal", 0x0000_0000_0000_0001, [128, 0, 0, 0]),
    (
        "negative maximum subnormal",
        0x800f_ffff_ffff_ffff,
        [128, 0, 0, 0],
    ),
    (
        "half U8 quantum",
        0x3f70_0000_0000_0000,
        [129, 128, 32_768, 8_388_608],
    ),
    (
        "negative half U8 quantum",
        0xbf70_0000_0000_0000,
        [128, -128, -32_768, -8_388_608],
    ),
    (
        "below half U8 quantum",
        0x3f6f_ffff_ffff_ffff,
        [128, 128, 32_768, 8_388_608],
    ),
    (
        "above half U8 quantum",
        0x3f70_0000_0000_0001,
        [129, 128, 32_768, 8_388_608],
    ),
    (
        "half S16 quantum",
        0x3ef0_0000_0000_0000,
        [128, 1, 128, 32_768],
    ),
    (
        "negative half S16 quantum",
        0xbef0_0000_0000_0000,
        [128, -1, -128, -32_768],
    ),
    (
        "below half S16 quantum",
        0x3eef_ffff_ffff_ffff,
        [128, 0, 128, 32_768],
    ),
    (
        "above half S16 quantum",
        0x3ef0_0000_0000_0001,
        [128, 1, 128, 32_768],
    ),
    ("half S24 quantum", 0x3e70_0000_0000_0000, [128, 0, 1, 128]),
    (
        "negative half S24 quantum",
        0xbe70_0000_0000_0000,
        [128, 0, -1, -128],
    ),
    (
        "below half S24 quantum",
        0x3e6f_ffff_ffff_ffff,
        [128, 0, 0, 128],
    ),
    (
        "above half S24 quantum",
        0x3e70_0000_0000_0001,
        [128, 0, 1, 128],
    ),
    ("half S32 quantum", 0x3df0_0000_0000_0000, [128, 0, 0, 1]),
    (
        "negative half S32 quantum",
        0xbdf0_0000_0000_0000,
        [128, 0, 0, -1],
    ),
    (
        "below half S32 quantum",
        0x3def_ffff_ffff_ffff,
        [128, 0, 0, 0],
    ),
    (
        "above half S32 quantum",
        0x3df0_0000_0000_0001,
        [128, 0, 0, 1],
    ),
    (
        "positive full scale",
        0x3ff0_0000_0000_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative full scale",
        0xbff0_0000_0000_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "positive finite overflow",
        0x3ff4_0000_0000_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative finite overflow",
        0xc00c_0000_0000_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "positive infinity",
        0x7ff0_0000_0000_0000,
        [255, 32_767, 8_388_607, 2_147_483_647],
    ),
    (
        "negative infinity",
        0xfff0_0000_0000_0000,
        [0, -32_768, -8_388_608, -2_147_483_648],
    ),
    (
        "one quarter",
        0x3fd0_0000_0000_0000,
        [160, 8_192, 2_097_152, 536_870_912],
    ),
    (
        "negative one half",
        0xbfe0_0000_0000_0000,
        [64, -16_384, -4_194_304, -1_073_741_824],
    ),
];

#[test]
fn float_to_integer_matches_fixed_policy_boundaries() {
    for (name, bits, expected) in FLOAT_TO_INTEGER_CASES32 {
        for (target, expected) in INTEGER_FORMATS.into_iter().zip(*expected) {
            pcm_assert_f32_to_integer(&[*bits], &[expected], target, MONO)
                .unwrap_or_else(|err| panic!("f32 {name} {target:?}: {err}"));
        }
    }
    for (name, bits, expected) in FLOAT_TO_INTEGER_CASES64 {
        for (target, expected) in INTEGER_FORMATS.into_iter().zip(*expected) {
            pcm_assert_f64_to_integer(&[*bits], &[expected], target, MONO)
                .unwrap_or_else(|err| panic!("f64 {name} {target:?}: {err}"));
        }
    }
}

#[test]
fn float_to_integer_rejects_policy_width_and_order_mutations() {
    let source = [
        0x7f80_0001,
        0x7fc0_0002, // NaN payloads must both quantize as zero amplitude
        0x7f80_0000,
        0xff80_0000, // +Inf/-Inf
        0x3780_0000,
        0x3e80_0000, // S16 rounding tie and 0.25
        0x3f80_0000,
        0xbf80_0000, // exact full scale
    ];
    let correct: Vec<_> = source
        .into_iter()
        .map(|bits| native_float_to_integer32(bits, PcmIntegerFormat::S16))
        .collect();
    pcm_assert_f32_to_integer(&source, &correct, PcmIntegerFormat::S16, STEREO).unwrap();

    let mut changed_payloads = source;
    changed_payloads[0] = 0x7fc0_0001;
    changed_payloads[1] = 0x7f80_0002;
    pcm_assert_f32_to_integer(&changed_payloads, &correct, PcmIntegerFormat::S16, STEREO).unwrap();

    let mut payload_leak = correct.clone();
    payload_leak[1] = 1;
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &payload_leak, PcmIntegerFormat::S16, STEREO),
        "frame 0, channel 1:",
        "payload-dependent NaN code",
    );

    let mut inverted_infinity = correct.clone();
    inverted_infinity[2] = -32_768;
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &inverted_infinity, PcmIntegerFormat::S16, STEREO),
        "frame 1, channel 0:",
        "infinity sign inversion",
    );

    let mut tie_to_even = correct.clone();
    tie_to_even[4] = 0;
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &tie_to_even, PcmIntegerFormat::S16, STEREO),
        "frame 2, channel 0:",
        "rounding mutation",
    );

    assert_rejection_starts(
        pcm_assert_f32_to_integer(&[0xbb80_0000], &[127], PcmIntegerFormat::U8, MONO),
        "frame 0, channel 0:",
        "U8 symmetric-tie rounding mutation",
    );

    let mut unclipped = correct.clone();
    unclipped[6] = 32_768;
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &unclipped, PcmIntegerFormat::S16, STEREO),
        "frame 3, channel 0:",
        "missing clip",
    );

    assert!(
        pcm_assert_f32_to_integer(&source, &correct, PcmIntegerFormat::S24, STEREO).is_err(),
        "S16 codes must not satisfy the S24 width/signage declaration"
    );

    let mut channel_order = correct.clone();
    channel_order.swap(4, 5);
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &channel_order, PcmIntegerFormat::S16, STEREO),
        "frame 2, channel 0:",
        "channel order mutation",
    );

    let mut frame_order = correct.clone();
    frame_order[..4].rotate_left(2);
    assert_rejection_starts(
        pcm_assert_f32_to_integer(&source, &frame_order, PcmIntegerFormat::S16, STEREO),
        "frame 0, channel 0:",
        "frame order mutation",
    );
}

fn assert_rejection_starts(result: Result<(), String>, prefix: &str, name: &str) {
    let err = result.unwrap_err();
    assert!(err.starts_with(prefix), "{name}: {err}");
}

#[test]
fn float_to_integer_checks_lengths_and_frame_shape() {
    let source = [0x3e80_0000, 0xbf00_0000, 0x3780_0000];
    let observed = [8_192, -16_384, 1];
    assert_eq!(
        pcm_assert_f32_to_integer(&source, &observed[..2], PcmIntegerFormat::S16, MONO)
            .unwrap_err(),
        "sample length mismatch: observed 2, source 3"
    );
    assert_eq!(
        pcm_assert_f32_to_integer(&source, &observed, PcmIntegerFormat::S16, STEREO).unwrap_err(),
        "PCM integer conversion ends with an incomplete interleaved frame"
    );
    assert!(
        pcm_assert_f64_to_integer(
            &[0x3fd0_0000_0000_0000],
            &[8_191],
            PcmIntegerFormat::S16,
            MONO,
        )
        .unwrap_err()
        .starts_with("frame 0, channel 0: input 0x3fd0000000000000, target S16,")
    );
}

fn native_widen(bits: u32) -> u64 {
    f64::from(f32::from_bits(black_box(bits))).to_bits()
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "native precision conversion is the observed operation"
)]
fn native_narrow(bits: u64) -> u32 {
    (f64::from_bits(black_box(bits)) as f32).to_bits()
}

#[test]
fn native_precision_witnesses() {
    let widened = PCM_WITNESS_F32.map(native_widen);
    let narrowed = PCM_WITNESS_F64.map(native_narrow);
    pcm_assert_f32_to_f64(&PCM_WITNESS_F32, &widened).unwrap();
    pcm_assert_f64_to_f32(&PCM_WITNESS_F64, &narrowed).unwrap();
    let roundtrip = native_narrow(widened[0]);
    pcm_assert_f64_to_f32(&[widened[0]], &[roundtrip]).unwrap();

    let endian_source = encode32(&PCM_WITNESS_F32, PcmByteOrder::Little);
    let endian_observed = encode32(&PCM_WITNESS_F32, PcmByteOrder::Big);
    pcm_assert_endian_repacking(
        &endian_source,
        &endian_observed,
        PcmWordWidth::F32,
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        PcmByteOrder::Big,
        STEREO,
    )
    .unwrap();
    let mut quieted = PCM_WITNESS_F32;
    quieted[0] |= 0x0040_0000;
    let quieted_observed = encode32(&quieted, PcmByteOrder::Big);
    assert!(
        pcm_assert_endian_repacking(
            &endian_source,
            &quieted_observed,
            PcmWordWidth::F32,
            PcmWordWidth::F32,
            PcmByteOrder::Little,
            PcmByteOrder::Big,
            STEREO,
        )
        .is_err()
    );

    let Ok(sha) = std::env::var("RF1171_WITNESS_SHA").or_else(|_| std::env::var("GITHUB_SHA"))
    else {
        return;
    };
    // Direct stdout keeps witness output visible in the canonical CI test log.
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "rf1171 witness os={} arch={} sha={sha}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
    .unwrap();
    for (source, observed) in PCM_WITNESS_F32.into_iter().zip(widened) {
        writeln!(
            out,
            "input {} output {}",
            describe32(source),
            describe64(observed)
        )
        .unwrap();
    }
    for (source, observed) in PCM_WITNESS_F64.into_iter().zip(narrowed) {
        writeln!(
            out,
            "input {} output {}",
            describe64(source),
            describe32(observed)
        )
        .unwrap();
    }
    writeln!(
        out,
        "input {} intermediate {} output {}",
        describe32(PCM_WITNESS_F32[0]),
        describe64(widened[0]),
        describe32(roundtrip)
    )
    .unwrap();
    writeln!(
        out,
        "endian input {} little_to_big correct_repacking accepted quiet_bit_output {} rejected",
        describe32(PCM_WITNESS_F32[0]),
        describe32(quieted[0])
    )
    .unwrap();
}

fn native_float_to_integer32(bits: u32, target: PcmIntegerFormat) -> i32 {
    native_float_to_integer(f64::from(f32::from_bits(black_box(bits))), target)
}

fn native_float_to_integer64(bits: u64, target: PcmIntegerFormat) -> i32 {
    native_float_to_integer(f64::from_bits(black_box(bits)), target)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "the policy clips before casting, so every value fits the target integer code"
)]
fn native_float_to_integer(value: f64, target: PcmIntegerFormat) -> i32 {
    let clipped = if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    };
    match target {
        PcmIntegerFormat::U8 => (clipped * 128.0 + 128.0).round().clamp(0.0, 255.0) as i32,
        PcmIntegerFormat::S16 => (clipped * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i32,
        PcmIntegerFormat::S24 => (clipped * 8_388_608.0)
            .round()
            .clamp(-8_388_608.0, 8_388_607.0) as i32,
        PcmIntegerFormat::S32 => (clipped * 2_147_483_648.0)
            .round()
            .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32,
        _ => unreachable!("fixed witness covers the declared integer formats"),
    }
}

#[test]
fn native_float_to_integer_witnesses() {
    for target in INTEGER_FORMATS {
        let observed32: Vec<_> = PCM_FLOAT_TO_INT_WITNESS_F32
            .into_iter()
            .map(|bits| native_float_to_integer32(bits, target))
            .collect();
        pcm_assert_f32_to_integer(&PCM_FLOAT_TO_INT_WITNESS_F32, &observed32, target, STEREO)
            .unwrap();
        let observed64: Vec<_> = PCM_FLOAT_TO_INT_WITNESS_F64
            .into_iter()
            .map(|bits| native_float_to_integer64(bits, target))
            .collect();
        pcm_assert_f64_to_integer(&PCM_FLOAT_TO_INT_WITNESS_F64, &observed64, target, STEREO)
            .unwrap();
    }

    let Ok(sha) = std::env::var("RF1171_WITNESS_SHA").or_else(|_| std::env::var("GITHUB_SHA"))
    else {
        return;
    };
    let mut out = io::stdout().lock();
    writeln!(
        out,
        "rf1171 integer witness os={} arch={} sha={sha} policy={PCM_FLOAT_TO_INTEGER_POLICY}",
        std::env::consts::OS,
        std::env::consts::ARCH
    )
    .unwrap();
    for target in INTEGER_FORMATS {
        write_integer_witness32(&mut out, target);
        write_integer_witness64(&mut out, target);
    }
}

fn write_integer_witness32(out: &mut impl Write, target: PcmIntegerFormat) {
    for (sample, bits) in PCM_FLOAT_TO_INT_WITNESS_F32.into_iter().enumerate() {
        writeln!(
            out,
            "int input {} frame {} channel {} target {} output {} policy {}",
            describe32(bits),
            sample / 2,
            sample % 2,
            integer_format_label(target),
            native_float_to_integer32(bits, target),
            PCM_FLOAT_TO_INTEGER_POLICY
        )
        .unwrap();
    }
}

fn write_integer_witness64(out: &mut impl Write, target: PcmIntegerFormat) {
    for (sample, bits) in PCM_FLOAT_TO_INT_WITNESS_F64.into_iter().enumerate() {
        writeln!(
            out,
            "int input {} frame {} channel {} target {} output {} policy {}",
            describe64(bits),
            sample / 2,
            sample % 2,
            integer_format_label(target),
            native_float_to_integer64(bits, target),
            PCM_FLOAT_TO_INTEGER_POLICY
        )
        .unwrap();
    }
}

fn integer_format_label(target: PcmIntegerFormat) -> &'static str {
    match target {
        PcmIntegerFormat::U8 => "U8 unsigned8 zero128",
        PcmIntegerFormat::S16 => "S16 signed16",
        PcmIntegerFormat::S24 => "S24 signed24",
        PcmIntegerFormat::S32 => "S32 signed32",
        _ => "unknown",
    }
}

fn describe32(bits: u32) -> String {
    let class = classify(
        u64::from((bits >> 23) & 0xff),
        u64::from(bits & 0x007f_ffff),
        0xff,
        22,
    );
    format!("f32 {bits:#010x} {class}")
}

fn describe64(bits: u64) -> String {
    let class = classify(
        (bits >> 52) & 0x7ff,
        bits & 0x000f_ffff_ffff_ffff,
        0x7ff,
        51,
    );
    format!("f64 {bits:#018x} {class}")
}

fn classify(exponent: u64, fraction: u64, max_exponent: u64, quiet_bit: u32) -> &'static str {
    match (exponent, fraction) {
        (0, 0) => "zero",
        (0, _) => "subnormal",
        (e, 0) if e == max_exponent => "infinity",
        (e, f) if e == max_exponent && f & (1 << quiet_bit) == 0 => "sNaN",
        (e, _) if e == max_exponent => "qNaN",
        _ => "normal",
    }
}
