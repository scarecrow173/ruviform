//! A two-stream AVI. Every audio packet is retained; video is actually decoded.
use ruviform_io_avi::{AviDemuxer, open_demuxer, open_video_indexed};
use ruviform_media_core::{Fact, MediaTime, StreamId, TimeBase, TimestampProvenance};
use ruviform_media_io::{
    BackendInfo, ContainerInfo, DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Packet,
    Result, StreamInfo,
};
use ruviform_rt::MasterClock;
use ruviform_video::{
    FramePipeline, FrameScheduler, RoutedVideoSession as Session, SyncDecision, SyncThresholds,
    VideoStep,
};
use ruviform_video_core::{VideoFrame, VideoPictureOrigin};
use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len()).unwrap().to_le_bytes();
    let mut b = [id, &size, body].concat();
    if body.len() % 2 == 1 {
        b.push(0);
    }
    b
}
fn list(kind: &[u8], body: &[u8]) -> Vec<u8> {
    chunk(b"LIST", &[kind, body].concat())
}
fn stream(kind: &[u8], rate: u32, length: u32, size: u32, fmt: &[u8]) -> Vec<u8> {
    let mut h = [0; 56];
    h[..4].copy_from_slice(kind);
    for (offset, n) in [(20, 1), (24, rate), (32, length), (44, size)] {
        h[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
    }
    list(b"strl", &[chunk(b"strh", &h), chunk(b"strf", fmt)].concat())
}
fn avi() -> Vec<u8> {
    avi_with_video([Some(1), Some(2), Some(3)])
}

fn avi_with_video(values: [Option<u8>; 3]) -> Vec<u8> {
    let mut main = [0; 56];
    for (at, v) in [(0, 40000u32), (16, 3), (24, 2), (32, 2), (36, 1)] {
        main[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    let audio = stream(
        b"auds",
        8000,
        960,
        2,
        b"\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0",
    );
    let mut dib = [0; 40];
    dib[..16].copy_from_slice(b"\x28\0\0\0\x02\0\0\0\x01\0\0\0\x01\0\x18\0");
    let video = stream(b"vids", 25, 3, 0, &dib);
    let headers = list(b"hdrl", &[chunk(b"avih", &main), audio, video].concat());
    let mut data = vec![];
    let mut index = vec![];
    for value in values {
        let k = value.unwrap_or_default();
        let dib = [0, 0, k, 0, 0, k, 0, 0];
        let body = if value.is_some() { &dib[..] } else { &[] };
        for (id, body) in [(b"00wb", &[0; 640][..]), (b"01db", body)] {
            index.extend_from_slice(id);
            index.extend_from_slice(&16u32.to_le_bytes());
            index.extend_from_slice(&u32::try_from(data.len() + 4).unwrap().to_le_bytes());
            index.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
            data.extend(chunk(id, body));
        }
    }
    chunk(
        b"RIFF",
        &[
            b"AVI ".to_vec(),
            headers,
            list(b"movi", &data),
            chunk(b"idx1", &index),
        ]
        .concat(),
    )
}
fn source() -> AviDemuxer {
    open_demuxer(Cursor::new(avi())).unwrap()
}
fn open<D: Demuxer>(src: D, id: u32) -> Result<Session<D>> {
    Session::open(
        src,
        StreamId(id),
        FramePipeline::new(),
        FrameScheduler::new(SyncThresholds::default()),
    )
}
#[test]
fn interleaved_audio_and_video_are_not_conflated() {
    assert_eq!(avi().len(), 2420);
    assert_eq!(
        open(source(), 0).err().unwrap().kind(),
        ErrorKind::Unsupported
    );
    assert_eq!(
        open(source(), 99).err().unwrap().kind(),
        ErrorKind::InvalidValue
    );
    let mut session = open(source(), 1).unwrap();
    let mut reference = source();
    assert_eq!(
        session
            .seek(MediaTime::new(0, TimeBase::COMMON_90K))
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
    assert_eq!(session.generation(), 0);
    for k in 1..=3u8 {
        let VideoStep::OtherPacket { generation, packet } = session.step().unwrap() else {
            panic!()
        };
        assert_eq!(generation, 0);
        assert_eq!(packet, reference.read_packet().unwrap().unwrap());
        assert_eq!(packet.pts.unwrap().ticks, 320 * i64::from(k - 1));
        reference.read_packet().unwrap().unwrap();
        assert!(matches!(session.step().unwrap(), VideoStep::Progress));
        let VideoStep::Frame { frame, generation } = session.step().unwrap() else {
            panic!()
        };
        assert_eq!((generation, frame.pts().value()), (0, i64::from(k - 1)));
        assert_eq!(
            frame.plane(0).unwrap().row(0).unwrap(),
            [k, 0, 0, 255, k, 0, 0, 255]
        );
    }
    assert!(matches!(session.step().unwrap(), VideoStep::Progress));
    for _ in 0..2 {
        assert!(matches!(session.step().unwrap(), VideoStep::End));
    }
}
#[test]
fn canonical_routed_dib_repeat_does_not_look_like_a_new_picture() {
    let bytes = avi_with_video([Some(4), Some(4), None]);
    assert_eq!(
        open_video_indexed(Cursor::new(bytes.clone()), StreamId(1))
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Unsupported,
        "zero-byte DIBs are still unsupported by indexed seeking"
    );
    let mut session = open(open_demuxer(Cursor::new(bytes)).unwrap(), 1).unwrap();
    let base = TimeBase::new(1, 25).unwrap();
    for tick in 0..3 {
        let VideoStep::OtherPacket { generation, packet } = session.step().unwrap() else {
            panic!("expected unchanged other-stream packet");
        };
        assert_eq!(generation, 0);
        assert_eq!(packet.stream, StreamId(0));
        assert_eq!(packet.data.as_slice(), &[0; 640]);
        assert!(matches!(session.step().unwrap(), VideoStep::Progress));
        let VideoStep::Frame { generation, frame } = session.step().unwrap() else {
            panic!("expected canonical frame at tick {tick}");
        };
        assert_eq!(generation, 0);
        let observed = frame.presentation_observation().unwrap();
        assert_eq!(observed.timestamp.time, MediaTime::new(tick, base));
        assert_eq!(observed.timestamp.provenance, TimestampProvenance::Derived);
        let origin = if tick == 2 {
            VideoPictureOrigin::Repeated {
                original_pts: MediaTime::new(1, base),
            }
        } else {
            VideoPictureOrigin::Decoded
        };
        assert_eq!(observed.origin, origin);
        assert_eq!(
            frame.plane(0).unwrap().row(0).unwrap(),
            [4, 0, 0, 255, 4, 0, 0, 255]
        );
    }
    assert!(matches!(session.step().unwrap(), VideoStep::Progress));
    assert!(matches!(session.step().unwrap(), VideoStep::End));
}

#[test]
fn canonical_routed_indexed_seek_preserves_observation_but_retires_old_generation() {
    let demux = open_video_indexed(Cursor::new(avi()), StreamId(1)).unwrap();
    let mut session = open(demux, 1).unwrap();
    let capture = |session: &mut Session<AviDemuxer>| -> (u64, VideoFrame) {
        for _ in 0..8 {
            if let VideoStep::Frame { generation, frame } = session.step().unwrap() {
                return (generation, frame);
            }
        }
        panic!("expected a bounded real indexed AVI frame");
    };
    let (old_generation, old) = capture(&mut session);
    let old_observed = old.presentation_observation().unwrap();
    assert_eq!(
        old_observed.timestamp.provenance,
        TimestampProvenance::Derived
    );
    assert_eq!(old_observed.origin, VideoPictureOrigin::Decoded);
    session.seek(old.pts()).unwrap();
    let (new_generation, new) = capture(&mut session);
    assert_eq!((old_generation, new_generation), (0, 1));
    assert_eq!(old.pts(), new.pts());
    assert_eq!(new.presentation_observation(), Some(old_observed));
    let clock = MasterClock::new(1, 48000).unwrap();
    assert_eq!(
        session.decide(old_generation, &old, &clock),
        SyncDecision::Drop
    );
    assert_eq!(
        session.decide(new_generation, &new, &clock),
        SyncDecision::Present
    );
}

#[derive(Default)]
struct Count {
    read: AtomicUsize,
    send: AtomicUsize,
    drain: AtomicUsize,
    receive: AtomicUsize,
    flush: AtomicUsize,
}
struct Input {
    inner: AviDemuxer,
    rows: Vec<StreamInfo>,
    log: Arc<Count>,
    others: usize,
    at: usize,
    packet: Packet,
    fail: bool,
}
fn mock(log: &Arc<Count>, others: usize, fail: bool) -> Input {
    let mut inner = source();
    inner.read_packet().unwrap();
    let packet = inner.read_packet().unwrap().unwrap();
    let mut rows = inner.streams().to_vec();
    let mut extra = rows[1].clone();
    extra.stream.id = StreamId(2);
    rows.push(extra);
    Input {
        inner,
        rows,
        log: log.clone(),
        others,
        at: 0,
        packet,
        fail,
    }
}
impl Demuxer for Input {
    fn backend_info(&self) -> BackendInfo {
        self.inner.backend_info()
    }
    fn container(&self) -> &ContainerInfo {
        self.inner.container()
    }
    fn streams(&self) -> &[StreamInfo] {
        &self.rows
    }
    fn seek(&mut self, _: MediaTime) -> Result<()> {
        self.at = 0;
        Ok(())
    }
    fn seekable(&self) -> Fact<()> {
        Fact::Known(())
    }
    fn read_packet(&mut self) -> Result<Option<Packet>> {
        self.log.read.fetch_add(1, Relaxed);
        if self.at > self.others {
            return Ok(None);
        }
        let mut p = self.packet.clone();
        if self.at < self.others {
            p.stream = if self.at == 0 {
                StreamId(2)
            } else {
                StreamId(0)
            };
        }
        self.at += 1;
        Ok(Some(p))
    }
    fn make_decoder(&self, id: StreamId, mode: DecodeMode) -> Result<Box<dyn Decoder>> {
        Ok(Box::new(Repeat {
            inner: Demuxer::make_decoder(&self.inner, id, mode)?,
            last: None,
            log: self.log.clone(),
            fail: self.fail,
        }))
    }
}
struct Repeat {
    inner: Box<dyn Decoder>,
    last: Option<Packet>,
    log: Arc<Count>,
    fail: bool,
}
impl Decoder for Repeat {
    fn send_packet(&mut self, p: Packet) -> Result<()> {
        self.log.send.fetch_add(1, Relaxed);
        if self.fail {
            return Err(Error::from_kind(ErrorKind::Io));
        }
        self.inner.send_packet(p.clone())?;
        self.inner.send_packet(p.clone())?;
        self.last = Some(p);
        Ok(())
    }
    fn drain(&mut self) -> Result<()> {
        self.log.drain.fetch_add(1, Relaxed);
        self.inner.send_packet(self.last.take().unwrap())?;
        self.inner.drain()
    }
    fn receive_frame(&mut self) -> Result<Option<Frame>> {
        self.log.receive.fetch_add(1, Relaxed);
        self.inner.receive_frame()
    }
    fn flush(&mut self) -> Result<()> {
        self.log.flush.fetch_add(1, Relaxed);
        self.last = None;
        self.inner.flush()
    }
}
#[test]
fn caller_owns_backpressure_and_seek_invalidates_pending_results() {
    let log = Arc::new(Count::default());
    let mut session = open(mock(&log, 2048, false), 1).unwrap();
    for n in 0..2048 {
        let VideoStep::OtherPacket { packet, .. } = session.step().unwrap() else {
            panic!()
        };
        assert_eq!(packet.stream, StreamId(if n == 0 { 2 } else { 0 }));
        assert_eq!(log.read.load(Relaxed), n + 1);
    }
    for output in [false, true, true, false, true] {
        assert_eq!(
            matches!(session.step(), Ok(VideoStep::Frame { .. })),
            output
        );
    }
    for _ in 0..2 {
        assert!(matches!(session.step().unwrap(), VideoStep::End));
    }
    assert_eq!(
        (
            log.read.load(Relaxed),
            log.send.load(Relaxed),
            log.drain.load(Relaxed),
            log.receive.load(Relaxed)
        ),
        (2050, 1, 1, 2054)
    );
    session
        .seek(MediaTime::new(0, TimeBase::COMMON_90K))
        .unwrap();
    assert!(matches!(
        session.step(),
        Ok(VideoStep::OtherPacket { generation: 1, .. })
    ));
    assert_eq!(log.flush.load(Relaxed), 1);
}
#[test]
fn same_pts_is_not_the_same_generation() {
    let log = Arc::new(Count::default());
    let mut session = open(mock(&log, 0, false), 1).unwrap();
    let clock = MasterClock::new(1, 48000).unwrap();
    session.step().unwrap();
    let VideoStep::Frame { frame, generation } = session.step().unwrap() else {
        panic!()
    };
    assert_eq!(
        session.decide(generation, &frame, &clock),
        SyncDecision::Present
    );
    session
        .seek(MediaTime::new(0, TimeBase::COMMON_90K))
        .unwrap();
    assert_eq!(
        session.decide(generation, &frame, &clock),
        SyncDecision::Drop
    );
    assert_eq!(session.decide(1, &frame, &clock), SyncDecision::Present);
    session
        .seek(MediaTime::new(1, TimeBase::COMMON_90K))
        .unwrap();
    assert_eq!(session.decide(2, &frame, &clock), SyncDecision::Drop);
}
#[test]
fn failure_never_retries_and_duplicate_selection_fails() {
    let log = Arc::new(Count::default());
    let mut input = mock(&log, 0, false);
    input.rows.push(input.rows[1].clone());
    assert_eq!(open(input, 1).err().unwrap().kind(), ErrorKind::InvalidData);
    let mut session = open(mock(&log, 0, true), 1).unwrap();
    assert_eq!(session.step().unwrap_err().kind(), ErrorKind::Io);
    assert_eq!(session.step().unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(log.send.load(Relaxed), 1);
}
