//! ISOBMFF structural observation scanner.
//!
//! This module is intentionally independent of the backend demuxer: the
//! backend exposes packets and decoded units, while the observation
//! contract needs declared box structure that the backend does not expose.
//! The scanner reads only metadata-bearing boxes on a seekable source,
//! restores the source position, and never interprets `mdat` payload as
//! metadata. Its output uses media-io value types only.

// Box names are the ISOBMFF fourcc vocabulary; similar local names are intentional.
#![allow(clippy::similar_names)]

use std::io::SeekFrom;

use ruviform_media_core::Fact;
use ruviform_media_io::{
    CONTAINER_OBSERVATION_SEMANTICS_VERSION, ContainerFactProvenance, ContainerObservation,
    IsobmffBrands, IsobmffChunkFact, IsobmffChunkMap, IsobmffChunkOffsets,
    IsobmffCompositionOffsetEntry, IsobmffCompositionOffsets, IsobmffEditList,
    IsobmffEditListEntry, IsobmffMediaHeaderFacts, IsobmffMovieFacts, IsobmffObservation,
    IsobmffSampleEntry, IsobmffSampleSizes, IsobmffSampleTable, IsobmffSampleToChunkEntry,
    IsobmffSkippedBox, IsobmffSoundSampleEntry, IsobmffSyncSamples, IsobmffTimeToSampleEntry,
    IsobmffTrackFacts, IsobmffVideoSampleEntry, MediaSource,
};

/// Largest metadata box body the observer will buffer (`ftyp`/`moov`).
/// `mdat` and other uninterpreted boxes are skipped by seeking, so this
/// bounds metadata memory without charging media payload against it.
pub(crate) const MAX_METADATA_BOX_BYTES: u64 = 64 * 1024 * 1024;
/// Largest entry count accepted for one compressed or expanded table.
pub(crate) const MAX_TABLE_ENTRIES: usize = 1_000_000;
/// Largest number of skipped boxes retained per file.
pub(crate) const MAX_SKIPPED_BOXES: usize = 4_096;
/// Largest number of edit-list entries retained per track.
pub(crate) const MAX_EDIT_ENTRIES: usize = 4_096;
/// Largest number of tracks observed per file.
pub(crate) const MAX_TRACKS: usize = 1_024;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum ScanError {
    Malformed,
    Unsupported,
    Io,
}

type ScanResult<T> = Result<T, ScanError>;

impl From<std::io::Error> for ScanError {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}

fn fact<T>(result: ScanResult<T>) -> Fact<T> {
    match result {
        Ok(value) => Fact::Known(value),
        Err(ScanError::Malformed) => Fact::Malformed,
        Err(ScanError::Unsupported | ScanError::Io) => Fact::Unsupported,
    }
}

/// Observes an ISOBMFF source without consuming its position.
///
/// The scan starts at the source's current position and restores that
/// position before returning. Unseekable sources and I/O failures report
/// `Unsupported`; non-ISOBMFF input reports `NotDeclared`.
pub(crate) fn observe_source(source: &mut dyn MediaSource) -> Fact<ContainerObservation> {
    let Ok(start) = source.stream_position() else {
        return Fact::Unsupported;
    };
    let Ok(len) = source.seek(SeekFrom::End(0)) else {
        let _ = source.seek(SeekFrom::Start(start));
        return Fact::Unsupported;
    };
    let scanned = scan_file(source, start, len);
    if source.seek(SeekFrom::Start(start)).is_err() {
        return Fact::Unsupported;
    }
    match scanned {
        Ok(Some(observation)) => Fact::Known(ContainerObservation::Isobmff(observation)),
        Ok(None) => Fact::NotDeclared,
        Err(ScanError::Malformed) => Fact::Malformed,
        Err(ScanError::Unsupported | ScanError::Io) => Fact::Unsupported,
    }
}

fn read_exact_at(source: &mut dyn MediaSource, offset: u64, buf: &mut [u8]) -> ScanResult<()> {
    source.seek(SeekFrom::Start(offset))?;
    source.read_exact(buf)?;
    Ok(())
}

struct FileBox {
    tag: [u8; 4],
    offset: u64,
    size: u64,
    body_start: u64,
    body_end: u64,
    next: u64,
}

fn read_file_box(
    source: &mut dyn MediaSource,
    offset: u64,
    parent_end: u64,
) -> ScanResult<FileBox> {
    if parent_end
        .checked_sub(offset)
        .is_none_or(|remaining| remaining < 8)
    {
        return Err(ScanError::Malformed);
    }
    let mut head = [0_u8; 8];
    read_exact_at(source, offset, &mut head)?;
    let size32 = u32::from_be_bytes(head[0..4].try_into().unwrap_or([0; 4]));
    let tag = head[4..8].try_into().unwrap_or([0; 4]);
    let (size, header_len) = if size32 == 1 {
        let mut large = [0_u8; 8];
        read_exact_at(source, offset + 8, &mut large)?;
        (u64::from_be_bytes(large), 16_u64)
    } else if size32 == 0 {
        (parent_end - offset, 8_u64)
    } else {
        (u64::from(size32), 8_u64)
    };
    if size < header_len {
        return Err(ScanError::Malformed);
    }
    let next = offset.checked_add(size).ok_or(ScanError::Malformed)?;
    if next > parent_end {
        return Err(ScanError::Malformed);
    }
    Ok(FileBox {
        tag,
        offset,
        size,
        body_start: offset + header_len,
        body_end: next,
        next,
    })
}

fn read_body(source: &mut dyn MediaSource, body_start: u64, body_end: u64) -> ScanResult<Vec<u8>> {
    let len = body_end
        .checked_sub(body_start)
        .ok_or(ScanError::Malformed)?;
    if len > MAX_METADATA_BOX_BYTES {
        return Err(ScanError::Unsupported);
    }
    let len = usize::try_from(len).map_err(|_| ScanError::Unsupported)?;
    let mut body = vec![0_u8; len];
    read_exact_at(source, body_start, &mut body)?;
    Ok(body)
}

struct MemBox {
    tag: [u8; 4],
    offset: usize,
    size: usize,
    body_start: usize,
    body_end: usize,
    next: usize,
}

fn next_mem_box(data: &[u8], offset: usize, parent_end: usize) -> ScanResult<Option<MemBox>> {
    if offset == parent_end {
        return Ok(None);
    }
    if parent_end
        .checked_sub(offset)
        .is_none_or(|remaining| remaining < 8)
    {
        return Err(ScanError::Malformed);
    }
    let size32 = be_u32(data, offset)?;
    let tag: [u8; 4] = data[offset + 4..offset + 8]
        .try_into()
        .map_err(|_| ScanError::Malformed)?;
    let (size, header_len) = if size32 == 1 {
        if parent_end - offset < 16 {
            return Err(ScanError::Malformed);
        }
        let large = be_u64(data, offset + 8)?;
        let large = usize::try_from(large).map_err(|_| ScanError::Malformed)?;
        (large, 16_usize)
    } else if size32 == 0 {
        (parent_end - offset, 8_usize)
    } else {
        (
            usize::try_from(size32).map_err(|_| ScanError::Malformed)?,
            8_usize,
        )
    };
    if size < header_len {
        return Err(ScanError::Malformed);
    }
    let next = offset.checked_add(size).ok_or(ScanError::Malformed)?;
    if next > parent_end {
        return Err(ScanError::Malformed);
    }
    Ok(Some(MemBox {
        tag,
        offset,
        size,
        body_start: offset + header_len,
        body_end: next,
        next,
    }))
}

fn be_u16(data: &[u8], at: usize) -> ScanResult<u16> {
    let bytes: [u8; 2] = data
        .get(at..at + 2)
        .ok_or(ScanError::Malformed)?
        .try_into()
        .map_err(|_| ScanError::Malformed)?;
    Ok(u16::from_be_bytes(bytes))
}

fn be_i16(data: &[u8], at: usize) -> ScanResult<i16> {
    Ok(be_u16(data, at)?.cast_signed())
}

fn be_u32(data: &[u8], at: usize) -> ScanResult<u32> {
    let bytes: [u8; 4] = data
        .get(at..at + 4)
        .ok_or(ScanError::Malformed)?
        .try_into()
        .map_err(|_| ScanError::Malformed)?;
    Ok(u32::from_be_bytes(bytes))
}

fn be_i32(data: &[u8], at: usize) -> ScanResult<i32> {
    Ok(be_u32(data, at)?.cast_signed())
}

fn be_u64(data: &[u8], at: usize) -> ScanResult<u64> {
    let bytes: [u8; 8] = data
        .get(at..at + 8)
        .ok_or(ScanError::Malformed)?
        .try_into()
        .map_err(|_| ScanError::Malformed)?;
    Ok(u64::from_be_bytes(bytes))
}

fn be_i64(data: &[u8], at: usize) -> ScanResult<i64> {
    Ok(be_u64(data, at)?.cast_signed())
}

fn entry_count(body: &[u8], at: usize, width: usize, limit: usize) -> ScanResult<usize> {
    let count = usize::try_from(be_u32(body, at)?).map_err(|_| ScanError::Unsupported)?;
    if count > limit {
        return Err(ScanError::Unsupported);
    }
    let needed = count.checked_mul(width).ok_or(ScanError::Unsupported)?;
    if body
        .len()
        .checked_sub(at + 4)
        .is_none_or(|available| available < needed)
    {
        return Err(ScanError::Malformed);
    }
    Ok(count)
}

fn mdhd_language(value: u16) -> String {
    if value == 0 {
        return "und".into();
    }
    let chars: Vec<u8> = [
        u8::try_from(((value >> 10) & 0x1f) + 0x60).unwrap_or(b'`'),
        u8::try_from(((value >> 5) & 0x1f) + 0x60).unwrap_or(b'`'),
        u8::try_from((value & 0x1f) + 0x60).unwrap_or(b'`'),
    ]
    .into_iter()
    .filter(u8::is_ascii_lowercase)
    .collect();
    if chars.len() == 3 {
        String::from_utf8(chars).unwrap_or_else(|_| "und".into())
    } else {
        "und".into()
    }
}

fn parse_ftyp(body: &[u8]) -> ScanResult<IsobmffBrands> {
    if body.len() < 8 || !(body.len() - 8).is_multiple_of(4) {
        return Err(ScanError::Malformed);
    }
    let brand_count = (body.len() - 8) / 4;
    if brand_count > MAX_TABLE_ENTRIES {
        return Err(ScanError::Unsupported);
    }
    let mut compatible_brands = Vec::with_capacity(brand_count);
    for index in 0..brand_count {
        compatible_brands.push(
            body[8 + index * 4..12 + index * 4]
                .try_into()
                .map_err(|_| ScanError::Malformed)?,
        );
    }
    Ok(IsobmffBrands {
        major_brand: body[0..4].try_into().map_err(|_| ScanError::Malformed)?,
        minor_version: be_u32(body, 4)?,
        compatible_brands,
    })
}

fn parse_mvhd(body: &[u8]) -> ScanResult<IsobmffMovieFacts> {
    if body.len() < 20 {
        return Err(ScanError::Malformed);
    }
    let version = body[0];
    let (timescale, duration) = match version {
        0 => (be_u32(body, 12)?, u64::from(be_u32(body, 16)?)),
        1 => {
            if body.len() < 32 {
                return Err(ScanError::Malformed);
            }
            (be_u32(body, 20)?, be_u64(body, 24)?)
        }
        _ => return Err(ScanError::Unsupported),
    };
    if timescale == 0 {
        return Err(ScanError::Malformed);
    }
    Ok(IsobmffMovieFacts {
        version,
        timescale,
        duration,
    })
}

fn parse_tkhd(body: &[u8]) -> ScanResult<(u32, u64)> {
    if body.len() < 24 {
        return Err(ScanError::Malformed);
    }
    match body[0] {
        0 => Ok((be_u32(body, 12)?, u64::from(be_u32(body, 20)?))),
        1 => {
            if body.len() < 36 {
                return Err(ScanError::Malformed);
            }
            Ok((be_u32(body, 20)?, be_u64(body, 28)?))
        }
        _ => Err(ScanError::Unsupported),
    }
}

fn parse_mdhd(body: &[u8]) -> ScanResult<IsobmffMediaHeaderFacts> {
    if body.len() < 24 {
        return Err(ScanError::Malformed);
    }
    let version = body[0];
    let (timescale, duration, language_at) = match version {
        0 => (be_u32(body, 12)?, u64::from(be_u32(body, 16)?), 20),
        1 => {
            if body.len() < 34 {
                return Err(ScanError::Malformed);
            }
            (be_u32(body, 20)?, be_u64(body, 24)?, 32)
        }
        _ => return Err(ScanError::Unsupported),
    };
    if timescale == 0 {
        return Err(ScanError::Malformed);
    }
    let language_packed = be_u16(body, language_at)?;
    Ok(IsobmffMediaHeaderFacts {
        version,
        timescale,
        duration,
        language_packed,
        language: mdhd_language(language_packed),
    })
}

fn parse_hdlr(body: &[u8]) -> ScanResult<[u8; 4]> {
    if body.len() < 12 {
        return Err(ScanError::Malformed);
    }
    body[8..12].try_into().map_err(|_| ScanError::Malformed)
}

fn parse_elst(body: &[u8]) -> ScanResult<IsobmffEditList> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let version = body[0];
    let width = match version {
        0 => 12,
        1 => 20,
        _ => return Err(ScanError::Unsupported),
    };
    let count = entry_count(body, 4, width, MAX_EDIT_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 8 + index * width;
        let (segment_duration, media_time, rate_at) = if version == 0 {
            (
                u64::from(be_u32(body, at)?),
                i64::from(be_i32(body, at + 4)?),
                at + 8,
            )
        } else {
            (be_u64(body, at)?, be_i64(body, at + 8)?, at + 16)
        };
        entries.push(IsobmffEditListEntry {
            segment_duration,
            media_time,
            media_rate_integer: be_i16(body, rate_at)?,
            media_rate_fraction: be_u16(body, rate_at + 2)?,
        });
    }
    Ok(IsobmffEditList { version, entries })
}

fn parse_sound_entry(body: &[u8], format: [u8; 4]) -> ScanResult<IsobmffSampleEntry> {
    if body.len() < 28 {
        return Err(ScanError::Malformed);
    }
    // Versions 0 and 1 share the base fields observed here. Version 2
    // redefines several fields and needs a separate lossless surface.
    if !matches!(be_u16(body, 8)?, 0 | 1) {
        return Err(ScanError::Unsupported);
    }
    Ok(IsobmffSampleEntry::Sound(IsobmffSoundSampleEntry {
        format,
        channels: be_u16(body, 16)?,
        bits_per_sample: be_u16(body, 18)?,
        sample_rate: be_u32(body, 24)? >> 16,
    }))
}

fn parse_video_entry(body: &[u8], format: [u8; 4]) -> ScanResult<IsobmffSampleEntry> {
    if body.len() < 78 {
        return Err(ScanError::Malformed);
    }
    Ok(IsobmffSampleEntry::Video(IsobmffVideoSampleEntry {
        format,
        width: be_u16(body, 24)?,
        height: be_u16(body, 26)?,
    }))
}

fn record_sample_entry_children(
    body: &[u8],
    start: usize,
    end: usize,
    base: u64,
    path: &[[u8; 4]],
    skipped: &mut Skipped,
    depth: usize,
) -> ScanResult<()> {
    if depth > 8 {
        return Err(ScanError::Unsupported);
    }
    let mut at = start;
    while let Some(child) = next_mem_box(body, at, end)? {
        let absolute = base + child.offset as u64;
        let child_path = child_path(path, child.tag);
        skipped.push(child_path.clone(), absolute, child.size as u64);
        // QuickTime `wave` is a container wrapper inside sound sample
        // entries. Other codec-specific boxes have codec-private layouts,
        // so only `wave` is traversed further.
        if &child.tag == b"wave" {
            record_sample_entry_children(
                body,
                child.body_start,
                child.body_end,
                base,
                &child_path,
                skipped,
                depth + 1,
            )?;
        }
        at = child.next;
    }
    Ok(())
}

fn parse_stsd(
    body: &[u8],
    handler: Option<[u8; 4]>,
    base: u64,
    stbl_path: &[[u8; 4]],
    skipped: &mut Skipped,
) -> ScanResult<Vec<IsobmffSampleEntry>> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let count = usize::try_from(be_u32(body, 4)?).map_err(|_| ScanError::Unsupported)?;
    if count > MAX_TABLE_ENTRIES {
        return Err(ScanError::Unsupported);
    }
    let stsd_path = child_path(stbl_path, *b"stsd");
    let mut entries = Vec::with_capacity(count);
    let mut at = 8;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let entry_body = &body[child.body_start..child.body_end];
        let entry = match handler {
            Some(tag) if tag == *b"soun" => parse_sound_entry(entry_body, child.tag)?,
            Some(tag) if tag == *b"vide" => parse_video_entry(entry_body, child.tag)?,
            _ => IsobmffSampleEntry::Other { format: child.tag },
        };
        let children_at = match (handler, entry) {
            (Some(tag), IsobmffSampleEntry::Sound(_)) if tag == *b"soun" => {
                Some(if be_u16(entry_body, 8)? == 0 { 28 } else { 44 })
            }
            (Some(tag), IsobmffSampleEntry::Video(_)) if tag == *b"vide" => Some(78),
            _ => None,
        };
        if let Some(children_at) = children_at {
            let entry_path = child_path(&stsd_path, child.tag);
            record_sample_entry_children(
                entry_body,
                children_at,
                entry_body.len(),
                base + child.body_start as u64,
                &entry_path,
                skipped,
                0,
            )?;
        }
        entries.push(entry);
        at = child.next;
    }
    if entries.len() != count {
        return Err(ScanError::Malformed);
    }
    Ok(entries)
}

fn parse_stts(body: &[u8]) -> ScanResult<Vec<IsobmffTimeToSampleEntry>> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let count = entry_count(body, 4, 8, MAX_TABLE_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 8 + index * 8;
        entries.push(IsobmffTimeToSampleEntry {
            sample_count: be_u32(body, at)?,
            sample_delta: be_u32(body, at + 4)?,
        });
    }
    Ok(entries)
}

fn parse_ctts(body: &[u8]) -> ScanResult<IsobmffCompositionOffsets> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let version = body[0];
    if version > 1 {
        return Err(ScanError::Unsupported);
    }
    let count = entry_count(body, 4, 8, MAX_TABLE_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 8 + index * 8;
        let composition_offset = if version == 0 {
            i64::from(be_u32(body, at + 4)?)
        } else {
            i64::from(be_i32(body, at + 4)?)
        };
        entries.push(IsobmffCompositionOffsetEntry {
            sample_count: be_u32(body, at)?,
            composition_offset,
        });
    }
    Ok(IsobmffCompositionOffsets { version, entries })
}

fn parse_stss(body: &[u8]) -> ScanResult<Vec<u32>> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let count = entry_count(body, 4, 4, MAX_TABLE_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        entries.push(be_u32(body, 8 + index * 4)?);
    }
    Ok(entries)
}

fn parse_stsz(body: &[u8]) -> ScanResult<IsobmffSampleSizes> {
    if body.len() < 12 {
        return Err(ScanError::Malformed);
    }
    let uniform = be_u32(body, 4)?;
    let count = be_u32(body, 8)?;
    if usize::try_from(count).map_err(|_| ScanError::Unsupported)? > MAX_TABLE_ENTRIES {
        return Err(ScanError::Unsupported);
    }
    if uniform != 0 {
        return Ok(IsobmffSampleSizes::Uniform {
            sample_size: uniform,
            sample_count: count,
        });
    }
    let count = usize::try_from(count).map_err(|_| ScanError::Unsupported)?;
    let needed = count.checked_mul(4).ok_or(ScanError::Unsupported)?;
    if body
        .len()
        .checked_sub(12)
        .is_none_or(|available| available < needed)
    {
        return Err(ScanError::Malformed);
    }
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        entries.push(be_u32(body, 12 + index * 4)?);
    }
    Ok(IsobmffSampleSizes::Entries(entries))
}

fn parse_stsc(body: &[u8]) -> ScanResult<Vec<IsobmffSampleToChunkEntry>> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let count = entry_count(body, 4, 12, MAX_TABLE_ENTRIES)?;
    let mut entries = Vec::with_capacity(count);
    for index in 0..count {
        let at = 8 + index * 12;
        entries.push(IsobmffSampleToChunkEntry {
            first_chunk: be_u32(body, at)?,
            samples_per_chunk: be_u32(body, at + 4)?,
            sample_description_index: be_u32(body, at + 8)?,
        });
    }
    Ok(entries)
}

fn parse_chunk_offsets(body: &[u8], wide: bool) -> ScanResult<IsobmffChunkOffsets> {
    if body.len() < 8 {
        return Err(ScanError::Malformed);
    }
    let width = if wide { 8 } else { 4 };
    let count = entry_count(body, 4, width, MAX_TABLE_ENTRIES)?;
    if wide {
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            entries.push(be_u64(body, 8 + index * 8)?);
        }
        Ok(IsobmffChunkOffsets::Offset64(entries))
    } else {
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            entries.push(be_u32(body, 8 + index * 4)?);
        }
        Ok(IsobmffChunkOffsets::Offset32(entries))
    }
}

fn total_samples(mut entries: impl Iterator<Item = u32>) -> ScanResult<u64> {
    entries.try_fold(0_u64, |total, count| {
        total
            .checked_add(u64::from(count))
            .ok_or(ScanError::Malformed)
    })
}

fn derive_chunk_map(
    sample_sizes: &IsobmffSampleSizes,
    sample_to_chunk: &[IsobmffSampleToChunkEntry],
    chunk_offsets: &IsobmffChunkOffsets,
    sample_description_count: usize,
    file_len: u64,
) -> ScanResult<IsobmffChunkMap> {
    let chunk_count = chunk_offsets.len();
    let declared_samples = sample_sizes.sample_count();
    if chunk_count == 0 {
        if declared_samples != 0 || !sample_to_chunk.is_empty() {
            return Err(ScanError::Malformed);
        }
        return Ok(IsobmffChunkMap {
            provenance: ContainerFactProvenance::Derived,
            chunks: Vec::new(),
        });
    }
    if sample_to_chunk.is_empty() || sample_to_chunk[0].first_chunk != 1 {
        return Err(ScanError::Malformed);
    }

    let mut assignments: Vec<(u32, u32)> = Vec::with_capacity(chunk_count);
    for (index, run) in sample_to_chunk.iter().enumerate() {
        if run.first_chunk == 0 || run.samples_per_chunk == 0 || run.sample_description_index == 0 {
            return Err(ScanError::Malformed);
        }
        if usize::try_from(run.sample_description_index).map_err(|_| ScanError::Malformed)?
            > sample_description_count
        {
            return Err(ScanError::Malformed);
        }
        let start = usize::try_from(run.first_chunk - 1).map_err(|_| ScanError::Malformed)?;
        let end = match sample_to_chunk.get(index + 1) {
            Some(next) => {
                if next.first_chunk <= run.first_chunk {
                    return Err(ScanError::Malformed);
                }
                usize::try_from(next.first_chunk - 1).map_err(|_| ScanError::Malformed)?
            }
            None => chunk_count,
        };
        if start != assignments.len() || end > chunk_count || end < start {
            return Err(ScanError::Malformed);
        }
        for _ in start..end {
            assignments.push((run.samples_per_chunk, run.sample_description_index));
        }
    }
    if assignments.len() != chunk_count {
        return Err(ScanError::Malformed);
    }

    let mut chunks = Vec::with_capacity(chunk_count);
    let mut sample_index = 0_u64;
    for (chunk_index, (samples_per_chunk, sample_description_index)) in
        assignments.iter().enumerate()
    {
        let samples_per_chunk = u64::from(*samples_per_chunk);
        if sample_index
            .checked_add(samples_per_chunk)
            .is_none_or(|end| end > declared_samples)
        {
            return Err(ScanError::Malformed);
        }
        let mut byte_len = 0_u64;
        for offset in sample_index..sample_index + samples_per_chunk {
            let size = sample_sizes.size_at(offset).ok_or(ScanError::Malformed)?;
            byte_len = byte_len
                .checked_add(u64::from(size))
                .ok_or(ScanError::Malformed)?;
        }
        let file_offset = chunk_offsets.get(chunk_index).ok_or(ScanError::Malformed)?;
        let end_offset = file_offset
            .checked_add(byte_len)
            .ok_or(ScanError::Malformed)?;
        if end_offset > file_len {
            return Err(ScanError::Malformed);
        }
        chunks.push(IsobmffChunkFact {
            index: u32::try_from(chunk_index).map_err(|_| ScanError::Unsupported)?,
            file_offset,
            first_sample: sample_index,
            sample_count: u32::try_from(samples_per_chunk).map_err(|_| ScanError::Malformed)?,
            sample_description_index: *sample_description_index,
            byte_len,
        });
        sample_index += samples_per_chunk;
    }
    if sample_index != declared_samples {
        return Err(ScanError::Malformed);
    }
    Ok(IsobmffChunkMap {
        provenance: ContainerFactProvenance::Derived,
        chunks,
    })
}

struct RawTable {
    stts: Vec<IsobmffTimeToSampleEntry>,
    ctts: Fact<IsobmffCompositionOffsets>,
    stsz: IsobmffSampleSizes,
    stsc: Vec<IsobmffSampleToChunkEntry>,
    offsets: IsobmffChunkOffsets,
}

fn build_sample_table(
    raw: RawTable,
    sample_description_count: usize,
    file_len: u64,
) -> ScanResult<IsobmffSampleTable> {
    match &raw.ctts {
        Fact::Unsupported => return Err(ScanError::Unsupported),
        Fact::Malformed => return Err(ScanError::Malformed),
        _ => {}
    }
    let declared = raw.stsz.sample_count();
    if total_samples(raw.stts.iter().map(|entry| entry.sample_count))? != declared {
        return Err(ScanError::Malformed);
    }
    if let Fact::Known(ctts) = &raw.ctts
        && total_samples(ctts.entries.iter().map(|entry| entry.sample_count))? != declared
    {
        return Err(ScanError::Malformed);
    }
    let chunk_map = derive_chunk_map(
        &raw.stsz,
        &raw.stsc,
        &raw.offsets,
        sample_description_count,
        file_len,
    )?;
    Ok(IsobmffSampleTable {
        time_to_sample: raw.stts,
        composition_time_to_sample: raw.ctts,
        sample_sizes: raw.stsz,
        sample_to_chunk: raw.stsc,
        chunk_offsets: raw.offsets,
        chunk_map,
    })
}

struct Skipped {
    boxes: Vec<IsobmffSkippedBox>,
    overflowed: bool,
}

impl Skipped {
    fn new() -> Self {
        Self {
            boxes: Vec::new(),
            overflowed: false,
        }
    }

    fn push(&mut self, path: Vec<[u8; 4]>, offset: u64, size: u64) {
        if self.boxes.len() >= MAX_SKIPPED_BOXES {
            self.overflowed = true;
            return;
        }
        self.boxes.push(IsobmffSkippedBox { path, offset, size });
    }

    fn finish(self) -> Fact<Vec<IsobmffSkippedBox>> {
        if self.overflowed {
            Fact::Unsupported
        } else {
            Fact::Known(self.boxes)
        }
    }
}

fn child_path(parent: &[[u8; 4]], tag: [u8; 4]) -> Vec<[u8; 4]> {
    let mut path = parent.to_vec();
    path.push(tag);
    path
}

struct StblFacts {
    codec: Fact<[u8; 4]>,
    sample_entries: Fact<Vec<IsobmffSampleEntry>>,
    sync_samples: Fact<IsobmffSyncSamples>,
    sample_count: Fact<u64>,
    sample_table: Fact<IsobmffSampleTable>,
}

#[allow(clippy::too_many_lines)]
fn parse_stbl(
    body: &[u8],
    base: u64,
    handler: Option<[u8; 4]>,
    file_len: u64,
    skipped: &mut Skipped,
) -> ScanResult<StblFacts> {
    let path: Vec<[u8; 4]> = [*b"moov", *b"trak", *b"mdia", *b"minf", *b"stbl"].into();
    let mut stsd: Option<ScanResult<Vec<IsobmffSampleEntry>>> = None;
    let mut stts: Option<ScanResult<Vec<IsobmffTimeToSampleEntry>>> = None;
    let mut ctts: Option<ScanResult<IsobmffCompositionOffsets>> = None;
    let mut stss: Option<ScanResult<Vec<u32>>> = None;
    let mut stsz: Option<ScanResult<IsobmffSampleSizes>> = None;
    let mut stsc: Option<ScanResult<Vec<IsobmffSampleToChunkEntry>>> = None;
    let mut offsets: Option<ScanResult<IsobmffChunkOffsets>> = None;
    let mut duplicate = false;

    let mut at = 0;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let child_body = &body[child.body_start..child.body_end];
        let absolute = base + child.offset as u64;
        match &child.tag {
            b"stsd" => {
                duplicate |= stsd
                    .replace(parse_stsd(
                        child_body,
                        handler,
                        base + child.body_start as u64,
                        &path,
                        skipped,
                    ))
                    .is_some();
            }
            b"stts" => {
                duplicate |= stts.replace(parse_stts(child_body)).is_some();
            }
            b"ctts" => {
                duplicate |= ctts.replace(parse_ctts(child_body)).is_some();
            }
            b"stss" => {
                duplicate |= stss.replace(parse_stss(child_body)).is_some();
            }
            b"stsz" => {
                duplicate |= stsz.replace(parse_stsz(child_body)).is_some();
            }
            b"stsc" => {
                duplicate |= stsc.replace(parse_stsc(child_body)).is_some();
            }
            b"stco" => {
                duplicate |= offsets
                    .replace(parse_chunk_offsets(child_body, false))
                    .is_some();
            }
            b"co64" => {
                duplicate |= offsets
                    .replace(parse_chunk_offsets(child_body, true))
                    .is_some();
            }
            _ => skipped.push(child_path(&path, child.tag), absolute, child.size as u64),
        }
        at = child.next;
    }

    let sample_entries = stsd.map_or(Fact::Malformed, fact);
    if duplicate {
        return Ok(StblFacts {
            codec: Fact::Malformed,
            sample_entries: Fact::Malformed,
            sync_samples: Fact::Malformed,
            sample_count: Fact::Malformed,
            sample_table: Fact::Malformed,
        });
    }
    let codec = match &sample_entries {
        Fact::Known(entries) => entries
            .first()
            .map_or(Fact::NotDeclared, |entry| Fact::Known(entry.format())),
        Fact::Malformed => Fact::Malformed,
        Fact::NotDeclared => Fact::NotDeclared,
        _ => Fact::Unsupported,
    };

    let mut sync_samples = stss.map_or(Fact::Known(IsobmffSyncSamples::All), |result| {
        fact(result.map(IsobmffSyncSamples::Indices))
    });

    let presence = [
        stts.is_some(),
        stsz.is_some(),
        stsc.is_some(),
        offsets.is_some(),
    ];
    let sample_table = if presence.iter().all(|present| !present) {
        Fact::NotDeclared
    } else if presence.iter().any(|present| !present) {
        Fact::Malformed
    } else {
        let unsupported = matches!(&stts, Some(Err(ScanError::Unsupported)))
            || matches!(&ctts, Some(Err(ScanError::Unsupported)))
            || matches!(&stsz, Some(Err(ScanError::Unsupported)))
            || matches!(&stsc, Some(Err(ScanError::Unsupported)))
            || matches!(&offsets, Some(Err(ScanError::Unsupported)));
        let stts = stts.unwrap_or(Err(ScanError::Malformed));
        let ctts_fact = ctts.map_or(Fact::NotDeclared, fact);
        let stsz = stsz.unwrap_or(Err(ScanError::Malformed));
        let stsc = stsc.unwrap_or(Err(ScanError::Malformed));
        let offsets = offsets.unwrap_or(Err(ScanError::Malformed));
        if unsupported {
            Fact::Unsupported
        } else {
            match (stts, stsz, stsc, offsets) {
                (Ok(stts), Ok(stsz), Ok(stsc), Ok(offsets)) => {
                    let description_count = match &sample_entries {
                        Fact::Known(entries) => Some(entries.len()),
                        _ => None,
                    };
                    match description_count {
                        Some(count) => fact(build_sample_table(
                            RawTable {
                                stts,
                                ctts: ctts_fact,
                                stsz,
                                stsc,
                                offsets,
                            },
                            count,
                            file_len,
                        )),
                        None => match sample_entries {
                            Fact::Unsupported => Fact::Unsupported,
                            _ => Fact::Malformed,
                        },
                    }
                }
                _ => Fact::Malformed,
            }
        }
    };

    if let Fact::Known(table) = &sample_table {
        let count = table.sample_sizes.sample_count();
        if let Fact::Known(IsobmffSyncSamples::Indices(indices)) = &sync_samples
            && indices
                .iter()
                .any(|index| *index == 0 || u64::from(*index) > count)
        {
            sync_samples = Fact::Malformed;
        }
    }

    let sample_count = match &sample_table {
        Fact::Known(table) => Fact::Known(table.sample_sizes.sample_count()),
        Fact::NotDeclared => Fact::NotDeclared,
        Fact::Malformed => Fact::Malformed,
        _ => Fact::Unsupported,
    };

    Ok(StblFacts {
        codec,
        sample_entries,
        sync_samples,
        sample_count,
        sample_table,
    })
}

struct MdiaFacts {
    media: Fact<IsobmffMediaHeaderFacts>,
    handler: Fact<[u8; 4]>,
    stbl: Option<StblFacts>,
}

fn parse_mdia(
    body: &[u8],
    base: u64,
    file_len: u64,
    skipped: &mut Skipped,
) -> ScanResult<MdiaFacts> {
    let mut media = Fact::NotDeclared;
    let mut handler = Fact::NotDeclared;
    let mdia_path: Vec<[u8; 4]> = [*b"moov", *b"trak", *b"mdia"].into();

    // First pass: mdhd/hdlr may legally follow minf, while stsd
    // interpretation needs the handler. Scan twice instead of retaining
    // every child header so tiny-box hostile input cannot amplify memory.
    let mut at = 0;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let child_body = &body[child.body_start..child.body_end];
        match &child.tag {
            b"mdhd" => media = fact(parse_mdhd(child_body)),
            b"hdlr" => handler = fact(parse_hdlr(child_body)),
            _ => {}
        }
        at = child.next;
    }

    let handler_value = handler.value();
    let mut stbl = None;
    let minf_path = child_path(&mdia_path, *b"minf");
    at = 0;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let child_body = &body[child.body_start..child.body_end];
        let absolute = base + child.offset as u64;
        match &child.tag {
            b"mdhd" | b"hdlr" => {}
            b"minf" => {
                let mut minf_at = 0;
                while let Some(minf_child) = next_mem_box(child_body, minf_at, child_body.len())? {
                    let minf_body = &child_body[minf_child.body_start..minf_child.body_end];
                    let minf_base = base + child.body_start as u64;
                    let minf_absolute = minf_base + minf_child.offset as u64;
                    if &minf_child.tag == b"stbl" {
                        stbl = Some(parse_stbl(
                            minf_body,
                            minf_base + minf_child.body_start as u64,
                            handler_value,
                            file_len,
                            skipped,
                        )?);
                    } else {
                        skipped.push(
                            child_path(&minf_path, minf_child.tag),
                            minf_absolute,
                            minf_child.size as u64,
                        );
                    }
                    minf_at = minf_child.next;
                }
            }
            other => skipped.push(child_path(&mdia_path, *other), absolute, child.size as u64),
        }
        at = child.next;
    }

    Ok(MdiaFacts {
        media,
        handler,
        stbl,
    })
}

fn parse_trak(
    body: &[u8],
    base: u64,
    index: u32,
    file_len: u64,
    skipped: &mut Skipped,
) -> ScanResult<IsobmffTrackFacts> {
    let trak_path: Vec<[u8; 4]> = [*b"moov", *b"trak"].into();
    let mut track_id = Fact::NotDeclared;
    let mut movie_duration = Fact::NotDeclared;
    let mut edit_list = Fact::NotDeclared;
    let mut media = Fact::NotDeclared;
    let mut handler = Fact::NotDeclared;
    let mut stbl = None;

    let mut at = 0;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let child_body = &body[child.body_start..child.body_end];
        let absolute = base + child.offset as u64;
        match &child.tag {
            b"tkhd" => {
                let parsed = parse_tkhd(child_body);
                track_id = fact(parsed.map(|(id, _)| id));
                movie_duration = fact(parsed.map(|(_, duration)| duration));
            }
            b"edts" => {
                let edts_path = child_path(&trak_path, *b"edts");
                let mut edts_at = 0;
                while let Some(edts_child) = next_mem_box(child_body, edts_at, child_body.len())? {
                    let edts_body = &child_body[edts_child.body_start..edts_child.body_end];
                    let edts_base = base + child.body_start as u64;
                    let edts_absolute = edts_base + edts_child.offset as u64;
                    if &edts_child.tag == b"elst" {
                        edit_list = fact(parse_elst(edts_body));
                    } else {
                        skipped.push(
                            child_path(&edts_path, edts_child.tag),
                            edts_absolute,
                            edts_child.size as u64,
                        );
                    }
                    edts_at = edts_child.next;
                }
            }
            b"mdia" => {
                let facts = parse_mdia(
                    child_body,
                    base + child.body_start as u64,
                    file_len,
                    skipped,
                )?;
                media = facts.media;
                handler = facts.handler;
                stbl = facts.stbl;
            }
            other => skipped.push(child_path(&trak_path, *other), absolute, child.size as u64),
        }
        at = child.next;
    }

    if media.is_unavailable() && matches!(media, Fact::NotDeclared) {
        media = Fact::Malformed;
    }
    if handler.is_unavailable() && matches!(handler, Fact::NotDeclared) {
        handler = Fact::Malformed;
    }
    let Some(stbl) = stbl else {
        return Ok(IsobmffTrackFacts {
            index,
            track_id,
            handler,
            media,
            movie_duration,
            codec: Fact::Malformed,
            sample_entries: Fact::Malformed,
            edit_list,
            sync_samples: Fact::Malformed,
            sample_count: Fact::Malformed,
            sample_table: Fact::Malformed,
        });
    };

    Ok(IsobmffTrackFacts {
        index,
        track_id,
        handler,
        media,
        movie_duration,
        codec: stbl.codec,
        sample_entries: stbl.sample_entries,
        edit_list,
        sync_samples: stbl.sync_samples,
        sample_count: stbl.sample_count,
        sample_table: stbl.sample_table,
    })
}

fn parse_moov(
    body: &[u8],
    base: u64,
    file_len: u64,
    skipped: &mut Skipped,
) -> ScanResult<(Fact<IsobmffMovieFacts>, Vec<IsobmffTrackFacts>)> {
    let moov_path: Vec<[u8; 4]> = [*b"moov"].into();
    let mut movie = Fact::NotDeclared;
    let mut tracks = Vec::new();
    let mut at = 0;
    while let Some(child) = next_mem_box(body, at, body.len())? {
        let child_body = &body[child.body_start..child.body_end];
        let absolute = base + child.offset as u64;
        match &child.tag {
            b"mvhd" => movie = fact(parse_mvhd(child_body)),
            b"trak" => {
                if tracks.len() >= MAX_TRACKS {
                    return Err(ScanError::Unsupported);
                }
                let index = u32::try_from(tracks.len()).map_err(|_| ScanError::Unsupported)?;
                tracks.push(parse_trak(
                    child_body,
                    base + child.body_start as u64,
                    index,
                    file_len,
                    skipped,
                )?);
            }
            other => skipped.push(child_path(&moov_path, *other), absolute, child.size as u64),
        }
        at = child.next;
    }
    if matches!(movie, Fact::NotDeclared) {
        movie = Fact::Malformed;
    }
    if tracks.is_empty() {
        return Err(ScanError::Malformed);
    }
    Ok((movie, tracks))
}

fn scan_file(
    source: &mut dyn MediaSource,
    start: u64,
    len: u64,
) -> ScanResult<Option<IsobmffObservation>> {
    if len.checked_sub(start).is_none_or(|remaining| remaining < 8) {
        return Ok(None);
    }
    let mut head = [0_u8; 8];
    read_exact_at(source, start, &mut head)?;
    if head[4..8] != *b"ftyp" {
        return Ok(None);
    }

    let mut brands = Fact::NotDeclared;
    let mut movie = Fact::NotDeclared;
    let mut tracks = Vec::new();
    let mut skipped = Skipped::new();
    let mut moov_seen = false;
    let mut at = start;
    while at < len {
        if len - at < 8 {
            return Err(ScanError::Malformed);
        }
        let file_box = read_file_box(source, at, len)?;
        match &file_box.tag {
            b"ftyp" => {
                if brands.is_known() {
                    return Err(ScanError::Malformed);
                }
                let body = read_body(source, file_box.body_start, file_box.body_end)?;
                brands = fact(parse_ftyp(&body));
            }
            b"moof" | b"mfra" | b"styp" => return Err(ScanError::Unsupported),
            b"moov" => {
                if moov_seen {
                    return Err(ScanError::Malformed);
                }
                moov_seen = true;
                let body = read_body(source, file_box.body_start, file_box.body_end)?;
                let parsed = parse_moov(&body, file_box.body_start, len, &mut skipped)?;
                movie = parsed.0;
                tracks = parsed.1;
            }
            other => skipped.push(vec![*other], file_box.offset, file_box.size),
        }
        if file_box.next <= at {
            return Err(ScanError::Malformed);
        }
        at = file_box.next;
    }
    if !moov_seen {
        return Err(ScanError::Malformed);
    }
    if matches!(brands, Fact::NotDeclared) {
        return Err(ScanError::Malformed);
    }
    Ok(Some(IsobmffObservation {
        semantics_version: CONTAINER_OBSERVATION_SEMANTICS_VERSION,
        brands,
        movie,
        tracks,
        skipped_boxes: skipped.finish(),
    }))
}
