//! Independent RF64 fixtures; no writer under test participates.
#![cfg(feature = "rf64-read")]
use ruviform_io_wav::Rf64PcmReader as Reader;
use ruviform_media_core::{Fact, StreamId, TickTimestamp};
use ruviform_media_io::ErrorKind;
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
