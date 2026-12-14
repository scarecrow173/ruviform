//! Classic idx1 only. Every row, including audio, is checked against the
//! independent physical scan before a single video landing is exposed.
use crate::{
    decoder::StreamParams,
    demuxer::{Clock, StreamState, tick_advance},
    observation::{MAX_BYTES, jump, scan},
    riff::{self, ChunkHead},
};
use ruviform_media_core::{Fact, MediaTime, StreamId, TimeBase};
use ruviform_media_io::{
    AviMoviChunk, AviObservation, AviStreamFormat, AviStreamObservation, Error, ErrorKind,
    MediaSource, Result,
};
use std::io::SeekFrom;
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
fn value() -> Error {
    Error::from_kind(ErrorKind::InvalidValue)
}
fn overflow() -> Error {
    Error::from_kind(ErrorKind::TimeOverflow)
}
pub(crate) struct VideoIndex {
    rows: Vec<Landing>,
    end: MediaTime,
}
#[derive(Clone, Copy)]
pub(crate) struct Landing {
    pub(crate) pos: u64,
    pub(crate) clocks: [Clock; 2],
    pub(crate) ordinals: [u64; 2],
    pts: MediaTime,
}
impl VideoIndex {
    pub(crate) fn find(&self, at: MediaTime) -> Result<Landing> {
        if at >= self.end {
            return Err(value());
        }
        let index = self
            .rows
            .partition_point(|r| r.pts <= at)
            .checked_sub(1)
            .ok_or_else(value)?;
        Ok(self.rows[index])
    }
}
fn time(n: u64, base: TimeBase) -> Result<MediaTime> {
    Ok(MediaTime::new(
        i64::try_from(n).map_err(|_| overflow())?,
        base,
    ))
}
/// The lazy reader treats a trailing segment as a RIFF size mismatch.
/// In the explicit index path, classify a second AVIX as `OpenDML` instead.
pub(crate) fn preflight(src: &mut dyn MediaSource) -> Result<()> {
    let len = src.seek(SeekFrom::End(0)).map_err(|_| unsupported())?;
    jump(src, 0)?;
    if len >= 12 {
        let mut b = [0; 12];
        riff::read_body(src, &mut b)?;
        let end = 8 + u64::from(u32::from_le_bytes(
            b[4..8].try_into().map_err(|_| invalid())?,
        ));
        if &b[..4] == b"RIFF" && &b[8..] == b"AVI " && len >= end + 12 {
            jump(src, end)?;
            riff::read_body(src, &mut b)?;
            if &b[..4] == b"RIFF" && &b[8..] == b"AVIX" {
                return Err(unsupported());
            }
        }
    }
    jump(src, 0)
}
fn load(src: &mut dyn MediaSource, start: u64, end: u64) -> Result<AviObservation> {
    let result = scan(src, start, true)?;
    let length = src
        .seek(SeekFrom::End(0))
        .map_err(|e| Error::with_source(ErrorKind::Io, e))?;
    if end >= length {
        return Err(unsupported());
    }
    jump(src, end)?;
    let head = riff::read_head_at(src, length, end)?.ok_or_else(invalid)?;
    if &head.id != b"idx1" || head.next_off(end) != length {
        return Err(unsupported());
    }
    if !head.size.is_multiple_of(16) || head.size / 16 != result.chunks.len() as u64 {
        return Err(invalid());
    }
    Ok(result)
}
fn checked_size(state: &StreamState, size: u64, flags: u32) -> Result<()> {
    match state.params {
        StreamParams::Video(dib) => {
            if size == 0 {
                return Err(unsupported());
            }
            let length = dib
                .row_stride()
                .checked_mul(u64::from(dib.frame_height()))
                .ok_or_else(invalid)?;
            if size != length || flags & 0x10 == 0 {
                return Err(invalid());
            }
        }
        StreamParams::Audio(pcm) => {
            if !size.is_multiple_of(u64::from(pcm.block_align)) {
                return Err(invalid());
            }
        }
        _ => return Err(unsupported()),
    }
    Ok(())
}
fn check_budget(used: usize, count: usize) -> Result<()> {
    if count > MAX_BYTES.saturating_sub(used) / size_of::<Landing>() {
        return Err(unsupported());
    }
    Ok(())
}
fn dword(b: &[u8; 16], p: usize) -> u32 {
    u32::from_le_bytes([b[p], b[p + 1], b[p + 2], b[p + 3]])
}
fn check_entry(
    row: &AviMoviChunk,
    b: &[u8; 16],
    origin: u64,
    delta: &mut Option<i64>,
) -> Result<()> {
    if b[..4] != row.id || u64::from(dword(b, 12)) != row.size {
        return Err(invalid());
    }
    let relative = row.header_offset.checked_sub(origin).ok_or_else(invalid)?;
    let difference = i64::from(dword(b, 8)) - i64::try_from(relative).map_err(|_| invalid())?;
    if *delta.get_or_insert(difference) != difference {
        return Err(invalid());
    }
    Ok(())
}
pub(crate) fn build(
    src: &mut dyn MediaSource,
    state: &[StreamState],
    start: u64,
    end: u64,
    video: StreamId,
) -> Result<VideoIndex> {
    let selected = video.0 as usize;
    let target = state.get(selected).ok_or_else(value)?;
    let head = target.head.ok_or_else(invalid)?;
    if &head.fcc_type != b"vids" {
        return Err(value());
    }
    if head.sample_size != 0 || state.len() > 2 || !matches!(target.params, StreamParams::Video(_))
    {
        return Err(unsupported());
    }
    let base = TimeBase::new(1, head.rate).map_err(|_| invalid())?;
    let obs = load(src, start, end)?;
    if obs.streams.len() != state.len() {
        return Err(invalid());
    }
    let mut clocks = [Clock::default(); 2];
    for (i, stream) in state.iter().enumerate() {
        if !matches!(obs.streams[i].header, Fact::Known(_))
            || !matches!(obs.streams[i].format, Fact::Known(_))
        {
            return Err(invalid());
        }
        let h = stream.head.ok_or_else(invalid)?;
        if h.scale == 0 || h.rate == 0 {
            return Err(invalid());
        }
        if i != selected
            && (!matches!(stream.params, StreamParams::Audio(_))
                || !matches!(obs.streams[i].format,Fact::Known(AviStreamFormat::Audio(f)) if f.tag==1))
        {
            return Err(unsupported());
        }
        clocks[i].next = u64::from(h.start) * u64::from(h.scale);
    }
    let count = obs
        .chunks
        .iter()
        .filter(|c| c.stream_index == Some(video.0))
        .count();
    if count == 0 {
        return Err(unsupported());
    }
    let used = obs.chunks.capacity() * size_of::<AviMoviChunk>()
        + obs.streams.capacity() * size_of::<AviStreamObservation>();
    check_budget(used, count)?;
    let mut rows = Vec::new();
    rows.try_reserve_exact(count).map_err(|_| unsupported())?;
    let mut ordinals = [0; 2];
    let mut delta = None;
    for row in &obs.chunks {
        let mut entry = [0; 16];
        riff::read_body(src, &mut entry)?;
        check_entry(row, &entry, start - 4, &mut delta)?;
        if !row.emitted {
            return Err(unsupported());
        }
        let i = row.stream_index.ok_or_else(unsupported)? as usize;
        let stream = state.get(i).ok_or_else(unsupported)?;
        checked_size(stream, row.size, dword(&entry, 4))?;
        let pts = time(clocks[i].next, base)?;
        if i == selected {
            rows.push(Landing {
                pos: row.header_offset,
                clocks,
                ordinals,
                pts,
            });
        }
        let advance = tick_advance(
            ChunkHead {
                id: row.id,
                size: row.size,
            },
            stream.head,
            &mut clocks[i],
        );
        clocks[i].next = clocks[i].next.checked_add(advance).ok_or_else(overflow)?;
        i64::try_from(clocks[i].next).map_err(|_| overflow())?;
        ordinals[i] += 1;
    }
    if delta != Some(0) {
        return Err(unsupported());
    }
    Ok(VideoIndex {
        rows,
        end: time(clocks[selected].next, base)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_index_budget_does_not_round_up() {
        for n in [1, 10000] {
            let used = MAX_BYTES - n * size_of::<Landing>();
            for ok in [used - 1, used] {
                check_budget(ok, n).unwrap();
            }
            assert_eq!(
                check_budget(used + 1, n).unwrap_err().kind(),
                ErrorKind::Unsupported
            );
        }
    }
}
