//! Independent oracle authored with `tests/fixtures/make_bank.py` (synthetic
//! PCM, two explicitly encoded presets). No synthesizer or device required.
use ruviform_io_sf2::{BankIdentity, Error, MAX_BYTES, PARSER, inspect, inspect_reader};
use sha2::{Digest, Sha256};
use std::io::{self, Cursor, Read};

const BANK: &[u8] = include_bytes!("fixtures/two-banks.sf2");
const KNOWN: BankIdentity = BankIdentity {
    byte_len: 704,
    sha256: [
        0xfd, 0x2d, 0xaa, 0x3b, 0xf0, 0x6f, 0xda, 0x31, 0x7e, 0xad, 0xfa, 0x1d, 0xdb, 0x43, 0x73,
        0x4c, 0xdd, 0x46, 0x4d, 0x93, 0x4f, 0x41, 0x95, 0x65, 0xc9, 0x1a, 0x88, 0xd8, 0x71, 0xe8,
        0x9f, 0xda,
    ],
};

fn identify(data: &[u8]) -> BankIdentity {
    BankIdentity {
        byte_len: data.len() as u64,
        sha256: Sha256::digest(data).into(),
    }
}

fn payload(tag: &[u8]) -> usize {
    BANK.windows(4).position(|x| x == tag).unwrap() + 8
}

#[test]
fn assigned_bank_only_and_reproducible_physical_order() {
    let bank = inspect(BANK, KNOWN).unwrap();
    assert_eq!(bank, inspect_reader(Cursor::new(BANK), KNOWN).unwrap());
    assert_eq!(bank.identity(), KNOWN);
    assert_eq!(bank.parser(), PARSER);
    let entries: Vec<_> = bank
        .presets()
        .iter()
        .map(|p| (p.ordinal, p.bank, p.program, p.name.as_str()))
        .collect();
    assert_eq!(entries, [(0, 0, 0, "First"), (1, 42, 0, "Second")]);
    let found = bank.select(42, 0).unwrap();
    assert_eq!(found.identity(), KNOWN);
    assert_eq!(found.parser(), PARSER);
    assert_eq!(found.preset().name, "Second");
    assert_eq!(bank.select(0, 0).unwrap().preset().name, "First");
    assert_eq!(bank.select(1, 0).unwrap_err(), Error::MissingPreset);
    assert_eq!(bank.select(42, 1).unwrap_err(), Error::MissingPreset);
    assert_eq!(bank.select(16_384, 0).unwrap_err(), Error::InvalidKey);
    assert_eq!(bank.select(0, 128).unwrap_err(), Error::InvalidKey);
}

#[test]
fn duplicate_is_ambiguous_but_never_the_terminal() {
    let mut data = BANK.to_vec();
    let at = payload(b"phdr") + 38 + 22;
    data[at..at + 2].copy_from_slice(&0u16.to_le_bytes());
    let bank = inspect(&data, identify(&data)).unwrap();
    assert_eq!(bank.presets().len(), 2);
    assert_eq!(bank.select(0, 0).unwrap_err(), Error::AmbiguousPreset);
    data[at..at + 2].copy_from_slice(&16_384u16.to_le_bytes());
    let bank = inspect(&data, identify(&data)).unwrap();
    assert_eq!(bank.select(0, 0).unwrap().preset().name, "First");
    assert_eq!(bank.presets()[1].bank, 16_384);
    assert_eq!(bank.select(16_384, 0).unwrap_err(), Error::InvalidKey);
}

#[test]
fn changed_file_with_same_name_and_length_is_not_the_original() {
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    // create_new prevents replacing an unrelated or left-over test file.
    let file = ruviform_test_support::test_tmp_dir()
        .join(format!("ruviform-sf2-{}-identity.sf2", std::process::id()));
    let mut handle = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
        .unwrap();
    handle.write_all(BANK).unwrap();
    drop(handle);
    assert_eq!(
        inspect_reader(File::open(&file).unwrap(), KNOWN)
            .unwrap()
            .identity(),
        KNOWN
    );
    let mut changed = BANK.to_vec();
    changed[payload(b"smpl") + 2] ^= 1;
    fs::write(&file, &changed).unwrap();
    let result = inspect_reader(File::open(&file).unwrap(), KNOWN);
    fs::remove_file(&file).unwrap();
    assert_eq!(result.unwrap_err(), Error::DigestMismatch);
}

#[test]
fn preflight_rejects_lengths_padding_missing_lists_and_bad_indices() {
    for (offset, bytes) in [
        (4, u32::MAX.to_le_bytes().to_vec()),
        (payload(b"phdr") - 4, u32::MAX.to_le_bytes().to_vec()),
        (payload(b"pbag") + 4, u16::MAX.to_le_bytes().to_vec()),
        (payload(b"phdr") + 24, 2u16.to_le_bytes().to_vec()),
        (payload(b"igen") + 2, 1u16.to_le_bytes().to_vec()), // sample terminal
        (payload(b"pgen") + 2, 1u16.to_le_bytes().to_vec()), // instrument terminal
        (payload(b"shdr") + 24, u32::MAX.to_le_bytes().to_vec()),
        (payload(b"phdr") + 2 * 38, b"Bad".to_vec()),
        (payload(b"pmod") - 8, b"XXXX".to_vec()),
        (payload(b"INAM") - 4, 3u32.to_le_bytes().to_vec()), // nonzero pad
    ] {
        let mut data = BANK.to_vec();
        data[offset..offset + bytes.len()].copy_from_slice(&bytes);
        assert_eq!(
            inspect(&data, identify(&data)).unwrap_err(),
            Error::Malformed
        );
    }
    let short = &BANK[..BANK.len() - 1];
    assert_eq!(inspect(short, KNOWN).unwrap_err(), Error::LengthMismatch);
    assert_eq!(
        inspect(short, identify(short)).unwrap_err(),
        Error::Malformed
    );
    let mut with_trailer = BANK.to_vec();
    with_trailer.push(0);
    assert_eq!(
        inspect(&with_trailer, identify(&with_trailer)).unwrap_err(),
        Error::Malformed
    );
}

struct NoReads;
impl Read for NoReads {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("over-limit declared length must fail before reading");
    }
}

#[test]
fn unsupported_pcm_profiles_and_input_limit_are_not_success() {
    for (tag, new_bytes) in [(b"smpl", &b"OggS"[..]), (b"ifil", &[3, 0][..])] {
        let mut data = BANK.to_vec();
        let at = payload(tag);
        data[at..at + new_bytes.len()].copy_from_slice(new_bytes);
        assert_eq!(
            inspect(&data, identify(&data)).unwrap_err(),
            Error::Unsupported
        );
    }
    let unknown = b"not a soundfont";
    assert_eq!(
        inspect(unknown, identify(unknown)).unwrap_err(),
        Error::Unsupported
    );
    let oversized = BankIdentity {
        byte_len: MAX_BYTES as u64 + 1,
        ..KNOWN
    };
    assert_eq!(
        inspect_reader(NoReads, oversized).unwrap_err(),
        Error::InputLimit
    );
    let mut extra = Cursor::new(vec![0_u8; 1_000]);
    assert_eq!(
        inspect_reader(&mut extra, KNOWN).unwrap_err(),
        Error::LengthMismatch
    );
    assert_eq!(extra.position(), KNOWN.byte_len + 1);
}

#[test]
fn physically_present_oversized_hydra_table_is_rejected_before_parser_allocation() {
    let at = payload(b"pmod");
    let additional = 65_536 * 10;
    let mut data = BANK.to_vec();
    data.splice(at..at, std::iter::repeat_n(0, additional));
    for pos in [4, payload(b"phdr") - 16, at - 4] {
        let size = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
        let size = size + u32::try_from(additional).unwrap();
        data[pos..pos + 4].copy_from_slice(&size.to_le_bytes());
    }
    assert_eq!(
        inspect(&data, identify(&data)).unwrap_err(),
        Error::RecordLimit
    );
}
