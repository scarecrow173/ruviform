//! Independent byte-level oracle. No f32 conversion, no decoder normalization.
use ruviform_audio_core::SampleRate;
use ruviform_io_file::StagedFile;
use ruviform_io_wav::NativeF64WavWriter as Writer;
use ruviform_media_core::MediaDuration;
use ruviform_media_io::ErrorKind;
use std::io::{Cursor, Error, Read, Result, Seek, SeekFrom, Write};
fn rate() -> SampleRate {
    SampleRate::new(48_000).unwrap()
}
fn out() -> Cursor<Vec<u8>> {
    Cursor::new(vec![])
}
#[test]
fn golden_header_and_exact_nonfinite_and_finite_payloads() {
    let words = [
        0,
        1 << 63,
        1,
        (1.0 + f64::EPSILON).to_bits(),
        (-2.0f64).to_bits(),
        f64::INFINITY.to_bits(),
        f64::NEG_INFINITY.to_bits(),
        0x7ff8_0000_0000_0042,
        0x7ff8_0000_0000_0055,
        0x7ff0_0000_0000_0001,
        f64::MAX.to_bits(),
        2,
    ];
    let samples = words.map(f64::from_bits).repeat(100);
    for n in [1u16, 2, 3, 6] {
        let mut w = Writer::new(out(), n, rate()).unwrap();
        w.write_interleaved(&samples).unwrap();
        let (bytes, receipt) = w.finish().unwrap();
        assert_eq!(bytes.position(), 9644);
        let frames = 1200 / u64::from(n);
        assert_eq!(
            (
                receipt.total_frames,
                receipt.total_bytes,
                receipt.first_pts_ticks
            ),
            (frames, 9600, None)
        );
        assert_eq!(
            receipt.duration,
            MediaDuration::new(i64::try_from(frames).unwrap(), rate().time_base())
        );
        let b = bytes.into_inner();
        assert_eq!(&b[..22], b"RIFF\xa4\x25\0\0WAVEfmt \x10\0\0\0\x03\0");
        assert_eq!(&b[22..24], &n.to_le_bytes());
        assert_eq!(&b[24..28], &48_000u32.to_le_bytes());
        assert_eq!(&b[28..32], &(384_000 * u32::from(n)).to_le_bytes());
        assert_eq!(&b[32..34], &(8 * n).to_le_bytes());
        assert_eq!(&b[34..44], b"\x40\0data\x80\x25\0\0");
        for (i, s) in b[44..].as_chunks::<8>().0.iter().enumerate() {
            assert_eq!(u64::from_le_bytes(*s), words[i % words.len()]);
        }
        let mut w = Writer::new(out(), n, rate()).unwrap();
        if n > 1 {
            assert_eq!(
                w.write_interleaved(&[0.0]).unwrap_err().kind(),
                ErrorKind::InvalidValue
            );
        }
        for block in samples.chunks(12) {
            w.write_interleaved(block).unwrap();
        }
        assert_eq!(w.finish().unwrap().0.into_inner(), b);
    }
}
#[test]
fn invalid_geometry_does_not_write_and_empty_is_valid() {
    for (n, r) in [
        (0, rate()),
        (8192, rate()),
        (1, SampleRate::new(u32::MAX).unwrap()),
    ] {
        let mut sink = out();
        assert_eq!(
            Writer::new(&mut sink, n, r).unwrap_err().kind(),
            ErrorKind::InvalidValue
        );
        assert_eq!(sink.into_inner(), [] as [u8; 0]);
    }
    let mut sink = Cursor::new(vec![9]);
    assert_eq!(
        Writer::new(&mut sink, 1, rate()).unwrap_err().kind(),
        ErrorKind::InvalidValue
    );
    assert_eq!(sink.into_inner(), [9]);
    let mut w = Writer::new(out(), 1, rate()).unwrap();
    w.write_interleaved(&[]).unwrap();
    let (s, r) = w.finish().unwrap();
    assert_eq!(r.total_frames, 0);
    assert_eq!(s.into_inner(),b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x03\0\x01\0\x80\xbb\0\0\0\xdc\x05\0\x08\0\x40\0data\0\0\0\0");
}
#[derive(Debug)]
struct Failing {
    inner: Cursor<Vec<u8>>,
    mode: u8,
}
impl Write for Failing {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        if self.mode == 0 && self.inner.position() == 47 {
            self.mode = 9;
            return Err(Error::other("payload"));
        }
        self.inner.write(
            &b[..b
                .len()
                .min(if self.inner.position() == 44 { 3 } else { 47 })],
        )
    }
    fn flush(&mut self) -> Result<()> {
        if self.mode == 2 {
            return Err(Error::other("flush"));
        }
        Ok(())
    }
}
impl Seek for Failing {
    fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
        if self.mode == 1 && pos == SeekFrom::Start(40) {
            return Err(Error::other("backpatch"));
        }
        self.inner.seek(pos)
    }
}
#[test]
fn partial_write_seek_and_flush_are_terminal() {
    for mode in 0..3 {
        let mut w = Writer::new(Failing { inner: out(), mode }, 1, rate()).unwrap();
        if mode == 0 {
            assert_eq!(
                w.write_interleaved(&[0.0]).unwrap_err().kind(),
                ErrorKind::Io
            );
            assert!(w.write_interleaved(&[1.0]).is_err());
            assert!(w.finish().is_err());
        } else {
            assert_eq!(w.finish().unwrap_err().kind(), ErrorKind::Io);
        }
    }
}
#[test]
fn staged_readback_without_publication_preserves_old_destination() {
    let base =
        ruviform_test_support::test_tmp_dir().join(format!("rf-native-f64-{}", std::process::id()));
    std::fs::create_dir(&base).unwrap();
    let path = base.join("out.wav");
    std::fs::write(&path, b"old").unwrap();
    {
        let mut staged = StagedFile::create(&path).unwrap();
        let mut w = Writer::new(&mut staged, 1, rate()).unwrap();
        w.write_interleaved(&[-0.0]).unwrap();
        let (_, r) = w.finish().unwrap();
        assert_eq!(r.total_frames, 1);
        let mut sealed = staged.seal();
        let mut b = vec![];
        sealed.open_readback().unwrap().read_to_end(&mut b).unwrap();
        assert_eq!(&b[44..], &(-0.0f64).to_le_bytes());
    }
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(base).unwrap();
}
