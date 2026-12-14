//! Non-RT, bounded Standard MIDI File IO. Absolute ticks are track-local;
//! no tempo map, playback, or merging is implied, including for format 2.
use ruviform_media_core::SmfDivision;
use std::ops::Range;

mod read;
mod write;
pub use read::parse_smf;
pub use write::{encode_edited, encode_smf};

/// Required budgets. Chunks include the header; events include every EOT.
/// Individual payloads include header extensions, opaque data, MIDI data,
/// meta and `SysEx` bodies, not the aggregate enclosing track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmfLimits {
    pub input_bytes: usize,
    pub chunks: usize,
    pub tracks: usize,
    pub events: usize,
    pub payload_bytes: usize,
    pub output_bytes: usize,
}

/// The first failed check, with zero-based byte offset and track when known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmfError {
    pub kind: ErrorKind,
    pub offset: usize,
    pub track: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    Malformed,
    Unsupported,
    Limit(Limit),
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Limit {
    Input,
    Chunks,
    Tracks,
    Events,
    Payload,
    Output,
    Allocation,
}

type Result<T> = std::result::Result<T, SmfError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Mode {
    Original,
    Canonical,
}

/// No mutable access to the original path. Consume this value to edit.
#[derive(Debug)]
pub struct SmfDocument<'a> {
    limits: SmfLimits,
    original: &'a [u8],
    score: Score<'a>,
}

impl<'a> SmfDocument<'a> {
    #[must_use]
    pub fn score(&self) -> &Score<'a> {
        &self.score
    }
    #[must_use]
    pub fn into_editable(self) -> Score<'a> {
        self.score
    }
}

/// Editable track data. Source locations are provenance, never output offsets.
/// The writer uses vector order and recomputes indices and lengths.
#[derive(Debug, PartialEq, Eq)]
pub struct Score<'a> {
    pub format: u16,
    pub division: SmfDivision,
    pub extension: &'a [u8],
    pub chunks: Vec<Chunk<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub source_range: Range<usize>,
    pub data: ChunkData<'a>,
}

#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ChunkData<'a> {
    Track(Vec<Event<'a>>),
    Opaque { id: [u8; 4], payload: &'a [u8] },
}

#[derive(Debug, PartialEq, Eq)]
pub struct Event<'a> {
    pub track: usize,
    pub ordinal: usize,
    pub absolute_tick: i64,
    pub kind: EventKind<'a>,
    /// Delta's first byte through one past the last payload byte.
    pub source_range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EventKind<'a> {
    Channel { status: u8, data: &'a [u8] },
    Meta { tag: u8, payload: &'a [u8] },
    SysEx { status: u8, payload: &'a [u8] },
}

impl EventKind<'_> {
    fn is_end(self) -> bool {
        matches!(self, Self::Meta { tag: 0x2f, .. })
    }
}

fn channel_len(status: u8) -> usize {
    if matches!(status, 0xc0..=0xdf) { 1 } else { 2 }
}

fn valid_tracks(format: u16, count: usize) -> bool {
    match format {
        0 => count == 1,
        1 | 2 => count != 0,
        _ => false,
    }
}

#[derive(Clone, Copy, Default)]
struct Position {
    offset: usize,
    track: Option<usize>,
}
impl Position {
    fn error(self, kind: ErrorKind) -> SmfError {
        SmfError {
            kind,
            offset: self.offset,
            track: self.track,
        }
    }
    fn require(self, condition: bool) -> Result<()> {
        if condition {
            Ok(())
        } else {
            Err(self.error(ErrorKind::Malformed))
        }
    }
    fn budget(self, allowed: bool, which: Limit) -> Result<()> {
        if allowed {
            Ok(())
        } else {
            Err(self.error(ErrorKind::Limit(which)))
        }
    }
    fn add(self, n: usize) -> Result<usize> {
        self.offset
            .checked_add(n)
            .ok_or_else(|| self.error(ErrorKind::Overflow))
    }
    fn push<T>(self, items: &mut Vec<T>, item: T) -> Result<()> {
        items
            .try_reserve(1)
            .map_err(|_| self.error(ErrorKind::Limit(Limit::Allocation)))?;
        items.push(item);
        Ok(())
    }
}
