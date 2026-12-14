//! Real PCM and FLAC backends, with a controlled packet source for the step protocol.
use ruviform_io_symphonia::{SymphoniaDemuxer, open_demuxer};
use ruviform_media_core::{MediaTime, StreamId};
use ruviform_media_io::{
    BackendInfo, ContainerInfo, DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Packet,
    Result, StreamInfo,
};
use ruviform_media_reader::{AudioPump, AudioStep, PumpBudget, PumpError, PumpLimits, PumpPhase};
use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
};
const LIMITS: PumpLimits = PumpLimits {
    max_packet_bytes: 8,
    max_pcm_payload_bytes: 16,
    max_packets_without_output: 3,
};
#[derive(Default)]
struct Log {
    reads: AtomicUsize,
    sends: AtomicUsize,
    drains: AtomicUsize,
    receives: AtomicUsize,
    cancel: AtomicBool,
}
#[derive(Clone, Copy, PartialEq)]
enum Action {
    Normal,
    OnRead,
    OnFrame,
    OnSend,
    OnDrain,
    OtherStream,
    BadPacket,
    BadDrain,
    WrongMode,
}
struct Adapter {
    inner: SymphoniaDemuxer,
    rows: Vec<StreamInfo>,
    log: Arc<Log>,
    p: Packet,
    act: Action,
}
fn wav() -> SymphoniaDemuxer {
    let mut bytes=b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\x08\0\0\0".to_vec();
    bytes.extend_from_slice(&[0, 64, 0, 32, 0, 16, 0, 8]);
    open_demuxer(Cursor::new(bytes)).unwrap()
}
fn adapter(log: &Arc<Log>, act: Action) -> Box<Adapter> {
    let mut inner = wav();
    let rows = inner.streams().to_vec();
    let p = inner.read_packet().unwrap().unwrap();
    Box::new(Adapter {
        inner,
        rows,
        log: log.clone(),
        p,
        act,
    })
}
impl Demuxer for Adapter {
    fn backend_info(&self) -> BackendInfo {
        self.inner.backend_info()
    }
    fn streams(&self) -> &[StreamInfo] {
        &self.rows
    }
    fn container(&self) -> &ContainerInfo {
        self.inner.container()
    }
    fn seek(&mut self, at: MediaTime) -> Result<()> {
        self.inner.seek(at)
    }
    fn read_packet(&mut self) -> Result<Option<Packet>> {
        let mut p = self.p.clone();
        match self.log.reads.fetch_add(1, Relaxed) {
            _ if self.act == Action::OtherStream => p.stream = StreamId(999),
            0 | 1 => p.stream = StreamId(999),
            2 => (),
            _ => return Ok(None),
        }
        if self.act == Action::OnRead {
            self.log.cancel.store(true, Relaxed);
        }
        Ok(Some(p))
    }
    fn make_decoder(&self, id: StreamId, mode: DecodeMode) -> Result<Box<dyn Decoder>> {
        let mode = if self.act == Action::WrongMode {
            DecodeMode::Native
        } else {
            mode
        };
        Ok(Box::new(Codec {
            inner: Demuxer::make_decoder(&self.inner, id, mode)?,
            last: None,
            act: self.act,
            log: self.log.clone(),
        }))
    }
}
struct Codec {
    inner: Box<dyn Decoder>,
    last: Option<Packet>,
    act: Action,
    log: Arc<Log>,
}
impl Decoder for Codec {
    fn send_packet(&mut self, p: Packet) -> Result<()> {
        self.log.sends.fetch_add(1, Relaxed);
        if self.act == Action::BadPacket {
            return Err(Error::from_kind(ErrorKind::InvalidData));
        }
        self.inner.send_packet(p.clone())?;
        self.inner.send_packet(p.clone())?;
        self.last = Some(p);
        if self.act == Action::OnSend {
            self.log.cancel.store(true, Relaxed);
        }
        Ok(())
    }
    fn receive_frame(&mut self) -> Result<Option<Frame>> {
        self.log.receives.fetch_add(1, Relaxed);
        let output = self.inner.receive_frame()?;
        if self.act == Action::OnFrame && output.is_some() {
            self.log.cancel.store(true, Relaxed);
        }
        Ok(output)
    }
    fn drain(&mut self) -> Result<()> {
        self.log.drains.fetch_add(1, Relaxed);
        if self.act == Action::BadDrain {
            return Err(Error::from_kind(ErrorKind::Io));
        }
        self.inner.send_packet(self.last.take().unwrap())?;
        if self.act == Action::OnDrain {
            self.log.cancel.store(true, Relaxed);
        }
        self.inner.drain()
    }
    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}
fn pump(log: &Arc<Log>, act: Action, limits: PumpLimits) -> AudioPump<'static> {
    let demux = adapter(log, act);
    let id = demux.p.stream;
    AudioPump::open(demux, id, DecodeMode::Canonical, 7, limits).unwrap()
}
#[test]
fn one_packet_per_demand_and_no_io_after_end() {
    let log = Arc::new(Log::default());
    let mut p = pump(&log, Action::Normal, LIMITS);
    assert!(matches!(p.step(0, &log.cancel), Ok(AudioStep::Stale)));
    assert_eq!(log.receives.load(Relaxed), 0);
    for (i, expected_reads) in [1, 2, 3, 3, 3, 4, 4, 4, 4].into_iter().enumerate() {
        let step = p.step(7, &log.cancel).unwrap();
        match i {
            0..=2 | 5 => assert!(matches!(step, AudioStep::Progress)),
            3 | 4 | 6 => assert!(matches!(
                step,
                AudioStep::Frame {
                    generation: 7,
                    frame: Frame::Audio(_),
                    ..
                }
            )),
            _ => {
                let AudioStep::End(t) = step else { panic!() };
                assert_eq!(
                    (
                        t.packets,
                        t.selected,
                        t.skipped,
                        t.frames,
                        t.peak_packet_bytes,
                        t.peak_pcm_bytes
                    ),
                    (3, 1, 2, 6, 8, 16)
                );
            }
        }
        assert_eq!(log.reads.load(Relaxed), expected_reads);
    }
    assert_eq!(
        (
            log.sends.load(Relaxed),
            log.drains.load(Relaxed),
            log.receives.load(Relaxed)
        ),
        (1, 1, 8)
    );
}
#[test]
fn stop_and_discard_after_foreign_calls() {
    for (act, count, drains) in [
        (Action::OnRead, 1, 0),
        (Action::OnFrame, 4, 0),
        (Action::OnSend, 3, 0),
        (Action::OnDrain, 6, 1),
    ] {
        let log = Arc::new(Log::default());
        let mut p = pump(&log, act, LIMITS);
        for n in 1..count {
            let step = p.step(7, &log.cancel).unwrap();
            if n <= 3 {
                assert!(matches!(step, AudioStep::Progress));
            } else {
                assert!(matches!(step, AudioStep::Frame { generation: 7, .. }));
            }
        }
        for _ in 0..2 {
            assert!(matches!(p.step(7, &log.cancel), Ok(AudioStep::Cancelled)));
            log.cancel.store(false, Relaxed);
        }
        assert_eq!(log.receives.load(Relaxed), count);
        assert_eq!(log.drains.load(Relaxed), drains);
    }
}
#[test]
fn failures_keep_phase_and_latch() {
    for (act, n, phase, kind) in [
        (
            Action::BadPacket,
            3,
            PumpPhase::Send,
            ErrorKind::InvalidData,
        ),
        (Action::BadDrain, 6, PumpPhase::Drain, ErrorKind::Io),
        (
            Action::WrongMode,
            4,
            PumpPhase::Validate,
            ErrorKind::InvalidData,
        ),
    ] {
        let log = Arc::new(Log::default());
        let mut p = pump(&log, act, LIMITS);
        for _ in 1..n {
            p.step(7, &log.cancel).unwrap();
        }
        assert!(
            matches!(p.step(7,&log.cancel),Err(PumpError::Media{phase:a,source}) if a==phase && source.kind()==kind)
        );
        assert!(matches!(p.step(7, &log.cancel), Err(PumpError::Faulted)));
        assert_eq!(log.receives.load(Relaxed), n);
    }
}
#[test]
fn exact_limits_and_ambiguous_streams() {
    let log = Arc::new(Log::default());
    let mut d = adapter(&log, Action::Normal);
    let id = d.p.stream;
    d.rows.push(d.rows[0].clone());
    assert!(AudioPump::open(d, id, DecodeMode::Canonical, 7, LIMITS).is_err());
    for (limits, n, target, observed) in [
        (
            PumpLimits {
                max_packet_bytes: 7,
                ..LIMITS
            },
            1,
            PumpBudget::PacketBytes,
            8,
        ),
        (
            PumpLimits {
                max_packets_without_output: 2,
                ..LIMITS
            },
            3,
            PumpBudget::WithoutOutput,
            3,
        ),
        (
            PumpLimits {
                max_pcm_payload_bytes: 15,
                ..LIMITS
            },
            4,
            PumpBudget::PcmBytes,
            16,
        ),
    ] {
        let log = Arc::new(Log::default());
        let mut p = pump(&log, Action::Normal, limits);
        for _ in 1..n {
            p.step(7, &log.cancel).unwrap();
        }
        assert!(
            matches!(p.step(7,&log.cancel),Err(PumpError::BudgetExceeded{kind,actual,limit}) if kind==target && actual==observed && limit==observed-1)
        );
        assert!(matches!(p.step(7, &log.cancel), Err(PumpError::Faulted)));
    }
}
#[test]
fn real_flac_4096_frames_both_modes() {
    // FFmpeg anullsrc=r=48000:cl=stereo, atrim=end_sample=4096, s16,
    // frame_size 4096. Only STREAMINFO and the audio frame retained.
    let bytes: [u8; 56] = [
        102, 76, 97, 67, 128, 0, 0, 34, 16, 0, 16, 0, 0, 0, 0, 0, 66, 24, 11, 184, 2, 240, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 248, 202, 24, 0, 127, 0, 0, 0, 0,
        0, 0, 174, 2,
    ];
    for (mode, size) in [(DecodeMode::Native, 65536), (DecodeMode::Canonical, 32768)] {
        for limit in [size - 1, size] {
            let demux = open_demuxer(Cursor::new(bytes.to_vec())).unwrap();
            let id = demux.streams()[0].stream.id;
            let limits = PumpLimits {
                max_packet_bytes: 100,
                max_pcm_payload_bytes: limit,
                ..LIMITS
            };
            let mut p = AudioPump::open(Box::new(demux), id, mode, 7, limits).unwrap();
            let cancel = AtomicBool::new(false);
            assert!(matches!(p.step(7, &cancel), Ok(AudioStep::Progress)));
            let step = p.step(7, &cancel);
            if limit == size {
                assert!(matches!(step,Ok(AudioStep::Frame{stream_id,..}) if stream_id==id));
                assert!(matches!(p.step(7, &cancel), Ok(AudioStep::Progress)));
                assert!(
                    matches!(p.step(7,&cancel),Ok(AudioStep::End(t)) if t.frames==4096 && t.peak_pcm_bytes==size)
                );
            } else {
                assert!(
                    matches!(step,Err(PumpError::BudgetExceeded{kind:PumpBudget::PcmBytes,actual,..}) if actual==size)
                );
            }
        }
    }
}

#[test]
fn long_unselected_run_stops_between_any_two_packets() {
    let log = Arc::new(Log::default());
    let mut p = pump(
        &log,
        Action::OtherStream,
        PumpLimits {
            max_packets_without_output: 4096,
            ..LIMITS
        },
    );
    for n in 1..=4096 {
        assert!(matches!(p.step(7, &log.cancel), Ok(AudioStep::Progress)));
        assert!(matches!(p.step(6, &log.cancel), Ok(AudioStep::Stale)));
        assert_eq!(log.reads.load(Relaxed), n);
    }
    log.cancel.store(true, Relaxed);
    assert!(matches!(p.step(7, &log.cancel), Ok(AudioStep::Cancelled)));
    assert_eq!(log.receives.load(Relaxed), 4096);
    assert_eq!(log.reads.load(Relaxed), 4096);
    assert_eq!(log.sends.load(Relaxed), 0);
    assert_eq!(log.drains.load(Relaxed), 0);
}
