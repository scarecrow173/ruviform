//! A demuxer that lands at zero. The backend PCM decoder is real; the
#![allow(clippy::float_cmp)] // Exact small integer counts after power-of-two rescaling.
//! test adapter splits one WAV packet and releases the last on drain.
use ruviform_io_symphonia::SymphoniaDemuxer;
use ruviform_media_core::{Fact, MediaTime, StreamId, TickTimestamp};
use ruviform_media_io::{
    BackendInfo, ContainerInfo, DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Packet,
    Result, StreamInfo,
};
use ruviform_media_reader::{Prefetch, PrefetchConfig, SourceFrame, SourceReader};
use ruviform_rt::RtContext;
use std::io::Cursor;

const NO_PTS: u8 = 0x80;
struct Chunks {
    inner: SymphoniaDemuxer,
    prototype: Packet,
    order: Vec<u8>,
    next: usize,
}
fn fixture(order: &[u8]) -> Box<Chunks> {
    let mut bytes=b"RIFF\x44\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data\x20\0\0\0".to_vec();
    for x in 0i16..16 {
        bytes.extend_from_slice(&x.to_le_bytes());
    }
    let mut inner = ruviform_io_symphonia::open_demuxer(Cursor::new(bytes)).unwrap();
    let prototype = inner.read_packet().unwrap().unwrap();
    Box::new(Chunks {
        inner,
        prototype,
        order: order.to_vec(),
        next: 0,
    })
}
struct LastOnDrain {
    inner: Box<dyn Decoder>,
    last: Option<Packet>,
}
impl Decoder for LastOnDrain {
    fn send_packet(&mut self, p: Packet) -> Result<()> {
        if p.pts == Some(TickTimestamp::carried(12)) {
            self.last = Some(p);
            Ok(())
        } else {
            self.inner.send_packet(p)
        }
    }
    fn drain(&mut self) -> Result<()> {
        if let Some(p) = self.last.take() {
            self.inner.send_packet(p)?;
        }
        self.inner.drain()
    }
    fn receive_frame(&mut self) -> Result<Option<Frame>> {
        self.inner.receive_frame()
    }
    fn flush(&mut self) -> Result<()> {
        self.last = None;
        self.inner.flush()
    }
}
impl Demuxer for Chunks {
    fn backend_info(&self) -> BackendInfo {
        self.inner.backend_info()
    }
    fn streams(&self) -> &[StreamInfo] {
        self.inner.streams()
    }
    fn container(&self) -> &ContainerInfo {
        self.inner.container()
    }
    fn seek(&mut self, _: MediaTime) -> Result<()> {
        self.next = 0;
        Ok(())
    }
    fn seekable(&self) -> Fact<()> {
        Fact::known(())
    }
    fn read_packet(&mut self) -> Result<Option<Packet>> {
        let Some(&offset) = self.order.get(self.next) else {
            return Ok(None);
        };
        self.next += 1;
        if offset == 255 {
            return Err(Error::from_kind(ErrorKind::UnexpectedEos));
        }
        let mut p = self.prototype.clone();
        if offset == 254 {
            p.stream = StreamId(999);
            return Ok(Some(p));
        }
        let stamped = offset & NO_PTS == 0;
        let offset = offset & !NO_PTS;
        let start = usize::from(offset) * 2;
        p.data = p.data[start..start + 8].to_vec();
        p.pts = stamped.then(|| TickTimestamp::carried(i64::from(offset)));
        p.duration = Some(4);
        Ok(Some(p))
    }
    fn make_decoder(&self, id: StreamId, mode: DecodeMode) -> Result<Box<dyn Decoder>> {
        Ok(Box::new(LastOnDrain {
            inner: Demuxer::make_decoder(&self.inner, id, mode)?,
            last: None,
        }))
    }
}
fn open(order: &[u8], mode: DecodeMode) -> SourceReader<'static> {
    let src = fixture(order);
    let id = src.prototype.stream;
    SourceReader::open(src, id, mode).unwrap()
}
#[test]
fn canonical_skips_whole_blocks_and_partial_prefix() {
    for t in [10u8, 0, 3, 4, 8, 12, 16] {
        let mut reader = open(&[0, 254, 4, 8, 12], DecodeMode::Canonical);
        let receipt = reader.seek_source_frame(SourceFrame(t.into())).unwrap();
        assert_eq!(reader.position().0, u64::from(t));
        let mut out = [0.; 4];
        let first = reader.read_planar(&mut [&mut out[..1]], 1).unwrap();
        let rest = reader.read_planar(&mut [&mut out[1..]], 3).unwrap();
        if t == 16 {
            assert!(reader.finished() && first.eof);
            assert_eq!(receipt.landed, SourceFrame(16));
        } else {
            assert_eq!(
                out.map(|v| v * 32768.),
                [t, t + 1, t + 2, t + 3].map(f32::from)
            );
            assert_eq!(receipt.landed, SourceFrame(0));
            assert_eq!(first.frames + rest.frames, 4);
        }
    }
}
#[test]
fn gaps_and_invalid_blocks_are_not_joined() {
    let mut reader = open(&[0, 4, 12], DecodeMode::Canonical);
    assert_eq!(
        reader.seek_source_frame(SourceFrame(10)).unwrap().landed,
        SourceFrame(12)
    );
    assert_eq!(reader.position().0, 12);
    for (order, expected) in [
        ([0, 4, 255], ErrorKind::UnexpectedEos),
        ([0, 4, 4], ErrorKind::InvalidData),
        ([4, 0, 8], ErrorKind::InvalidData),
    ] {
        let mut reader = open(&order, DecodeMode::Canonical);
        assert_eq!(
            reader
                .seek_source_frame(SourceFrame(10))
                .unwrap_err()
                .kind(),
            expected
        );
    }
}
#[test]
fn native_retains_whole_first_packet() {
    let mut reader = open(&[0, 4, 8, 12], DecodeMode::Native);
    assert_eq!(
        reader.seek_source_frame(SourceFrame(10)).unwrap().landed,
        SourceFrame(0)
    );
    let Some(Frame::NativeAudio(frame)) = reader.next_frame().unwrap() else {
        unreachable!()
    };
    assert_eq!(frame.pts(), TickTimestamp::carried(0));
    assert_eq!(frame.samples(), &[0., 1., 2., 3.]);
}
#[test]
fn both_generation_changes_publish_actual_first_frame() {
    for reopen in [true, false] {
        let reader = open(&[0, 4, 8, 12], DecodeMode::Canonical);
        let cfg = PrefetchConfig {
            block_frames: 4,
            block_count: 4,
            channels: 1,
            sample_rate: 48000,
        };
        let (mut handle, mut producer, mut consumer) = Prefetch::manual(reader, cfg).unwrap();
        producer.pump().unwrap();
        if reopen {
            handle
                .reopen_at(
                    Box::new(Cursor::new(Vec::<u8>::new())),
                    Box::new(|_| Ok(fixture(&[0, 4, 8, 12]))),
                    SourceFrame(10),
                )
                .unwrap();
        } else {
            handle.seek(SourceFrame(10)).unwrap();
        }
        for _ in 0..5 {
            producer.pump().unwrap();
        }
        let ctx = RtContext::mint();
        assert_eq!(consumer.discard_pending(&ctx).boundary, Some(10));
        let mut out = [0.; 4];
        assert_eq!(
            consumer
                .fill(&mut [&mut out], SourceFrame(10), &ctx)
                .written,
            4
        );
        assert_eq!(out.map(|v| v * 32768.), [10., 11., 12., 13.]);
    }
}
#[test]
fn accepted_seek_followed_by_decode_error_ends_generation() {
    let reader = open(&[0, 4, 255], DecodeMode::Canonical);
    let cfg = PrefetchConfig {
        block_frames: 4,
        block_count: 4,
        channels: 1,
        sample_rate: 48000,
    };
    let (mut handle, mut producer, mut consumer) = Prefetch::manual(reader, cfg).unwrap();
    handle.seek(SourceFrame(10)).unwrap();
    for _ in 0..5 {
        producer.pump().unwrap();
    }
    let ctx = RtContext::mint();
    assert_eq!(consumer.discard_pending(&ctx).boundary, Some(10));
    let mut out = [0.; 4];
    let report = consumer.fill(&mut [&mut out], SourceFrame(10), &ctx);
    assert_eq!(report.faults.truncated, 1);
    assert!(report.eof);
}

#[test]
fn canonical_frame_after_seek_or_planar_pull_never_replays_pcm() {
    for prefix in [0, 1] {
        let mut reader = open(&[0, 4, 8, 12], DecodeMode::Canonical);
        assert_eq!(
            reader.seek_source_frame(SourceFrame(10)).unwrap().landed,
            SourceFrame(0)
        );
        let mut out = [0.; 1];
        reader.read_planar(&mut [&mut out], prefix).unwrap();
        if prefix != 0 {
            assert_eq!(out[0] * 32768., 10.);
        }
        let Some(Frame::Audio(frame)) = reader.next_frame().unwrap() else {
            unreachable!()
        };
        assert_eq!(
            frame
                .buffer()
                .data()
                .iter()
                .map(|x| x * 32768.)
                .collect::<Vec<_>>(),
            [10., 11.][prefix..]
        );
        let base = ruviform_media_core::TimeBase::sample_rate(48_000).unwrap();
        let start = 10 + i64::try_from(prefix).unwrap();
        assert_eq!(
            frame.pts(),
            ruviform_media_core::MediaTimestamp::derived(MediaTime::new(start, base))
        );
        assert_eq!(
            frame.duration(),
            Some(ruviform_media_core::MediaDuration::new(12 - start, base))
        );
        assert_eq!(reader.position(), SourceFrame(12));
        let mut tail = [0.; 5];
        let end = reader.read_planar(&mut [&mut tail], 5).unwrap();
        assert_eq!(tail.map(|x| x * 32768.), [12., 13., 14., 15., 0.]);
        assert!(end.eof && end.frames == 4);
    }
}

#[test]
fn missing_initial_pts_after_flush_uses_the_request_not_the_decoder_zero() {
    use ruviform_media_core::TimestampProvenance::Estimated;
    let mut reader = open(&[NO_PTS + 8, NO_PTS + 12], DecodeMode::Canonical);
    let receipt = reader.seek_source_frame(SourceFrame(8)).unwrap();
    assert_eq!(receipt.landed, SourceFrame(8));
    assert_eq!(receipt.landing_provenance, Estimated);
    assert_eq!(reader.position_provenance(), Estimated);
    let Some(Frame::Audio(audio)) = reader.next_frame().unwrap() else {
        unreachable!()
    };
    assert_eq!(audio.pts().time.value(), 8);
    assert_eq!(audio.pts().provenance, Estimated);
    assert_eq!(reader.position(), SourceFrame(12));
    let mut last = [0.; 4];
    assert_eq!(reader.read_planar(&mut [&mut last], 4).unwrap().frames, 4);
    assert_eq!(last.map(|x| x * 32768.), [12., 13., 14., 15.]);
    assert_eq!(reader.position(), SourceFrame(16));
    assert_eq!(reader.position_provenance(), Estimated);

    let mut reader = open(&[0, 4, NO_PTS + 8], DecodeMode::Canonical);
    assert_eq!(
        reader.seek_source_frame(SourceFrame(10)).unwrap().landed,
        SourceFrame(0)
    );
    let Some(Frame::Audio(audio)) = reader.next_frame().unwrap() else {
        unreachable!()
    };
    assert_eq!(audio.pts().time.value(), 10);
    assert_eq!(audio.pts().provenance, Estimated);
}

#[test]
fn exact_planar_distinguishes_preroll_short_decode_fault_and_missed_seek() {
    for (order, start, result) in [
        (&[0, 4, 8, 12][..], 10, None),
        (&[0, 4, 12], 10, Some(ErrorKind::InvalidData)),
        (&[0, 4], 6, Some(ErrorKind::UnexpectedEos)),
        (&[0, 4, 255], 6, Some(ErrorKind::UnexpectedEos)),
    ] {
        let reader = open(order, DecodeMode::Canonical);
        let format = reader.metadata().canonical;
        let cfg = PrefetchConfig {
            block_frames: 2,
            block_count: 1,
            channels: 1,
            sample_rate: 48000,
        };
        let (mut h, mut p, mut c) = Prefetch::manual(reader, cfg).unwrap();
        let range = ruviform_media_reader::RequestedRange {
            start: SourceFrame(start),
            frames: 4,
        };
        let pcm = Prefetch::prepare_exact_planar(&mut h, &mut p, &mut c, format, range, 16);
        if let Some(kind) = result {
            assert_eq!(pcm.unwrap_err().kind(), kind, "{order:?}");
        } else {
            assert_eq!(pcm.unwrap()[0], [10., 11., 12., 13.].map(|x| x / 32768.));
        }
    }
}
