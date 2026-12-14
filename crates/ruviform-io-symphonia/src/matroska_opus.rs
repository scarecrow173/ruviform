//! Bounded immutable Matroska/WebM observations, independent of Opus decoding.
//! Tick coordinates are evidence, not a second source of trim. Non-RT only.
use crate::{
    OpusHead,
    matroska::{Budget, complete_unknown},
    packet_frames_48k, parse_opus_head,
};
use ruviform_media_core::TickTimestamp;
use ruviform_media_io::{
    Packet,
    opus_timeline::{PacketWindow, SampleSpan, TimelineError as Error, TimelineJob},
};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, Error>;
const MALFORMED: Error = Error::Invalid("invalid or oversized EBML structure");
const OVERFLOW: Error = Error::Invalid("sample clock overflow");

/// A single, unlaced Opus packet. No PCM is held.
#[derive(Debug)]
#[non_exhaustive]
pub struct OpusBlock<'a> {
    pub payload: &'a [u8],
    pub raw_tick: i128,
    /// Timestamp after subtracting codec delay once, in 48 kHz units.
    /// Unlike the gapless packet cursor this can include tick quantization.
    pub clock_sample: i128,
    pub discard_padding_ns: i64,
    pub window: PacketWindow,
    /// Backend evidence only. Never used to infer pre-skip.
    pub input_pts: Option<TickTimestamp>,
}

/// One selected track. All ns fields retain their original precision.
#[derive(Debug)]
#[non_exhaustive]
pub struct MatroskaOpusTimeline<'a> {
    pub generation: u64,
    pub doc_type: &'a str,
    pub unknown_segment: bool,
    pub track_number: u32,
    pub track_uid: u64,
    pub codec_private: &'a [u8],
    pub head: OpusHead,
    pub timestamp_scale_ns: u64,
    pub codec_delay_ns: u64,
    pub seek_pre_roll_ns: u64,
    pub seek_pre_roll_samples: u64,
    pub decoded_raw: u64,
    pub frames: u64,
    pub blocks: Vec<OpusBlock<'a>>,
}

fn samples(ns: i128) -> Result<i128> {
    const SECOND: i128 = 1_000_000_000;
    let n = ns.checked_mul(48000).ok_or(OVERFLOW)?;
    let q = n.div_euclid(SECOND);
    let r = n.rem_euclid(SECOND);
    Ok(q + i128::from(r > SECOND / 2 || (r == SECOND / 2 && q % 2 != 0)))
}
fn unsigned(data: &[u8]) -> Result<u64> {
    if !(1..=8).contains(&data.len()) {
        return Err(MALFORMED);
    }
    Ok(data.iter().fold(0, |n, b| (n << 8) | u64::from(*b)))
}
fn signed(data: &[u8]) -> Result<i64> {
    if !(1..=8).contains(&data.len()) {
        return Err(MALFORMED);
    }
    let mut full = if data[0] & 128 == 0 { [0; 8] } else { [255; 8] };
    full[8 - data.len()..].copy_from_slice(data);
    Ok(i64::from_be_bytes(full))
}
fn once<T>(slot: &mut Option<T>, v: T) -> Result<()> {
    if slot.replace(v).is_some() {
        return Err(Error::Invalid("duplicate element"));
    }
    Ok(())
}

struct Walker<'a> {
    reader: Budget<'a>,
    job: &'a TimelineJob<'a>,
    tracks: BTreeSet<u32>,
    packets: usize,
}

#[derive(Default)]
struct Track<'a> {
    number: Option<u32>,
    uid: Option<u64>,
    kind: Option<u64>,
    codec: Option<&'a [u8]>,
    private: Option<&'a [u8]>,
    delay: Option<u64>,
    preroll: Option<u64>,
    transformed: bool,
}

impl Walker<'_> {
    fn next<'a>(&mut self, bytes: &mut &'a [u8]) -> Result<(u32, &'a [u8])> {
        self.job.check()?;
        self.reader.element(bytes).ok_or(MALFORMED)
    }
    fn header(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > self.job.limits.max_header_bytes {
            return Err(Error::Limit("Matroska header"));
        }
        Ok(())
    }
    fn document<'a>(&mut self, mut bytes: &'a [u8]) -> Result<(&'a str, bool, &'a [u8])> {
        let source = bytes;
        let (id, mut header) = self.next(&mut bytes)?;
        if id != 0x1a45_dfa3 {
            return Err(MALFORMED);
        }
        self.header(header)?;
        let mut kind = None;
        while !header.is_empty() {
            let (key, data) = self.next(&mut header)?;
            if key == 0x4282 {
                if !matches!(data, b"webm" | b"matroska") {
                    return Err(Error::Unsupported("DocType"));
                }
                once(&mut kind, std::str::from_utf8(data).map_err(|_| MALFORMED)?)?;
            }
        }
        let (id, len, width) = self.reader.header(&mut bytes).ok_or(MALFORMED)?;
        if id != 0x1853_8067 {
            return Err(MALFORMED);
        }
        let unknown = len == (1u64 << (7 * width)) - 1;
        if unknown {
            let proved = complete_unknown(source, self.job.cancel);
            self.job.check()?;
            if !proved {
                return Err(Error::Unsupported("unproved unknown-size Segment"));
            }
        } else if usize::try_from(len) != Ok(bytes.len()) {
            return Err(MALFORMED);
        }
        Ok((kind.ok_or(MALFORMED)?, unknown, bytes))
    }
    fn scale(&mut self, mut bytes: &[u8]) -> Result<u64> {
        self.header(bytes)?;
        let mut scale = None;
        while !bytes.is_empty() {
            let (id, p) = self.next(&mut bytes)?;
            if id == 0x002a_d7b1 {
                once(&mut scale, unsigned(p)?)?;
            }
        }
        match scale {
            Some(0) => Err(MALFORMED),
            _ => Ok(scale.unwrap_or(1_000_000)),
        }
    }
    fn track<'a>(&mut self, mut bytes: &'a [u8]) -> Result<Track<'a>> {
        let mut t = Track::default();
        while !bytes.is_empty() {
            let (id, p) = self.next(&mut bytes)?;
            match id {
                0xd7 => once(
                    &mut t.number,
                    u32::try_from(unsigned(p)?).map_err(|_| MALFORMED)?,
                )?,
                0x73c5 => once(&mut t.uid, unsigned(p)?)?,
                0x83 => once(&mut t.kind, unsigned(p)?)?,
                0x86 => once(&mut t.codec, p)?,
                0x63a2 => once(&mut t.private, p)?,
                0x56aa => once(&mut t.delay, unsigned(p)?)?,
                0x56bb => once(&mut t.preroll, unsigned(p)?)?,
                0x0023_314f | 0x537f | 0x6d80 => t.transformed = true,
                _ => {}
            }
        }
        Ok(t)
    }
    fn select<'a>(&mut self, mut bytes: &'a [u8], number: u32) -> Result<Track<'a>> {
        self.header(bytes)?;
        let mut ids = BTreeSet::new();
        let mut selected = None;
        while !bytes.is_empty() {
            let (id, data) = self.next(&mut bytes)?;
            if id != 0xae {
                continue;
            }
            let t = self.track(data)?;
            let n = t.number.ok_or(MALFORMED)?;
            let uid = t.uid.ok_or(MALFORMED)?;
            if n == 0 || uid == 0 || !self.tracks.insert(n) || !ids.insert(uid) {
                return Err(Error::Invalid("track identity"));
            }
            if n == number {
                selected = Some(t);
            }
        }
        let t = selected.ok_or(Error::Invalid("missing track"))?;
        if t.kind != Some(2) || t.codec != Some(b"A_OPUS") || t.transformed {
            return Err(Error::Unsupported("not plain A_OPUS"));
        }
        Ok(t)
    }
    fn group<'a>(&mut self, mut bytes: &'a [u8]) -> Result<(&'a [u8], i64)> {
        let mut block = None;
        let mut pad = None;
        while !bytes.is_empty() {
            let (id, p) = self.next(&mut bytes)?;
            match id {
                0xa1 => once(&mut block, p)?,
                0x75a2 => once(&mut pad, signed(p)?)?,
                0xa4 => return Err(Error::Unsupported("CodecState")),
                _ => {}
            }
        }
        Ok((block.ok_or(MALFORMED)?, pad.unwrap_or(0)))
    }
    fn cluster<'a>(
        &mut self,
        mut bytes: &'a [u8],
        selected: &mut MatroskaOpusTimeline<'a>,
    ) -> Result<()> {
        let mut base = None;
        while !bytes.is_empty() {
            let (id, p) = self.next(&mut bytes)?;
            let (mut rest, padding) = match id {
                0xe7 => {
                    once(&mut base, unsigned(p)?)?;
                    continue;
                }
                0xa3 => (p, 0),
                0xa0 => self.group(p)?,
                _ => continue,
            };
            let (n, _) = self.reader.vint(&mut rest, false).ok_or(MALFORMED)?;
            let track = u32::try_from(n).map_err(|_| MALFORMED)?;
            if !self.tracks.contains(&track) {
                return Err(Error::Invalid("undeclared track"));
            }
            let h = rest.split_off(..3).ok_or(MALFORMED)?;
            if h[2] & 6 != 0 {
                return Err(Error::Unsupported("laced block"));
            }
            if rest.is_empty() {
                return Err(MALFORMED);
            }
            if self.packets >= self.job.limits.max_packets
                || rest.len() > self.job.limits.max_packet_bytes
            {
                return Err(Error::Limit("block budget"));
            }
            self.packets += 1;
            let tick =
                i128::from(base.ok_or(MALFORMED)?) + i128::from(i16::from_be_bytes([h[0], h[1]]));
            if track == selected.track_number {
                selected.append(tick, rest, padding, self.job)?;
            }
        }
        base.ok_or(MALFORMED)?;
        Ok(())
    }
}

impl<'a> MatroskaOpusTimeline<'a> {
    /// Select by `TrackNumber`, not zero-based stream list index. A complete,
    /// immutable single-Segment snapshot is required; never converts EOF.
    pub fn scan(bytes: &'a [u8], number: u32, job: &TimelineJob<'_>) -> Result<Self> {
        job.admit(bytes.len())?;
        let mut w = Walker {
            reader: Budget::for_observation(job.cancel),
            job,
            tracks: BTreeSet::new(),
            packets: 0,
        };
        let (doc_type, unknown_segment, mut segment) = w.document(bytes)?;
        let mut scale = None;
        let mut track = None;
        let mut selected = None;
        while !segment.is_empty() {
            let (key, data) = w.next(&mut segment)?;
            match key {
                0x1549_a966 => once(&mut scale, w.scale(data)?)?,
                0x1654_ae6b => once(&mut track, w.select(data, number)?)?,
                0x1f43_b675 => {
                    if selected.is_none() {
                        let t = track.as_ref().ok_or(MALFORMED)?;
                        let codec_private =
                            t.private.ok_or(Error::Invalid("missing CodecPrivate"))?;
                        let head = parse_opus_head(codec_private)
                            .map_err(|_| Error::Invalid("OpusHead"))?;
                        let codec_delay_ns = t.delay.unwrap_or(0);
                        let seek_pre_roll_ns = t.preroll.unwrap_or(0);
                        if samples(i128::from(codec_delay_ns))? != i128::from(head.pre_skip) {
                            return Err(Error::Invalid("CodecDelay and pre-skip mismatch"));
                        }
                        selected = Some(Self {
                            generation: job.generation,
                            doc_type,
                            unknown_segment,
                            track_number: number,
                            track_uid: t.uid.ok_or(MALFORMED)?,
                            codec_private,
                            head,
                            timestamp_scale_ns: scale.ok_or(MALFORMED)?,
                            codec_delay_ns,
                            seek_pre_roll_ns,
                            seek_pre_roll_samples: u64::try_from(samples(i128::from(
                                seek_pre_roll_ns,
                            ))?)
                            .map_err(|_| OVERFLOW)?,
                            decoded_raw: 0,
                            frames: 0,
                            blocks: Vec::new(),
                        });
                    }
                    w.cluster(data, selected.as_mut().ok_or(MALFORMED)?)?;
                }
                0x1853_8067 | 0x1a45_dfa3 => return Err(Error::Unsupported("multiple segments")),
                _ => {}
            }
        }
        job.check()?;
        let t = selected.ok_or(MALFORMED)?;
        if t.blocks.is_empty() || t.decoded_raw < u64::from(t.head.pre_skip) {
            return Err(Error::MissingSamples);
        }
        Ok(t)
    }

    fn append(
        &mut self,
        tick: i128,
        payload: &'a [u8],
        padding: i64,
        job: &TimelineJob<'_>,
    ) -> Result<()> {
        let ns = tick
            .checked_mul(i128::from(self.timestamp_scale_ns))
            .and_then(|t| t.checked_sub(i128::from(self.codec_delay_ns)))
            .ok_or(OVERFLOW)?;
        let clock_sample = samples(ns)?;
        if self
            .blocks
            .last()
            .is_some_and(|prior| prior.raw_tick > tick)
        {
            return Err(Error::Invalid("nonmonotonic block timestamp"));
        }
        // With independently rounded ticks, a difference can be one tick off.
        // Reject discontinuities instead of filling gaps or deleting samples.
        if let Some(first) = self.blocks.first() {
            let expected = first
                .clock_sample
                .checked_add(i128::from(self.decoded_raw))
                .ok_or(OVERFLOW)?;
            let tolerance =
                (i128::from(self.timestamp_scale_ns) * 48000 + 999_999_999) / 1_000_000_000;
            if clock_sample.abs_diff(expected) > tolerance.unsigned_abs() {
                return Err(Error::Unsupported("discontinuous timestamp"));
            }
        }
        let count =
            u64::from(packet_frames_48k(payload).map_err(|_| Error::Invalid("Opus packet"))?);
        if count > job.limits.max_pending_samples {
            return Err(Error::Limit("pending samples"));
        }
        let raw = SampleSpan {
            start: self.decoded_raw,
            end: self.decoded_raw.checked_add(count).ok_or(OVERFLOW)?,
        };
        let skip = u64::from(self.head.pre_skip)
            .saturating_sub(raw.start)
            .min(count);
        let discard = samples(i128::from(padding))?;
        let cut = u64::try_from(discard.unsigned_abs()).map_err(|_| OVERFLOW)?;
        if cut > count - skip {
            return Err(Error::Invalid("discard exceeds valid block"));
        }
        let mut keep = SampleSpan {
            start: raw.start + skip,
            end: raw.end,
        };
        if discard < 0 {
            keep.start += cut;
        } else {
            keep.end -= cut;
        }
        let window = PacketWindow {
            raw,
            keep,
            presentation_start: self.frames,
        };
        self.decoded_raw = raw.end;
        self.frames = self.frames.checked_add(keep.frames()?).ok_or(OVERFLOW)?;
        self.blocks.push(OpusBlock {
            payload,
            raw_tick: tick,
            clock_sample,
            discard_padding_ns: padding,
            window,
            input_pts: None,
        });
        Ok(())
    }

    /// Bind a demuxed packet by track, ordinal and *exact* payload. Raw
    /// timestamps and trimmed lengths stay independent from the backend PTS.
    pub fn observe_packet(&mut self, p: &Packet) -> Result<()> {
        let index = usize::try_from(p.index).map_err(|_| MALFORMED)?;
        let b = self.blocks.get_mut(index).ok_or(Error::MissingSamples)?;
        if p.stream.0 != self.track_number || p.data != b.payload {
            return Err(Error::Invalid("packet identity"));
        }
        b.input_pts = p.pts;
        Ok(())
    }

    /// Decode starting here, then project each window with the original
    /// requested presentation sample. Pre-roll never shortens the track.
    pub fn seek_packet(&self, requested: u64) -> Result<usize> {
        if requested > self.frames {
            return Err(Error::Invalid("seek past end"));
        }
        let target = requested.saturating_sub(self.seek_pre_roll_samples);
        if target == 0 {
            return Ok(0);
        }
        Ok(self
            .blocks
            .partition_point(|p| p.window.presentation_start < target)
            .saturating_sub(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruviform_media_io::opus_timeline::TimelineLimits;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    fn job() -> TimelineJob<'static> {
        static ACTIVE: AtomicU64 = AtomicU64::new(7);
        static CANCEL: AtomicBool = AtomicBool::new(false);
        TimelineJob {
            generation: 7,
            active: &ACTIVE,
            cancel: &CANCEL,
            limits: TimelineLimits {
                max_bytes: 65536,
                max_header_bytes: 8192,
                max_packet_bytes: 1024,
                max_packets: 102,
                max_pending_samples: 48000,
            },
        }
    }

    #[test]
    fn signed_nanoseconds_round_to_nearest() {
        for (n, want) in [
            (0, 0),
            (6_500_000, 312),
            (80_000_000, 3840),
            (13_500_000, 648),
            (10416, 0),
            (10417, 1),
            (31250, 2),
            (93750, 4),
        ] {
            assert_eq!(samples(n), Ok(want));
            assert_eq!(samples(-n), Ok(-want));
        }
        assert!(samples(i128::MAX).is_err());
        assert_eq!(signed(&[0xff]), Ok(-1));
    }
    #[test]
    fn malformed_rejected() {
        assert!(MatroskaOpusTimeline::scan(&[], 1, &job()).is_err());
    }

    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let raw = id.to_be_bytes();
        let mut bytes = raw[raw.iter().position(|b| *b != 0).unwrap()..].to_vec();
        let len = u16::try_from(body.len()).unwrap();
        bytes.extend((0x4000 | len).to_be_bytes());
        bytes.extend(body);
        bytes
    }
    fn track(number: u8, private: bool, delay: u32) -> Vec<u8> {
        let mut data = [
            el(0xd7, &[number]),
            el(0x73c5, &[number + 42]),
            el(0x83, &[2]),
            el(0x86, b"A_OPUS"),
            el(0x56aa, &delay.to_be_bytes()),
            el(0x56bb, &80_000_000u32.to_be_bytes()),
        ]
        .concat();
        if private {
            let mut h = b"OpusHead\x01\x01".to_vec();
            h.extend(312u16.to_le_bytes());
            h.extend(48000u32.to_le_bytes());
            h.extend([0; 3]);
            data.extend(el(0x63a2, &h));
        }
        el(0xae, &data)
    }
    fn block(n: u8, tick: i16, flags: u8, pad: Option<i64>) -> Vec<u8> {
        let [hi, lo] = tick.to_be_bytes();
        let data = [0x80 | n, hi, lo, flags, 0xf8, 0xff, n];
        if let Some(ns) = pad {
            return el(
                0xa0,
                &[el(0xa1, &data), el(0x75a2, &ns.to_be_bytes())].concat(),
            );
        }
        el(0xa3, &data)
    }
    fn snapshot(kind: &[u8], tracks: &[u8], blocks: &[u8]) -> Vec<u8> {
        let mut cluster = el(0xe7, &[0]);
        cluster.extend(blocks);
        let segment = [
            el(0x1549_a966, &[]),
            el(0x1654_ae6b, tracks),
            el(0x1f43_b675, &cluster),
        ]
        .concat();
        [
            el(0x1a45_dfa3, &el(0x4282, kind)),
            el(0x1853_8067, &segment),
        ]
        .concat()
    }
    fn pair(padding: Option<i64>, flags: u8) -> Vec<u8> {
        let tracks = [track(1, true, 6_500_000), track(2, true, 6_500_000)].concat();
        let blocks = [
            block(1, 0, 0, None),
            block(2, 0, 0, None),
            block(2, 21, 0, None),
            block(1, 21, flags, padding),
        ]
        .concat();
        snapshot(b"webm", &tracks, &blocks)
    }

    #[test]
    fn track_selection_and_pts_do_not_change_pcm_cursor() {
        use ruviform_media_core::StreamId;
        use ruviform_media_io::PacketFlags;
        let data = pair(Some(13_500_000), 0);
        for n in [1, 2, 1, 2] {
            let mut t = MatroskaOpusTimeline::scan(&data, n, &job()).unwrap();
            let want = if n == 1 { 960 } else { 1608 };
            assert_eq!(
                (t.frames, t.decoded_raw, t.seek_pre_roll_samples),
                (want, 1920, 3840)
            );
            assert_eq!(
                (t.doc_type, t.track_uid, t.head.pre_skip),
                ("webm", u64::from(n + 42), 312)
            );
            let packet = Packet {
                index: 0,
                stream: StreamId(n),
                data: t.blocks[0].payload.to_vec(),
                pts: Some(TickTimestamp::carried(-6)),
                dts: None,
                duration: None,
                trim_start: 312,
                trim_end: 0,
                flags: PacketFlags::NONE,
            };
            t.observe_packet(&packet).unwrap();
            assert_eq!(t.blocks[0].input_pts, packet.pts);
            assert_eq!((t.blocks[0].raw_tick, t.blocks[0].clock_sample), (0, -312));
            assert_eq!(
                (
                    t.blocks[1].clock_sample,
                    t.blocks[1].window.presentation_start
                ),
                (696, 648)
            );
            let mut wrong = packet;
            wrong.stream = StreamId(3 - n);
            assert!(t.observe_packet(&wrong).is_err());
            wrong.stream = StreamId(n);
            wrong.data[1] ^= 1;
            assert!(t.observe_packet(&wrong).is_err());
            assert_eq!(t.frames, want);
        }
    }

    #[test]
    fn discard_is_signed_and_once_only() {
        for (padding, start, end) in [
            (None, 960, 1920),
            (Some(13_500_000), 960, 1272),
            (Some(-13_500_000), 1608, 1920),
        ] {
            let data = pair(padding, 0);
            let t = MatroskaOpusTimeline::scan(&data, 1, &job()).unwrap();
            let w = t.blocks[1].window;
            assert_eq!(w.keep, SampleSpan { start, end });
            for input in [w.raw, w.keep] {
                let s = w.project(Some(input), 707).unwrap().unwrap();
                assert_eq!((s.frames, s.presentation_start), (end - start - 59, 707));
            }
        }
        for ns in [20_020_833, -20_020_833] {
            assert!(matches!(
                MatroskaOpusTimeline::scan(&pair(Some(ns), 0), 1, &job()),
                Err(Error::Invalid(_))
            ));
        }
    }
    #[test]
    fn preroll_primes_without_shortening_output() {
        let mut blocks = Vec::new();
        for i in 0..51 {
            blocks.extend(block(1, i * 20, 0, (i == 50).then_some(13_500_000)));
        }
        let bytes = snapshot(b"matroska", &track(1, true, 6_500_000), &blocks);
        let t = MatroskaOpusTimeline::scan(&bytes, 1, &job()).unwrap();
        assert_eq!(t.frames, 48000);
        for start in [0, 312, 3840, 12000, 47312, 48000] {
            let index = t.seek_packet(start).unwrap();
            if start >= 3840 {
                assert!(t.blocks[index].window.presentation_start <= start - 3840);
            }
            let mut position = start;
            for b in &t.blocks[index..] {
                if let Some(s) = b.window.project(Some(b.window.raw), start).unwrap() {
                    assert_eq!(s.presentation_start, position);
                    position += s.frames;
                }
            }
            assert_eq!(position, t.frames);
        }
        assert!(t.seek_packet(48001).is_err());
    }
    #[test]
    fn structural_failures_never_turn_into_end_of_stream() {
        let bytes = pair(None, 0);
        for n in 0..bytes.len() {
            assert!(MatroskaOpusTimeline::scan(&bytes[..n], 1, &job()).is_err());
        }
        let tracks = track(1, true, 6_500_000);
        let block1 = block(1, 0, 0, None);
        let mut oversized = el(0x1a45_dfa3, &el(0x4282, b"webm"));
        oversized.extend([0x18, 0x53, 0x80, 0x67, 1, 255, 255, 255, 255, 255, 255, 254]);
        for bad in [
            oversized,
            pair(None, 6),
            snapshot(b"not_webm", &tracks, &block1),
            snapshot(b"webm", &track(1, false, 6_500_000), &block1),
            snapshot(b"webm", &track(1, true, 6_000_000), &block1),
            snapshot(b"webm", &tracks, &block(2, 0, 0, None)),
            snapshot(
                b"webm",
                &tracks,
                &[block1.clone(), block(1, 42, 0, None)].concat(),
            ),
            snapshot(b"webm", &tracks.repeat(2), &block1),
        ] {
            assert!(MatroskaOpusTimeline::scan(&bad, 1, &job()).is_err());
        }
        let mut j = job();
        j.limits.max_packets = 3;
        assert!(matches!(
            MatroskaOpusTimeline::scan(&bytes, 1, &j),
            Err(Error::Limit(_))
        ));
        j.generation += 1;
        assert!(matches!(
            MatroskaOpusTimeline::scan(&bytes, 1, &j),
            Err(Error::Stale)
        ));
        let stop = AtomicBool::new(true);
        let j = TimelineJob {
            cancel: &stop,
            ..job()
        };
        assert!(matches!(
            MatroskaOpusTimeline::scan(&bytes, 1, &j),
            Err(Error::Cancelled)
        ));
    }
}
