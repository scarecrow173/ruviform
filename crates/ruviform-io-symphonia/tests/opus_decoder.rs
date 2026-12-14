//! Explicit factory only; no fixture files or system encoder needed.
#![cfg(feature = "opus-decode")]

use opus_codec::{Application, Channels, Encoder};
use ruviform_io_symphonia::{OpusCanonicalDecoder as Decoder48, capabilities};
use ruviform_media_core::{MediaDuration, MediaTime, MediaTimestamp, StreamId, TimeBase};
use ruviform_media_io::{
    AudioFrame, CodecId, DecodeMode, Decoder, ErrorKind, Frame, Packet, PacketFlags,
};

fn head(ch: u8, gain: i16) -> [u8; 19] {
    let mut h = *b"OpusHead\x01\x01\x38\x01\x44\xac\0\0\0\0\0";
    h[9] = ch;
    h[16..18].copy_from_slice(&gain.to_le_bytes());
    h
}
fn decoder(ch: u8, gain: i16) -> Decoder48 {
    Decoder48::new_untrimmed(StreamId(4), DecodeMode::Canonical, &head(ch, gain)).unwrap()
}
fn packet(index: u64, data: Vec<u8>) -> Packet {
    Packet {
        stream: StreamId(4),
        index,
        pts: None,
        dts: None,
        duration: None,
        trim_start: 312,
        trim_end: 648,
        flags: PacketFlags::NONE,
        data,
    }
}
fn tone(channels: Channels, frames: usize) -> Vec<u8> {
    let mut samples = Vec::new();
    for n in 0..frames {
        let t = f32::from(u16::try_from(n).unwrap()) * std::f32::consts::TAU / 48000.;
        samples.push(0.2 * (t * 440.).sin());
        if channels == Channels::Stereo {
            samples.push(0.2 * (t * 880.).sin());
        }
    }
    Encoder::new(48000, channels, Application::Audio)
        .unwrap()
        .encode_vec_float(&samples, 1275)
        .unwrap()
}
fn get(d: &mut Decoder48) -> AudioFrame {
    let Some(Frame::Audio(frame)) = d.receive_frame().unwrap() else {
        panic!("one canonical frame expected")
    };
    assert!(d.receive_frame().unwrap().is_none());
    frame
}

#[test]
fn only_the_explicit_canonical_factory_accepts_opus() {
    assert!(!capabilities().can_decode(CodecId::Opus));
    assert!(Decoder48::can_decode(CodecId::Opus, DecodeMode::Canonical));
    assert!(!Decoder48::can_decode(CodecId::Opus, DecodeMode::Native));
    assert_eq!(
        Decoder48::new_untrimmed(StreamId(4), DecodeMode::Native, &head(1, 0))
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Unsupported
    );
    let mut h = head(1, 0);
    h[18] = 1;
    assert!(Decoder48::new_untrimmed(StreamId(4), DecodeMode::Canonical, &h).is_err());
    let two = [head(1, 0), head(1, 0)].concat();
    assert!(Decoder48::new_untrimmed(StreamId(4), DecodeMode::Canonical, &two).is_err());
}

#[test]
fn duration_is_raw_and_not_the_original_input_rate() {
    for channels in [Channels::Mono, Channels::Stereo] {
        let mut d = decoder(if channels == Channels::Mono { 1 } else { 2 }, 0);
        assert_eq!(d.head().input_rate, 44100);
        let mut cursor = 0;
        for (ordinal, n) in [120, 960, 2880, 5760].into_iter().enumerate() {
            let data = if n == 5760 {
                [vec![0xfb, 6], [0xff, 0xfe].repeat(6)].concat()
            } else {
                tone(channels, n)
            };
            d.send_packet(packet(u64::try_from(ordinal).unwrap(), data))
                .unwrap();
            let frame = get(&mut d);
            let b = frame.buffer();
            assert_eq!(
                (b.sample_rate().get(), b.frames(), b.channels()),
                (48000, n, usize::from(d.head().channels))
            );
            let base = TimeBase::sample_rate(48000).unwrap();
            assert_eq!(
                frame.pts(),
                MediaTimestamp::derived(MediaTime::new(cursor, base))
            );
            let count = i64::try_from(n).unwrap();
            assert_eq!(frame.duration(), Some(MediaDuration::new(count, base)));
            cursor += count;
            if channels == Channels::Stereo && n == 960 {
                assert_ne!(b.channel(0), b.channel(1));
            }
        }
    }
}
#[test]
fn signed_header_gain_is_applied_exactly_once_before_and_after_reset() {
    let p = packet(0, tone(Channels::Mono, 960));
    let mut base = decoder(1, 0);
    base.send_packet(p.clone()).unwrap();
    let reference = get(&mut base);
    let samples = reference.buffer().channel(0).unwrap();
    assert!(samples.iter().any(|x| x.abs() > 0.1));
    for gain in [-256i16, 256] {
        let mut d = decoder(1, gain);
        for _ in 0..2 {
            d.send_packet(p.clone()).unwrap();
            let got = get(&mut d);
            let scale = 10.0_f32.powf(f32::from(gain) / (20. * 256.));
            for (a, b) in samples.iter().zip(got.buffer().channel(0).unwrap()) {
                assert!((a * scale - b).abs() < 0.0001);
            }
            d.flush().unwrap();
        }
    }
}
#[test]
fn malformed_or_wrong_track_never_becomes_concealed_pcm() {
    let mut d = decoder(1, 0);
    let p = packet(0, vec![0xf8, 0xff, 0xfe]);
    let mut wrong = p.clone();
    wrong.stream = StreamId(5);
    let mut bad = p.clone();
    bad.flags = PacketFlags::CORRUPT;
    for missing in [vec![0xf8], vec![0xf8, 0], vec![0xfa, 1, 0, 0xff, 0xfe]] {
        assert_eq!(
            d.send_packet(packet(0, missing)).unwrap_err().kind(),
            ErrorKind::Unsupported
        );
        assert!(d.receive_frame().unwrap().is_none());
    }
    for rejected in [
        wrong,
        bad,
        packet(0, vec![]),
        packet(0, vec![0xfb, 0x82, 88, 0]),
        packet(0, vec![255; 65537]),
    ] {
        assert_eq!(
            d.send_packet(rejected).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(d.receive_frame().unwrap().is_none());
    }
    d.send_packet(p.clone()).unwrap();
    assert!(d.send_packet(p.clone()).is_err());
    get(&mut d);
    assert!(d.send_packet(packet(2, p.data.clone())).is_err());
    d.send_packet(packet(1, p.data.clone())).unwrap();
    d.flush().unwrap();
    assert!(d.receive_frame().unwrap().is_none());
    d.send_packet(p.clone()).unwrap();
    d.drain().unwrap();
    assert_eq!(get(&mut d).pts().time.value(), 0);
    assert!(d.send_packet(p).is_err());
}
