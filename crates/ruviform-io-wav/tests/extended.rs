//! Independent integer and wire oracles for opt-in RIFF profiles.
use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};
use ruviform_io_wav::{
    BextMetadata, BextTimeReference as Reference, WavMuxer, WavOutputSpec,
    WavWriteOptions as Options, observe_bext_timing, parse_bext_timing, plan_wav,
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
        let b = render(info, rf.clone(), &bytes);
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
        let plain = render(stereo(), opt.clone(), &bytes);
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
    let boundary = Options::classic().with_bext_time_reference(Reference {
        samples_since_midnight: 86400 * 96000,
    });
    assert!(plan_wav(&stereo(), 0, &boundary).is_ok());
}
#[test]
fn rf64_48k_s16_accepts_large_unsigned_time_reference() {
    let info = WavOutputSpec {
        sample_rate: SampleRate::new(48000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::S16,
    }
    .stream_info();
    let reference = Reference {
        samples_since_midnight: 4_294_967_313,
    };
    let opts = Options::rf64().with_bext_time_reference(reference);
    let data = vec![0; 480 * 4];
    let plan = plan_wav(&info, 480, &opts).unwrap();
    assert_eq!(
        (plan.header_bytes, plan.data_bytes, plan.frames),
        (690, 1920, 480)
    );
    let bytes = render(info, opts, &data);
    assert_eq!(bytes.len(), 2610);
    let body = usize::try_from(plan.header_bytes).unwrap() - 8 - 602;
    assert_eq!(&bytes[body - 8..body], b"bext\x5a\x02\0\0");
    assert_eq!(num(&bytes, body + 338), 4_294_967_313);
    assert_eq!(&bytes[body + 338..body + 346], &[17, 0, 0, 0, 1, 0, 0, 0]);
    let mut source = Cursor::new(bytes);
    let observed = observe_bext_timing(&mut source, [(body as u64, 602)]).unwrap();
    assert_eq!(observed.get().unwrap().reference, reference);
}

#[test]
fn approved_bext_metadata_is_written_inside_exact_geometry() {
    let reference = Reference {
        samples_since_midnight: 4_294_967_313,
    };
    let umid = [0x42; 64];
    let metadata = BextMetadata::new(reference)
        .with_description("approved export")
        .unwrap()
        .with_originator("synvelis")
        .unwrap()
        .with_originator_reference("job-1837")
        .unwrap()
        .with_origination_date("2026-12-20")
        .unwrap()
        .with_origination_time("23:59:58")
        .unwrap()
        .with_umid(umid)
        .with_coding_history("A=PCM,F=48000\r\n")
        .unwrap();
    assert_eq!(
        (
            metadata.description(),
            metadata.originator(),
            metadata.originator_reference(),
            metadata.origination_date(),
            metadata.origination_time(),
            metadata.umid(),
            metadata.coding_history()
        ),
        (
            Some("approved export"),
            Some("synvelis"),
            Some("job-1837"),
            Some("2026-12-20"),
            Some("23:59:58"),
            Some(&umid),
            Some("A=PCM,F=48000\r\n")
        )
    );
    let opts = Options::rf64().with_bext_metadata(metadata);
    let plan = plan_wav(&stereo(), 1, &opts).unwrap();
    assert_eq!(
        (plan.header_bytes, plan.data_bytes, plan.file_len),
        (706, 8, 714)
    );
    let bytes = render(stereo(), opts, &[7; 8]);
    assert_eq!(bytes.len(), 714);
    assert_eq!(&bytes[72..80], b"bext\x69\x02\0\0");
    assert_eq!(&bytes[80..95], b"approved export");
    assert_eq!(&bytes[336..344], b"synvelis");
    assert_eq!(&bytes[368..376], b"job-1837");
    assert_eq!(&bytes[400..410], b"2026-12-20");
    assert_eq!(&bytes[410..418], b"23:59:58");
    assert_eq!(num(&bytes, 418), 4_294_967_313);
    assert_eq!(&bytes[426..428], &1u16.to_le_bytes());
    assert_eq!(&bytes[428..492], &[0x42; 64]);
    assert_eq!(&bytes[682..697], b"A=PCM,F=48000\r\n");
    assert_eq!(bytes[697], 0);
    assert_eq!(&bytes[698..702], b"data");
    assert_eq!(&bytes[706..714], &[7; 8]);
    let timing = parse_bext_timing(&bytes[80..682], 617).unwrap();
    assert_eq!((timing.version, timing.reference), (1, reference));
}

#[test]
fn chained_time_reference_preserves_approved_metadata_fields() {
    let original = Reference {
        samples_since_midnight: 4_294_967_313,
    };
    let replacement = Reference {
        samples_since_midnight: 123_456_789,
    };
    let umid = [0x42; 64];
    let metadata = BextMetadata::new(original)
        .with_description("approved export")
        .unwrap()
        .with_originator("synvelis")
        .unwrap()
        .with_originator_reference("job-1837")
        .unwrap()
        .with_origination_date("2026-12-20")
        .unwrap()
        .with_origination_time("23:59:58")
        .unwrap()
        .with_umid(umid)
        .with_coding_history("A=PCM,F=48000\r\n")
        .unwrap();
    let opts = Options::rf64()
        .with_bext_metadata(metadata)
        .with_bext_time_reference(replacement);
    let bytes = render(stereo(), opts, &[7; 8]);
    assert_eq!(bytes.len(), 714);
    assert_eq!(&bytes[72..80], b"bext\x69\x02\0\0");
    assert_eq!(&bytes[80..95], b"approved export");
    assert_eq!(&bytes[336..344], b"synvelis");
    assert_eq!(&bytes[368..376], b"job-1837");
    assert_eq!(&bytes[400..410], b"2026-12-20");
    assert_eq!(&bytes[410..418], b"23:59:58");
    assert_eq!(num(&bytes, 418), 123_456_789);
    assert_eq!(&bytes[426..428], &1u16.to_le_bytes());
    assert_eq!(&bytes[428..492], &[0x42; 64]);
    assert_eq!(&bytes[682..697], b"A=PCM,F=48000\r\n");
    assert_eq!(bytes[697], 0);
    let timing = parse_bext_timing(&bytes[80..682], 617).unwrap();
    assert_eq!((timing.version, timing.reference), (1, replacement));
}

#[test]
fn unapproved_bext_fields_are_rejected_before_writing() {
    let reference = Reference {
        samples_since_midnight: 0,
    };
    let base = || BextMetadata::new(reference);
    for text in [
        "x".repeat(257),
        "control\n".to_owned(),
        "non-ascii-é".to_owned(),
    ] {
        assert_eq!(
            base().with_description(&text).unwrap_err().kind(),
            ErrorKind::InvalidValue
        );
    }
    assert_eq!(
        base().with_originator(&"x".repeat(33)).unwrap_err().kind(),
        ErrorKind::InvalidValue
    );
    assert_eq!(
        base()
            .with_originator_reference("bad\0id")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidValue
    );
    for date in ["2026-02-29", "2026-13-01", "2026-01-00", "20-01-01"] {
        assert_eq!(
            base().with_origination_date(date).unwrap_err().kind(),
            ErrorKind::InvalidValue,
            "{date}"
        );
    }
    assert!(base().with_origination_date("2028-02-29").is_ok());
    for time in ["24:00:00", "12:60:00", "12:00:60", "120000"] {
        assert_eq!(
            base().with_origination_time(time).unwrap_err().kind(),
            ErrorKind::InvalidValue,
            "{time}"
        );
    }
    for history in ["bad\0history", "non-ascii-é"] {
        assert_eq!(
            base().with_coding_history(history).unwrap_err().kind(),
            ErrorKind::InvalidValue
        );
    }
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
    let path = ruviform_test_support::test_tmp_dir()
        .join(format!("rf-wav-append-{}.wav", std::process::id()));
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
