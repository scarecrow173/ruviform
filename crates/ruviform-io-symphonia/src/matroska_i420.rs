//! Incremental native I420 decoding from one explicit Matroska track.
//! This opt-in reader does not change Symphonia's audio demux or decode.
mod metadata;

use std::{
    collections::BTreeSet,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use ruviform_media_core::{MediaTime, MediaTimestamp, TimeBase};
use ruviform_media_io::{Error, ErrorKind};
use ruviform_video_core::{ColorInfo, PixelFormat, SharedPlane, VideoFrame, VideoPictureOrigin};

use crate::matroska::Budget;
use metadata::{Metadata, Track};

const CLUSTER: u32 = 0x1f43_b675;
const INFO: u32 = 0x1549_a966;
const TRACKS: u32 = 0x1654_ae6b;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_STEPS: usize = 131_072;
const MAX_METADATA_ELEMENT: usize = 2 * 1024 * 1024;

type Result<T> = std::result::Result<T, MatroskaI420Error>;

/// Limits for one immutable input and selected-track reader, all nonzero.
/// Values above the built-in ceilings do not increase those ceilings.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct MatroskaI420Limits {
    /// Entire file capacity, hard ceiling 64 MiB.
    pub max_input_bytes: usize,
    /// Bytes in one selected picture, hard ceiling 16 MiB.
    pub max_frame_bytes: usize,
    /// EBML elements inspected across open and all steps, hard ceiling 131,072.
    pub max_elements: usize,
    /// Lifetime budget for incremental steps, hard ceiling 131,072.
    pub max_steps: usize,
}

impl Default for MatroskaI420Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: MAX_BYTES,
            max_frame_bytes: MAX_FRAME,
            max_elements: MAX_STEPS,
            max_steps: MAX_STEPS,
        }
    }
}

/// Native identity of one video `TrackEntry`, independent of codec support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MatroskaVideoTrack {
    /// Nonzero on-wire `TrackNumber`; not an ordinal or a Symphonia stream ID.
    pub track_number: u32,
    /// Nonzero `TrackUID` from the same entry.
    pub track_uid: u64,
}

/// Enumerate video tracks in on-wire `TrackEntry` order for the same finite
/// Matroska v4 subset as [`open_matroska_i420`]. Non-video entries are excluded;
/// a video entry's presence does not imply its codec can be decoded. Use the
/// zero-based position only for selection, then open its native number on the
/// **same immutable bytes** and compare the opened UID before consuming frames.
/// Inspects metadata before the first Cluster, not frame payloads or later cues.
///
/// **RT contract:** non-RT only; the returned list owns its identities.
///
/// # Errors
/// Returns no partial list on malformed or ambiguous identities/types,
/// unsupported structure, cancellation, or resource exhaustion.
pub fn matroska_i420_video_tracks(
    bytes: &[u8],
    limits: MatroskaI420Limits,
    cancel: &AtomicBool,
) -> Result<Vec<MatroskaVideoTrack>> {
    let mut reader = Reader::for_input(bytes, limits, cancel, false)?;
    let rows = metadata::video_tracks(bytes, &mut reader)?;
    checkpoint(cancel)?;
    Ok(rows)
}

/// Exact declaration for one selected stream.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct MatroskaI420Track {
    /// The container's one-based track number, not an enumeration index.
    pub track_number: u32,
    /// The container's persistent track UID.
    pub track_uid: u64,
    /// Native luma samples per row.
    pub width: u32,
    /// Native luma row count.
    pub height: u32,
    /// Explicit matrix, primaries, transfer, and range for BT.709 SDR.
    pub color: ColorInfo,
    /// Nanoseconds per segment tick, including Matroska's defined default.
    pub timestamp_scale_ns: u64,
    /// Declared duration per frame in nanoseconds, if present. Does not supply PTS.
    pub default_duration_ns: Option<u64>,
}

/// Native decode progress. Progress without a selected frame is not EOF.
#[derive(Debug)]
#[non_exhaustive]
pub enum MatroskaI420Step {
    /// The reader made bounded progress without decoding the selected track.
    Progress,
    /// A new decoded I420 image and its exact source presentation observation.
    Frame(VideoFrame),
    /// The finite Segment finished without a refusal.
    End,
}

/// Stable separation of cancellation, exhaustion and media failures.
#[derive(Debug)]
#[non_exhaustive]
pub enum MatroskaI420Error {
    /// The caller cancelled.
    Cancelled,
    /// An input, frame, element, metadata or step budget was exhausted.
    Limit(&'static str),
    /// Unsupported, corrupt or unrepresentable media.
    Media(Error),
    /// The reader stopped after an earlier refusal.
    Stopped,
}

impl fmt::Display for MatroskaI420Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Matroska I420 input cancelled"),
            Self::Limit(name) => write!(f, "Matroska I420 {name} budget exhausted"),
            Self::Media(error) => write!(f, "Matroska I420: {error}"),
            Self::Stopped => f.write_str("Matroska I420 reader already stopped"),
        }
    }
}
impl std::error::Error for MatroskaI420Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Media(error) => Some(error),
            _ => None,
        }
    }
}

fn media(kind: ErrorKind, text: &'static str) -> MatroskaI420Error {
    MatroskaI420Error::Media(Error::with_source(kind, std::io::Error::other(text)))
}
fn malformed(text: &'static str) -> MatroskaI420Error {
    media(ErrorKind::InvalidData, text)
}
fn unsupported(text: &'static str) -> MatroskaI420Error {
    media(ErrorKind::Unsupported, text)
}

fn checkpoint(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(MatroskaI420Error::Cancelled)
    } else {
        Ok(())
    }
}
fn unsigned(bytes: &[u8]) -> Result<u64> {
    if !(1..=8).contains(&bytes.len()) {
        return Err(malformed("wrong unsigned element length"));
    }
    Ok(bytes.iter().fold(0_u64, |n, b| n << 8 | u64::from(*b)))
}
fn once<T>(target: &mut Option<T>, value: T) -> Result<()> {
    if target.is_some() {
        return Err(malformed("duplicate element"));
    }
    *target = Some(value);
    Ok(())
}

struct Reader<'a> {
    budget: Budget<'a>,
    cancel: &'a AtomicBool,
}
impl<'c> Reader<'c> {
    fn for_input(
        bytes: &[u8],
        limits: MatroskaI420Limits,
        cancel: &'c AtomicBool,
        invalid_selection: bool,
    ) -> Result<Self> {
        checkpoint(cancel)?;
        if bytes.len() > limits.max_input_bytes.min(MAX_BYTES) {
            return Err(MatroskaI420Error::Limit("input bytes"));
        }
        if limits.max_input_bytes == 0
            || limits.max_frame_bytes == 0
            || limits.max_elements == 0
            || limits.max_steps == 0
            || invalid_selection
        {
            return Err(media(
                ErrorKind::InvalidValue,
                "zero resource budget or selected track number",
            ));
        }
        Ok(Reader {
            budget: Budget::bounded_observation(cancel, limits.max_elements),
            cancel,
        })
    }

    fn failure(&self, text: &'static str) -> MatroskaI420Error {
        if self.cancel.load(Ordering::Acquire) {
            MatroskaI420Error::Cancelled
        } else if self.budget.limit_hit() {
            MatroskaI420Error::Limit("EBML headers")
        } else {
            malformed(text)
        }
    }

    fn element<'a>(&mut self, bytes: &mut &'a [u8]) -> Result<(u32, &'a [u8])> {
        let (id, size, width) = self
            .budget
            .header(bytes)
            .ok_or_else(|| self.failure("invalid element header"))?;
        if size == (1u64 << (width * 7)) - 1 {
            return Err(if id == CLUSTER {
                unsupported("unknown-size Cluster")
            } else {
                malformed("unknown size for finite child")
            });
        }
        let size = usize::try_from(size).map_err(|_| malformed("unrepresentable element size"))?;
        let (body, rest) = bytes
            .split_at_checked(size)
            .ok_or_else(|| malformed("truncated EBML child"))?;
        *bytes = rest;
        Ok((id, body))
    }

    fn block_track(&mut self, bytes: &mut &[u8]) -> Result<u32> {
        let (track, width) = self
            .budget
            .vint(bytes, false)
            .ok_or_else(|| self.failure("invalid block track number"))?;
        if track == 0 || track == (1u64 << (width * 7)) - 1 {
            return Err(malformed("reserved block track number"));
        }
        u32::try_from(track).map_err(|_| malformed("unrepresentable block track number"))
    }

    fn metadata(bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_METADATA_ELEMENT {
            return Err(MatroskaI420Error::Limit("metadata"));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct PlaneLayout {
    width: usize,
    luma_len: usize,
    chroma_len: usize,
    total: usize,
}
impl PlaneLayout {
    fn new(width: u32, height: u32, limit: usize) -> Result<Self> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(unsupported("I420 requires nonzero even dimensions"));
        }
        let len_error = || MatroskaI420Error::Limit("frame bytes");
        let width = usize::try_from(width).map_err(|_| len_error())?;
        let height = usize::try_from(height).map_err(|_| len_error())?;
        let luma_len = width.checked_mul(height).ok_or_else(len_error)?;
        let chroma_len = luma_len / 4;
        let total = luma_len
            .checked_add(chroma_len * 2)
            .filter(|size| *size <= limit.min(MAX_FRAME))
            .ok_or_else(len_error)?;
        Ok(Self {
            width,
            luma_len,
            chroma_len,
            total,
        })
    }

    fn decode(
        &self,
        payload: &[u8],
        source: &MatroskaI420Track,
        pts: MediaTime,
        cancel: &AtomicBool,
    ) -> Result<VideoFrame> {
        if payload.len() != self.total {
            return Err(malformed(
                "I420 payload length disagrees with declared geometry",
            ));
        }
        let (y, uv) = payload.split_at(self.luma_len);
        let (cb, cr) = uv.split_at(self.chroma_len);
        let mut planes = Vec::with_capacity(3);
        for (bytes, stride) in [(y, self.width), (cb, self.width / 2), (cr, self.width / 2)] {
            checkpoint(cancel)?;
            planes.push(SharedPlane {
                data: Arc::from(bytes),
                stride,
            });
        }
        checkpoint(cancel)?;
        let mut frame = VideoFrame::from_shared_planes(
            PixelFormat::Yuv420p,
            source.width,
            source.height,
            pts,
            planes,
        )
        .map_err(|error| MatroskaI420Error::Media(error.into()))?;
        frame.set_color(source.color);
        frame.set_presentation_observation(
            MediaTimestamp::derived(pts),
            VideoPictureOrigin::Decoded,
        );
        Ok(frame)
    }
}

struct ActiveCluster<'a> {
    rest: &'a [u8],
    time: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Live,
    End,
    Stopped,
}

/// An immutable, finite single-Segment reader. Each step decodes at most
/// one selected frame. It retains only the cursor and metadata, not images.
pub struct MatroskaI420<'a> {
    reader: Reader<'a>,
    segment: &'a [u8],
    cluster: Option<ActiveCluster<'a>>,
    selected: MatroskaI420Track,
    track_numbers: BTreeSet<u32>,
    layout: PlaneLayout,
    nano: TimeBase,
    previous_pts: Option<i64>,
    steps: usize,
    state: State,
}

/// Open one selected Matroska v4 uncompressed I420 track. Only definite-size
/// structure and explicit progressive BT.709 with Full or Limited range are
/// recognized. This reader never schedules, seeks, or converts the picture.
///
/// **RT contract:** non-RT only.
///
/// # Errors
/// A corrupt file, unsupported declaration, absent selected track,
/// cancellation, or exhaustion of a supplied or built-in resource limit.
pub fn open_matroska_i420<'a>(
    bytes: &'a [u8],
    track_number: u32,
    limits: MatroskaI420Limits,
    cancel: &'a AtomicBool,
) -> Result<MatroskaI420<'a>> {
    let mut reader = Reader::for_input(bytes, limits, cancel, track_number == 0)?;
    let (segment, meta) = Metadata::open(bytes, track_number, &mut reader)?;
    let Track {
        width,
        height,
        color,
        uid,
        duration_ns,
    } = meta.track;
    let selected = MatroskaI420Track {
        track_number,
        track_uid: uid,
        width,
        height,
        color,
        timestamp_scale_ns: meta.scale,
        default_duration_ns: duration_ns,
    };
    let layout = PlaneLayout::new(width, height, limits.max_frame_bytes)?;
    let nano =
        TimeBase::new(1, 1_000_000_000).map_err(|error| MatroskaI420Error::Media(error.into()))?;
    checkpoint(cancel)?;
    Ok(MatroskaI420 {
        reader,
        segment,
        cluster: None,
        selected,
        track_numbers: meta.numbers,
        layout,
        nano,
        previous_pts: None,
        steps: limits.max_steps.min(MAX_STEPS),
        state: State::Live,
    })
}

impl MatroskaI420<'_> {
    /// Declared metadata for the selected track.
    #[must_use]
    pub const fn track(&self) -> &MatroskaI420Track {
        &self.selected
    }

    /// Process one bounded unit. Nonselected payloads are not decoded.
    /// Gaps keep their original PTS. Duplicate or reverse PTS is a fault.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    /// Unsupported layout or packaging, corrupt data, cancellation, or
    /// resource exhaustion. The first fault prevents all later presentation.
    pub fn step(&mut self) -> Result<MatroskaI420Step> {
        match self.state {
            State::Stopped => return Err(MatroskaI420Error::Stopped),
            State::End => return Ok(MatroskaI420Step::End),
            State::Live => {}
        }
        let result = self.next();
        match &result {
            Ok(MatroskaI420Step::End) => self.state = State::End,
            Err(_) => self.state = State::Stopped,
            _ => {}
        }
        result
    }

    fn next(&mut self) -> Result<MatroskaI420Step> {
        checkpoint(self.reader.cancel)?;
        if self.cluster.is_none() && self.segment.is_empty() {
            return Ok(MatroskaI420Step::End);
        }
        self.steps = self
            .steps
            .checked_sub(1)
            .ok_or(MatroskaI420Error::Limit("step count"))?;
        if let Some(mut cluster) = self.cluster.take() {
            if cluster.rest.is_empty() {
                cluster
                    .time
                    .ok_or_else(|| malformed("missing Cluster Timestamp"))?;
                return Ok(MatroskaI420Step::Progress);
            }
            let (id, data) = self.reader.element(&mut cluster.rest)?;
            let result = match id {
                0xe7 => {
                    once(&mut cluster.time, unsigned(data)?)?;
                    MatroskaI420Step::Progress
                }
                0xa3 => self.simple_block(data, cluster.time)?,
                0xa0 => {
                    self.skip_other_group(data, cluster.time)?;
                    MatroskaI420Step::Progress
                }
                0xaf => return Err(unsupported("encrypted block")),
                _ => MatroskaI420Step::Progress,
            };
            self.cluster = Some(cluster);
            return Ok(result);
        }
        let (id, body) = self.reader.element(&mut self.segment)?;
        match id {
            CLUSTER => {
                self.cluster = Some(ActiveCluster {
                    rest: body,
                    time: None,
                });
            }
            INFO | TRACKS => return Err(malformed("late or duplicate Segment metadata")),
            0x1853_8067 | 0x1a45_dfa3 => return Err(unsupported("multiple Segments")),
            _ => {}
        }
        Ok(MatroskaI420Step::Progress)
    }

    fn validated_track(&mut self, data: &mut &[u8]) -> Result<u32> {
        let number = self.reader.block_track(data)?;
        if !self.track_numbers.contains(&number) {
            return Err(malformed("block track number was not declared"));
        }
        Ok(number)
    }

    fn skip_other_group(&mut self, mut data: &[u8], time: Option<u64>) -> Result<()> {
        time.ok_or_else(|| malformed("block group precedes Cluster Timestamp"))?;
        let mut number = None;
        while !data.is_empty() {
            let (id, mut child) = self.reader.element(&mut data)?;
            if id == 0xa1 {
                let found = self.validated_track(&mut child)?;
                if found == self.selected.track_number {
                    return Err(unsupported("selected track uses a block group"));
                }
                once(&mut number, found)?;
            }
        }
        number.ok_or_else(|| malformed("missing block in block group"))?;
        Ok(())
    }

    fn simple_block(
        &mut self,
        mut body: &[u8],
        cluster_time: Option<u64>,
    ) -> Result<MatroskaI420Step> {
        let base = cluster_time.ok_or_else(|| malformed("block precedes Cluster Timestamp"))?;
        let number = self.validated_track(&mut body)?;
        let (hdr, payload) = body
            .split_at_checked(3)
            .ok_or_else(|| malformed("truncated block header"))?;
        if number != self.selected.track_number {
            return Ok(MatroskaI420Step::Progress);
        }
        if hdr[2] & 0x7e != 0 {
            return Err(unsupported(
                "laced, invisible, or reserved selected block flags",
            ));
        }
        let raw = i128::from(base) + i128::from(i16::from_be_bytes([hdr[0], hdr[1]]));
        let ns = raw
            .checked_mul(i128::from(self.selected.timestamp_scale_ns))
            .and_then(|n| i64::try_from(n).ok())
            .ok_or_else(|| media(ErrorKind::TimeOverflow, "unrepresentable presentation time"))?;
        if self.previous_pts.is_some_and(|previous| ns <= previous) {
            return Err(malformed("non-increasing selected PTS"));
        }
        let frame = self.layout.decode(
            payload,
            &self.selected,
            MediaTime::new(ns, self.nano),
            self.reader.cancel,
        )?;
        self.previous_pts = Some(ns);
        Ok(MatroskaI420Step::Frame(frame))
    }
}
