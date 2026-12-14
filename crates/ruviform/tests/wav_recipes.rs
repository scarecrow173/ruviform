//! In-memory examples only. Finalizing a sink does not publish it.
#![cfg(any(feature = "codec-wav", feature = "codec-rf64-read"))]
use ruviform::media::{codec::wav, io::ErrorKind};
use std::io::Cursor;

#[cfg(feature = "codec-rf64-read")]
#[test]
fn read_rf64_without_a_writer_or_decoder() {
    // Independent 8-bit mono fixture: ds64 reports two frames and no table.
    let mut bytes = b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0".to_vec();
    for size in [74_u64, 2, 2] {
        bytes.extend_from_slice(&size.to_le_bytes());
    }
    bytes.extend_from_slice(b"\0\0\0\0fmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(b"\x80\xbb\0\0\x80\xbb\0\0\x01\0\x08\0data\xff\xff\xff\xff\x03\x04");
    let source = || Cursor::new(bytes.as_slice());
    assert_eq!(
        wav::Rf64PcmReader::open(source(), 0).unwrap_err().kind(),
        ErrorKind::InvalidValue
    );
    let mut reader = wav::Rf64PcmReader::open(source(), 1).unwrap();
    let facts: &wav::Rf64Facts = reader.facts();
    assert_eq!((facts.frames, facts.format.sample_rate.get()), (2, 48_000));
    reader.seek_frame(1).unwrap();
    assert_eq!(reader.read_packet().unwrap().unwrap().data, [4]);
    assert!(reader.read_packet().unwrap().is_none());
    assert!(reader.seek_frame(3).is_err());
    assert!(wav::Rf64PcmReader::open(Cursor::new(&bytes[..81]), 1).is_err());
}

#[cfg(feature = "codec-wav")]
#[test]
fn plan_before_writing_and_finalize_explicit_rf64() {
    use ruviform::{
        audio::{ChannelLayout, SampleFormat, SampleRate},
        media::{
            io::{Packet, PacketFlags},
            writer::Muxer,
        },
    };
    let info = wav::WavOutputSpec {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
    .stream_info();
    let frames = 1 << 29; // 4 GiB of data, not allocated.
    let classic = wav::WavWriteOptions::classic();
    assert_eq!(
        wav::plan_wav(&info, frames, &classic).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    let options = wav::WavWriteOptions::rf64();
    let plan: wav::WavSizePlan = wav::plan_wav(&info, frames, &options).unwrap();
    assert_eq!(plan.container, wav::WavContainer::Rf64);
    assert_eq!(plan.data_bytes, 1 << 32);

    let stream = info.stream.id;
    let mut mux = wav::WavMuxer::with_options(Cursor::new(Vec::new()), &[info], options).unwrap();
    mux.write_packet(Packet {
        stream,
        index: 0,
        pts: None,
        dts: None,
        duration: Some(1),
        trim_start: 0,
        trim_end: 0,
        flags: PacketFlags::KEYFRAME,
        data: vec![0; 8],
    })
    .unwrap();
    let receipt = mux.finalize().unwrap();
    assert_eq!((receipt.total_frames, receipt.total_bytes), (1, 8));
    let bytes = mux.into_sink().into_inner();
    assert_eq!(&bytes[..4], b"RF64");
    assert_eq!(&bytes[28..36], &8_u64.to_le_bytes());
    #[cfg(feature = "codec-rf64-read")]
    {
        let mut reader = wav::Rf64PcmReader::open(Cursor::new(bytes), 8).unwrap();
        assert_eq!(reader.read_packet().unwrap().unwrap().data, [0; 8]);
        assert!(reader.read_packet().unwrap().is_none());
    }
}

#[cfg(all(feature = "codec-wav", feature = "codec-symphonia"))]
#[test]
fn native_riff_preserves_samples_through_seek_and_decode() {
    use ruviform::{
        audio::{SampleFormat, SampleRate},
        media::{
            codec::symphonia::open_demuxer,
            io::{CodecId, DecodeMode, Demuxer, Frame},
            time::MediaTime,
        },
    };
    let rate = SampleRate::new(48_000).unwrap();
    let input = [1.0 + 2_f64.powi(-40), -2.0, 0.25];
    let mut writer = wav::NativeF64WavWriter::new(Cursor::new(Vec::new()), 1, rate).unwrap();
    writer.write_interleaved(&input).unwrap();
    let (sink, receipt) = writer.finish().unwrap();
    assert_eq!(receipt.total_frames, 3);

    let mut source = open_demuxer(Cursor::new(sink.into_inner())).unwrap();
    let stream = source
        .streams()
        .iter()
        .find(|s| s.codec.codec == CodecId::Pcm)
        .unwrap()
        .stream
        .id;
    let mut decoder = Demuxer::make_decoder(&source, stream, DecodeMode::Native).unwrap();
    source.seek(MediaTime::new(0, rate.time_base())).unwrap();
    decoder.flush().unwrap();
    let mut observed = Vec::new();
    let mut receive = |decoder: &mut dyn ruviform::media::io::Decoder| {
        while let Some(frame) = decoder.receive_frame().unwrap() {
            let Frame::NativeAudio(audio) = frame else {
                panic!("expected native PCM")
            };
            assert_eq!(audio.format().sample_format, SampleFormat::F64);
            assert!(!audio.is_lossy());
            observed.extend(audio.samples().iter().map(|x| x.to_bits()));
        }
    };
    while let Some(packet) = source.read_packet().unwrap() {
        if packet.stream == stream {
            decoder.send_packet(packet).unwrap();
            receive(&mut *decoder);
        }
    }
    decoder.drain().unwrap();
    receive(&mut *decoder);
    assert_eq!(observed, input.map(f64::to_bits));
}
