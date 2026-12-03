//! Native PCM witnesses and deliberate contract violations for Issue #1171.

use std::hint::black_box;
use std::io::{self, Write};
use std::num::NonZeroU16;

use ruviform_audio_test::oracle::{
    PcmByteOrder, PcmWordWidth, pcm_assert_f32_to_f64, pcm_assert_f64_to_f32,
    pcm_assert_transparent_transfer,
};
use ruviform_audio_test::pcm::{PCM_WITNESS_F32, PCM_WITNESS_F64};

const STEREO: NonZeroU16 = NonZeroU16::new(2).unwrap();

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
