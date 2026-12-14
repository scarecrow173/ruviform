//! Independent, bounded, non-RT structural pass. Never reads movi payloads.
use crate::{
    demuxer::{Clock, emits, tick_advance},
    format::{self, StreamHead},
    riff::{self, ChunkHead},
};
use ruviform_media_core::Fact;
use ruviform_media_io::{
    AviMoviChunk, AviObservation, AviStreamFormat, AviStreamHeader, AviStreamObservation,
    CONTAINER_OBSERVATION_SEMANTICS_VERSION, ContainerObservation, Error, ErrorKind, MediaSource,
    Result, WavFormat,
};
use std::io::SeekFrom;
pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
pub(crate) const MAX_CHUNKS: usize = 1_000_000;
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
pub(crate) fn jump(s: &mut dyn MediaSource, pos: u64) -> Result<()> {
    if s.seek(SeekFrom::Start(pos))
        .map_err(|e| Error::with_source(ErrorKind::Io, e))?
        != pos
    {
        return Err(Error::from_kind(ErrorKind::Io));
    }
    Ok(())
}
pub(crate) fn observe(s: &mut dyn MediaSource, start: u64) -> Result<Fact<ContainerObservation>> {
    if s.stream_position().ok() != Some(start) {
        return Ok(Fact::Unsupported);
    }
    let scan = scan(s, start, false);
    jump(s, start)?;
    Ok(match scan {
        Ok(a) => Fact::Known(ContainerObservation::Avi(a)),
        Err(e) if e.kind() == ErrorKind::InvalidData => Fact::Malformed,
        Err(_) => Fact::Unsupported,
    })
}
fn word(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes([b[p], b[p + 1]])
}
fn dword(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}
fn format_fact(header: Fact<AviStreamHeader>, raw: &[u8]) -> Fact<AviStreamFormat> {
    let Fact::Known(h) = header else {
        return Fact::Unsupported;
    };
    match &h.fcc_type {
        b"auds" if raw.len() < 16 => Fact::Malformed,
        b"auds" => {
            let f = WavFormat {
                tag: word(raw, 0),
                channels: word(raw, 2),
                sample_rate: dword(raw, 4),
                byte_rate: dword(raw, 8),
                block_align: word(raw, 12),
                bits_per_sample: word(raw, 14),
            };
            if matches!(format::wave_format(raw), format::WaveClass::Malformed) {
                return Fact::Malformed;
            }
            Fact::Known(AviStreamFormat::Audio(f))
        }
        b"vids" => match format::dib_header(raw) {
            format::DibClass::Malformed => Fact::Malformed,
            format::DibClass::Rgb(d) | format::DibClass::Unsupported(d) => {
                Fact::Known(AviStreamFormat::Video {
                    compression: d.compression,
                    width: d.width,
                    height: d.height,
                    bits_per_pixel: d.bit_count,
                })
            }
        },
        _ => Fact::Unsupported,
    }
}
struct Scan<'a> {
    source: &'a mut dyn MediaSource,
    remaining: usize,
    classic: bool,
}
impl Scan<'_> {
    fn next(&mut self, pos: u64, end: u64) -> Result<ChunkHead> {
        self.remaining = self.remaining.checked_sub(1).ok_or_else(unsupported)?;
        jump(self.source, pos)?;
        let h = riff::read_head_at(self.source, end, pos)?.ok_or_else(invalid)?;
        if self.classic && (matches!(&h.id, b"indx" | b"dmlh" | b"RIFF") || &h.id[..2] == b"ix") {
            return Err(unsupported());
        }
        Ok(h)
    }
    fn list(&mut self, head: ChunkHead) -> Result<Option<[u8; 4]>> {
        if head.id != riff::LIST {
            return Ok(None);
        }
        if head.size < 4 {
            return Err(invalid());
        }
        let mut kind = [0; 4];
        riff::read_body(self.source, &mut kind)?;
        if self.classic && &kind == b"odml" {
            return Err(unsupported());
        }
        Ok(Some(kind))
    }
    fn stream(&mut self, mut pos: u64, end: u64, index: u32) -> Result<AviStreamObservation> {
        let mut header = Fact::NotDeclared;
        let mut format = None;
        let mut duplicate = false;
        let mut raw = [0; 40];
        while pos < end {
            let h = self.next(pos, end)?;
            if &h.id == b"strh" {
                if !matches!(header, Fact::NotDeclared) || h.size < 48 {
                    header = Fact::Malformed;
                } else {
                    let mut body = [0; 48];
                    riff::read_body(self.source, &mut body)?;
                    let f = format::stream_head(&body).ok_or_else(invalid)?;
                    header = Fact::Known(AviStreamHeader {
                        fcc_type: f.fcc_type,
                        fcc_handler: body[4..8].try_into().map_err(|_| invalid())?,
                        scale: f.scale,
                        rate: f.rate,
                        start: f.start,
                        length: f.length,
                        sample_size: f.sample_size,
                    });
                }
            } else if &h.id == b"strf" {
                duplicate |= format.is_some();
                let n = usize::try_from(h.size.min(40)).map_err(|_| invalid())?;
                riff::read_body(self.source, &mut raw[..n])?;
                format = Some(n);
            }
            pos = h.next_off(pos);
        }
        let format = if duplicate {
            Fact::Malformed
        } else {
            format.map_or(Fact::NotDeclared, |n| format_fact(header, &raw[..n]))
        };
        Ok(AviStreamObservation {
            index,
            header,
            format,
        })
    }
    fn streams(&mut self, mut pos: u64, end: u64) -> Result<Vec<AviStreamObservation>> {
        let mut rows = Vec::new();
        while pos < end {
            let head = self.next(pos, end)?;
            if self.list(head)? == Some(*b"strl") {
                if rows.len() == 1024 {
                    return Err(unsupported());
                }
                rows.try_reserve(1).map_err(|_| unsupported())?;
                rows.push(self.stream(
                    pos + 12,
                    pos + 8 + head.size,
                    u32::try_from(rows.len()).map_err(|_| unsupported())?,
                )?);
            }
            pos = head.next_off(pos);
        }
        Ok(rows)
    }
}
struct Timeline {
    head: Option<StreamHead>,
    clock: Clock,
    ordinal: u64,
    valid: bool,
}
impl Timeline {
    fn new(stream: &AviStreamObservation) -> Self {
        let head = stream.header.get().map(|h| StreamHead {
            fcc_type: h.fcc_type,
            scale: h.scale,
            rate: h.rate,
            start: h.start,
            length: h.length,
            sample_size: h.sample_size,
        });
        let clock = Clock {
            next: head.map_or(0, |h| u64::from(h.start) * u64::from(h.scale)),
            rem: 0,
        };
        Self {
            head,
            clock,
            ordinal: 0,
            valid: head.is_some_and(|h| h.rate != 0 && h.scale != 0),
        }
    }
    fn record(&mut self, h: ChunkHead, row: &mut AviMoviChunk) {
        if emits(h, self.head) {
            row.emitted = true;
            row.ordinal = Some(self.ordinal);
            self.ordinal += 1;
        }
        let advance = tick_advance(h, self.head, &mut self.clock);
        let start = self.clock.next;
        if self.valid
            && let Some(end) = start.checked_add(advance)
            && i64::try_from(end).is_ok()
            && let Ok(t) = i64::try_from(start)
        {
            row.start_tick = Fact::Known(t);
            row.advance = Fact::Known(advance);
            self.clock.next = end;
        } else {
            self.valid = false;
            row.start_tick = Fact::Malformed;
            row.advance = Fact::Malformed;
        }
    }
}
pub(crate) fn scan(s: &mut dyn MediaSource, start: u64, classic: bool) -> Result<AviObservation> {
    let end = s.seek(SeekFrom::End(0)).map_err(|_| unsupported())?;
    if classic {
        jump(s, 0)?;
        let root = riff::read_head_at(s, end, 0)?.ok_or_else(invalid)?;
        if root.id != riff::RIFF || root.size + 8 != end {
            return Err(unsupported());
        }
    }
    let mut parser = Scan {
        classic,
        source: s,
        remaining: MAX_CHUNKS,
    };
    let mut pos = 12;
    let mut streams = None;
    let mut movi = None;
    while pos < end {
        let head = parser.next(pos, end)?;
        if classic && &head.id == b"idx1" && movi.is_none() {
            return Err(unsupported());
        }
        match parser.list(head)?.as_ref() {
            Some(b"hdrl") => {
                if streams.is_some() {
                    return Err(invalid());
                }
                streams = Some(parser.streams(pos + 12, pos + 8 + head.size)?);
            }
            Some(b"movi") => {
                if movi.is_some() || pos + 12 != start {
                    return Err(invalid());
                }
                movi = Some(pos + 8 + head.size);
            }
            _ => (),
        }
        pos = head.next_off(pos);
    }
    let streams = streams.ok_or_else(invalid)?;
    let mut clocks = Vec::new();
    clocks
        .try_reserve_exact(streams.len())
        .map_err(|_| unsupported())?;
    clocks.extend(streams.iter().map(Timeline::new));
    let overhead = streams.capacity() * size_of::<AviStreamObservation>()
        + clocks.capacity() * size_of::<Timeline>();
    let cap = (MAX_BYTES - overhead) / size_of::<AviMoviChunk>();
    let mut chunks = Vec::new();
    let end = movi.ok_or_else(invalid)?;
    pos = start;
    while pos < end {
        let h = parser.next(pos, end)?;
        if parser.list(h)? == Some(*b"rec ") {
            return Err(unsupported());
        }
        if chunks.len() == cap {
            return Err(unsupported());
        }
        if chunks.len() == chunks.capacity() {
            let extra = (cap - chunks.len()).min(chunks.len().max(32));
            chunks.try_reserve_exact(extra).map_err(|_| unsupported())?;
        }
        let mut row = AviMoviChunk {
            id: h.id,
            header_offset: pos,
            size: h.size,
            payload: pos + 8..pos + 8 + h.size,
            stream_index: h.stream_chunk(),
            emitted: false,
            ordinal: None,
            start_tick: Fact::NotDeclared,
            advance: Fact::NotDeclared,
        };
        if let Some(clock) = row.stream_index.and_then(|i| clocks.get_mut(i as usize)) {
            clock.record(h, &mut row);
        }
        chunks.push(row);
        pos = h.next_off(pos);
    }
    Ok(AviObservation {
        semantics_version: CONTAINER_OBSERVATION_SEMANTICS_VERSION,
        streams,
        chunks,
    })
}
