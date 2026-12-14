//! Indexed seek must reproduce the exact suffix of ordinary multiplex order.
use ruviform_io_avi::{
    AviDemuxer, open_demuxer, open_demuxer_with_avi_observation, open_video_indexed,
};
use ruviform_media_core::{Fact, MediaTime, StreamId, TimeBase};
use ruviform_media_io::{Demuxer, ErrorKind, Packet};
use std::{
    io::{Cursor, Error, Read, Result, Seek, SeekFrom},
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
    for k in 1..=3 {
        for (id, body) in [
            (b"00wb", &[0; 640][..]),
            (b"01db", &[0, 0, k, 0, 0, k, 0, 0][..]),
        ] {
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
fn indexed(b: Vec<u8>) -> ruviform_media_io::Result<AviDemuxer> {
    open_video_indexed(Cursor::new(b), StreamId(1))
}
fn ms(t: i64) -> MediaTime {
    MediaTime::new(t, TimeBase::new(1, 1000).unwrap())
}
fn packets(d: &mut AviDemuxer) -> Vec<Packet> {
    let mut ps = vec![];
    while let Some(p) = d.read_packet().unwrap() {
        ps.push(p);
    }
    ps
}
#[test]
fn all_landings_match_the_unmodified_suffix() {
    let bytes = avi();
    assert_eq!(bytes.len(), 2420);
    assert_eq!(&bytes[320..324], b"movi");
    assert_eq!(&bytes[2316..2320], b"idx1");
    let mut plain = open_demuxer(Cursor::new(bytes.clone())).unwrap();
    let mut observed = open_demuxer_with_avi_observation(Cursor::new(bytes.clone())).unwrap();
    let expected = packets(&mut plain);
    assert_eq!(packets(&mut observed), expected);
    let mut d = indexed(bytes).unwrap();
    assert_eq!(d.seekable(), Fact::Known(()));
    assert_eq!(packets(&mut d), expected);
    for t in [0, 1, 2, 3, 39, 40, 41, 79, 80, 81, 119, 0, 119, 40] {
        d.seek(ms(t)).unwrap();
        for bad in [-1, 120] {
            assert_eq!(d.seek(ms(bad)).unwrap_err().kind(), ErrorKind::InvalidValue);
        }
        let index = usize::try_from(t / 40).unwrap() * 2 + 1;
        assert_eq!(packets(&mut d), expected[index..]);
    }
    d.seek(ms(40)).unwrap();
    let video = d.read_packet().unwrap().unwrap();
    let audio = d.read_packet().unwrap().unwrap();
    assert_eq!(
        (
            video.index,
            video.pts.unwrap().ticks,
            audio.index,
            audio.pts.unwrap().ticks
        ),
        (1, 1, 2, 640)
    );
}
#[test]
fn no_origin_guess_or_partially_verified_index() {
    for row in 0..6 {
        for field in [0, 8, 12] {
            let mut b = avi();
            b[2324 + row * 16 + field] ^= 1;
            assert_eq!(indexed(b).err().unwrap().kind(), ErrorKind::InvalidData);
        }
    }
    let mut b = avi();
    b[2324 + 16 + 4] = 0;
    assert_eq!(indexed(b).err().unwrap().kind(), ErrorKind::InvalidData);
    let mut b = avi();
    for row in 0..6 {
        b[2332 + row * 16] -= 4;
    }
    assert_eq!(indexed(b).err().unwrap().kind(), ErrorKind::Unsupported);
    let mut b = avi();
    b.truncate(2316);
    b[4..8].copy_from_slice(&2308u32.to_le_bytes());
    assert_eq!(indexed(b).err().unwrap().kind(), ErrorKind::Unsupported);
    assert_eq!(
        open_video_indexed(Cursor::new(avi()), StreamId(0))
            .err()
            .unwrap()
            .kind(),
        ErrorKind::InvalidValue
    );
}
struct Fails {
    inner: Cursor<Vec<u8>>,
    errors: Arc<AtomicUsize>,
}
impl Read for Fails {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        self.inner.read(b)
    }
}
impl Seek for Fails {
    fn seek(&mut self, p: SeekFrom) -> Result<u64> {
        let n = self.errors.load(Relaxed);
        if n > 0 {
            self.errors.store(n - 1, Relaxed);
            self.inner.set_position(42);
            return Err(Error::other("interrupted movement"));
        }
        self.inner.seek(p)
    }
}
#[test]
fn failed_seek_restores_both_reader_and_state_or_latches_io() {
    for n in [1, 2] {
        let errors = Arc::new(AtomicUsize::new(0));
        let mut d = open_video_indexed(
            Fails {
                inner: Cursor::new(avi()),
                errors: errors.clone(),
            },
            StreamId(1),
        )
        .unwrap();
        let first = d.read_packet().unwrap().unwrap();
        assert_eq!(first.stream, StreamId(0));
        errors.store(n, Relaxed);
        assert_eq!(d.seek(ms(80)).unwrap_err().kind(), ErrorKind::Io);
        if n == 1 {
            let video = d.read_packet().unwrap().unwrap();
            assert_eq!((video.stream, video.index), (StreamId(1), 0));
        } else {
            assert_eq!(d.read_packet().unwrap_err().kind(), ErrorKind::Io);
            assert_eq!(d.seek(ms(0)).unwrap_err().kind(), ErrorKind::Io);
        }
    }
}

#[test]
fn classic_only_even_when_movi_and_idx_are_consistent() {
    let mut extended = avi();
    extended[24..28].copy_from_slice(b"indx");
    assert_eq!(
        indexed(extended).err().unwrap().kind(),
        ErrorKind::Unsupported
    );
    let mut trailing = avi();
    trailing.extend(chunk(b"RIFF", b"AVIX"));
    assert_eq!(
        indexed(trailing).err().unwrap().kind(),
        ErrorKind::Unsupported
    );
}
