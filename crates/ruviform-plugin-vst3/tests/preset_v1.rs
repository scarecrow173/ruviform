//! Independent wire fixtures. No host, library loading or SDK calls.
#![cfg(feature = "host")]

use ruviform_plugin_core::wire::WIRE_MAX_STATE_BYTES;
use ruviform_plugin_vst3::preset::{
    PresetClassId, PresetError,
    PresetLayout::{Distributed, Single},
    decode_v1, encode_v1,
};

const ID: PresetClassId = PresetClassId([
    0, 17, 34, 51, 68, 85, 102, 119, 136, 153, 170, 187, 204, 221, 238, 255,
]);
const RF: &[u8] = &[3, 0, 0, 0, 1, 2, 3, 2, 0, 0, 0, 160, 176];
const GOLDEN: &[u8] = b"VST3\x01\0\0\x0000112233445566778899AABBCCDDEEFF\x35\0\0\0\0\0\0\0\
    \x01\x02\x03\xa0\xb0List\x02\0\0\0Comp\x30\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\
    Cont\x33\0\0\0\0\0\0\0\x02\0\0\0\0\0\0\0";

#[test]
fn independent_preset_and_com_memory_have_same_class() {
    let com = PresetClassId::from_com([
        51, 34, 17, 0, 85, 68, 119, 102, 136, 153, 170, 187, 204, 221, 238, 255,
    ]);
    assert_eq!(com, ID);
    assert_eq!(GOLDEN.len(), 101);
    assert_eq!(decode_v1(GOLDEN, com, Distributed).unwrap(), RF);
    assert_eq!(encode_v1(RF, ID, Distributed).unwrap(), GOLDEN);
    let mut reversed = GOLDEN.to_vec();
    reversed[8..40].make_ascii_lowercase();
    reversed[61..].rotate_left(20);
    assert_eq!(decode_v1(&reversed, ID, Distributed).unwrap(), RF);
}

#[test]
fn native_descriptor_id_is_strict_and_uses_platform_byte_order() {
    // Independent literal COM memory and display-order golden values.
    let native = if cfg!(windows) {
        "33221100554477668899aabbccddeeff"
    } else {
        "00112233445566778899aabbccddeeff"
    };
    assert_eq!(PresetClassId::from_native_descriptor_id(native), Some(ID));
    assert_eq!(
        PresetClassId::from_native_descriptor_id(&native.to_ascii_uppercase()),
        Some(ID)
    );
    for invalid in [
        "",
        &native[..31],
        &format!("{native}0"),
        &format!(" {native}"),
        &format!("{}G", &native[..31]),
        &format!("{}é", &native[..30]),
        "00112233-4455-6677-8899-AABBCCDDEEFF",
        "{00112233-4455-6677-8899-AABBCCDDEEFF}",
        "org.ruviform-test.clap-test-stateful",
    ] {
        assert_eq!(
            PresetClassId::from_native_descriptor_id(invalid),
            None,
            "{invalid:?} must not be accepted as a native VST3 descriptor"
        );
    }
}

#[test]
fn empty_component_is_present_and_empty_controller_omitted() {
    for layout in [Single, Distributed] {
        let empty = encode_v1(&[0; 8], ID, layout).unwrap();
        assert_eq!(empty.len(), 76);
        assert_eq!(&empty[48..60], b"List\x01\0\0\0Comp");
        assert_eq!(decode_v1(&empty, ID, layout).unwrap(), [0; 8]);
        let state = [1, 0, 0, 0, 255, 0, 0, 0, 0];
        let file = encode_v1(&state, ID, layout).unwrap();
        assert_eq!(decode_v1(&file, ID, layout).unwrap(), state);
    }
    let mut empty_ctrl = GOLDEN.to_vec();
    empty_ctrl[93] = 0;
    assert_eq!(
        decode_v1(&empty_ctrl, ID, Single),
        Err(PresetError::LayoutMismatch)
    );
    assert_eq!(
        decode_v1(&empty_ctrl, ID, Distributed).unwrap(),
        [3, 0, 0, 0, 1, 2, 3, 0, 0, 0, 0]
    );
}

#[test]
fn reject_unsupported_or_incompatible_data_without_fallback() {
    assert_eq!(
        decode_v1(GOLDEN, PresetClassId([0; 16]), Distributed),
        Err(PresetError::ClassMismatch)
    );
    assert_eq!(
        decode_v1(GOLDEN, ID, Single),
        Err(PresetError::LayoutMismatch)
    );
    assert_eq!(encode_v1(RF, ID, Single), Err(PresetError::LayoutMismatch));
    for (offset, bytes, error) in [
        (4, &[2u8][..], PresetError::UnsupportedVersion),
        (8, b"G", PresetError::InvalidFormat),
        (81, b"Info", PresetError::UnsupportedChunk),
        (61, b"Prog", PresetError::UnsupportedChunk),
        (81, b"Comp", PresetError::InvalidFormat),
        (61, b"Cont", PresetError::InvalidFormat),
        (57, b"\xff\xff\xff\xff", PresetError::InvalidFormat),
    ] {
        let mut file = GOLDEN.to_vec();
        file[offset..offset + bytes.len()].copy_from_slice(bytes);
        assert_eq!(decode_v1(&file, ID, Distributed), Err(error));
    }
    for end in 0..RF.len() {
        assert_eq!(
            encode_v1(&RF[..end], ID, Distributed),
            Err(PresetError::InvalidFormat)
        );
    }
    assert_eq!(
        encode_v1(&[RF, &[0]].concat(), ID, Distributed),
        Err(PresetError::InvalidFormat)
    );
}

#[test]
fn reject_bad_spans_and_incomplete_directories() {
    for end in 0..GOLDEN.len() {
        assert_eq!(
            decode_v1(&GOLDEN[..end], ID, Distributed),
            Err(PresetError::InvalidFormat)
        );
    }
    assert_eq!(
        decode_v1(&[GOLDEN, &[0]].concat(), ID, Distributed),
        Err(PresetError::InvalidFormat)
    );
    for (offset, value) in [
        (40, 47i64),
        (40, -1),
        (40, i64::MAX),
        (65, -1),
        (65, 47),
        (73, -1),
        (73, i64::MAX),
        (85, 50),
        (85, 54),
        (93, 3),
    ] {
        let mut file = GOLDEN.to_vec();
        file[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        assert_eq!(
            decode_v1(&file, ID, Distributed),
            Err(PresetError::InvalidFormat)
        );
    }
}

#[test]
fn state_budget_counts_both_prefixes() {
    let mut state = vec![0; WIRE_MAX_STATE_BYTES as usize];
    state[..4].copy_from_slice(&(WIRE_MAX_STATE_BYTES - 8).to_le_bytes());
    let mut preset = encode_v1(&state, ID, Single).unwrap();
    assert_eq!(decode_v1(&preset, ID, Single).unwrap(), state);
    state.push(0);
    assert_eq!(encode_v1(&state, ID, Single), Err(PresetError::TooLarge));
    let list = preset.len() - 28;
    preset.insert(list, 0);
    preset[40..48].copy_from_slice(&i64::try_from(list + 1).unwrap().to_le_bytes());
    preset[list + 21..].copy_from_slice(&i64::from(WIRE_MAX_STATE_BYTES - 7).to_le_bytes());
    assert_eq!(decode_v1(&preset, ID, Single), Err(PresetError::TooLarge));
    preset.resize(WIRE_MAX_STATE_BYTES as usize + 97, 0);
    assert_eq!(
        decode_v1(&preset, ID, Distributed),
        Err(PresetError::TooLarge)
    );
}
