//! Independent integer and wire oracles for opt-in RIFF profiles.
use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};
use ruviform_io_wav::{
    BextTimeReference as Reference, WavMuxer, WavOutputSpec, WavWriteOptions as Options,
    observe_bext_timing, parse_bext_timing, plan_wav,
};
use ruviform_media_core::{Fact, StreamId};
use ruviform_media_io::{ErrorKind, Muxer, Packet, PacketFlags, StreamInfo};
use std::io::{Cursor, Error, Result, Seek, SeekFrom, Write};
fn spec(layout: ChannelLayout, sample_format: SampleFormat) -> StreamInfo {
    WavOutputSpec {
        sample_rate: SampleRate::new(96000).unwrap(),
        layout,
        sample_format,
    }
    .stream_info()
}
fn stereo() -> StreamInfo {
    spec(ChannelLayout::Stereo, SampleFormat::F32)
}
fn packet(data: &[u8]) -> Packet {
    Packet {
        stream: StreamId(0),
        index: 0,
        pts: None,
        dts: None,
        duration: None,
        trim_start: 0,
        trim_end: 0,
        flags: PacketFlags::KEYFRAME,
        data: data.to_vec(),
    }
}
fn render(info: StreamInfo, opts: Options, data: &[u8]) -> Vec<u8> {
    let mut m = WavMuxer::with_options(Cursor::new(Vec::new()), &[info], opts).unwrap();
    let mut wrong = packet(data);
    wrong.stream = StreamId(1);
    assert_eq!(
        m.write_packet(wrong).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    m.write_packet(packet(data)).unwrap();
    let r = m.finalize().unwrap();
    assert_eq!(r.total_bytes, data.len() as u64);
    let s = m.into_sink();
    assert_eq!(s.position(), s.get_ref().len() as u64);
    s.into_inner()
}
#[test]
fn capacity_is_for_entire_file_and_exact_duration() {
    let c = Options::classic();
    let rf = Options::rf64();
    let p = plan_wav(&stereo(), 536_870_907, &c).unwrap();
    assert_eq!(
        (p.max_frames, p.max_data_bytes, p.data_bytes, p.riff_size),
        (536_870_907, 4_294_967_256, 4_294_967_256, 4_294_967_292)
    );
    assert_eq!(
        plan_wav(&stereo(), 536_870_908, &c).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    let p = plan_wav(&stereo(), 1 << 29, &rf).unwrap();
    assert_eq!(
        (p.data_bytes, p.riff_size, p.frames),
        (1 << 32, 4_294_967_368, 536_870_912)
    );
    for opt in [c, rf] {
        for info in [
            stereo(),
            spec(ChannelLayout::Mono, SampleFormat::U8),
            spec(ChannelLayout::FivePointOne, SampleFormat::S24),
        ] {
            let plan = plan_wav(&info, 0, &opt).unwrap();
            assert_eq!(
                plan_wav(&info, plan.max_frames, &opt).unwrap().data_bytes,
                plan.max_data_bytes
            );
            assert!(plan_wav(&info, plan.max_frames + 1, &opt).is_err());
        }
    }
}
fn num(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}
#[test]
fn rf64_wire_and_padding() {
    let rf = Options::rf64();
    for (info, bytes, total) in [
        (stereo(), vec![1; 24], 104),
        (spec(ChannelLayout::Mono, SampleFormat::U8), vec![5; 3], 84),
        (
            spec(ChannelLayout::FivePointOne, SampleFormat::S24),
            vec![7; 54],
            158,
        ),
    ] {
        let p = plan_wav(&info, 3, &rf).unwrap();
        let b = render(info, rf, &bytes);
        assert_eq!(b.len(), total);
        assert_eq!(&b[..20], b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0");
        assert_eq!(
            (num(&b, 20), num(&b, 28), num(&b, 36)),
            (total as u64 - 8, bytes.len() as u64, 3)
        );
        assert_eq!(&b[44..52], b"\0\0\0\0fmt ");
        let pos = usize::try_from(p.header_bytes).unwrap();
        assert_eq!(&b[pos - 8..pos], b"data\xff\xff\xff\xff");
        assert_eq!(&b[pos..pos + bytes.len()], &bytes);
        if bytes.len() == 3 {
            assert_eq!(b[83], 0);
        }
    }
    let b = render(stereo(), rf, &[]);
    assert_eq!(
        (b.len(), num(&b, 20), num(&b, 28), num(&b, 36)),
        (80, 72, 0, 0)
    );
}
#[test]
fn metadata_changes_only_container_geometry() {
    let reference = Reference {
        samples_since_midnight: (1 << 32) + 17,
    };
    assert!(!reference.within_day(SampleRate::new(48000).unwrap()));
    assert!(reference.within_day(SampleRate::new(96000).unwrap()));
    for (opt, expected) in [(Options::classic(), 678), (Options::rf64(), 714)] {
        let bytes = vec![0x55; 24];
        let plain = render(stereo(), opt, &bytes);
        let opts = opt.with_bext_time_reference(reference);
        let b = render(stereo(), opts, &bytes);
        assert_eq!(b.len(), expected);
        assert_eq!(&b[expected - 24..], &plain[plain.len() - 24..]);
        let offset = expected - 24 - 8 - 602;
        assert_eq!(&b[offset - 8..offset], b"bext\x5a\x02\0\0");
        assert_eq!(num(&b, offset + 338), (1 << 32) + 17);
        assert_eq!(&b[offset..offset + 338], &[0; 338]);
        assert_eq!(&b[offset + 346..offset + 602], &[0; 256]);
        if expected == 714 {
            assert_eq!((num(&b, 20), num(&b, 28)), (706, 24));
        } else {
            assert_eq!(&b[4..8], &670u32.to_le_bytes());
        }
        let mut source = Cursor::new(b);
        source.set_position(3);
        let loc = (offset as u64, 602);
        let t = observe_bext_timing(&mut source, [loc]).unwrap();
        assert_eq!(t.get().unwrap().reference, reference);
        assert_eq!(
            observe_bext_timing(&mut source, []).unwrap(),
            Fact::NotDeclared
        );
        assert_eq!(
            observe_bext_timing(&mut source, [loc, loc]).unwrap(),
            Fact::Malformed
        );
        assert_eq!(source.position(), 3);
    }
    let mut sink = Cursor::new(Vec::new());
    let bad = Options::classic().with_bext_time_reference(Reference {
        samples_since_midnight: 86400 * 96000,
    });
    assert_eq!(
        WavMuxer::with_options(&mut sink, &[stereo()], bad)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidValue
    );
    assert_eq!(sink.into_inner(), [] as [u8; 0]);
}
#[test]
fn prefix_has_unsigned_semantics() {
    for raw in [0, 1, (1 << 32) - 1, 1 << 32, u64::MAX] {
        let mut b = [0; 607];
        b[338..346].copy_from_slice(&raw.to_le_bytes());
        for version in 0..3u16 {
            b[346..348].copy_from_slice(&version.to_le_bytes());
            let t = parse_bext_timing(&b[..602], 607).unwrap();
            assert_eq!(
                (t.version, t.reference.samples_since_midnight),
                (version, raw)
            );
            assert_eq!(
                t.reference
                    .to_media_time(SampleRate::new(48000).unwrap())
                    .is_err(),
                raw == u64::MAX
            );
        }
        b[346] = 3;
        assert_eq!(
            parse_bext_timing(&b, 602).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        assert_eq!(
            parse_bext_timing(&b, 601).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            parse_bext_timing(&b[..601], 602).unwrap_err().kind(),
            ErrorKind::UnexpectedEos
        );
    }
}
struct Fault {
    inner: Cursor<Vec<u8>>,
    mode: u8,
}
impl Write for Fault {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        if self.mode == 0 {
            if self.inner.position() == 80 {
                return self.inner.write(&bytes[..1]);
            }
            if self.inner.position() == 81 {
                self.mode = 9;
                return Err(Error::other("partial write"));
            }
        }
        self.inner.write(bytes)
    }
    fn flush(&mut self) -> Result<()> {
        if self.mode == 2 {
            self.mode = 9;
            return Err(Error::other("flush"));
        }
        Ok(())
    }
}
impl Seek for Fault {
    fn seek(&mut self, at: SeekFrom) -> Result<u64> {
        if self.mode == 1 && at == SeekFrom::Start(20) {
            self.mode = 9;
            return Err(Error::other("seek"));
        }
        if self.mode == 3 && at == SeekFrom::Start(20) {
            return self.inner.seek(SeekFrom::Start(21));
        }
        self.inner.seek(at)
    }
}
#[test]
fn no_receipt_after_transient_io_failure() {
    for mode in 0..=3 {
        let mut m = WavMuxer::with_options(
            Fault {
                inner: Cursor::new(vec![]),
                mode,
            },
            &[stereo()],
            Options::rf64(),
        )
        .unwrap();
        if mode == 0 {
            assert_eq!(
                m.write_packet(packet(&[5; 8])).unwrap_err().kind(),
                ErrorKind::Io
            );
        } else {
            assert_eq!(m.finalize().unwrap_err().kind(), ErrorKind::Io);
        }
        assert!(m.write_packet(packet(&[5; 8])).is_err());
        assert!(m.finalize().is_err());
        assert!(m.receipt().is_none());
    }
}

// An ordinary append-mode file is seekable and accepts every write, but
// header updates become extra trailing bytes instead of replacing sizes.
#[test]
fn append_only_files_never_receive_completion_receipts() {
    let path = std::env::temp_dir().join(format!("rf-wav-append-{}.wav", std::process::id()));
    let open = || {
        std::fs::OpenOptions::new()
            .read(true)
            .append(true)
            .create_new(true)
            .open(&path)
            .unwrap()
    };
    let mut errors = vec![];
    for opts in [Options::classic(), Options::rf64()] {
        let mut mux = WavMuxer::with_options(open(), &[stereo()], opts).unwrap();
        mux.write_packet(packet(&[1; 8])).unwrap();
        let result = mux.finalize();
        let receipt = mux.receipt().is_some();
        let retry_failed = mux.finalize().is_err();
        drop(mux);
        std::fs::remove_file(&path).unwrap();
        errors.push((result.err().map(|e| e.kind()), receipt, retry_failed));
    }
    let mut native =
        ruviform_io_wav::NativeF64WavWriter::new(open(), 1, SampleRate::new(48000).unwrap())
            .unwrap();
    native.write_interleaved(&[0.5]).unwrap();
    let failure = native.finish().err().map(|e| e.kind());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        (errors, failure),
        (
            vec![(Some(ErrorKind::InvalidData), false, true); 2],
            Some(ErrorKind::InvalidData)
        )
    );
}

impl std::io::Read for Fault {
    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        self.inner.read(bytes)
    }
}

#[test]
fn wrong_bext_landing_is_io_even_when_the_prefix_looks_valid() {
    for (saved, target) in [(0, 20), (20, 0)] {
        let mut src = Fault {
            inner: Cursor::new(vec![0; 630]),
            mode: 3,
        };
        src.inner.set_position(saved);
        assert_eq!(
            observe_bext_timing(&mut src, [(target, 602)])
                .unwrap_err()
                .kind(),
            ErrorKind::Io
        );
        if saved == 0 {
            assert_eq!(src.inner.position(), saved);
        }
    }
}
