//! Non-RT SF2 inspection and explicit, bounded offline sample playback.
//! Identity, metadata selection and playback preparation use the same immutable bytes.
use sha2::{Digest, Sha256};
use std::io::{self, Read};

pub mod offline;
mod preflight;

/// Maximum serialized input, including RIFF and headers.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Exact parser version/revision whose input assumptions are checked.
pub const PARSER: &str = "rustysynth/1.3.8@8aa60afb3c14be0fd53d3ef40ef44a7ff8b72a45";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BankIdentity {
    pub byte_len: u64,
    pub sha256: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preset {
    /// Physical header ordinal, excluding the terminal header.
    pub ordinal: usize,
    pub bank: u16,
    pub program: u16,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bank {
    identity: BankIdentity,
    parser: &'static str,
    presets: Vec<Preset>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedPreset<'a> {
    bank: &'a Bank,
    preset: &'a Preset,
}

impl<'a> SelectedPreset<'a> {
    #[must_use]
    pub const fn identity(self) -> BankIdentity {
        self.bank.identity()
    }

    #[must_use]
    pub const fn parser(self) -> &'static str {
        self.bank.parser()
    }

    #[must_use]
    pub const fn preset(self) -> &'a Preset {
        self.preset
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Error {
    InputLimit,
    RecordLimit,
    LengthMismatch,
    DigestMismatch,
    Malformed,
    Unsupported,
    InvalidKey,
    MissingPreset,
    AmbiguousPreset,
    Read(io::ErrorKind),
}

impl Bank {
    #[must_use]
    pub const fn identity(&self) -> BankIdentity {
        self.identity
    }

    #[must_use]
    pub const fn parser(&self) -> &'static str {
        self.parser
    }

    #[must_use]
    pub fn presets(&self) -> &[Preset] {
        &self.presets
    }

    /// No GM fallback, modulo, first-match rule or implicit rendering.
    pub fn select(&self, bank: u16, program: u16) -> Result<SelectedPreset<'_>, Error> {
        if bank > 16_383 || program > 127 {
            return Err(Error::InvalidKey);
        }
        let mut found = self
            .presets
            .iter()
            .filter(|p| (p.bank, p.program) == (bank, program));
        let preset = found.next().ok_or(Error::MissingPreset)?;
        if found.next().is_some() {
            return Err(Error::AmbiguousPreset);
        }
        Ok(SelectedPreset { bank: self, preset })
    }
}

/// Reads at most the recorded length plus a one-byte strict EOF probe.
/// Accepts an already opened reader; never reopens a pathname.
pub fn inspect_reader(mut input: impl Read, expected: BankIdentity) -> Result<Bank, Error> {
    if expected.byte_len > MAX_BYTES as u64 {
        return Err(Error::InputLimit);
    }
    let mut bytes = Vec::new();
    input
        .by_ref()
        .take(expected.byte_len + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::Read(e.kind()))?;
    inspect(&bytes, expected)
}

/// Check the length, digest and preflight bounds before invoking the real parser.
pub fn inspect(bytes: &[u8], expected: BankIdentity) -> Result<Bank, Error> {
    if bytes.len() > MAX_BYTES || expected.byte_len > MAX_BYTES as u64 {
        return Err(Error::InputLimit);
    }
    if bytes.len() as u64 != expected.byte_len {
        return Err(Error::LengthMismatch);
    }
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    if digest != expected.sha256 {
        return Err(Error::DigestMismatch);
    }
    preflight::validate(bytes)?;
    let mut reader = bytes;
    let sf = rustysynth::SoundFont::new(&mut reader).map_err(|_| Error::Malformed)?;
    if !reader.is_empty() {
        return Err(Error::Malformed);
    }
    let presets = sf
        .get_presets()
        .iter()
        .enumerate()
        .map(|(ordinal, p)| {
            Ok(Preset {
                ordinal,
                bank: u16::try_from(p.get_bank_number()).map_err(|_| Error::Malformed)?,
                program: u16::try_from(p.get_patch_number()).map_err(|_| Error::Malformed)?,
                name: p.get_name().to_owned(),
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(Bank {
        identity: expected,
        parser: PARSER,
        presets,
    })
}
