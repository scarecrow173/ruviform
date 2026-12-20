//! Bounded broadcast-extension timing and caller-approved metadata.
use crate::position::jump;
use ruviform_audio_core::SampleRate;
use ruviform_media_core::{Fact, MediaTime};
use ruviform_media_io::{Error, ErrorKind, Result};
use std::io::{Read, Seek};

/// Declared sample frames since midnight. The wire field is an unsigned
/// 64-bit integer; writers preserve values outside one day rather than
/// rejecting or wrapping them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BextTimeReference {
    /// Count of sample frames, not bytes or individual channel samples.
    pub samples_since_midnight: u64,
}
impl BextTimeReference {
    /// True only inside the first 24 hours at this rate. This is an
    /// interpretation helper for callers, not a container validity rule.
    #[must_use]
    pub fn within_day(self, rate: SampleRate) -> bool {
        self.samples_since_midnight < 86_400 * u64::from(rate.get())
    }
    /// Keep the full sample count at the supplied time base.
    ///
    /// # Errors
    /// Returns a time overflow if signed ticks cannot represent the raw count.
    pub fn to_media_time(self, rate: SampleRate) -> Result<MediaTime> {
        Ok(MediaTime::new(
            i64::try_from(self.samples_since_midnight)
                .map_err(|_| Error::from_kind(ErrorKind::TimeOverflow))?,
            rate.time_base(),
        ))
    }
}
/// Source timing only. No date, zone, loudness or project origin inferred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BextTiming {
    /// Raw bext version, 0 to 2.
    pub version: u16,
    /// Raw time reference.
    pub reference: BextTimeReference,
}

fn invalid_value() -> Error {
    Error::from_kind(ErrorKind::InvalidValue)
}
fn fixed_text(value: &str, max: usize) -> Result<String> {
    if value.len() > max || !value.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(invalid_value());
    }
    Ok(value.to_owned())
}
fn coding_history(value: &str) -> Result<String> {
    let fits = u64::try_from(value.len()).is_ok_and(|len| len <= u64::from(u32::MAX) - 602);
    let printable = value
        .bytes()
        .all(|b| (0x20..=0x7e).contains(&b) || matches!(b, b'\r' | b'\n' | b'\t'));
    if !fits || !printable {
        return Err(invalid_value());
    }
    Ok(value.to_owned())
}
fn digits(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}
fn valid_date(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[..4]
            .iter()
            .chain(&b[5..7])
            .chain(&b[8..10])
            .all(u8::is_ascii_digit)
    {
        return false;
    }
    let year = digits(&b[..4]);
    let month = digits(&b[5..7]);
    let day = digits(&b[8..10]);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}
fn valid_time(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 8
        || b[2] != b':'
        || b[5] != b':'
        || !b[..2]
            .iter()
            .chain(&b[3..5])
            .chain(&b[6..8])
            .all(u8::is_ascii_digit)
    {
        return false;
    }
    digits(&b[..2]) < 24 && digits(&b[3..5]) < 60 && digits(&b[6..8]) < 60
}
fn write_fixed(slot: &mut [u8], value: Option<&str>) {
    if let Some(value) = value {
        slot[..value.len()].copy_from_slice(value.as_bytes());
    }
}

/// Validated broadcast-extension fields approved for embedding.
///
/// Construction is fail-closed: fixed ASCII fields must fit their wire
/// widths, date and time must use the BWF `YYYY-MM-DD` / `HH:MM:SS`
/// shapes, and coding history is ASCII without NUL or unrelated control
/// bytes. There is no API for appending an unparsed raw chunk. Strings
/// are never invented by the writer; only fields explicitly supplied by
/// the caller are nonzero.
///
/// Loudness measurements are outside this bounded profile. A UMID makes
/// the emitted chunk version 1; otherwise it remains version 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BextMetadata {
    reference: BextTimeReference,
    description: Option<String>,
    originator: Option<String>,
    originator_reference: Option<String>,
    origination_date: Option<String>,
    origination_time: Option<String>,
    umid: Option<[u8; 64]>,
    coding_history: Option<String>,
}
impl BextMetadata {
    /// Start an approved field set with its first-sample reference.
    #[must_use]
    pub const fn new(reference: BextTimeReference) -> Self {
        Self {
            reference,
            description: None,
            originator: None,
            originator_reference: None,
            origination_date: None,
            origination_time: None,
            umid: None,
            coding_history: None,
        }
    }
    /// First-sample reference carried by this field set.
    #[must_use]
    pub const fn reference(&self) -> BextTimeReference {
        self.reference
    }
    /// Replace the first-sample reference and preserve every approved field.
    #[must_use]
    pub fn with_reference(mut self, reference: BextTimeReference) -> Self {
        self.reference = reference;
        self
    }
    /// Approve a description of at most 256 printable ASCII bytes.
    pub fn with_description(mut self, value: &str) -> Result<Self> {
        self.description = Some(fixed_text(value, 256)?);
        Ok(self)
    }
    /// Approved description, when supplied.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
    /// Approve an originator of at most 32 printable ASCII bytes.
    pub fn with_originator(mut self, value: &str) -> Result<Self> {
        self.originator = Some(fixed_text(value, 32)?);
        Ok(self)
    }
    /// Approved originator, when supplied.
    #[must_use]
    pub fn originator(&self) -> Option<&str> {
        self.originator.as_deref()
    }
    /// Approve an originator reference of at most 32 printable ASCII bytes.
    pub fn with_originator_reference(mut self, value: &str) -> Result<Self> {
        self.originator_reference = Some(fixed_text(value, 32)?);
        Ok(self)
    }
    /// Approved originator reference, when supplied.
    #[must_use]
    pub fn originator_reference(&self) -> Option<&str> {
        self.originator_reference.as_deref()
    }
    /// Approve a calendar date in BWF `YYYY-MM-DD` form.
    pub fn with_origination_date(mut self, value: &str) -> Result<Self> {
        if !valid_date(value) {
            return Err(invalid_value());
        }
        self.origination_date = Some(value.to_owned());
        Ok(self)
    }
    /// Approved origination date, when supplied.
    #[must_use]
    pub fn origination_date(&self) -> Option<&str> {
        self.origination_date.as_deref()
    }
    /// Approve a time of day in BWF `HH:MM:SS` form.
    pub fn with_origination_time(mut self, value: &str) -> Result<Self> {
        if !valid_time(value) {
            return Err(invalid_value());
        }
        self.origination_time = Some(value.to_owned());
        Ok(self)
    }
    /// Approved origination time, when supplied.
    #[must_use]
    pub fn origination_time(&self) -> Option<&str> {
        self.origination_time.as_deref()
    }
    /// Approve a complete 64-byte UMID field. The bytes are opaque here;
    /// consumers remain responsible for their identifier policy.
    #[must_use]
    pub fn with_umid(mut self, value: [u8; 64]) -> Self {
        self.umid = Some(value);
        self
    }
    /// Approved UMID bytes, when supplied.
    #[must_use]
    pub const fn umid(&self) -> Option<&[u8; 64]> {
        self.umid.as_ref()
    }
    /// Approve ASCII coding history. CR, LF and tab are the only control
    /// bytes allowed in this free-text suffix.
    pub fn with_coding_history(mut self, value: &str) -> Result<Self> {
        self.coding_history = Some(coding_history(value)?);
        Ok(self)
    }
    /// Approved coding history, when supplied.
    #[must_use]
    pub fn coding_history(&self) -> Option<&str> {
        self.coding_history.as_deref()
    }
    pub(crate) fn payload(&self) -> Vec<u8> {
        let mut body = vec![0; 602];
        write_fixed(&mut body[..256], self.description());
        write_fixed(&mut body[256..288], self.originator());
        write_fixed(&mut body[288..320], self.originator_reference());
        write_fixed(&mut body[320..330], self.origination_date());
        write_fixed(&mut body[330..338], self.origination_time());
        body[338..346].copy_from_slice(&self.reference.samples_since_midnight.to_le_bytes());
        body[346..348].copy_from_slice(&u16::from(self.umid.is_some()).to_le_bytes());
        if let Some(umid) = self.umid {
            body[348..412].copy_from_slice(&umid);
        }
        if let Some(history) = &self.coding_history {
            body.extend_from_slice(history.as_bytes());
        }
        body
    }
    pub(crate) fn chunk_len(&self) -> u64 {
        let body = 602
            + self
                .coding_history
                .as_ref()
                .map_or(0, |value| value.len() as u64);
        8 + body + (body & 1)
    }
}
/// Parse the 602-byte fixed prefix; coding history is not inspected.
///
/// # Errors
/// Invalid declared length, short prefix or unknown version.
pub fn parse_bext_timing(prefix: &[u8], declared_len: u64) -> Result<BextTiming> {
    if declared_len < 602 {
        return Err(Error::from_kind(ErrorKind::InvalidData));
    }
    if prefix.len() < 602 {
        return Err(Error::from_kind(ErrorKind::UnexpectedEos));
    }
    let version = u16::from_le_bytes([prefix[346], prefix[347]]);
    if version > 2 {
        return Err(Error::from_kind(ErrorKind::Unsupported));
    }
    let mut time = [0; 8];
    time.copy_from_slice(&prefix[338..346]);
    Ok(BextTiming {
        version,
        reference: BextTimeReference {
            samples_since_midnight: u64::from_le_bytes(time),
        },
    })
}
/// Given only bext (absolute body offset, declared length) pairs from a
/// chunk scan, read at most one prefix and restore the cursor. Non-RT.
///
/// # Errors
/// Seek/read failure, including failure to restore the original position.
pub fn observe_bext_timing<S: Read + Seek>(
    source: &mut S,
    chunks: impl IntoIterator<Item = (u64, u64)>,
) -> Result<Fact<BextTiming>> {
    let mut items = chunks.into_iter();
    let Some((offset, size)) = items.next() else {
        return Ok(Fact::NotDeclared);
    };
    if items.next().is_some() || size < 602 {
        return Ok(Fact::Malformed);
    }
    let io = |e| Error::with_source(ErrorKind::Io, e);
    let saved = source.stream_position().map_err(io)?;
    let mut prefix = [0u8; 602];
    if let Err(e) = jump(source, offset) {
        jump(source, saved)?;
        return Err(e);
    }
    let read = source.read_exact(&mut prefix);
    jump(source, saved)?;
    if let Err(e) = read {
        return if e.kind() == std::io::ErrorKind::UnexpectedEof {
            Ok(Fact::Malformed)
        } else {
            Err(io(e))
        };
    }
    Ok(match parse_bext_timing(&prefix, size) {
        Ok(t) => Fact::Known(t),
        Err(e) if e.kind() == ErrorKind::Unsupported => Fact::Unsupported,
        Err(_) => Fact::Malformed,
    })
}
