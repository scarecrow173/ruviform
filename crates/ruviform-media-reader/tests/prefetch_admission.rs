//! Bounds are checked before decoder construction, not after worker startup.
use ruviform_io_symphonia::SymphoniaDemuxer;
use ruviform_media_core::{Fact, MediaTime, StreamId};
use ruviform_media_io::{
    BackendInfo, ContainerInfo, DecodeMode, Decoder, Demuxer, Error, ErrorKind, Packet, Result,
    StreamInfo,
};
use ruviform_media_reader::{Prefetch, PrefetchConfig, SourceReader, stream_metadata};
use ruviform_rt::RtContext;
use std::io::Cursor;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
struct Counting {
    inner: SymphoniaDemuxer,
    rows: Vec<StreamInfo>,
    calls: Arc<AtomicUsize>,
    fail: bool,
}

impl Demuxer for Counting {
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
        self.inner.read_packet()
    }
    fn make_decoder(&self, id: StreamId, mode: DecodeMode) -> Result<Box<dyn Decoder>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if self.fail {
            return Err(Error::from_kind(ErrorKind::Io));
        }
        Demuxer::make_decoder(&self.inner, id, mode)
    }
}
fn fixture(calls: &Arc<AtomicUsize>) -> (Box<Counting>, StreamId, PrefetchConfig) {
    let mut bytes=b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\x08\0\0\0".to_vec();
    bytes.extend_from_slice(&[0, 64, 0, 32, 0, 16, 0, 8]);
    let inner = ruviform_io_symphonia::open_demuxer(Cursor::new(bytes)).unwrap();
    let rows = inner.streams().to_vec();
    let id = rows[0].stream.id;
    (
        Box::new(Counting {
            inner,
            rows,
            calls: calls.clone(),
            fail: false,
        }),
        id,
        PrefetchConfig {
            block_frames: 256,
            block_count: 4,
            channels: 2,
            sample_rate: 48000,
        },
    )
}

#[test]
fn validation_precedes_decoder_construction() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (d, id, cfg) = fixture(&calls);
    let meta = stream_metadata(d.as_ref(), id, DecodeMode::Canonical).unwrap();
    assert_eq!(cfg.validate_for(&meta, 8192).unwrap(), 8192);
    let native = stream_metadata(d.as_ref(), id, DecodeMode::Native).unwrap();
    assert_eq!(
        cfg.validate_for(&native, 8192).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    for bad in [
        PrefetchConfig { channels: 1, ..cfg },
        PrefetchConfig {
            sample_rate: 1,
            ..cfg
        },
        PrefetchConfig {
            block_count: 0,
            ..cfg
        },
        PrefetchConfig {
            block_frames: 0,
            ..cfg
        },
        PrefetchConfig {
            block_count: usize::MAX,
            ..cfg
        },
        PrefetchConfig {
            block_frames: usize::MAX,
            ..cfg
        },
    ] {
        let (src, id, _) = fixture(&calls);
        assert_eq!(
            Prefetch::open_bounded(src, id, bad, usize::MAX)
                .err()
                .unwrap()
                .kind(),
            ErrorKind::InvalidValue
        );
    }
    for capability in [Fact::NotDeclared, Fact::Unsupported] {
        let (mut src, id, _) = fixture(&calls);
        src.rows[0].facts.decodable = capability;
        assert_eq!(
            Prefetch::open_bounded(src, id, cfg, 8192)
                .err()
                .unwrap()
                .kind(),
            ErrorKind::InvalidValue
        );
    }
    assert_eq!(
        Prefetch::open_bounded(d, id, cfg, 8191)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::InvalidValue
    );
    let (src, _, _) = fixture(&calls);
    assert_eq!(
        Prefetch::open_bounded(src, StreamId(999), cfg, 8192)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::InvalidValue
    );
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    let (mut src, id, _) = fixture(&calls);
    src.fail = true;
    assert_eq!(
        Prefetch::open_bounded(src, id, cfg, 8192)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Io
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn bounded_worker_reclaims_exactly_the_admitted_pool() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (src, id, cfg) = fixture(&calls);
    let pf = Prefetch::open_bounded(src, id, cfg, 8192).unwrap();
    let audit = pf.handle.close(pf.consumer);
    assert!(audit.worker_joined);
    assert_eq!(
        (
            audit.reclaimed,
            audit.dropped,
            calls.load(Ordering::Relaxed)
        ),
        (4, 0, 1)
    );
}

#[test]
fn rt_manual_fill_after_admission_and_native_separation() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (src, id, cfg) = fixture(&calls);
    let meta = stream_metadata(src.as_ref(), id, DecodeMode::Canonical).unwrap();
    cfg.validate_for(&meta, 8192).unwrap();
    let reader = SourceReader::open(src, id, DecodeMode::Canonical).unwrap();
    cfg.validate_for(reader.metadata(), 8192).unwrap();
    let (handle, mut producer, mut consumer) = Prefetch::manual(reader, cfg).unwrap();
    for _ in 0..4 {
        producer.pump().unwrap();
    }
    let ctx = RtContext::mint();
    let (mut left, mut right) = ([0.; 3], [0.; 3]);
    let first = consumer.position();
    let report = assert_no_alloc::assert_no_alloc(|| {
        consumer.fill(&mut [&mut left, &mut right], first, &ctx)
    });
    assert_eq!(report.written, 2);
    assert_eq!(
        left.map(f32::to_bits),
        [0.5f32, 0.125, 0.].map(f32::to_bits)
    );
    assert!(report.eof);
    let audit = handle.close(consumer);
    assert!(!audit.worker_joined);
    assert_eq!(producer.close_audit().free_reclaimed, 4);
    let (src, id, _) = fixture(&calls);
    let mut native = SourceReader::open(src, id, DecodeMode::Native).unwrap();
    let Some(ruviform_media_io::Frame::NativeAudio(frame)) = native.next_frame().unwrap() else {
        unreachable!()
    };
    assert_eq!(frame.samples()[0].to_bits(), 16384_f64.to_bits());
    assert_eq!(frame.pts().ticks, 0);
}

#[test]
fn manual_close_counts_each_admitted_block_once_with_a_partial_consumer() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (src, id, cfg) = fixture(&calls);
    let reader = SourceReader::open(src, id, DecodeMode::Canonical).unwrap();
    assert_eq!(cfg.validate_for(reader.metadata(), 8192).unwrap(), 8192);
    let (handle, mut producer, mut consumer) = Prefetch::manual(reader, cfg).unwrap();
    for _ in 0..4 {
        producer.pump().unwrap();
    }
    let (mut left, mut right) = ([0.; 1], [0.; 1]);
    let ctx = RtContext::mint();
    let first = consumer.position();
    let partial = assert_no_alloc::assert_no_alloc(|| {
        consumer.fill(&mut [&mut left, &mut right], first, &ctx)
    });
    assert_eq!(partial.written, 1);
    assert!(!partial.eof);
    assert_eq!(
        (left[0].to_bits(), right[0].to_bits()),
        (0.5_f32.to_bits(), 0.25_f32.to_bits())
    );
    // Count free blocks before closing the consumer, so its returned
    // current block is not counted again as part of the producer inbox.
    let free = producer.close_audit().free_reclaimed;
    let audit = handle.close(consumer);
    assert!(!audit.worker_joined);
    assert_eq!((free, audit.reclaimed, audit.dropped), (3, 1, 0));
    assert_eq!(free + audit.reclaimed, audit.block_count);
}
