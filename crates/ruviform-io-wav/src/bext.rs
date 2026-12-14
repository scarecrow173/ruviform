//! Bounded time-only broadcast extension. Do not expose identifiers or free text.
use crate::position::jump;
use ruviform_audio_core::SampleRate;
use ruviform_media_core::{Fact, MediaTime};
use ruviform_media_io::{Error, ErrorKind, Result};
use std::io::{Read, Seek};

/// Declared sample frames since midnight. Never automatically wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BextTimeReference {
    /// Count of sample frames, not bytes or individual channel samples.
    pub samples_since_midnight: u64,
}
impl BextTimeReference {
    /// True only inside the first 24 hours at this rate.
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
