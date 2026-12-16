//! Generated-fixture coverage for `ruviform-io-avi`: a minimal AVI
//! writer (same chunk grammar the `AudioLens` `al-testkit` builder
//! produces) plus demux/decode/capability assertions through the
//! `ruviform-media-io` boundary.
// The byte-writer is fixture plumbing: fixed-width field casts are the
// point of the RIFF grammar it serializes.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::similar_names,
    clippy::trivially_copy_pass_by_ref
)]

use ruviform_io_avi::{capabilities, open_demuxer};
use ruviform_media_core::{Fact, StreamKind, TimestampProvenance};
use ruviform_media_io::Features;
use ruviform_media_io::{
    CodecFormat, CodecId, CodecTag, ContainerFormat, Decoder, Demuxer, ErrorKind, Frame,
    PacketFlags,
};
use ruviform_video_core::{PixelFormat, VideoPictureOrigin};

// ---------- generated AVI fixture ----------

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    put_u32(out, body.len() as u32);
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

fn list(out: &mut Vec<u8>, ty: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(b"LIST");
    put_u32(out, (body.len() + 4) as u32);
    out.extend_from_slice(ty);
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

#[allow(clippy::too_many_arguments)]
fn strh(
    fcc: &[u8; 4],
    scale: u32,
    rate: u32,
    start: u32,
    length: u32,
    sample_size: u32,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(fcc);
    body.extend_from_slice(fcc); // fccHandler — reuse the type code
    put_u32(&mut body, 0); // dwFlags
    put_u16(&mut body, 0); // wPriority
    put_u16(&mut body, 0); // wLanguage
    put_u32(&mut body, 0); // dwInitialFrames
    put_u32(&mut body, scale);
    put_u32(&mut body, rate);
    put_u32(&mut body, start);
    put_u32(&mut body, length);
    put_u32(&mut body, 0); // dwSuggestedBufferSize
    put_u32(&mut body, 0xFFFF_FFFF); // dwQuality
    put_u32(&mut body, sample_size);
    body.extend_from_slice(&[0u8; 16]); // rcFrame
    body
}

fn waveformatex(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
    let bytes_per = u32::from(bits / 8);
    let mut body = Vec::new();
    put_u16(&mut body, tag);
    put_u16(&mut body, channels);
    put_u32(&mut body, rate);
    put_u32(&mut body, rate * bytes_per * u32::from(channels)); // avg bytes/sec
    put_u16(&mut body, (bytes_per * u32::from(channels)) as u16); // block align
    put_u16(&mut body, bits);
    put_u16(&mut body, 0); // cbSize
    body
}

fn bitmapinfo(width: i32, height: i32, bpp: u16, compression: u32) -> Vec<u8> {
    let mut body = Vec::new();
    put_u32(&mut body, 40); // biSize
    body.extend_from_slice(&width.to_le_bytes());
    body.extend_from_slice(&height.to_le_bytes());
    put_u16(&mut body, 1); // biPlanes
    put_u16(&mut body, bpp);
    put_u32(&mut body, compression);
    put_u32(&mut body, 0); // biSizeImage
    put_u32(&mut body, 0); // biXPelsPerMeter
    put_u32(&mut body, 0); // biYPelsPerMeter
    put_u32(&mut body, 0); // biClrUsed
    put_u32(&mut body, 0); // biClrImportant
    body
}

fn strl(strh_body: &[u8], strf_body: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    chunk(&mut body, b"strh", strh_body);
    chunk(&mut body, b"strf", strf_body);
    body
}

/// Builds `RIFF AVI ` with `hdrl` + `movi` from per-stream headers and
/// an ordered movi chunk list `[(id, body)]`.
fn write_avi(strls: &[Vec<u8>], movi: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut hdrl = Vec::new();
    for s in strls {
        list(&mut hdrl, b"strl", s);
    }
    let mut movi_body = Vec::new();
    for (id, body) in movi {
        chunk(&mut movi_body, id, body);
    }
    let mut riff_body = Vec::new();
    list(&mut riff_body, b"hdrl", &hdrl);
    list(&mut riff_body, b"movi", &movi_body);
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    put_u32(&mut out, (riff_body.len() + 4) as u32);
    out.extend_from_slice(b"AVI ");
    out.extend_from_slice(&riff_body);
    if riff_body.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// 2×2 24bpp bottom-up DIB body: bottom row red, top row blue.
fn dib_2x2() -> Vec<u8> {
    let stride = 8; // 2 px * 3 bpp aligned to 4
    let mut body = vec![0u8; stride * 2];
    // bottom-up: first stored row = bottom = red (BGR)
    body[0..3].copy_from_slice(&[0, 0, 255]);
    body[3..6].copy_from_slice(&[0, 0, 255]);
    // second stored row = top = blue
    body[stride..stride + 3].copy_from_slice(&[255, 0, 0]);
    body[stride + 3..stride + 6].copy_from_slice(&[255, 0, 0]);
    body
}

fn av_audio_video() -> Vec<u8> {
    let vids = strl(&strh(b"vids", 1, 30, 0, 3, 0), &bitmapinfo(2, 2, 24, 0));
    let auds = strl(
        &strh(b"auds", 4, 192_000, 0, 16, 4),
        &waveformatex(1, 2, 48_000, 16),
    );
    let movi: Vec<([u8; 4], Vec<u8>)> = vec![
        (*b"00db", dib_2x2()),
        (*b"01wb", vec![1, 0, 2, 0, 3, 0, 4, 0]),
        (*b"00db", dib_2x2()),
        (*b"01wb", vec![5, 0, 6, 0, 7, 0, 8, 0]),
        (*b"00db", Vec::new()), // drop frame
    ];
    write_avi(&[vids, auds], &movi)
}

fn packets(demuxer: &mut AviDemuxerAlias) -> Vec<ruviform_media_io::Packet> {
    let mut out = Vec::new();
    while let Some(packet) = demuxer.read_packet().unwrap() {
        out.push(packet);
    }
    out
}

type AviDemuxerAlias = ruviform_io_avi::AviDemuxer;

// ---------- capability / probe ----------

#[test]
fn capability_table_declares_avi_scope() {
    let caps = capabilities();
    assert!(caps.functions.contains(Features::DEMUX));
    assert!(caps.functions.contains(Features::DECODE));
    assert!(caps.functions.contains(Features::NATIVE_AUDIO));
    assert!(!caps.functions.contains(Features::MUX));
    assert!(caps.decode_codecs.contains(&CodecId::Pcm));
    assert!(caps.decode_codecs.contains(&CodecId::Uncompressed));
}

#[test]
fn probe_enumerates_streams_with_declared_facts() {
    let demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    assert_eq!(demuxer.container().format, ContainerFormat::Avi);
    let streams = demuxer.streams();
    assert_eq!(streams.len(), 2);

    let video = &streams[0];
    assert_eq!(video.stream.kind, StreamKind::Video);
    assert_eq!(video.codec.codec, CodecId::Uncompressed);
    assert_eq!(video.facts.codec_tag, Some(CodecTag::FourCc([0, 0, 0, 0])));
    assert_eq!(video.facts.decodable, Fact::Known(()));
    assert_eq!(video.facts.declared_units, Fact::Known(3));
    assert_eq!(video.facts.start, Fact::Known(0));
    let vf = video.facts.video.unwrap();
    assert_eq!(vf.width, Some(2));
    assert_eq!(vf.height, Some(2));
    assert_eq!(
        vf.nominal_frame_rate.unwrap(),
        ruviform_media_core::FrameRate::new(30, 1).unwrap()
    );
    match video.codec.format {
        CodecFormat::Video(v) => {
            assert_eq!(v.width, 2);
            assert_eq!(v.format, PixelFormat::Rgba8);
        }
        _ => panic!("expected video codec format"),
    }
    // Native BGR encoding is inexpressible → Unsupported, not a relabel.
    assert_eq!(video.codec.native_format, Fact::Unsupported);
    assert_eq!(
        video.stream.time_base,
        Fact::Known(ruviform_media_core::TimeBase::new(1, 30).unwrap())
    );

    let audio = &streams[1];
    assert_eq!(audio.stream.kind, StreamKind::Audio);
    assert_eq!(audio.codec.codec, CodecId::Pcm);
    assert_eq!(audio.facts.codec_tag, Some(CodecTag::Numeric(1)));
    assert_eq!(audio.facts.decodable, Fact::Known(()));
    assert_eq!(audio.facts.declared_units, Fact::Known(16));
    match audio.codec.native_format {
        Fact::Known(CodecFormat::Audio(f)) => {
            assert_eq!(f.sample_format, ruviform_audio_core::SampleFormat::S16);
            assert_eq!(f.sample_rate.get(), 48_000);
        }
        _ => panic!("expected native audio format"),
    }
}

#[test]
fn packets_carry_derived_ticks_and_ordinals() {
    let mut demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let packets = packets(&mut demuxer);
    assert_eq!(packets.len(), 5);
    // Interleaved container order, per-stream ordinals, derived ticks.
    let video_ticks: Vec<i64> = packets
        .iter()
        .filter(|p| p.stream.0 == 0)
        .map(|p| p.pts.unwrap().ticks)
        .collect();
    assert_eq!(video_ticks, [0, 1, 2]);
    let audio_ticks: Vec<i64> = packets
        .iter()
        .filter(|p| p.stream.0 == 1)
        .map(|p| p.pts.unwrap().ticks)
        .collect();
    // 8 body bytes * scale 4 / sample_size 4 = 8 ticks per wb chunk.
    assert_eq!(audio_ticks, [0, 8]);
    for packet in &packets {
        assert_eq!(packet.pts.unwrap().provenance, TimestampProvenance::Derived);
        assert_eq!(packet.dts, packet.pts);
        assert_eq!(
            packet.duration,
            Some(if packet.stream.0 == 0 { 1 } else { 8 })
        );
        if packet.stream.0 == 0 {
            assert!(packet.flags.contains(PacketFlags::KEYFRAME));
        }
    }
    assert_eq!(packets[0].index, 0);
    assert_eq!(packets[2].index, 1);
    assert_eq!(packets[4].index, 2); // the zero-length drop chunk emits
    assert_eq!(packets[4].data, [] as [u8; 0]);
    assert_eq!(packets[0].data, dib_2x2());
}

// ---------- decode ----------

#[test]
fn audio_decode_canonical_and_native() {
    let mut demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let mut canonical = demuxer
        .make_decoder(ruviform_media_core::StreamId(1))
        .unwrap();
    let mut native = demuxer
        .make_native_decoder(ruviform_media_core::StreamId(1))
        .unwrap();

    while let Some(packet) = demuxer.read_packet().unwrap() {
        if packet.stream.0 != 1 {
            continue;
        }
        canonical.send_packet(packet.clone()).unwrap();
        native.send_packet(packet).unwrap();
        let Frame::Audio(frame) = canonical.receive_frame().unwrap().unwrap() else {
            panic!("expected canonical audio frame");
        };
        assert_eq!(frame.pts().provenance, TimestampProvenance::Derived);
        let buffer = frame.buffer();
        assert_eq!(buffer.channels(), 2);
        // s16 samples 1..8 normalized to /32768.
        let expect_l = [
            1.0f32 / 32768.0,
            3.0 / 32768.0,
            5.0 / 32768.0,
            7.0 / 32768.0,
        ];
        let expect_r = [
            2.0f32 / 32768.0,
            4.0 / 32768.0,
            6.0 / 32768.0,
            8.0 / 32768.0,
        ];
        if frame.pts().time.value() == 0 {
            assert_eq!(buffer.channel(0).unwrap(), &expect_l[..2]);
            assert_eq!(buffer.channel(1).unwrap(), &expect_r[..2]);
        } else {
            assert_eq!(buffer.channel(0).unwrap(), &expect_l[2..]);
            assert_eq!(buffer.channel(1).unwrap(), &expect_r[2..]);
        }

        let Frame::NativeAudio(native_frame) = native.receive_frame().unwrap().unwrap() else {
            panic!("expected native audio frame");
        };
        assert_eq!(
            native_frame.format().sample_format,
            ruviform_audio_core::SampleFormat::S16
        );
        assert_eq!(
            native_frame.transforms(),
            &[ruviform_media_io::PcmTransform::IntegerWidenedToF64]
        );
        let s = native_frame.samples();
        if native_frame.pts().ticks == 0 {
            assert_eq!(s, &[1.0, 2.0, 3.0, 4.0]);
        } else {
            assert_eq!(s, &[5.0, 6.0, 7.0, 8.0]);
        }
    }
}

#[test]
fn video_decode_swizzles_flips_and_repeats_drops() {
    use ruviform_media_core::{MediaTime, TimeBase};

    let mut demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let mut decoder = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .unwrap();
    let mut frames = Vec::new();
    while let Some(packet) = demuxer.read_packet().unwrap() {
        if packet.stream.0 != 0 {
            continue;
        }
        decoder.send_packet(packet).unwrap();
        while let Some(frame) = decoder.receive_frame().unwrap() {
            frames.push(frame);
        }
    }
    assert_eq!(frames.len(), 3);
    let base = TimeBase::new(1, 30).unwrap();
    for (i, frame) in frames.iter().enumerate() {
        let Frame::Video(v) = frame else {
            panic!("expected video frame")
        };
        assert_eq!(v.format(), PixelFormat::Rgba8);
        assert_eq!((v.width(), v.height()), (2, 2));
        assert_eq!(v.pts().value(), i as i64); // base 1/30 → tick = frame index
        assert_eq!(v.pts().base(), base);
        assert_eq!(v.duration().unwrap().value(), 1);
        let observed = v.presentation_observation().unwrap();
        assert_eq!(observed.timestamp.time, v.pts());
        assert_eq!(observed.timestamp.provenance, TimestampProvenance::Derived);
        assert_eq!(
            observed.origin,
            if i == 2 {
                VideoPictureOrigin::Repeated {
                    original_pts: MediaTime::new(1, base),
                }
            } else {
                VideoPictureOrigin::Decoded
            }
        );
        let plane = v.plane(0).unwrap();
        // top row = blue (RGBA), bottom row = red.
        assert_eq!(plane.row(0).unwrap()[0..4], [0, 0, 255, 255]);
        assert_eq!(plane.row(1).unwrap()[0..4], [255, 0, 0, 255]);
    }
    let (Frame::Video(original), Frame::Video(repeat)) = (&frames[1], &frames[2]) else {
        panic!("expected video presentations");
    };
    assert!(std::ptr::eq(
        original.plane(0).unwrap().row(0).unwrap(),
        repeat.plane(0).unwrap().row(0).unwrap(),
    ));
}

#[test]
fn leading_gap_and_flush_produce_no_fake_picture_and_repeats_keep_first_origin() {
    use ruviform_media_core::{MediaTime, TimeBase};

    let vids = strl(&strh(b"vids", 1, 30, 0, 5, 0), &bitmapinfo(2, 2, 24, 0));
    let mut changed = dib_2x2();
    changed[8] = 64;
    let movi = [
        (*b"00db", vec![]),
        (*b"00db", dib_2x2()),
        (*b"00db", vec![]),
        (*b"00dc", vec![]),
        (*b"00db", changed),
    ];
    let mut demuxer = open_demuxer(std::io::Cursor::new(write_avi(&[vids], &movi))).unwrap();
    let mut decoder = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .unwrap();
    let packets = packets(&mut demuxer);
    assert_eq!(packets.len(), 5);
    let base = TimeBase::new(1, 30).unwrap();

    decoder.send_packet(packets[0].clone()).unwrap();
    assert!(decoder.receive_frame().unwrap().is_none());
    for (packet, tick) in packets[1..].iter().zip(1..=4) {
        decoder.send_packet(packet.clone()).unwrap();
        let Some(Frame::Video(frame)) = decoder.receive_frame().unwrap() else {
            panic!("expected the presentation at tick {tick}");
        };
        let observed = frame.presentation_observation().unwrap();
        assert_eq!(observed.timestamp.time, MediaTime::new(tick, base));
        assert_eq!(observed.timestamp.provenance, TimestampProvenance::Derived);
        let expected = match tick {
            2 | 3 => VideoPictureOrigin::Repeated {
                original_pts: MediaTime::new(1, base),
            },
            _ => VideoPictureOrigin::Decoded,
        };
        assert_eq!(observed.origin, expected);
        assert!(decoder.receive_frame().unwrap().is_none());
    }

    decoder.flush().unwrap();
    // No history after flush: the same real drop packet cannot repeat an
    // image from the previous decode run.
    decoder.send_packet(packets[2].clone()).unwrap();
    assert!(decoder.receive_frame().unwrap().is_none());
    decoder.send_packet(packets[4].clone()).unwrap();
    let Some(Frame::Video(frame)) = decoder.receive_frame().unwrap() else {
        panic!("expected a fresh decode after flush");
    };
    assert_eq!(frame.pts(), MediaTime::new(4, base));
    assert_eq!(
        frame.presentation_observation().unwrap().origin,
        VideoPictureOrigin::Decoded
    );
    assert_eq!(
        frame.plane(0).unwrap().row(0).unwrap()[..4],
        [0, 0, 64, 255]
    );
}

#[test]
fn missing_packet_pts_stays_estimated_even_when_the_decode_tick_matches_cfr() {
    use ruviform_media_core::{MediaTime, TimeBase};

    let mut demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let mut decoder = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .unwrap();
    let base = TimeBase::new(1, 30).unwrap();
    for (mut packet, tick) in packets(&mut demuxer)
        .into_iter()
        .filter(|packet| packet.stream.0 == 0)
        .take(2)
        .zip(0..)
    {
        assert_eq!(packet.pts.unwrap().ticks, tick);
        if tick == 1 {
            packet.pts = None;
        }
        decoder.send_packet(packet).unwrap();
        let Some(Frame::Video(frame)) = decoder.receive_frame().unwrap() else {
            panic!("expected the original picture at tick {tick}");
        };
        let observed = frame.presentation_observation().unwrap();
        assert_eq!(observed.timestamp.time, MediaTime::new(tick, base));
        assert_eq!(observed.origin, VideoPictureOrigin::Decoded);
        assert_eq!(
            observed.timestamp.provenance,
            if tick == 0 {
                TimestampProvenance::Derived
            } else {
                TimestampProvenance::Estimated
            }
        );
    }
}

// ---------- explicit unsupported / malformed ----------

#[test]
fn compressed_video_reports_unsupported_not_decodable() {
    let vids = strl(
        &strh(b"vids", 1, 30, 0, 1, 0),
        &bitmapinfo(2, 2, 24, u32::from_le_bytes(*b"MJPG")),
    );
    let movi: Vec<([u8; 4], Vec<u8>)> = vec![(*b"00dc", vec![0xAA; 16])];
    let mut demuxer = open_demuxer(std::io::Cursor::new(write_avi(&[vids], &movi))).unwrap();
    let info = &demuxer.streams()[0];
    assert_eq!(info.codec.codec, CodecId::Mjpeg);
    assert_eq!(info.facts.codec_tag, Some(CodecTag::FourCc(*b"MJPG")));
    assert_eq!(info.facts.decodable, Fact::Unsupported);
    let err = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    // Packets still demux with their raw payload and derived ticks.
    let packet = demuxer.read_packet().unwrap().unwrap();
    assert_eq!(packet.data, vec![0xAA; 16]);
    assert_eq!(packet.flags, PacketFlags::NONE);
}

#[test]
fn unsupported_audio_tag_reports_unsupported() {
    // wFormatTag 0x0055 = MP3 — declared, not decodable.
    let mut strf = waveformatex(0x0055, 2, 48_000, 16);
    strf[12] = 1; // block_align 1 — still consistent-ish, unsupported anyway
    let auds = strl(&strh(b"auds", 1, 48_000, 0, 4, 1), &strf);
    let movi: Vec<([u8; 4], Vec<u8>)> = vec![(*b"00wb", vec![0; 8])];
    let demuxer = open_demuxer(std::io::Cursor::new(write_avi(&[auds], &movi))).unwrap();
    let info = &demuxer.streams()[0];
    assert_eq!(info.codec.codec, CodecId::Other);
    assert_eq!(info.facts.codec_tag, Some(CodecTag::Numeric(0x0055)));
    assert_eq!(info.facts.decodable, Fact::Unsupported);
    let err = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

#[test]
fn malformed_and_non_avi_fail_explicitly() {
    // Not RIFF at all → capability, not corruption.
    let err = open_demuxer(std::io::Cursor::new(b"NOPE".to_vec()))
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    // RIFF but not AVI.
    let mut not_avi = Vec::new();
    not_avi.extend_from_slice(b"RIFF");
    put_u32(&mut not_avi, 4);
    not_avi.extend_from_slice(b"WAVE");
    let err = open_demuxer(std::io::Cursor::new(not_avi)).err().unwrap();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
    // RIFF size ≠ source length → malformed.
    let mut avi = av_audio_video();
    avi[7] = 0x10; // inflate declared RIFF size
    let err = open_demuxer(std::io::Cursor::new(avi)).err().unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}

#[test]
fn malformed_strf_marks_decodable_malformed() {
    // BITMAPINFOHEADER truncated below 40 bytes.
    let vids = strl(&strh(b"vids", 1, 30, 0, 1, 0), &[1, 2, 3]);
    let movi: Vec<([u8; 4], Vec<u8>)> = vec![(*b"00db", vec![0; 8])];
    let demuxer = open_demuxer(std::io::Cursor::new(write_avi(&[vids], &movi))).unwrap();
    assert_eq!(demuxer.streams()[0].facts.decodable, Fact::Malformed);
    let err = demuxer
        .make_decoder(ruviform_media_core::StreamId(0))
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
}

#[test]
fn seek_reports_unsupported() {
    let mut demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let err = demuxer
        .seek(ruviform_media_core::MediaTime::new(
            0,
            ruviform_media_core::TimeBase::COMMON_90K,
        ))
        .err()
        .unwrap();
    assert_eq!(err.kind(), ErrorKind::Unsupported);
}

/// Non-seekable wrapper — exercises the read-discard skip path.
struct NoSeek(std::io::Cursor<Vec<u8>>);

impl std::io::Read for NoSeek {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

impl std::io::Seek for NoSeek {
    fn seek(&mut self, _pos: std::io::SeekFrom) -> std::io::Result<u64> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no seek",
        ))
    }
}

#[test]
fn non_seekable_source_still_demuxes() {
    let source = NoSeek(std::io::Cursor::new(av_audio_video()));
    let mut demuxer = open_demuxer(source).unwrap();
    let packets = packets(&mut demuxer);
    assert_eq!(packets.len(), 5);
}

// ---------- Issue #197 boundary additions ----------

#[test]
fn boundary_seekable_fact_declares_unsupported() {
    let demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    // AVI seek is not implemented — declared honestly at construction.
    assert_eq!(demuxer.seekable(), Fact::Unsupported);
}

#[test]
fn boundary_make_decoder_dispatches_both_modes() {
    use ruviform_media_io::DecodeMode;

    let demuxer = open_demuxer(std::io::Cursor::new(av_audio_video())).unwrap();
    let streams = demuxer.streams();
    let audio = streams
        .iter()
        .find(|s| s.stream.kind == StreamKind::Audio)
        .unwrap()
        .stream
        .id;

    let _canonical = Demuxer::make_decoder(&demuxer, audio, DecodeMode::Canonical).unwrap();
    let _native = Demuxer::make_decoder(&demuxer, audio, DecodeMode::Native).unwrap();
}

fn observed(b: Vec<u8>) -> AviDemuxerAlias {
    ruviform_io_avi::open_demuxer_with_avi_observation(std::io::Cursor::new(b)).unwrap()
}
fn report(d: &AviDemuxerAlias) -> &ruviform_media_io::AviObservation {
    let Fact::Known(ruviform_media_io::ContainerObservation::Avi(a)) = d.container_observation()
    else {
        panic!()
    };
    a
}
#[test]
fn observation_keeps_nonemitting_chunks_and_byte_remainders() {
    let audio = strl(
        &strh(b"auds", 3, 48000, 2, 5, 4),
        &waveformatex(1, 2, 48000, 16),
    );
    let video = strl(
        &strh(b"vids", 1001, 30000, 0, 3, 0),
        &bitmapinfo(2, -2, 24, 0),
    );
    let b = write_avi(
        &[audio, video],
        &[
            (*b"00wb", vec![1; 2]),
            (*b"01db", dib_2x2()),
            (*b"00xx", vec![0]),
            (*b"JUNK", vec![3]),
            (*b"01pc", vec![0]),
            (*b"99wb", vec![0]),
            (*b"00wb", vec![2; 5]),
            (*b"01dc", vec![]),
        ],
    );
    let mut plain = open_demuxer(std::io::Cursor::new(b.clone())).unwrap();
    let mut d = observed(b.clone());
    let a = report(&d);
    assert_eq!(a.streams.len(), 2);
    assert_eq!(a.chunks.len(), 8);
    assert!(matches!(
        a.streams[1].format,
        Fact::Known(ruviform_media_io::AviStreamFormat::Video { height: -2, .. })
    ));
    for (i, start, advance, ordinal) in [
        (0, 6, 1, Some(0)),
        (2, 7, 1, None),
        (6, 8, 4, Some(1)),
        (1, 0, 1001, Some(0)),
        (4, 1001, 1001, None),
        (7, 2002, 1001, Some(1)),
    ] {
        let row = &a.chunks[i];
        assert_eq!(
            (row.start_tick, row.advance, row.emitted, row.ordinal),
            (
                Fact::Known(start),
                Fact::Known(advance),
                ordinal.is_some(),
                ordinal
            )
        );
        assert_eq!(row.payload.end - row.payload.start, row.size);
        assert_eq!(
            &b[row.header_offset as usize..row.header_offset as usize + 4],
            &row.id
        );
    }
    for i in [3, 5] {
        assert_eq!(a.chunks[i].start_tick, Fact::NotDeclared);
    }
    assert_eq!(d.seekable(), Fact::Unsupported);
    assert_eq!(packets(&mut plain), packets(&mut d));
}
#[test]
fn duplicate_header_and_invalid_clock_are_local() {
    let good = strl(&strh(b"vids", 1, 25, 0, 3, 0), &bitmapinfo(2, 2, 24, 0));
    let mut bad = strl(
        &strh(b"auds", 1, 8000, 0, 3, 2),
        &waveformatex(1, 1, 8000, 16),
    );
    chunk(&mut bad, b"strh", &[1; 12]);
    chunk(&mut bad, b"strf", &[0; 4]);
    let zero = strl(&strh(b"vids", 0, 25, 0, 3, 0), &bitmapinfo(2, 2, 24, 0));
    let d = observed(write_avi(
        &[bad, good, zero],
        &[(*b"01db", dib_2x2()), (*b"02dc", vec![])],
    ));
    let a = report(&d);
    assert_eq!(a.streams[0].header, Fact::Malformed);
    assert_eq!(a.streams[0].format, Fact::Malformed);
    assert_eq!(a.chunks[0].start_tick, Fact::Known(0));
    assert_eq!(a.chunks[1].start_tick, Fact::Malformed);
}
#[test]
fn one_bad_boundary_returns_no_partial_observation() {
    let mut b = av_audio_video();
    let start = b.windows(4).position(|w| w == b"movi").unwrap() + 4;
    b[start + 4..start + 8].fill(0xff);
    let mut d = observed(b);
    assert_eq!(d.container_observation(), Fact::Malformed);
    assert_eq!(d.read_packet().unwrap_err().kind(), ErrorKind::InvalidData);
}
#[test]
fn stream_limit_is_inclusive() {
    for n in [1024, 1025] {
        let d = observed(write_avi(&vec![vec![]; n], &[]));
        if n == 1024 {
            assert_eq!(report(&d).streams.len(), n);
        } else {
            assert_eq!(d.container_observation(), Fact::Unsupported);
        }
    }
}
#[test]
fn nonseek_falls_back_without_consuming_packets() {
    struct Live(std::io::Cursor<Vec<u8>>);
    impl std::io::Read for Live {
        fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
            std::io::Read::read(&mut self.0, b)
        }
    }
    impl std::io::Seek for Live {
        fn seek(&mut self, _: std::io::SeekFrom) -> std::io::Result<u64> {
            Err(std::io::Error::other("stream"))
        }
    }
    let mut live = ruviform_io_avi::open_demuxer_with_avi_observation(Live(std::io::Cursor::new(
        av_audio_video(),
    )))
    .unwrap();
    assert_eq!(live.container_observation(), Fact::Unsupported);
    let mut d = observed(av_audio_video());
    let mut decoder = d.make_decoder(ruviform_media_core::StreamId(0)).unwrap();
    let decoded = packets(&mut d);
    assert_eq!(packets(&mut live), decoded);
    decoder.send_packet(decoded[0].clone()).unwrap();
    assert!(matches!(decoder.receive_frame(), Ok(Some(Frame::Video(_)))));
}
