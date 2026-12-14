//! Bounded non-RT RF64 input. One ds64, one fmt16 or extensible fmt, one data.
//! No format probing fallback, PCM conversion or inferred duration.
use crate::{BextTiming, observe_bext_timing};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_media_core::{Fact, StreamId, TickTimestamp};
use ruviform_media_io::{
    Error, ErrorKind, ExtensibleFacts, MediaSource, Packet, PacketFlags, Result, Subformat,
    WavFormat,
};
use std::io::{Read, Seek, SeekFrom};

/// Source declarations and derived geometry. Absolute positions refer to
/// the same seekable source from which this object was read.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Rf64Facts {
    /// RF64 signature position.
    pub start: u64,
    /// Declared ds64 RIFF size excluding the first eight bytes.
    pub riff_size: u64,
    /// Declared ds64 data size, excluding pad.
    pub data_size: u64,
    /// Raw ds64 count. Zero means unspecified.
    pub sample_count: u64,
    /// Extensible file declarations. The container width, not valid bits,
    /// determines packet storage. No decoder or device mapping is implied.
    pub extensible: Fact<ExtensibleFacts>,
    /// Validated file rate, layout and sample encoding.
    pub format: AudioFormat,
    /// Interleaved bytes per sample frame.
    pub block_align: u16,
    /// First byte after the data size sentinel.
    pub data_start: u64,
    /// Derived from data size divided by block alignment.
    pub frames: u64,
    /// Optional declared BWF timing, independent of presentation timestamps.
    pub bext: Fact<BextTiming>,
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
fn short() -> Error {
    Error::from_kind(ErrorKind::UnexpectedEos)
}
fn overflow() -> Error {
    Error::from_kind(ErrorKind::TimeOverflow)
}
fn value() -> Error {
    Error::from_kind(ErrorKind::InvalidValue)
}
fn io(e: std::io::Error) -> Error {
    Error::with_source(ErrorKind::Io, e)
}
fn read_error(e: std::io::Error) -> Error {
    let kind = if e.kind() == std::io::ErrorKind::UnexpectedEof {
        ErrorKind::UnexpectedEos
    } else {
        ErrorKind::Io
    };
    Error::with_source(kind, e)
}
fn read<const N: usize>(s: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    s.read_exact(&mut b).map_err(read_error)?;
    Ok(b)
}
fn jump(s: &mut impl Seek, pos: u64) -> Result<()> {
    if s.seek(SeekFrom::Start(pos)).map_err(io)? != pos {
        return Err(Error::from_kind(ErrorKind::Io));
    }
    Ok(())
}
struct Directory {
    start: u64,
    riff_size: u64,
    data_size: u64,
    sample_count: u64,
    data_start: u64,
    format: WavFormat,
    extensible: Fact<ExtensibleFacts>,
    timing: Vec<(u64, u64)>,
}
fn pcm_format(f: WavFormat, ext: Fact<ExtensibleFacts>) -> Result<AudioFormat> {
    let (tag, layout) = match ext {
        Fact::NotDeclared => (
            f.tag,
            match f.channels {
                0 => return Err(invalid()),
                1 => ChannelLayout::Mono,
                2 => ChannelLayout::Stereo,
                _ => return Err(unsupported()),
            },
        ),
        Fact::Known(e) => (
            match e.kind {
                Subformat::Pcm => 1,
                Subformat::IeeeFloat => 3,
                _ => return Err(unsupported()),
            },
            e.declared_layout()?,
        ),
        Fact::Malformed => return Err(invalid()),
        _ => return Err(unsupported()),
    };
    let sample_format = match (tag, f.bits_per_sample) {
        (1, 8) => SampleFormat::U8,
        (1, 16) => SampleFormat::S16,
        (1, 24) => SampleFormat::S24,
        (1, 32) => SampleFormat::S32,
        (3, 32) => SampleFormat::F32,
        (3, 64) if f.tag == 0xfffe => SampleFormat::F64,
        _ => return Err(unsupported()),
    };
    if !f.pcm_geometry_valid() {
        return Err(invalid());
    }
    Ok(AudioFormat {
        sample_rate: SampleRate::new(f.sample_rate).map_err(|_| invalid())?,
        layout,
        sample_format,
    })
}
fn directory(s: &mut impl MediaSource) -> Result<Directory> {
    let start = s.stream_position().map_err(io)?;
    let end = s.seek(SeekFrom::End(0)).map_err(io)?;
    jump(s, start)?;
    if read::<4>(s)? != *b"RF64" {
        return Err(unsupported());
    }
    if read::<8>(s)? != *b"\xff\xff\xff\xffWAVE" || read::<4>(s)? != *b"ds64" {
        return Err(invalid());
    }
    let ds_len = u64::from(u32::from_le_bytes(read(s)?));
    if ds_len < 28 {
        return Err(invalid());
    }
    let riff_size = u64::from_le_bytes(read(s)?);
    let data_size = u64::from_le_bytes(read(s)?);
    let sample_count = u64::from_le_bytes(read(s)?);
    let count = u64::from(u32::from_le_bytes(read(s)?));
    let declared_end = start
        .checked_add(8)
        .and_then(|v| v.checked_add(riff_size))
        .ok_or_else(overflow)?;
    if declared_end > end {
        return Err(short());
    }
    if declared_end != end || ds_len < 28 + 12 * count {
        return Err(invalid());
    }
    if ds_len != 28 || count != 0 {
        return Err(unsupported());
    }
    let mut pos = start.checked_add(48).ok_or_else(overflow)?;
    let mut fmt = None;
    let mut data = None;
    let mut timing = Vec::new();
    let mut chunks = 1;
    while pos < end {
        if chunks == 65_536 {
            return Err(unsupported());
        }
        chunks += 1;
        if end - pos < 8 {
            return Err(invalid());
        }
        jump(s, pos)?;
        let id = read::<4>(s)?;
        let size = u32::from_le_bytes(read(s)?);
        let body = pos + 8;
        let len = if id == *b"data" {
            if size != u32::MAX || data.replace(body).is_some() {
                return Err(invalid());
            }
            data_size
        } else {
            if size == u32::MAX {
                return Err(unsupported());
            }
            u64::from(size)
        };
        pos = body
            .checked_add(len)
            .and_then(|v| v.checked_add(len & 1))
            .ok_or_else(overflow)?;
        if pos > end {
            return Err(invalid());
        }
        match &id {
            b"ds64" => return Err(invalid()),
            b"fmt " if fmt.is_some() => return Err(invalid()),
            b"fmt " => {
                if len < 16 {
                    return Err(invalid());
                }
                let f = WavFormat::from_fmt16(read(s)?);
                if f.tag != 0xfffe && len != 16 {
                    return Err(unsupported());
                }
                fmt = Some((f, f.read_extensible_fmt(s, len).map_err(read_error)?));
            }
            b"bext" if timing.len() < 2 => timing.push((body, len)),
            _ => (),
        }
    }
    let (format, extensible) = fmt.ok_or_else(invalid)?;
    Ok(Directory {
        start,
        riff_size,
        data_size,
        sample_count,
        data_start: data.ok_or_else(invalid)?,
        format,
        extensible,
        timing,
    })
}

/// Inspect file declarations without requiring a supported PCM format or
/// inferring speaker roles. Non-RT. Validates RF64 chunk bounds, not decoded
/// geometry, sample count or playable layout. Restores the original position.
///
/// # Errors
/// Unsupported directory profile, malformed structure, bounds or I/O failure.
pub fn observe_rf64_format(s: &mut impl MediaSource) -> Result<(WavFormat, Fact<ExtensibleFacts>)> {
    let start = s.stream_position().map_err(io)?;
    let result = directory(s);
    jump(s, start)?;
    result.map(|d| (d.format, d.extensible))
}

fn scan(s: &mut impl MediaSource) -> Result<Rf64Facts> {
    let Directory {
        start,
        riff_size,
        data_size,
        sample_count,
        data_start,
        format: f,
        extensible,
        timing,
    } = directory(s)?;
    let format = pcm_format(f, extensible)?;
    let block_align = f.block_align;
    if !data_size.is_multiple_of(u64::from(block_align)) {
        return Err(invalid());
    }
    let frames = data_size / u64::from(block_align);
    if sample_count != 0 && sample_count != frames {
        return Err(invalid());
    }
    i64::try_from(frames).map_err(|_| overflow())?;
    let bext = observe_bext_timing(s, timing)?;
    Ok(Rf64Facts {
        start,
        riff_size,
        data_size,
        sample_count,
        extensible,
        format,
        block_align,
        data_start,
        frames,
        bext,
    })
}

/// Non-RT, seekable RF64 PCM packet reader. The caller must keep the
/// underlying source immutable. No codec or playback capability is implied.
#[derive(Debug)]
pub struct Rf64PcmReader<S: MediaSource> {
    source: S,
    facts: Rf64Facts,
    cursor: u64,
    index: u64,
    capacity: u64,
}
impl<S: MediaSource> Rf64PcmReader<S> {
    /// Validate and scan metadata from the current position, never buffering
    /// audio. The byte budget must accommodate at least one complete frame.
    ///
    /// # Errors
    /// Invalid or unsupported geometry, truncation, I/O, timestamp overflow,
    /// or insufficient packet byte budget.
    pub fn open(mut source: S, max_packet_bytes: usize) -> Result<Self> {
        if max_packet_bytes == 0 {
            return Err(value());
        }
        let facts = scan(&mut source)?;
        let capacity = (max_packet_bytes / usize::from(facts.block_align)).min(4096) as u64;
        if capacity == 0 {
            return Err(value());
        }
        jump(&mut source, facts.data_start)?;
        Ok(Self {
            source,
            facts,
            cursor: 0,
            index: 0,
            capacity,
        })
    }
    /// Declared and derived facts for this input.
    #[must_use]
    pub const fn facts(&self) -> &Rf64Facts {
        &self.facts
    }
    /// Position at a complete sample frame or exactly one past the end.
    /// Resets the returned packet ordinal only on success.
    ///
    /// # Errors
    /// Out of bounds, unrepresentable position, or source seek failure.
    pub fn seek_frame(&mut self, frame: u64) -> Result<()> {
        if frame > self.facts.frames {
            return Err(value());
        }
        self.position(frame)?;
        self.cursor = frame;
        self.index = 0;
        Ok(())
    }
    fn position(&mut self, frame: u64) -> Result<()> {
        let pos = frame
            .checked_mul(u64::from(self.facts.block_align))
            .and_then(|n| self.facts.data_start.checked_add(n))
            .ok_or_else(overflow)?;
        jump(&mut self.source, pos)
    }
    /// Return raw wire bytes for at most 4096 frames. Time base is 1/rate.
    /// EOF is stable. Reposition before every read to recover after a partial
    /// source error without replaying a suffix as the start of a packet.
    ///
    /// # Errors
    /// Packet index or time overflow, failed seek, I/O failure or truncation.
    pub fn read_packet(&mut self) -> Result<Option<Packet>> {
        let n = self.capacity.min(self.facts.frames - self.cursor);
        if n == 0 {
            return Ok(None);
        }
        let next_index = self.index.checked_add(1).ok_or_else(overflow)?;
        let len = usize::try_from(n)
            .map_err(|_| overflow())?
            .checked_mul(usize::from(self.facts.block_align))
            .ok_or_else(overflow)?;
        let pts = Some(TickTimestamp::derived(
            i64::try_from(self.cursor).map_err(|_| overflow())?,
        ));
        self.position(self.cursor)?;
        let mut data = vec![0; len];
        self.source.read_exact(&mut data).map_err(read_error)?;
        let packet = Packet {
            stream: StreamId(0),
            index: self.index,
            pts,
            dts: pts,
            duration: Some(n),
            trim_start: 0,
            trim_end: 0,
            flags: PacketFlags::KEYFRAME,
            data,
        };
        self.cursor += n;
        self.index = next_index;
        Ok(Some(packet))
    }
}
