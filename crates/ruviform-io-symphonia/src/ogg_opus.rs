//! Single-link 48 kHz granule accounting per RFC 7845 §4. Non-RT.
//! Only zero-based audio is supported. No PCM or decoder state is retained.
use crate::{OpusHead, packet_frames_48k, parse_opus_head};
use ruviform_media_io::opus_timeline::{
    PacketWindow, SampleSpan, TimelineError as Error, TimelineJob,
};

type Result<T> = std::result::Result<T, Error>;

/// Container facts, not proof that a decoder applied any trim.
#[derive(Debug)]
pub struct OggOpusTimeline {
    pub serial: u32,
    pub generation: u64,
    pub head: OpusHead,
    pub decoded_raw: u64,
    pub keep: SampleSpan,
    pub packets: Vec<PacketWindow>,
}

fn crc(bytes: &[u8]) -> u32 {
    let mut value = 0u32;
    for (index, &b) in bytes.iter().enumerate() {
        if !(22..26).contains(&index) {
            value ^= u32::from(b) << 24;
        }
        for _ in 0..8 {
            value = (value << 1)
                ^ if value & (1 << 31) != 0 {
                    0x04c1_1db7
                } else {
                    0
                };
        }
    }
    value
}

fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    input
        .split_off(..n)
        .ok_or(Error::Invalid("truncated Ogg data"))
}
fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("four-byte field"))
}

struct Page<'a> {
    flags: u8,
    granule: i64,
    serial: u32,
    sequence: u32,
    lacing: &'a [u8],
    body: &'a [u8],
}
impl<'a> Page<'a> {
    fn parse(input: &mut &'a [u8]) -> Result<Self> {
        let start = *input;
        let h = take(input, 27)?;
        if &h[..4] != b"OggS" || h[4] != 0 || h[5] & !7 != 0 {
            return Err(Error::Invalid("Ogg header"));
        }
        let lacing = take(input, usize::from(h[26]))?;
        let body = take(input, lacing.iter().map(|&n| usize::from(n)).sum())?;
        if crc(&start[..start.len() - input.len()]) != word(&h[22..26]) {
            return Err(Error::Invalid("Ogg CRC"));
        }
        Ok(Self {
            flags: h[5],
            granule: i64::from_le_bytes(h[6..14].try_into().expect("granule")),
            serial: word(&h[14..18]),
            sequence: word(&h[18..22]),
            lacing,
            body,
        })
    }
}

fn tags(packet: &[u8]) -> Result<()> {
    let mut rest = packet
        .strip_prefix(b"OpusTags")
        .ok_or(Error::Invalid("missing OpusTags"))?;
    let vendor = word(take(&mut rest, 4)?) as usize;
    take(&mut rest, vendor)?;
    let count = word(take(&mut rest, 4)?);
    for _ in 0..count {
        let len = word(take(&mut rest, 4)?) as usize;
        take(&mut rest, len)?;
    }
    // RFC 7845 permits trailing binary metadata or padding.
    Ok(())
}

#[derive(Default)]
struct Scan {
    partial: Vec<u8>,
    tagged: bool,
    raw: u64,
    windows: Vec<PacketWindow>,
    last: Option<u64>,
}

impl Scan {
    fn page(&mut self, job: &TimelineJob<'_>, page: &Page<'_>, skip: u64) -> Result<()> {
        if page.flags & 2 != 0
            || page.lacing.is_empty()
            || ((page.flags & 1 != 0) == self.partial.is_empty())
        {
            return Err(Error::Invalid("Ogg continuation or BOS"));
        }
        let was_header = !self.tagged;
        let mut data = page.body;
        let before = self.raw;
        for (index, &segment) in page.lacing.iter().enumerate() {
            job.check()?;
            let limit = if self.tagged {
                job.limits.max_packet_bytes
            } else {
                job.limits.max_header_bytes
            };
            let len = usize::from(segment);
            if self
                .partial
                .len()
                .checked_add(len)
                .is_none_or(|n| n > limit)
            {
                return Err(Error::Limit("packet or header bytes"));
            }
            self.partial.extend_from_slice(take(&mut data, len)?);
            if segment == 255 {
                continue;
            }
            if self.tagged {
                if self.windows.len() >= job.limits.max_packets {
                    return Err(Error::Limit("packets"));
                }
                let count = u64::from(
                    packet_frames_48k(&self.partial).map_err(|_| Error::Invalid("Opus packet"))?,
                );
                let start = self.raw;
                self.raw = start
                    .checked_add(count)
                    .ok_or(Error::Invalid("decoded count overflow"))?;
                if self.raw - before > job.limits.max_pending_samples {
                    return Err(Error::Limit("pending samples"));
                }
                let raw = SampleSpan {
                    start,
                    end: self.raw,
                };
                self.windows.push(PacketWindow {
                    raw,
                    keep: SampleSpan {
                        start: start.max(skip).min(self.raw),
                        end: self.raw,
                    },
                    presentation_start: start.saturating_sub(skip),
                });
            } else {
                if index + 1 != page.lacing.len() {
                    return Err(Error::Invalid("tags must end their page"));
                }
                tags(&self.partial)?;
                self.tagged = true;
            }
            self.partial.clear();
        }
        if page.flags & 4 != 0 && (!self.partial.is_empty() || self.raw == before) {
            return Err(Error::Invalid("incomplete EOS"));
        }
        if self.raw == before {
            let expected = if was_header && self.tagged { 0 } else { -1 };
            if page.granule != expected {
                return Err(Error::Invalid("page without audio"));
            }
        } else {
            let end = u64::try_from(page.granule).map_err(|_| Error::Invalid("missing granule"))?;
            if self.last.is_none() && end > self.raw {
                return Err(Error::Unsupported("nonzero initial granule"));
            }
            if end < self.last.unwrap_or(0)
                || end > self.raw
                || (page.flags & 4 == 0 && end != self.raw)
            {
                return Err(Error::Invalid("granule sequence"));
            }
            self.last = Some(end);
        }
        Ok(())
    }
}

impl OggOpusTimeline {
    /// Scan a complete bounded snapshot. One partial packet and packet metadata
    /// are retained; the pending-sample budget is charged per page.
    pub fn scan(mut bytes: &[u8], job: &TimelineJob<'_>) -> Result<Self> {
        job.admit(bytes.len())?;
        let header = Page::parse(&mut bytes)?;
        if header.flags != 2
            || header.sequence != 0
            || header.granule != 0
            || header.lacing.len() != 1
            || header.lacing[0] == 255
        {
            return Err(Error::Invalid("invalid OpusHead page"));
        }
        if header.body.len() > job.limits.max_header_bytes {
            return Err(Error::Limit("header bytes"));
        }
        if header.body.get(18).is_some_and(|&family| family != 0) {
            return Err(Error::Unsupported("Opus mapping family"));
        }
        let head = parse_opus_head(header.body).map_err(|_| Error::Invalid("OpusHead"))?;
        let start = u64::from(head.pre_skip);
        let mut state = Scan::default();
        let mut sequence = 1u32;
        loop {
            job.check()?;
            let page = Page::parse(&mut bytes)?;
            if page.serial != header.serial {
                return Err(Error::Unsupported("multiple logical streams"));
            }
            if page.sequence != sequence {
                return Err(Error::Invalid("Ogg page sequence"));
            }
            sequence = sequence.wrapping_add(1);
            state.page(job, &page, start)?;
            if page.flags & 4 != 0 {
                break;
            }
        }
        if !bytes.is_empty() {
            return Err(Error::Unsupported("chained or trailing data"));
        }
        let end = state.last.ok_or(Error::Invalid("missing audio"))?;
        if end < start {
            return Err(Error::Invalid("pre-skip exceeds EOS"));
        }
        for window in state.windows.iter_mut().rev() {
            if window.raw.end <= end {
                break;
            }
            window.keep.end = window.raw.start.max(end);
            window.keep.start = window.keep.start.min(window.keep.end);
            window.presentation_start = window.presentation_start.min(end - start);
        }
        job.check()?;
        Ok(Self {
            serial: header.serial,
            generation: job.generation,
            head,
            decoded_raw: state.raw,
            keep: SampleSpan { start, end },
            packets: state.windows,
        })
    }

    /// First packet to decode for at least 80ms of pre-roll. Pass the original
    /// requested presentation sample to `PacketWindow::project`, not a rebased PTS.
    pub fn seek_packet(&self, requested: u64) -> Result<usize> {
        if requested > self.keep.frames()? {
            return Err(Error::Invalid("seek past end"));
        }
        if requested < 3840 {
            return Ok(0);
        }
        let target = self.keep.start + (requested - 3840);
        Ok(self.packets.partition_point(|p| p.raw.end <= target))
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
                max_header_bytes: 1024,
                max_packet_bytes: 512,
                max_packets: 51,
                max_pending_samples: 48000,
            },
        }
    }

    fn page(seq: u32, flags: u8, end: i64, lacing: &[u8], body: &[u8]) -> Vec<u8> {
        let mut p = b"OggS\0".to_vec();
        p.push(flags);
        p.extend(end.to_le_bytes());
        p.extend(42u32.to_le_bytes());
        p.extend(seq.to_le_bytes());
        p.extend([0; 4]);
        p.push(u8::try_from(lacing.len()).unwrap());
        p.extend(lacing);
        p.extend(body);
        let checksum = crc(&p);
        p[22..26].copy_from_slice(&checksum.to_le_bytes());
        p
    }

    fn headers(skip: u16) -> Vec<u8> {
        let mut h = b"OpusHead\x01\x01".to_vec();
        h.extend(skip.to_le_bytes());
        h.extend(48000u32.to_le_bytes());
        h.extend([0; 3]);
        let mut out = page(0, 2, 0, &[19], &h);
        out.extend(page(1, 0, 0, &[16], b"OpusTags\0\0\0\0\0\0\0\0"));
        out
    }
    fn audio(seq: u32, flags: u8, end: i64, n: usize) -> Vec<u8> {
        page(seq, flags, end, &vec![3; n], &[0xf8, 0xff, 0xfe].repeat(n))
    }

    fn fixture() -> Vec<u8> {
        [headers(312), audio(2, 0, 48000, 50), audio(3, 4, 48312, 1)].concat()
    }

    #[test]
    fn ordinary_demux_does_not_enable_an_opus_codec() {
        use ruviform_media_io::{DecodeMode, Demuxer, ErrorKind};
        let d = crate::open_demuxer(std::io::Cursor::new(fixture())).unwrap();
        for mode in [DecodeMode::Canonical, DecodeMode::Native] {
            assert_eq!(
                Demuxer::make_decoder(&d, d.streams()[0].stream.id, mode)
                    .err()
                    .unwrap()
                    .kind(),
                ErrorKind::Unsupported
            );
        }
    }

    #[cfg(feature = "opus-decode")]
    #[test]
    fn explicit_factory_delivers_raw_frames_for_exactly_one_window_projection() {
        use ruviform_media_core::StreamId;
        use ruviform_media_io::{DecodeMode, Demuxer, ErrorKind, Frame};
        let make = || crate::open_demuxer(std::io::Cursor::new(fixture())).unwrap();
        let source = make();
        let timeline = OggOpusTimeline::scan(&fixture(), &job()).unwrap();
        let id = source.streams()[0].stream.id;
        assert_eq!(
            crate::UntrimmedOpusDemuxer::new(make(), StreamId(0))
                .err()
                .unwrap()
                .kind(),
            ErrorKind::InvalidValue
        );
        let mut d = crate::UntrimmedOpusDemuxer::new(source, id).unwrap();
        assert!(d.make_decoder(id, DecodeMode::Native).is_err());
        assert!(d.make_decoder(StreamId(0), DecodeMode::Canonical).is_err());
        let mut decoder = d.make_decoder(id, DecodeMode::Canonical).unwrap();
        let mut raw = 0;
        let mut kept = 0;
        for window in timeline.packets {
            let p = d.read_packet().unwrap().unwrap();
            decoder.send_packet(p).unwrap();
            let Some(Frame::Audio(f)) = decoder.receive_frame().unwrap() else {
                panic!("missing canonical frame")
            };
            assert_eq!(raw, window.raw.start);
            let actual = u64::try_from(f.buffer().frames()).unwrap();
            assert_eq!(actual, window.raw.frames().unwrap());
            raw += actual;
            let selection = window.project(Some(window.raw), 0).unwrap().unwrap();
            assert_eq!(selection.presentation_start, kept);
            kept += selection.frames;
        }
        assert!(d.read_packet().unwrap().is_none());
        decoder.drain().unwrap();
        assert!(decoder.receive_frame().unwrap().is_none());
        assert_eq!((raw, kept), (48960, 48000));
    }

    #[cfg(feature = "opus-decode")]
    #[test]
    fn a_second_link_cannot_extend_the_bound_decoder() {
        use ruviform_media_io::{Demuxer, ErrorKind};
        let mut next = fixture();
        let mut pages = &mut next[..];
        while !pages.is_empty() {
            let header = 27 + usize::from(pages[26]);
            let body = pages[27..header]
                .iter()
                .map(|&n| usize::from(n))
                .sum::<usize>();
            let (p, tail) = pages.split_at_mut(header + body);
            p[14..18].copy_from_slice(&43u32.to_le_bytes());
            let checksum = crc(p);
            p[22..26].copy_from_slice(&checksum.to_le_bytes());
            pages = tail;
        }
        let source = crate::open_demuxer(std::io::Cursor::new([fixture(), next].concat())).unwrap();
        let id = source.streams()[0].stream.id;
        let mut d = crate::UntrimmedOpusDemuxer::new(source, id).unwrap();
        for _ in 0..51 {
            assert_eq!(d.read_packet().unwrap().unwrap().stream, id);
        }
        for _ in 0..2 {
            assert_eq!(d.read_packet().unwrap_err().kind(), ErrorKind::InvalidData);
        }
    }

    #[test]
    fn decoded_and_trimmed_agree_through_seek() {
        let t = OggOpusTimeline::scan(&fixture(), &job()).unwrap();
        assert_eq!(
            t.keep,
            SampleSpan {
                start: 312,
                end: 48312
            }
        );
        assert_eq!(
            (t.generation, t.serial, t.decoded_raw, t.packets.len()),
            (7, 42, 48960, 51)
        );
        assert_eq!(t.packets[0].keep.frames(), Ok(648));
        assert_eq!(t.packets[50].keep.frames(), Ok(312));
        for requested in [0, 1, 648, 3839, 3840, 40000, 47999, 48000] {
            let index = t.seek_packet(requested).unwrap();
            assert_eq!(
                index,
                if requested < 3840 {
                    0
                } else {
                    usize::try_from((requested + 312 - 3840) / 960).unwrap()
                }
            );
            for trim in 0..3 {
                let mut next = requested;
                for &p in &t.packets[index..] {
                    let actual = match trim {
                        0 => p.raw,
                        1 => SampleSpan {
                            start: p.raw.start,
                            end: p.keep.end,
                        },
                        _ => p.keep,
                    };
                    if let Some(slice) = p.project(Some(actual), requested).unwrap() {
                        assert_eq!(slice.presentation_start, next);
                        next += slice.frames;
                    }
                }
                assert_eq!(next, 48000);
            }
        }
        assert!(t.seek_packet(48001).is_err());
    }

    #[test]
    fn skip_and_final_trim_can_cross_packets() {
        let t =
            OggOpusTimeline::scan(&[headers(1200), audio(2, 4, 1700, 4)].concat(), &job()).unwrap();
        let lengths: Vec<_> = t.packets.iter().map(|p| p.keep.frames().unwrap()).collect();
        assert_eq!(lengths, [0, 500, 0, 0]);
        assert_eq!(t.packets[1].presentation_start, 0);
        let tail =
            OggOpusTimeline::scan(&[headers(0), audio(2, 4, 959, 1)].concat(), &job()).unwrap();
        assert_eq!(tail.keep.frames(), Ok(959));
    }

    #[test]
    fn continued_packet_requires_unknown_granule_then_continuation() {
        let mut data = [0; 255];
        data[0] = 0xf8;
        let bytes = |end, flags| {
            [
                headers(0),
                page(2, 0, end, &[255], &data),
                page(3, flags, 960, &[1], &[4]),
            ]
            .concat()
        };
        assert_eq!(
            OggOpusTimeline::scan(&bytes(-1, 5), &job())
                .unwrap()
                .decoded_raw,
            960
        );
        for v in [
            bytes(0, 5),
            bytes(-1, 4),
            [headers(0), page(2, 4, -1, &[255], &data)].concat(),
        ] {
            assert!(matches!(
                OggOpusTimeline::scan(&v, &job()),
                Err(Error::Invalid(_))
            ));
        }
    }

    #[test]
    fn stream_evidence_fails_closed() {
        let base = fixture();
        for end in 0..base.len() {
            assert!(OggOpusTimeline::scan(&base[..end], &job()).is_err());
        }
        let mut damaged = fixture();
        *damaged.last_mut().unwrap() ^= 1;
        for v in [
            damaged,
            [headers(0), audio(2, 0, 960, 1), audio(3, 4, 959, 1)].concat(),
            [headers(0), audio(3, 4, 900, 1)].concat(),
            [headers(901), audio(2, 4, 900, 1)].concat(),
            [headers(0), audio(2, 0, 959, 1), audio(3, 4, 1920, 1)].concat(),
        ] {
            assert!(matches!(
                OggOpusTimeline::scan(&v, &job()),
                Err(Error::Invalid(_))
            ));
        }
        let mut other = audio(2, 4, 960, 1);
        other[14] ^= 1;
        let checksum = crc(&other);
        other[22..26].copy_from_slice(&checksum.to_le_bytes());
        for v in [
            [base, fixture()].concat(),
            [headers(0), audio(2, 4, 961, 1)].concat(),
            [headers(0), other].concat(),
        ] {
            assert!(matches!(
                OggOpusTimeline::scan(&v, &job()),
                Err(Error::Unsupported(_))
            ));
        }
    }

    #[test]
    fn all_limits_cancel_and_generation() {
        let data = fixture();
        for i in 0..5 {
            let mut j = job();
            match i {
                0 => j.limits.max_bytes = data.len() - 1,
                1 => j.limits.max_header_bytes = 18,
                2 => j.limits.max_packet_bytes = 2,
                3 => j.limits.max_packets = 50,
                _ => j.limits.max_pending_samples = 47999,
            }
            assert!(matches!(
                OggOpusTimeline::scan(&data, &j),
                Err(Error::Limit(_))
            ));
        }
        let cancelled = AtomicBool::new(true);
        let j = TimelineJob {
            cancel: &cancelled,
            ..job()
        };
        assert!(matches!(
            OggOpusTimeline::scan(&data, &j),
            Err(Error::Cancelled)
        ));
        let j = TimelineJob {
            generation: 6,
            ..job()
        };
        assert!(matches!(
            OggOpusTimeline::scan(&data, &j),
            Err(Error::Stale)
        ));
    }
}
