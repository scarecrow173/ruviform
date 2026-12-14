//! Round-trip verification: PCM WAV written by `ruviform-io-wav`
//! reopened and decoded by `ruviform-io-symphonia` — the acceptance
//! `PoC` for `Issue #191` (AC1, AC3, AC4).

use ruviform_audio_core::{AudioBuffer, BufferSpec, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_test::oracle::{
    PCM_FLOAT_TO_INTEGER_POLICY, PcmByteOrder, PcmIntegerFormat, PcmWordWidth,
    pcm_assert_endian_repacking, pcm_assert_f32_to_f64, pcm_assert_f32_to_integer,
    pcm_assert_f64_to_f32, pcm_assert_transparent_transfer, pcm_describe_f32_bits,
    pcm_describe_f64_bits,
};
use ruviform_audio_test::pcm::{PCM_FLOAT_TO_INT_WITNESS_F32, PCM_WITNESS_F32, PCM_WITNESS_F64};
use ruviform_io_wav::{WavOutputSpec, WavReceipt, make_encoder, open_muxer};
use ruviform_media_core::{MediaTime, MediaTimestamp};
use ruviform_media_io::{
    AudioFrame, Decoder, Demuxer, Encoder, Frame, Muxer, NativeAudioFrame, PcmTransform, StreamInfo,
};
use std::hint::black_box;
use std::io::{self, Cursor, Write};
use std::num::NonZeroU16;

fn spec(rate: u32, layout: ChannelLayout, wire: SampleFormat) -> WavOutputSpec {
    WavOutputSpec {
        sample_rate: SampleRate::new(rate).unwrap(),
        layout,
        sample_format: wire,
    }
}

/// Deterministic per-channel test signal: channel `c`, frame `i` → a
/// bounded value in (-0.75, 0.75) — inside full scale so integer
/// formats exercise real quantization rather than clipping.
// Values stay under 100, so the usize→f32 cast is exact; the lint
// can't see the bound.
#[allow(clippy::cast_precision_loss)]
fn signal(channels: usize, frames: usize) -> Vec<Vec<f32>> {
    (0..channels)
        .map(|channel| {
            (0..frames)
                .map(|i| {
                    let phase = ((i * 7 + channel * 31) % 97) as f32 / 97.0;
                    phase * 1.5 - 0.75
                })
                .collect()
        })
        .collect()
}

fn buffer_of(rate: u32, layout: ChannelLayout, planes: &[Vec<f32>]) -> AudioBuffer {
    let mut buffer = AudioBuffer::new(BufferSpec {
        layout,
        frames: planes[0].len(),
        sample_rate: SampleRate::new(rate).unwrap(),
    });
    for (index, plane) in planes.iter().enumerate() {
        buffer.channel_mut(index).unwrap().copy_from_slice(plane);
    }
    buffer
}

/// Encodes `frames` through `WavEncoder` into `WavMuxer` over an
/// in-memory sink and finalizes — the full
/// `Frame → Packet → container` path.
fn write_wav(info: &StreamInfo, frames: Vec<Frame>) -> (Vec<u8>, WavReceipt) {
    let mut encoder = make_encoder(info).unwrap();
    for frame in frames {
        encoder.send_frame(frame).unwrap();
    }
    encoder.drain().unwrap();

    let sink = Cursor::new(Vec::new());
    let mut muxer = open_muxer(sink, std::slice::from_ref(info)).unwrap();
    while let Some(packet) = encoder.receive_packet().unwrap() {
        muxer.write_packet(packet).unwrap();
    }
    let receipt = muxer.finalize().unwrap();
    (muxer.into_sink().into_inner(), receipt)
}

/// Reopens `bytes` through `ruviform-io-symphonia` and decodes the
/// first stream to canonical `f32` planes.
fn decode_wav(bytes: &[u8]) -> (StreamInfo, usize, usize, Vec<Vec<f32>>) {
    let mut demuxer = ruviform_io_symphonia::open_demuxer(Cursor::new(bytes.to_vec()))
        .expect("written wav must reopen");
    let (info, stream_count) = {
        let streams = demuxer.streams();
        assert_eq!(streams.len(), 1, "wav must carry exactly one stream");
        (streams[0].clone(), streams.len())
    };
    let id = info.stream.id;
    let mut decoder = demuxer.make_decoder(id).expect("wav stream must decode");

    let mut planes: Vec<Vec<f32>> = Vec::new();
    let mut total_frames = 0usize;
    while let Some(packet) = demuxer.read_packet().unwrap() {
        decoder.send_packet(packet).unwrap();
        while let Some(frame) = decoder.receive_frame().unwrap() {
            if let Frame::Audio(audio) = frame {
                let buffer = audio.buffer();
                if planes.is_empty() {
                    planes = vec![Vec::new(); buffer.channels()];
                }
                for (channel, plane) in planes.iter_mut().enumerate() {
                    plane.extend_from_slice(buffer.channel(channel).unwrap());
                }
                total_frames += buffer.frames();
            }
        }
    }
    decoder.drain().unwrap();
    while let Some(frame) = decoder.receive_frame().unwrap() {
        if let Frame::Audio(audio) = frame {
            let buffer = audio.buffer();
            if planes.is_empty() {
                planes = vec![Vec::new(); buffer.channels()];
            }
            for (channel, plane) in planes.iter_mut().enumerate() {
                plane.extend_from_slice(buffer.channel(channel).unwrap());
            }
            total_frames += buffer.frames();
        }
    }
    (info, stream_count, total_frames, planes)
}

/// Maximum per-sample error allowed by the wire format's quantization
/// (one LSB of the destination encoding plus a small epsilon).
fn tolerance(wire: SampleFormat) -> f32 {
    match wire {
        SampleFormat::U8 => 1.0 / 128.0 + 1e-6,
        SampleFormat::S16 => 1.0 / 32768.0 + 1e-6,
        SampleFormat::S24 => 1.0 / 8_388_608.0 + 1e-7,
        SampleFormat::S32 => 1.0 / 2_147_483_648.0 + 1e-8,
        SampleFormat::F32 => 1e-7,
        _ => 1e-6,
    }
}

fn roundtrip(rate: u32, layout: ChannelLayout, wire: SampleFormat, frames: usize) {
    let info = spec(rate, layout, wire).stream_info();
    let channels = layout.channels() as usize;
    let source = signal(channels, frames);
    let buffers = buffer_of(rate, layout, &source);
    let pts = MediaTimestamp::carried(MediaTime::new(
        0,
        SampleRate::new(rate).unwrap().time_base(),
    ));
    let frame = Frame::Audio(AudioFrame::new(buffers, pts));

    let (bytes, receipt) = write_wav(&info, vec![frame]);
    assert_eq!(receipt.total_frames, frames as u64);
    assert_eq!(
        receipt.total_bytes,
        frames as u64 * channels as u64 * u64::from(wire.bits_per_sample()) / 8
    );

    let (decoded_info, stream_count, decoded_frames, planes) = decode_wav(&bytes);
    assert_eq!(stream_count, 1);
    assert_eq!(decoded_frames, frames);
    assert_eq!(planes.len(), channels);

    let tol = tolerance(wire);
    for channel in 0..channels {
        for (index, (&expected, &actual)) in source[channel]
            .iter()
            .zip(planes[channel].iter())
            .enumerate()
        {
            assert!(
                (expected - actual).abs() <= tol,
                "channel {channel} frame {index}: expected {expected}, got {actual} (tol {tol})"
            );
        }
    }
    let _ = decoded_info;
}

#[test]
fn roundtrip_stereo_s16_48k() {
    roundtrip(48_000, ChannelLayout::Stereo, SampleFormat::S16, 4_800);
}

#[test]
fn roundtrip_mono_s24_44k1() {
    roundtrip(44_100, ChannelLayout::Mono, SampleFormat::S24, 4_410);
}

#[test]
fn roundtrip_five_point_one_f32_96k_extensible() {
    roundtrip(
        96_000,
        ChannelLayout::FivePointOne,
        SampleFormat::F32,
        9_600,
    );
}

#[test]
fn roundtrip_stereo_s32_48k() {
    roundtrip(48_000, ChannelLayout::Stereo, SampleFormat::S32, 2_048);
}

#[test]
fn roundtrip_short_file() {
    roundtrip(48_000, ChannelLayout::Stereo, SampleFormat::S16, 7);
}

#[test]
fn zero_frame_file_reopens_empty() {
    let info = spec(48_000, ChannelLayout::Stereo, SampleFormat::S16).stream_info();
    let (bytes, receipt) = write_wav(&info, Vec::new());
    assert_eq!(receipt.total_frames, 0);
    let (_, count, decoded_frames, _) = decode_wav(&bytes);
    assert_eq!(count, 1);
    assert_eq!(decoded_frames, 0);
}

#[test]
fn nan_inf_and_clip_values_follow_declared_policy() {
    // Wire S16: NaN→0, ±Inf→±full scale, |x|>1 saturates.
    let info = spec(48_000, ChannelLayout::Mono, SampleFormat::S16).stream_info();
    let plane = vec![0.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 2.5, -2.5];
    let buffer = buffer_of(48_000, ChannelLayout::Mono, &[plane]);
    let frame = Frame::Audio(AudioFrame::new(
        buffer,
        MediaTimestamp::carried(MediaTime::new(
            0,
            SampleRate::new(48_000).unwrap().time_base(),
        )),
    ));
    let (bytes, _) = write_wav(&info, vec![frame]);
    let (_, _, decoded, planes) = decode_wav(&bytes);
    assert_eq!(decoded, 6);
    let tol = 1.0 / 32768.0 + 1e-4;
    let expected = [0.0_f32, 0.0, 1.0, -1.0, 1.0, -1.0];
    for (index, (&want, &got)) in expected.iter().zip(planes[0].iter()).enumerate() {
        assert!(
            (want - got).abs() <= tol,
            "sample {index}: expected {want}, got {got}"
        );
    }
}

#[test]
fn drain_then_receive_then_none() {
    let info = spec(48_000, ChannelLayout::Stereo, SampleFormat::S16).stream_info();
    let mut encoder = make_encoder(&info).unwrap();
    let planes = signal(2, 8);
    let buffer = buffer_of(48_000, ChannelLayout::Stereo, &planes);
    encoder
        .send_frame(Frame::Audio(AudioFrame::new(
            buffer,
            MediaTimestamp::carried(MediaTime::new(
                0,
                SampleRate::new(48_000).unwrap().time_base(),
            )),
        )))
        .unwrap();
    encoder.drain().unwrap();
    assert!(encoder.receive_packet().unwrap().is_some());
    assert!(encoder.receive_packet().unwrap().is_none());
}

#[test]
fn send_after_drain_is_invalid_data() {
    let info = spec(48_000, ChannelLayout::Stereo, SampleFormat::S16).stream_info();
    let mut encoder = make_encoder(&info).unwrap();
    encoder.drain().unwrap();
    let planes = signal(2, 4);
    let buffer = buffer_of(48_000, ChannelLayout::Stereo, &planes);
    let result = encoder.send_frame(Frame::Audio(AudioFrame::new(
        buffer,
        MediaTimestamp::carried(MediaTime::new(
            0,
            SampleRate::new(48_000).unwrap().time_base(),
        )),
    )));
    assert_eq!(
        result.unwrap_err().kind(),
        ruviform_media_io::ErrorKind::InvalidData
    );
}

const STEREO: NonZeroU16 = NonZeroU16::new(2).unwrap();
const F32_WORD_BYTES: usize = 4;

struct WavPayload<'a> {
    payload: &'a [u8],
    data_size: usize,
    frames: usize,
}

fn le_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn le_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn parse_wav_pcm(bytes: &[u8], wire: SampleFormat, channels: usize, rate: u32) -> WavPayload<'_> {
    assert!(bytes.len() >= 12, "WAV header is incomplete");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(u64::from(le_u32(bytes, 4)) + 8, bytes.len() as u64);

    let mut offset = 12usize;
    let mut saw_fmt = false;
    let mut data: Option<(usize, usize)> = None;
    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = usize::try_from(le_u32(bytes, offset + 4)).unwrap();
        let start = offset + 8;
        let end = start + size;
        assert!(end <= bytes.len(), "chunk extends past RIFF data");
        match id {
            b"fmt " => {
                assert!(!saw_fmt, "duplicate fmt chunk");
                assert_eq!(offset, 12, "fmt must be the first chunk");
                assert_eq!(size, 16, "stereo/mono oracle fixtures use WAVEFORMATEX");
                let want_tag = if wire == SampleFormat::F32 { 3 } else { 1 };
                assert_eq!(le_u16(bytes, start), want_tag);
                assert_eq!(usize::from(le_u16(bytes, start + 2)), channels);
                assert_eq!(le_u32(bytes, start + 4), rate);
                assert_eq!(
                    usize::from(le_u16(bytes, start + 12)),
                    channels * usize::from(wire.bits_per_sample() / 8)
                );
                assert_eq!(le_u16(bytes, start + 14), wire.bits_per_sample());
                saw_fmt = true;
            }
            b"data" => {
                assert!(saw_fmt, "data chunk precedes fmt chunk");
                assert!(data.is_none(), "duplicate data chunk");
                data = Some((start, size));
            }
            other => panic!("unexpected chunk {other:?} in writer output"),
        }
        offset = end + usize::try_from(le_u32(bytes, offset + 4) & 1).unwrap();
    }
    assert_eq!(
        offset,
        bytes.len(),
        "chunk padding or trailing bytes are inconsistent"
    );
    assert!(saw_fmt, "fmt chunk missing");
    let (data_offset, data_size) = data.expect("data chunk missing");
    let block_align = channels * usize::from(wire.bits_per_sample() / 8);
    assert_eq!(data_size % block_align, 0, "data chunk ends mid-frame");
    WavPayload {
        payload: &bytes[data_offset..data_offset + data_size],
        data_size,
        frames: data_size / block_align,
    }
}

fn assert_receipt_and_container<'a>(
    bytes: &'a [u8],
    receipt: &WavReceipt,
    wire: SampleFormat,
    channels: usize,
    rate: u32,
    frames: usize,
) -> WavPayload<'a> {
    let parsed = parse_wav_pcm(bytes, wire, channels, rate);
    assert_eq!(parsed.frames, frames);
    assert_eq!(receipt.total_frames, frames as u64);
    assert_eq!(receipt.total_bytes, parsed.data_size as u64);
    assert_eq!(receipt.total_bytes, parsed.payload.len() as u64);
    parsed
}

fn frame_from_f32_words(words: &[u32], rate: u32, layout: ChannelLayout) -> Frame {
    let channels = layout.channels() as usize;
    assert_eq!(words.len() % channels, 0, "witness ends mid-frame");
    let frames = words.len() / channels;
    let mut planes = vec![Vec::with_capacity(frames); channels];
    for frame in 0..frames {
        for (channel, plane) in planes.iter_mut().enumerate() {
            plane.push(f32::from_bits(words[frame * channels + channel]));
        }
    }
    let buffer = buffer_of(rate, layout, &planes);
    Frame::Audio(AudioFrame::new(
        buffer,
        MediaTimestamp::carried(MediaTime::new(
            0,
            SampleRate::new(rate).unwrap().time_base(),
        )),
    ))
}

fn write_f32_words_wav(words: &[u32], wire: SampleFormat) -> (Vec<u8>, WavReceipt) {
    let rate = 48_000;
    let layout = ChannelLayout::Stereo;
    let info = spec(rate, layout, wire).stream_info();
    write_wav(&info, vec![frame_from_f32_words(words, rate, layout)])
}

fn encode32(words: &[u32], order: PcmByteOrder) -> Vec<u8> {
    words
        .iter()
        .flat_map(|word| match order {
            PcmByteOrder::Little => word.to_le_bytes(),
            _ => word.to_be_bytes(),
        })
        .collect()
}

fn byte_swap_f32_words(bytes: &[u8]) -> Vec<u8> {
    bytes
        .as_chunks::<F32_WORD_BYTES>()
        .0
        .iter()
        .flat_map(|word| word.iter().rev().copied())
        .collect()
}

fn interleaved_bytes_from_planes(planes: &[Vec<f32>]) -> Vec<u8> {
    let channels = planes.len();
    let frames = planes.first().map_or(0, Vec::len);
    let mut out = Vec::with_capacity(frames * channels * F32_WORD_BYTES);
    for frame in 0..frames {
        for plane in planes.iter().take(channels) {
            out.extend_from_slice(&black_box(plane[frame]).to_bits().to_le_bytes());
        }
    }
    out
}

fn f32_mutations(observed: &[u8], order: PcmByteOrder) -> Vec<(&'static str, Vec<u8>)> {
    let mut mutations = vec![
        ("quiet bit", observed.to_vec()),
        ("sign", observed.to_vec()),
        ("payload", observed.to_vec()),
        ("channel order", observed.to_vec()),
        ("frame order", observed.to_vec()),
    ];
    let (high, low, quiet_byte) = match order {
        PcmByteOrder::Little => (3, 0, 2),
        _ => (0, 3, 1),
    };
    mutations[0].1[quiet_byte] ^= 0x40;
    mutations[1].1[high] ^= 0x80;
    mutations[2].1[low] ^= 0x02;
    mutations[3].1[..8].rotate_left(4);
    mutations[4].1[..16].rotate_left(8);
    mutations
}

fn assert_first_word_rejection(result: Result<(), String>, name: &str) {
    let err = result.unwrap_err();
    assert!(err.starts_with("frame 0, channel 0:"), "{name}: {err}");
}

fn decode_wav_native(bytes: &[u8]) -> Vec<NativeAudioFrame> {
    let mut demuxer = ruviform_io_symphonia::open_demuxer(Cursor::new(bytes.to_vec()))
        .expect("written wav must reopen");
    let id = {
        let streams = demuxer.streams();
        assert_eq!(streams.len(), 1, "wav must carry exactly one stream");
        streams[0].stream.id
    };
    let mut decoder = demuxer.make_native_decoder(id).expect("native decoder");
    let mut frames = Vec::new();
    while let Some(packet) = demuxer.read_packet().unwrap() {
        decoder.send_packet(packet).unwrap();
        while let Some(frame) = decoder.receive_frame().unwrap() {
            let Frame::NativeAudio(native) = frame else {
                panic!("native decoder emitted canonical frame")
            };
            frames.push(native);
        }
    }
    decoder.drain().unwrap();
    while let Some(frame) = decoder.receive_frame().unwrap() {
        let Frame::NativeAudio(native) = frame else {
            panic!("native decoder emitted canonical frame")
        };
        frames.push(native);
    }
    frames
}

fn native_samples(frames: &[NativeAudioFrame]) -> Vec<f64> {
    frames
        .iter()
        .flat_map(|frame| frame.samples().iter().copied())
        .collect()
}

fn assert_native_shape(
    frames: &[NativeAudioFrame],
    wire: SampleFormat,
    channels: usize,
    expected_frames: usize,
) {
    let expected_transform = match wire {
        SampleFormat::F32 => PcmTransform::Float32WidenedToF64,
        SampleFormat::U8 | SampleFormat::S16 | SampleFormat::S24 | SampleFormat::S32 => {
            PcmTransform::IntegerWidenedToF64
        }
        _ => unreachable!("unsupported oracle wire format"),
    };
    let mut total_frames = 0usize;
    for frame in frames {
        let format = frame.format();
        assert_eq!(format.sample_format, wire);
        assert_eq!(format.sample_rate.get(), 48_000);
        assert_eq!(format.layout.channels() as usize, channels);
        assert_eq!(frame.samples().len() % channels, 0);
        assert_eq!(
            frame.transforms(),
            std::slice::from_ref(&expected_transform)
        );
        assert!(!frame.is_lossy());
        total_frames += frame.frames();
    }
    assert_eq!(total_frames, expected_frames);
}

fn witness_sha() -> Option<String> {
    std::env::var("RF1171_WITNESS_SHA")
        .or_else(|_| std::env::var("GITHUB_SHA"))
        .ok()
}

fn witness_header(out: &mut impl Write, case: &str, format: &str, frames: usize, channels: usize) {
    if let Some(sha) = witness_sha() {
        writeln!(
            out,
            "rf1171 io-wav witness os={} arch={} sha={sha} case={case} format={format} frames={frames} channels={channels}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )
        .unwrap();
    }
}

fn word_at_le32(bytes: &[u8], sample: usize) -> u32 {
    let offset = sample * 4;
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

#[test]
fn rf1171_f32_wire_write_and_read_transparent_transfer() {
    let (bytes, receipt) = write_f32_words_wav(&PCM_WITNESS_F32, SampleFormat::F32);
    let parsed = assert_receipt_and_container(
        &bytes,
        &receipt,
        SampleFormat::F32,
        2,
        48_000,
        PCM_WITNESS_F32.len() / 2,
    );
    let payload = black_box(parsed.payload);
    let source = encode32(&PCM_WITNESS_F32, PcmByteOrder::Little);
    pcm_assert_transparent_transfer(
        &source,
        payload,
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        STEREO,
    )
    .unwrap();

    let (_, _, decoded_frames, planes) = decode_wav(&bytes);
    assert_eq!(decoded_frames, PCM_WITNESS_F32.len() / 2);
    let roundtrip = interleaved_bytes_from_planes(&planes);
    pcm_assert_transparent_transfer(
        &source,
        black_box(&roundtrip),
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        STEREO,
    )
    .unwrap();

    let big_payload = byte_swap_f32_words(payload);
    pcm_assert_endian_repacking(
        &source,
        &big_payload,
        PcmWordWidth::F32,
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        PcmByteOrder::Big,
        STEREO,
    )
    .unwrap();
    pcm_assert_endian_repacking(
        &big_payload,
        &source,
        PcmWordWidth::F32,
        PcmWordWidth::F32,
        PcmByteOrder::Big,
        PcmByteOrder::Little,
        STEREO,
    )
    .unwrap();
    let big_source = encode32(&PCM_WITNESS_F32, PcmByteOrder::Big);
    let big_observed = black_box(big_source.clone());
    pcm_assert_transparent_transfer(
        &big_source,
        &big_observed,
        PcmWordWidth::F32,
        PcmByteOrder::Big,
        STEREO,
    )
    .unwrap();

    if witness_sha().is_some() {
        let mut out = io::stdout().lock();
        witness_header(
            &mut out,
            "f32-wire-transparent",
            "F32 little-endian RIFF/WAVE",
            8,
            2,
        );
        for (sample, input) in PCM_WITNESS_F32.into_iter().enumerate() {
            writeln!(
                out,
                "sample {sample} frame {} channel {} input {} wire {} roundtrip {} mutations quiet_bit=rejected sign=rejected payload=rejected channel_order=rejected frame_order=rejected endian=accepted",
                sample / 2,
                sample % 2,
                pcm_describe_f32_bits(input),
                pcm_describe_f32_bits(word_at_le32(payload, sample)),
                pcm_describe_f32_bits(word_at_le32(&roundtrip, sample))
            )
            .unwrap();
        }
    }
}

#[test]
fn rf1171_f32_wire_mutations_are_rejected() {
    let (bytes, receipt) = write_f32_words_wav(&PCM_WITNESS_F32, SampleFormat::F32);
    let parsed = assert_receipt_and_container(
        &bytes,
        &receipt,
        SampleFormat::F32,
        2,
        48_000,
        PCM_WITNESS_F32.len() / 2,
    );
    let payload = black_box(parsed.payload);
    let source = encode32(&PCM_WITNESS_F32, PcmByteOrder::Little);
    pcm_assert_transparent_transfer(
        &source,
        payload,
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        STEREO,
    )
    .unwrap();
    for (name, mutated) in f32_mutations(payload, PcmByteOrder::Little) {
        assert_first_word_rejection(
            pcm_assert_transparent_transfer(
                &source,
                &mutated,
                PcmWordWidth::F32,
                PcmByteOrder::Little,
                STEREO,
            ),
            name,
        );
    }

    let big_payload = byte_swap_f32_words(payload);
    pcm_assert_endian_repacking(
        &source,
        &big_payload,
        PcmWordWidth::F32,
        PcmWordWidth::F32,
        PcmByteOrder::Little,
        PcmByteOrder::Big,
        STEREO,
    )
    .unwrap();
    for (name, mutated) in f32_mutations(&big_payload, PcmByteOrder::Big) {
        assert_first_word_rejection(
            pcm_assert_endian_repacking(
                &source,
                &mutated,
                PcmWordWidth::F32,
                PcmWordWidth::F32,
                PcmByteOrder::Little,
                PcmByteOrder::Big,
                STEREO,
            ),
            name,
        );
    }
    let mut broken = big_payload.clone();
    broken[..4].swap(0, 1);
    assert_first_word_rejection(
        pcm_assert_endian_repacking(
            &source,
            &broken,
            PcmWordWidth::F32,
            PcmWordWidth::F32,
            PcmByteOrder::Little,
            PcmByteOrder::Big,
            STEREO,
        ),
        "broken repacking",
    );
    assert!(
        pcm_assert_endian_repacking(
            &source,
            &big_payload,
            PcmWordWidth::F32,
            PcmWordWidth::F64,
            PcmByteOrder::Little,
            PcmByteOrder::Big,
            STEREO,
        )
        .is_err(),
        "width declaration mismatch must fail"
    );
    assert!(
        pcm_assert_endian_repacking(
            &source,
            &big_payload,
            PcmWordWidth::F32,
            PcmWordWidth::F32,
            PcmByteOrder::Little,
            PcmByteOrder::Little,
            STEREO,
        )
        .is_err(),
        "endian declaration inconsistent with the byte repacking must fail"
    );
}

#[test]
fn rf1171_f32_to_f64_native_widening_matches_precision_oracle() {
    let (bytes, receipt) = write_f32_words_wav(&PCM_WITNESS_F32, SampleFormat::F32);
    assert_receipt_and_container(
        &bytes,
        &receipt,
        SampleFormat::F32,
        2,
        48_000,
        PCM_WITNESS_F32.len() / 2,
    );
    let frames = decode_wav_native(&bytes);
    assert_native_shape(&frames, SampleFormat::F32, 2, PCM_WITNESS_F32.len() / 2);
    let samples = native_samples(&frames);
    assert_eq!(samples.len(), PCM_WITNESS_F32.len());
    let observed: Vec<u64> = samples
        .iter()
        .map(|sample| black_box(*sample).to_bits())
        .collect();
    pcm_assert_f32_to_f64(&PCM_WITNESS_F32, &observed).unwrap();

    for nan_sample in 0..4 {
        for replacement in [
            0,
            0x3ff0_0000_0000_0000,
            0x7ff0_0000_0000_0000,
            0xfff0_0000_0000_0000,
        ] {
            let mut mutated = observed.clone();
            mutated[nan_sample] = replacement;
            assert!(
                pcm_assert_f32_to_f64(&PCM_WITNESS_F32, &mutated).is_err(),
                "NaN sample {nan_sample} mutated to {replacement:#x}"
            );
        }
    }
    let mut signed_zero = observed.clone();
    signed_zero[5] = 0;
    assert!(pcm_assert_f32_to_f64(&PCM_WITNESS_F32, &signed_zero).is_err());
    let mut finite = observed.clone();
    finite[12] ^= 1;
    assert!(pcm_assert_f32_to_f64(&PCM_WITNESS_F32, &finite).is_err());

    if witness_sha().is_some() {
        let mut out = io::stdout().lock();
        witness_header(
            &mut out,
            "f32-to-f64-native",
            "F32 WAV native decode widening",
            8,
            2,
        );
        for (sample, (input, output)) in PCM_WITNESS_F32.into_iter().zip(observed).enumerate() {
            writeln!(
                out,
                "sample {sample} frame {} channel {} input {} output {} transform=Float32WidenedToF64 mutations nan_to_zero=rejected nan_to_finite=rejected nan_to_inf=rejected signed_zero=rejected finite_bit=rejected",
                sample / 2,
                sample % 2,
                pcm_describe_f32_bits(input),
                pcm_describe_f64_bits(output)
            )
            .unwrap();
        }
    }
}

const F64_NARROWING_BOUNDARIES: [u64; 14] = [
    0x3ff0_0000_0fff_ffff,
    0x3ff0_0000_1000_0000,
    0x3ff0_0000_1000_0001,
    0x3ff0_0000_3000_0000,
    0x3fff_ffff_f000_0000,
    0x3690_0000_0000_0000,
    0x3690_0000_0000_0001,
    0x36a8_0000_0000_0000,
    0x380f_ffff_dfff_ffff,
    0x380f_ffff_e000_0000,
    0x47ef_ffff_e000_0000,
    0x47ef_ffff_efff_ffff,
    0x47ef_ffff_f000_0000,
    0x7ff0_0000_0000_0000,
];

fn narrowing_inputs() -> Vec<u64> {
    let mut inputs = PCM_WITNESS_F64.to_vec();
    for base in F64_NARROWING_BOUNDARIES {
        inputs.push(base);
        inputs.push(base | (1 << 63));
    }
    inputs
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "native narrowing is the harness operation under observation"
)]
fn native_narrow(bits: u64) -> u32 {
    (f64::from_bits(black_box(bits)) as f32).to_bits()
}

#[test]
fn rf1171_f64_to_f32_harness_narrowing_then_wav_widening() {
    // io-wav accepts canonical f32. This harness-side narrowing is not an
    // F64 wire format and not a product f64 input path.
    let inputs = narrowing_inputs();
    let narrowed: Vec<u32> = inputs.iter().map(|bits| native_narrow(*bits)).collect();
    pcm_assert_f64_to_f32(&inputs, &narrowed).unwrap();

    for nan_sample in 0..4 {
        for replacement in [0, 0x3f80_0000, 0x7f80_0000, 0xff80_0000] {
            let mut mutated = narrowed.clone();
            mutated[nan_sample] = replacement;
            assert!(
                pcm_assert_f64_to_f32(&inputs, &mutated).is_err(),
                "NaN sample {nan_sample} mutated to {replacement:#x}"
            );
        }
    }
    let mut signed_zero = narrowed.clone();
    signed_zero[5] = 0;
    assert!(pcm_assert_f64_to_f32(&inputs, &signed_zero).is_err());
    let mut rounding = narrowed.clone();
    rounding[16] ^= 1;
    assert!(pcm_assert_f64_to_f32(&inputs, &rounding).is_err());

    let (bytes, receipt) = write_f32_words_wav(&narrowed, SampleFormat::F32);
    assert_receipt_and_container(
        &bytes,
        &receipt,
        SampleFormat::F32,
        2,
        48_000,
        narrowed.len() / 2,
    );
    let frames = decode_wav_native(&bytes);
    assert_native_shape(&frames, SampleFormat::F32, 2, narrowed.len() / 2);
    let widened: Vec<u64> = native_samples(&frames)
        .iter()
        .map(|sample| black_box(*sample).to_bits())
        .collect();
    pcm_assert_f32_to_f64(&narrowed, &widened).unwrap();

    if witness_sha().is_some() {
        let mut out = io::stdout().lock();
        witness_header(
            &mut out,
            "f64-to-f32-harness-then-wav",
            "test-local narrowing plus F32 WAV native widening",
            narrowed.len() / 2,
            2,
        );
        for sample in 0..narrowed.len() {
            writeln!(
                out,
                "sample {sample} frame {} channel {} input {} intermediate {} output {} transform=Float32WidenedToF64 mutations nan_to_zero=rejected nan_to_finite=rejected nan_to_inf=rejected signed_zero=rejected rounding_bit=rejected",
                sample / 2,
                sample % 2,
                pcm_describe_f64_bits(inputs[sample]),
                pcm_describe_f32_bits(narrowed[sample]),
                pcm_describe_f64_bits(widened[sample])
            )
            .unwrap();
        }
    }
}

fn integer_format(wire: SampleFormat) -> PcmIntegerFormat {
    match wire {
        SampleFormat::U8 => PcmIntegerFormat::U8,
        SampleFormat::S16 => PcmIntegerFormat::S16,
        SampleFormat::S24 => PcmIntegerFormat::S24,
        SampleFormat::S32 => PcmIntegerFormat::S32,
        _ => unreachable!("not an integer wire format"),
    }
}

fn integer_wire_bytes(wire: SampleFormat) -> usize {
    usize::from(wire.bits_per_sample() / 8)
}

fn decode_integer_wire(payload: &[u8], wire: SampleFormat) -> Vec<i32> {
    match wire {
        SampleFormat::U8 => payload.iter().map(|byte| i32::from(*byte)).collect(),
        SampleFormat::S16 => payload
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| i32::from(i16::from_le_bytes(*bytes)))
            .collect(),
        SampleFormat::S24 => payload
            .as_chunks::<3>()
            .0
            .iter()
            .map(|bytes| {
                i32::from_le_bytes([
                    bytes[0],
                    bytes[1],
                    bytes[2],
                    if bytes[2] & 0x80 == 0 { 0 } else { 0xff },
                ])
            })
            .collect(),
        SampleFormat::S32 => payload
            .as_chunks::<4>()
            .0
            .iter()
            .map(|bytes| i32::from_le_bytes(*bytes))
            .collect(),
        _ => unreachable!("not an integer wire format"),
    }
}

fn wire_word_hex(payload: &[u8], sample: usize, width: usize) -> String {
    let offset = sample * width;
    payload[offset..offset + width]
        .iter()
        .fold(String::new(), |mut out, byte| {
            use std::fmt::Write as _;
            write!(out, "{byte:02x}").unwrap();
            out
        })
}

fn integer_wire_case(wire: SampleFormat) -> (Vec<i32>, Vec<f64>, Vec<u8>) {
    let (bytes, receipt) = write_f32_words_wav(&PCM_FLOAT_TO_INT_WITNESS_F32, wire);
    let parsed = assert_receipt_and_container(
        &bytes,
        &receipt,
        wire,
        2,
        48_000,
        PCM_FLOAT_TO_INT_WITNESS_F32.len() / 2,
    );
    let payload = black_box(parsed.payload);
    let observed = decode_integer_wire(payload, wire);
    pcm_assert_f32_to_integer(
        &PCM_FLOAT_TO_INT_WITNESS_F32,
        &observed,
        integer_format(wire),
        STEREO,
    )
    .unwrap();

    let native_frames = decode_wav_native(&bytes);
    assert_native_shape(
        &native_frames,
        wire,
        2,
        PCM_FLOAT_TO_INT_WITNESS_F32.len() / 2,
    );
    let native = native_samples(&native_frames);
    for (sample, (&code, &native_sample)) in observed.iter().zip(&native).enumerate() {
        let wire_back = if wire == SampleFormat::U8 {
            code - 128
        } else {
            code
        };
        assert_eq!(
            black_box(native_sample).to_bits(),
            f64::from(wire_back).to_bits(),
            "native integer exactness mismatch at sample {sample}"
        );
    }
    (observed, native, payload.to_vec())
}

#[test]
fn rf1171_integer_wire_payloads_match_float_to_integer_oracle() {
    for wire in [
        SampleFormat::U8,
        SampleFormat::S16,
        SampleFormat::S24,
        SampleFormat::S32,
    ] {
        let (observed, native, payload) = integer_wire_case(wire);
        let target = integer_format(wire);
        let mut nan_payload = observed.clone();
        nan_payload[0] += 1;
        assert!(
            pcm_assert_f32_to_integer(&PCM_FLOAT_TO_INT_WITNESS_F32, &nan_payload, target, STEREO,)
                .is_err(),
            "{wire:?}: NaN payload-dependent output must fail"
        );
        let mut rounding = observed.clone();
        rounding[8] += 1;
        assert!(
            pcm_assert_f32_to_integer(&PCM_FLOAT_TO_INT_WITNESS_F32, &rounding, target, STEREO,)
                .is_err(),
            "{wire:?}: rounding mutation must fail"
        );
        let mut clipping = observed.clone();
        clipping[14] = clipping[14].wrapping_sub(1);
        assert!(
            pcm_assert_f32_to_integer(&PCM_FLOAT_TO_INT_WITNESS_F32, &clipping, target, STEREO,)
                .is_err(),
            "{wire:?}: full-scale mutation must fail"
        );
        let mut channel_order = observed.clone();
        channel_order.swap(20, 21);
        assert!(
            pcm_assert_f32_to_integer(
                &PCM_FLOAT_TO_INT_WITNESS_F32,
                &channel_order,
                target,
                STEREO,
            )
            .is_err(),
            "{wire:?}: channel order mutation must fail"
        );

        if witness_sha().is_some() {
            let width = integer_wire_bytes(wire);
            let mut out = io::stdout().lock();
            witness_header(
                &mut out,
                "integer-wire",
                &format!("{wire:?} little-endian RIFF/WAVE"),
                PCM_FLOAT_TO_INT_WITNESS_F32.len() / 2,
                2,
            );
            for sample in 0..observed.len() {
                writeln!(
                    out,
                    "sample {sample} frame {} channel {} input {} wire_word=0x{} wire_code={} native_code={} policy={} mutations nan_payload=rejected rounding=rejected full_scale=rejected channel_order=rejected",
                    sample / 2,
                    sample % 2,
                    pcm_describe_f32_bits(PCM_FLOAT_TO_INT_WITNESS_F32[sample]),
                    wire_word_hex(&payload, sample, width),
                    observed[sample],
                    native[sample],
                    PCM_FLOAT_TO_INTEGER_POLICY
                )
                .unwrap();
            }
        }
    }
}

#[test]
fn extensible_writer_preserves_file_roles_and_independent_impulses() {
    use ruviform_media_core::Fact;
    use ruviform_media_io::{ContainerObservation, Subformat};
    let layout = ChannelLayout::FivePointOne;
    let info = spec(48_000, layout, SampleFormat::S24).stream_info();
    let mut signals = vec![vec![0.; 6]; 6];
    for (c, line) in signals.iter_mut().enumerate() {
        line[c] = 0.5;
    }
    let frame = Frame::Audio(AudioFrame::new(
        buffer_of(48_000, layout, &signals),
        MediaTimestamp::carried(MediaTime::new(
            0,
            SampleRate::new(48_000).unwrap().time_base(),
        )),
    ));
    let (bytes, _) = write_wav(&info, vec![frame]);
    let observed =
        ruviform_io_symphonia::open_demuxer_with_wav_observation(Cursor::new(bytes.clone()))
            .unwrap();
    let Fact::Known(ContainerObservation::Wav(w)) = observed.container_observation() else {
        panic!("missing RIFF facts")
    };
    let e = w.extensible.get().unwrap();
    assert_eq!(
        (e.kind, e.channel_mask, e.valid_bits, e.container_bits),
        (Subformat::Pcm, 63, 24, 24)
    );
    let (_, _, frames, planes) = decode_wav(&bytes);
    assert_eq!(frames, 6);
    assert_eq!(planes, signals);
    for i in 0..6 {
        assert_eq!(e.checked_role(i, layout).unwrap().bits(), 1 << i);
    }
}
