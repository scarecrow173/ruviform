//! Independent RF64 fixtures and writer/readback interoperability.
#![cfg(feature = "rf64-read")]
use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};
use ruviform_io_wav::{
    BextTimeReference, Rf64PcmReader as Reader, WavMuxer, WavOutputSpec, WavWriteOptions,
};
use ruviform_media_core::{Fact, StreamId, TickTimestamp};
use ruviform_media_io::{ErrorKind, Muxer, Packet, PacketFlags};
use std::io::{Cursor, Error, Read, Result, Seek, SeekFrom};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
fn header(floating: bool, frames: u64, meta: bool) -> Vec<u8> {
    let align = if floating { 8 } else { 1 };
    let bytes = frames * align;
    let riff = 72 + bytes + (bytes & 1) + 610 * u64::from(meta);
    let mut b = b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0".to_vec();
    for n in [riff, bytes, frames] {
        b.extend_from_slice(&n.to_le_bytes());
    }
    b.extend_from_slice(b"\0\0\0\0fmt \x10\0\0\0");
    b.extend_from_slice(if floating {
        b"\x03\0\x02\0\x00\x77\x01\0\0\xb8\x0b\0\x08\0\x20\0"
    } else {
        b"\x01\0\x01\0\x00\x77\x01\0\x00\x77\x01\0\x01\0\x08\0"
    });
    if meta {
        b.extend_from_slice(b"bext\x5a\x02\0\0");
        let mut body = [0; 602];
        body[338..346].copy_from_slice(&4_294_967_313u64.to_le_bytes());
        b.extend_from_slice(&body);
    }
    b.extend_from_slice(b"data\xff\xff\xff\xff");
    b
}
fn fixture(float: bool, meta: bool) -> Vec<u8> {
    let mut b = header(float, 3, meta);
    if float {
        b.extend(0..24u8);
    } else {
        b.extend_from_slice(&[10, 20, 30, 0]);
    }
    b
}
#[test]
fn rf64_stereo_s16_large_time_reference_roundtrips_through_reader() {
    let info = WavOutputSpec {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::S16,
    }
    .stream_info();
    let reference = BextTimeReference {
        samples_since_midnight: 4_294_967_313,
    };
    let options = WavWriteOptions::rf64().with_bext_time_reference(reference);
    let data = vec![0x11; 480 * 4];
    let mut muxer = WavMuxer::with_options(Cursor::new(Vec::new()), &[info], options).unwrap();
    muxer
        .write_packet(Packet {
            stream: StreamId(0),
            index: 0,
            pts: None,
            dts: None,
            duration: None,
            trim_start: 0,
            trim_end: 0,
            flags: PacketFlags::KEYFRAME,
            data: data.clone(),
        })
        .unwrap();
    let receipt = muxer.finalize().unwrap();
    assert_eq!(
        (receipt.total_frames, receipt.total_bytes),
        (480, data.len() as u64)
    );
    let bytes = muxer.into_sink().into_inner();
    let mut reader = Reader::open(Cursor::new(bytes), data.len()).unwrap();
    let facts = reader.facts();
    assert_eq!(
        (
            facts.data_size,
            facts.sample_count,
            facts.frames,
            facts.format.sample_rate.get(),
            facts.format.layout,
            facts.format.sample_format
        ),
        (
            data.len() as u64,
            480,
            480,
            48_000,
            ChannelLayout::Stereo,
            SampleFormat::S16
        )
    );
    assert_eq!(facts.bext.get().unwrap().reference, reference);
    assert_eq!(reader.read_packet().unwrap().unwrap().data, data);
    assert!(reader.read_packet().unwrap().is_none());
}
#[test]
fn raw_pcm_and_timing_do_not_depend_on_a_decoder() {
    for (float, meta, size) in [(true, false, 104), (false, false, 84), (true, true, 714)] {
        let b = fixture(float, meta);
        assert_eq!(b.len(), size);
        let align = if float { 8 } else { 1 };
        let pcm = &b[size - if float { 24 } else { 4 }..];
        let mut cursor = Cursor::new([&[9, 9][..], &b].concat());
        cursor.set_position(2);
        let mut r = Reader::open(cursor, align * 2 + usize::from(float)).unwrap();
        let facts = r.facts();
        assert_eq!(
            (
                facts.start,
                facts.frames,
                facts.sample_count,
                facts.format.sample_rate.get()
            ),
            (2, 3, 3, 96_000)
        );
        if meta {
            assert_eq!(
                facts.bext.get().unwrap().reference.samples_since_midnight,
                4_294_967_313
            );
        } else {
            assert_eq!(facts.bext, Fact::NotDeclared);
        }
        let packet = r.read_packet().unwrap().unwrap();
        assert_eq!(
            (
                packet.stream,
                packet.index,
                packet.pts,
                packet.dts,
                packet.duration
            ),
            (
                StreamId(0),
                0,
                Some(TickTimestamp::derived(0)),
                packet.pts,
                Some(2)
            )
        );
        assert_eq!(packet.data, &pcm[..align * 2]);
        let packet = r.read_packet().unwrap().unwrap();
        assert_eq!(
            (packet.index, packet.pts, packet.duration),
            (1, Some(TickTimestamp::derived(2)), Some(1))
        );
        assert_eq!(packet.data, &pcm[align * 2..align * 3]);
        assert!(r.read_packet().unwrap().is_none());
        assert!(r.read_packet().unwrap().is_none());
        r.seek_frame(1).unwrap();
        assert!(r.seek_frame(4).is_err());
        let packet = r.read_packet().unwrap().unwrap();
        assert_eq!(
            (packet.index, packet.pts),
            (0, Some(TickTimestamp::derived(1)))
        );
        assert_eq!(packet.data, &pcm[align..align * 3]);
        r.seek_frame(3).unwrap();
        assert!(r.read_packet().unwrap().is_none());
    }
}
#[test]
fn declarations_and_limits_are_checked() {
    let bytes = fixture(true, false);
    let kind = |b: Vec<u8>, limit| Reader::open(Cursor::new(b), limit).unwrap_err().kind();
    for budget in [0, 7] {
        assert_eq!(kind(bytes.clone(), budget), ErrorKind::InvalidValue);
    }
    for length in [0, 4, 8, 21, 48, 60, 80, 103] {
        assert_eq!(kind(bytes[..length].to_vec(), 32), ErrorKind::UnexpectedEos);
    }
    for at in [4, 12, 28, 36, 44, 48, 64, 68, 76] {
        let mut b = bytes.clone();
        b[at] ^= 1;
        assert_eq!(kind(b, 100), ErrorKind::InvalidData, "offset {at}");
    }
    let mut b = bytes.clone();
    b[20..28].fill(255);
    assert_eq!(kind(b, 100), ErrorKind::TimeOverflow);
    let mut b = bytes.clone();
    b[56] = 6;
    assert_eq!(kind(b, 100), ErrorKind::Unsupported);
    let mut b = bytes;
    b[36..44].fill(0);
    let r = Reader::open(Cursor::new(b), 8).unwrap();
    assert_eq!((r.facts().sample_count, r.facts().frames), (0, 3));
}
struct Sparse {
    prefix: Cursor<Vec<u8>>,
    bytes: Arc<AtomicUsize>,
    fail_read: bool,
    fail_seek: bool,
}
impl Seek for Sparse {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        if self.fail_seek {
            return Err(Error::other("seek"));
        }
        if pos == SeekFrom::End(0) {
            return self.prefix.seek(SeekFrom::Start(80 + (1 << 32)));
        }
        self.prefix.seek(pos)
    }
}
impl Read for Sparse {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        self.bytes.fetch_add(b.len(), Relaxed);
        let pos = self.prefix.position();
        if pos < 80 {
            return self.prefix.read(b);
        }
        if self.fail_read {
            self.fail_read = false;
            self.prefix.set_position(pos + 1);
            return Err(Error::other("read"));
        }
        assert_eq!(pos, 72 + (1 << 32));
        b.fill(0x55);
        self.prefix.set_position(pos + b.len() as u64);
        Ok(b.len())
    }
}
#[test]
fn sparse_four_gib_seek_and_retry_after_failed_read() {
    let bytes = Arc::new(AtomicUsize::default());
    let src = |fail_seek| Sparse {
        prefix: Cursor::new(header(true, 1 << 29, false)),
        bytes: bytes.clone(),
        fail_seek,
        fail_read: true,
    };
    assert!(matches!(Reader::open(src(true),8),Err(e) if e.kind()==ErrorKind::Io));
    assert!(matches!(Reader::open(src(false),7),Err(e) if e.kind()==ErrorKind::InvalidValue));
    let mut r = Reader::open(src(false), 8).unwrap();
    assert_eq!(bytes.load(Relaxed), 160);
    let last = (1 << 29) - 1;
    r.seek_frame(last).unwrap();
    assert_eq!(r.read_packet().unwrap_err().kind(), ErrorKind::Io);
    let p = r.read_packet().unwrap().unwrap();
    assert_eq!(p.data, [0x55; 8]);
    assert_eq!(
        (p.index, p.pts),
        (0, Some(TickTimestamp::derived(536_870_911)))
    );
    assert!(r.read_packet().unwrap().is_none());
    assert_eq!(bytes.load(Relaxed), 176);
}

fn extended(mask: u32) -> Vec<u8> {
    let mut b = header(true, 1, false);
    b.truncate(52);
    b[20..28].copy_from_slice(&120u64.to_le_bytes());
    b[28..36].copy_from_slice(&24u64.to_le_bytes());
    b.extend_from_slice(
        b"\x28\0\0\0\xfe\xff\x06\0\x80\xbb\0\0\0\x94\x11\0\x18\0\x20\0\x16\0\x18\0",
    );
    b.extend_from_slice(&mask.to_le_bytes());
    b.extend_from_slice(b"\x01\0\0\0\0\0\x10\0\x80\0\0\xaa\0\x38\x9b\x71data\xff\xff\xff\xff");
    for sample in [-8_388_608i32, -1, 0, 1, 257, 8_388_607] {
        b.extend_from_slice(&(sample << 8).to_le_bytes());
    }
    assert_eq!(b.len(), 128);
    b
}

#[test]
fn extended_rf64_preserves_interleaved_storage() {
    for (mask, mapped) in [(0x3f, 0x3f), (0x60f, 207)] {
        let b = extended(mask);
        let mut r = Reader::open(Cursor::new(b.clone()), 24).unwrap();
        assert_eq!(r.facts().format.layout.speaker_mask().bits(), mapped);
        assert_eq!(r.facts().frames, 1);
        assert_eq!(r.read_packet().unwrap().unwrap().data, &b[104..]);
        assert!(r.read_packet().unwrap().is_none());
    }
}

#[test]
fn ambiguous_roles_and_nonpcm_preserve_evidence_only() {
    use ruviform_io_wav::observe_rf64_format;
    use ruviform_media_io::{OrderStatus, Subformat};
    for (mask, order) in [
        (0, OrderStatus::Unspecified),
        (3, OrderStatus::Conflict),
        (0x8000_001f, OrderStatus::UnsupportedBits),
    ] {
        let mut c = Cursor::new(extended(mask));
        let (_, ext) = observe_rf64_format(&mut c).unwrap();
        assert_eq!(c.position(), 0);
        let e = ext.get().unwrap();
        assert_eq!(
            (e.order, e.channel_mask, e.container_bits, e.valid_bits),
            (order, mask, 32, 24)
        );
        assert_eq!(
            e.declared_layout().unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        assert_eq!(
            Reader::open(c, 24).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
    }
    let mut b = extended(63);
    b[95] ^= 1;
    let mut c = Cursor::new(b);
    let (_, ext) = observe_rf64_format(&mut c).unwrap();
    let e = ext.get().unwrap();
    assert_eq!(e.kind, Subformat::Other);
    assert_eq!(e.raw_guid_le[15], 0x70);
    assert_eq!(
        Reader::open(c, 24).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn extensible_profile_checks_before_any_audio_read() {
    use ruviform_audio_core::SampleFormat;
    use ruviform_io_wav::observe_rf64_format;
    for (at, value) in [
        (52, 39),
        (72, 21),
        (72, 65535),
        (74, 0),
        (74, 33),
        (68, 8),
        (64, 1),
    ] {
        let mut b = extended(63);
        b[at..at + 2].copy_from_slice(&u16::to_le_bytes(value));
        let mut c = Cursor::new(b);
        assert_eq!(
            observe_rf64_format(&mut c).unwrap().1,
            Fact::Malformed,
            "offset {at}"
        );
        assert_eq!(
            Reader::open(c, 24).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
    let mut b = extended(63);
    b[80] = 3;
    assert_eq!(
        Reader::open(Cursor::new(b.clone()), 24).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    b[74] = 32;
    let r = Reader::open(Cursor::new(b.clone()), 24).unwrap();
    assert_eq!(r.facts().format.sample_format, SampleFormat::F32);
    b[58] = 3;
    b[70] = 64;
    b[74] = 64;
    b[76] = 7;
    let r = Reader::open(Cursor::new(b.clone()), 24).unwrap();
    assert_eq!(r.facts().format.sample_format, SampleFormat::F64);
    b.truncate(95);
    assert_eq!(
        Reader::open(Cursor::new(b), 24).unwrap_err().kind(),
        ErrorKind::UnexpectedEos
    );
}

#[test]
fn fmt_skips_large_odd_extensions_instead_of_reading_them() {
    use ruviform_media_io::WavFormat;
    let mut b = extended(63);
    b[72..74].copy_from_slice(&u16::MAX.to_le_bytes());
    let f = WavFormat::from_fmt16(b[56..72].try_into().unwrap());
    let mut extra = Cursor::new(&b[72..96]);
    assert!(
        f.read_extensible_fmt(&mut extra, u64::MAX)
            .unwrap()
            .get()
            .is_some()
    );
    assert_eq!(extra.position(), 24);
    // 18 + 65535 bytes of fmt and one pad byte. The pad is not part of cbSize.
    b[52..56].copy_from_slice(&65553u32.to_le_bytes());
    b.splice(96..96, std::iter::repeat_n(0x7f, 65514));
    let size = u64::try_from(b.len() - 8).unwrap();
    b[20..28].copy_from_slice(&size.to_le_bytes());
    let mut r = Reader::open(Cursor::new(b.clone()), 24).unwrap();
    assert_eq!(r.facts().data_start, 65_618);
    assert_eq!(r.read_packet().unwrap().unwrap().data, &b[65_618..]);
}

#[test]
fn sealed_readback_needs_no_send_or_path_reopen() {
    use ruviform_io_file::StagedFile;
    use std::io::Write;

    fn still_send<T: Send>() {}
    still_send::<Reader<Cursor<Vec<u8>>>>();

    let destination = ruviform_test_support::test_tmp_dir()
        .join(format!("rf64-borrow-{}-test.wav", std::process::id()));
    assert!(!destination.exists());
    let mut stage = StagedFile::create(&destination).unwrap();
    stage.write_all(&fixture(true, true)).unwrap();
    let mut sealed = stage.seal();
    {
        // ReadbackFile holds a non-Send borrow of the staged OS object.
        let mut borrow = sealed.open_readback().unwrap();
        let (format, _) = ruviform_io_wav::observe_rf64_format(&mut borrow).unwrap();
        assert_eq!(format.channels, 2);
        borrow.rewind().unwrap();
        let mut r = Reader::open(borrow.reader(), 16).unwrap();
        assert_eq!(r.facts().data_size, 24);
        assert_eq!(r.facts().sample_count, 3);
        assert_eq!(
            r.facts()
                .bext
                .get()
                .unwrap()
                .reference
                .samples_since_midnight,
            4_294_967_313
        );
        assert_eq!(
            r.read_packet().unwrap().unwrap().data,
            (0..16u8).collect::<Vec<_>>()
        );
        assert_eq!(
            r.read_packet().unwrap().unwrap().data,
            (16..24u8).collect::<Vec<_>>()
        );
        assert!(r.read_packet().unwrap().is_none());
        r.seek_frame(2).unwrap();
        assert_eq!(
            r.read_packet().unwrap().unwrap().data,
            (16..24u8).collect::<Vec<_>>()
        );
    }
    sealed.abort().unwrap();
    assert!(!destination.exists());
}
