//! Structural admission for the deliberately narrow I420 subset.
use super::{
    CLUSTER, INFO, MatroskaVideoTrack, Reader, Result, TRACKS, malformed, media, once, unsigned,
    unsupported,
};
use ruviform_media_io::ErrorKind;
use ruviform_video_core::{
    ColorInfo, ColorPrimaries, ColorRange, MatrixCoefficients, TransferCharacteristics,
};
use std::collections::BTreeSet;

const EBML: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const DEFAULT_TICK_NS: u64 = 1_000_000;

pub(super) struct Track {
    pub(super) uid: u64,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) color: ColorInfo,
    pub(super) duration_ns: Option<u64>,
}

pub(super) struct Metadata {
    pub(super) scale: u64,
    pub(super) track: Track,
    pub(super) numbers: BTreeSet<u32>,
}

impl Metadata {
    pub(super) fn open<'a>(
        bytes: &'a [u8],
        selected: u32,
        reader: &mut Reader<'_>,
    ) -> Result<(&'a [u8], Self)> {
        let (rest, scale, (track, numbers)) =
            before_cluster(bytes, reader, |body, reader| select(body, selected, reader))?;
        Ok((
            rest,
            Self {
                scale,
                track,
                numbers,
            },
        ))
    }
}

pub(super) fn video_tracks(
    bytes: &[u8],
    reader: &mut Reader<'_>,
) -> Result<Vec<MatroskaVideoTrack>> {
    let (_, _, rows) = before_cluster(bytes, reader, |body, reader| {
        let mut rows = Vec::new();
        visit_tracks(body, reader, |raw, track_number, track_uid, _| {
            match raw.kind {
                Some(1) => rows.push(MatroskaVideoTrack {
                    track_number,
                    track_uid,
                }),
                // Defined Matroska TrackType values other than video.
                Some(2 | 3 | 16 | 17 | 18 | 32 | 33) => {}
                _ => return Err(malformed("missing or invalid TrackType")),
            }
            Ok(())
        })?;
        Ok(rows)
    })?;
    Ok(rows)
}

fn before_cluster<'a, T>(
    bytes: &'a [u8],
    reader: &mut Reader<'_>,
    mut read_tracks: impl FnMut(&[u8], &mut Reader<'_>) -> Result<T>,
) -> Result<(&'a [u8], u64, T)> {
    let mut segment = finite_segment(bytes, reader)?;
    let mut scale = None;
    let mut tracks = None;
    while !segment.is_empty() && !segment.starts_with(&CLUSTER.to_be_bytes()) {
        let (id, body) = reader.element(&mut segment)?;
        match id {
            INFO => once(&mut scale, timestamp_scale(body, reader)?)?,
            TRACKS => once(&mut tracks, read_tracks(body, reader)?)?,
            EBML | SEGMENT => return Err(unsupported("multiple Segments")),
            _ => {}
        }
    }
    if segment.is_empty() {
        return Err(malformed("Segment has no Cluster"));
    }
    let tracks = tracks.ok_or_else(|| malformed("missing Tracks before Cluster"))?;
    let scale = scale.ok_or_else(|| malformed("missing Info before Cluster"))?;
    Ok((segment, scale, tracks))
}

fn finite_segment<'a>(mut bytes: &'a [u8], reader: &mut Reader<'_>) -> Result<&'a [u8]> {
    let (id, header) = reader.element(&mut bytes)?;
    if id != EBML {
        return Err(unsupported("not an EBML document"));
    }
    document_header(header, reader)?;
    let (id, size, width) = reader
        .budget
        .header(&mut bytes)
        .ok_or_else(|| reader.failure("missing or invalid Segment header"))?;
    if id != SEGMENT {
        return Err(malformed("missing Segment"));
    }
    if size == (1u64 << (width * 7)) - 1 {
        return Err(unsupported("unknown-size Segment"));
    }
    let size = usize::try_from(size).map_err(|_| malformed("unrepresentable Segment size"))?;
    if size > bytes.len() {
        return Err(media(ErrorKind::UnexpectedEos, "truncated Segment"));
    }
    if size != bytes.len() {
        return Err(unsupported("data beyond the single Segment"));
    }
    Ok(bytes)
}

#[derive(Default)]
struct Header<'a> {
    doc_type: Option<&'a [u8]>,
    version: Option<u64>,
    read_version: Option<u64>,
    ebml_version: Option<u64>,
    ebml_read_version: Option<u64>,
    max_id: Option<u64>,
    max_size: Option<u64>,
}

fn document_header(mut data: &[u8], reader: &mut Reader<'_>) -> Result<()> {
    Reader::metadata(data)?;
    let mut header = Header::default();
    while !data.is_empty() {
        let (id, body) = reader.element(&mut data)?;
        match id {
            0x4282 => once(&mut header.doc_type, body)?,
            0x4287 => once(&mut header.version, unsigned(body)?)?,
            0x4285 => once(&mut header.read_version, unsigned(body)?)?,
            0x4286 => once(&mut header.ebml_version, unsigned(body)?)?,
            0x42f7 => once(&mut header.ebml_read_version, unsigned(body)?)?,
            0x42f2 => once(&mut header.max_id, unsigned(body)?)?,
            0x42f3 => once(&mut header.max_size, unsigned(body)?)?,
            _ => {}
        }
    }
    if header.doc_type != Some(b"matroska")
        || header.version != Some(4)
        || !(1..=4).contains(&header.read_version.unwrap_or(1))
        || header.ebml_version.unwrap_or(1) != 1
        || header.ebml_read_version.unwrap_or(1) != 1
        || header.max_id.unwrap_or(4) != 4
        || header.max_size.unwrap_or(8) != 8
    {
        return Err(unsupported(
            "only plain Matroska v4 EBML documents with standard lengths",
        ));
    }
    Ok(())
}

fn timestamp_scale(mut data: &[u8], reader: &mut Reader<'_>) -> Result<u64> {
    Reader::metadata(data)?;
    let mut scale = None;
    while !data.is_empty() {
        let (id, body) = reader.element(&mut data)?;
        if id == 0x002a_d7b1 {
            once(&mut scale, unsigned(body)?)?;
        }
    }
    let scale = scale.unwrap_or(DEFAULT_TICK_NS);
    if scale == 0 {
        return Err(malformed("zero TimestampScale"));
    }
    Ok(scale)
}

#[derive(Default)]
struct RawTrack<'a> {
    number: Option<u32>,
    uid: Option<u64>,
    kind: Option<u64>,
    codec: Option<&'a [u8]>,
    video: Option<&'a [u8]>,
    duration: Option<u64>,
    delay: Option<u64>,
    timestamp_scale: Option<&'a [u8]>,
    offset: Option<&'a [u8]>,
    unsupported_transform: bool,
}

impl<'a> RawTrack<'a> {
    fn read(mut bytes: &'a [u8], reader: &mut Reader<'_>) -> Result<Self> {
        let mut track = Self::default();
        while !bytes.is_empty() {
            let (id, body) = reader.element(&mut bytes)?;
            match id {
                0xd7 => once(
                    &mut track.number,
                    u32::try_from(unsigned(body)?)
                        .map_err(|_| malformed("unrepresentable track number"))?,
                )?,
                0x73c5 => once(&mut track.uid, unsigned(body)?)?,
                0x83 => once(&mut track.kind, unsigned(body)?)?,
                0x86 => once(&mut track.codec, body)?,
                0xe0 => once(&mut track.video, body)?,
                0x0023_e383 => once(&mut track.duration, unsigned(body)?)?,
                0x56aa => once(&mut track.delay, unsigned(body)?)?,
                0x0023_314f => once(&mut track.timestamp_scale, body)?,
                0x537f => once(&mut track.offset, body)?,
                0x63a2 | 0x6d80 | 0x6624 => track.unsupported_transform = true,
                _ => {}
            }
        }
        Ok(track)
    }

    fn selected(self, uid: u64, r: &mut Reader<'_>) -> Result<Track> {
        if self.kind != Some(1)
            || self.codec != Some(b"V_UNCOMPRESSED")
            || self.unsupported_transform
            || self.delay.unwrap_or(0) != 0
            || self
                .offset
                .is_some_and(|data| !(1..=8).contains(&data.len()) || data.iter().any(|b| *b != 0))
            || self.timestamp_scale.is_some_and(|data| {
                !matches!(data, [0x3f, 0x80, 0, 0] | [0x3f, 0xf0, 0, 0, 0, 0, 0, 0])
            })
        {
            return Err(unsupported(
                "selected track is not plain uncompressed video with unit clock scale",
            ));
        }
        if self.duration == Some(0) {
            return Err(malformed("zero DefaultDuration"));
        }
        let bytes = self
            .video
            .ok_or_else(|| malformed("selected track has no Video metadata"))?;
        video(bytes, uid, self.duration, r)
    }
}

fn select(bytes: &[u8], selected: u32, reader: &mut Reader<'_>) -> Result<(Track, BTreeSet<u32>)> {
    let mut chosen = None;
    let numbers = visit_tracks(bytes, reader, |raw, number, uid, reader| {
        if number == selected {
            chosen = Some(raw.selected(uid, reader)?);
        }
        Ok(())
    })?;
    Ok((
        chosen.ok_or_else(|| media(ErrorKind::InvalidValue, "selected track is absent"))?,
        numbers,
    ))
}

fn visit_tracks(
    mut bytes: &[u8],
    reader: &mut Reader<'_>,
    mut visit: impl FnMut(RawTrack<'_>, u32, u64, &mut Reader<'_>) -> Result<()>,
) -> Result<BTreeSet<u32>> {
    Reader::metadata(bytes)?;
    let mut numbers = BTreeSet::new();
    let mut uids = BTreeSet::new();
    while !bytes.is_empty() {
        let (id, body) = reader.element(&mut bytes)?;
        if id == 0xae {
            let raw = RawTrack::read(body, reader)?;
            let n = raw
                .number
                .ok_or_else(|| malformed("missing track number"))?;
            let uid = raw.uid.ok_or_else(|| malformed("missing track UID"))?;
            if n == 0 || uid == 0 || !numbers.insert(n) || !uids.insert(uid) {
                return Err(malformed("invalid or duplicate track identity"));
            }
            visit(raw, n, uid, reader)?;
        }
    }
    Ok(numbers)
}

#[derive(Default)]
struct VideoFacts<'a> {
    width: Option<u64>,
    height: Option<u64>,
    interlaced: Option<u64>,
    fourcc: Option<&'a [u8]>,
    colour: Option<&'a [u8]>,
}

fn video(
    mut bytes: &[u8],
    uid: u64,
    duration_ns: Option<u64>,
    reader: &mut Reader<'_>,
) -> Result<Track> {
    let mut facts = VideoFacts::default();
    while !bytes.is_empty() {
        let (id, body) = reader.element(&mut bytes)?;
        match id {
            0xb0 => once(&mut facts.width, unsigned(body)?)?,
            0xba => once(&mut facts.height, unsigned(body)?)?,
            0x9a => once(&mut facts.interlaced, unsigned(body)?)?,
            0x002e_b524 => once(&mut facts.fourcc, body)?,
            0x55b0 => once(&mut facts.colour, body)?,
            // Pixel cropping, alpha, and stereo packing must not change
            // the interpretation of the exact native picture planes.
            0x54aa | 0x54bb | 0x54cc | 0x54dd | 0x53c0 | 0x53b8 if unsigned(body)? != 0 => {
                return Err(unsupported("crop, alpha or stereo packing"));
            }
            0x7670 => return Err(unsupported("projected video geometry")),
            _ => {}
        }
    }
    if facts.interlaced != Some(2) || facts.fourcc != Some(b"I420") {
        return Err(unsupported("explicit progressive I420 required"));
    }
    let color = colour(
        facts
            .colour
            .ok_or_else(|| unsupported("missing Colour declaration"))?,
        reader,
    )?;
    let dimension = |v: Option<u64>| {
        u32::try_from(v.ok_or_else(|| malformed("missing video geometry"))?)
            .map_err(|_| malformed("unrepresentable video geometry"))
    };
    Ok(Track {
        uid,
        width: dimension(facts.width)?,
        height: dimension(facts.height)?,
        color,
        duration_ns,
    })
}

fn colour(mut bytes: &[u8], reader: &mut Reader<'_>) -> Result<ColorInfo> {
    let mut matrix = None;
    let mut range = None;
    let mut primaries = None;
    let mut transfer = None;
    while !bytes.is_empty() {
        let (id, body) = reader.element(&mut bytes)?;
        match id {
            0x55b1 => once(&mut matrix, unsigned(body)?)?,
            0x55b9 => once(&mut range, unsigned(body)?)?,
            0x55bb => once(&mut primaries, unsigned(body)?)?,
            0x55ba => once(&mut transfer, unsigned(body)?)?,
            0x55b2 if !matches!(unsigned(body)?, 0 | 8) => {
                return Err(unsupported("non-8-bit colour"));
            }
            0x55b3 | 0x55b4 if unsigned(body)? != 1 => {
                return Err(unsupported("non-I420 chroma subsampling"));
            }
            0x55b5 | 0x55b6 if unsigned(body)? != 0 => {
                return Err(unsupported("distinct Cb and Cr geometry"));
            }
            0x55bc | 0x55bd | 0x55d0 => return Err(unsupported("HDR metadata")),
            _ => {}
        }
    }
    if matrix != Some(1) || primaries != Some(1) || transfer != Some(1) {
        return Err(unsupported(
            "explicit BT.709 primaries, matrix and transfer required",
        ));
    }
    let range = match range {
        Some(1) => ColorRange::Limited,
        Some(2) => ColorRange::Full,
        _ => {
            return Err(unsupported(
                "explicit Full or Limited colour range required",
            ));
        }
    };
    Ok(ColorInfo {
        primaries: ColorPrimaries::Bt709,
        transfer: TransferCharacteristics::Bt709,
        matrix: MatrixCoefficients::Bt709,
        range,
        hdr: None,
    })
}
