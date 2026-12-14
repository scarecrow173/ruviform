#![cfg(feature = "codec-symphonia")]

use ruviform::media::{codec::symphonia, io::CodecId};

#[test]
fn generic_capabilities_are_not_the_explicit_opus_factory() {
    let caps = symphonia::capabilities();
    assert!(caps.can_demux() && caps.can_decode(CodecId::Pcm));
    assert!(!caps.can_decode(CodecId::Opus));
    // Another workspace package may also enable the owner's AAC feature.
    #[cfg(feature = "codec-aac")]
    assert!(caps.can_decode(CodecId::Aac));
}

#[cfg(feature = "codec-opus")]
#[test]
fn explicit_opus_decodes_raw_frames_only_for_the_selected_stream() {
    use ruviform::media::{
        codec::symphonia::{OpusCanonicalDecoder, UntrimmedOpusDemuxer},
        io::{DecodeMode, Decoder, Demuxer, ErrorKind, Frame, Packet, PacketFlags, StreamId},
    };

    fn supports_demux<T: Demuxer>() {}
    supports_demux::<UntrimmedOpusDemuxer>();
    let stream = StreamId(3);
    let head = b"OpusHead\x01\x01\x38\x01\x44\xac\0\0\0\0\0";
    assert_eq!(
        OpusCanonicalDecoder::new_untrimmed(stream, DecodeMode::Native, head)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Unsupported
    );
    let mut decoder =
        OpusCanonicalDecoder::new_untrimmed(stream, DecodeMode::Canonical, head).unwrap();
    let silence = |stream| Packet {
        stream,
        index: 0,
        pts: None,
        dts: None,
        duration: None,
        trim_start: 312,
        trim_end: 0,
        flags: PacketFlags::NONE,
        data: vec![0xf8, 0xff, 0xfe],
    };
    assert!(decoder.send_packet(silence(StreamId(4))).is_err());
    assert!(decoder.receive_frame().unwrap().is_none());
    decoder.send_packet(silence(stream)).unwrap();
    let Some(Frame::Audio(frame)) = decoder.receive_frame().unwrap() else {
        panic!("expected one canonical frame");
    };
    // A 20 ms packet has 960 samples at 48 kHz, including all priming samples.
    assert_eq!(frame.buffer().sample_rate().get(), 48_000);
    assert_eq!(frame.buffer().frames(), 960);
    assert!(decoder.receive_frame().unwrap().is_none());
    decoder.drain().unwrap();
}
