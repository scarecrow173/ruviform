//! Integration tests use the actual WAV encoder, muxer and staged publication.
use ruviform_audio::render::{
    FrameWriteSpec, OutputFacts, RenderError, RenderOutput, write_frames,
};
use ruviform_audio_core::{AudioBuffer, BufferSpec, ChannelLayout, SampleFormat, SampleRate};
use ruviform_exec::{CancellationToken, Progress};
use ruviform_io_file::{Durability, PublishMode, PublishOptions, SealedFile, StagedFile};
use ruviform_io_wav::WavOutputSpec;
use ruviform_media_core::{MediaDuration, MediaTime, MediaTimestamp, StreamId};
use ruviform_media_io::{
    AudioFrame, Encoder, Error as MediaError, ErrorKind, Frame, Muxer, Packet, PacketFlags,
    StreamInfo,
};
use std::{cell::Cell, io::Read};

fn wire() -> WavOutputSpec {
    WavOutputSpec {
        sample_rate: SampleRate::new(48000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}
fn failure() -> MediaError {
    MediaError::from_kind(ErrorKind::InvalidData)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Immediate,
    Delayed,
    Short,
    Extra,
    Gap,
    Empty,
    TooLarge,
    Duration,
    WrongStream,
    PacketLimit,
    InputError,
    Send,
    Receive,
    Write,
    Drain,
    Finish,
    Verify,
    Swap,
    Cancel,
    CancelAfterVerify,
    WrongPacket,
    Trim,
    Corrupt,
    PacketPts,
    Length,
    Zero,
    Missing,
}
struct CheckedEncoder {
    case: Case,
    wav: ruviform_io_wav::WavEncoder,
    drained: bool,
}
impl Encoder for CheckedEncoder {
    fn send_frame(&mut self, frame: Frame) -> Result<(), MediaError> {
        if self.case == Case::Send {
            return Err(failure());
        }
        self.wav.send_frame(frame)
    }
    fn receive_packet(&mut self) -> Result<Option<Packet>, MediaError> {
        if self.case == Case::Delayed && !self.drained {
            return Ok(None);
        }
        let Some(mut p) = self.wav.receive_packet()? else {
            return Ok(None);
        };
        match self.case {
            Case::WrongPacket => p.stream = StreamId(1),
            Case::Trim => p.trim_end = 1,
            Case::Corrupt => p.flags = PacketFlags::CORRUPT,
            Case::PacketPts => p.pts = None,
            Case::Length => p.data.clear(),
            Case::Zero => p.duration = Some(0),
            Case::Missing => return Ok(None),
            Case::Receive => return Err(failure()),
            _ => {}
        }
        Ok(Some(p))
    }
    fn drain(&mut self) -> Result<(), MediaError> {
        assert!(!self.drained);
        self.drained = true;
        if self.case == Case::Drain {
            return Err(failure());
        }
        self.wav.drain()
    }
}

struct CheckedMux<'a> {
    wav: Box<dyn Muxer + 'a>,
    case: Case,
}
impl Muxer for CheckedMux<'_> {
    fn streams(&self) -> &[StreamInfo] {
        self.wav.streams()
    }
    fn write_packet(&mut self, packet: Packet) -> Result<(), MediaError> {
        if self.case == Case::Write {
            return Err(failure());
        }
        self.wav.write_packet(packet)
    }
    fn finish(&mut self) -> Result<(), MediaError> {
        if self.case == Case::Finish {
            return Err(failure());
        }
        self.wav.finish()
    }
}

fn make_muxer(
    case: Case,
    mut stream: StreamInfo,
) -> impl for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError> {
    fn build<'a>(
        staged: &'a mut StagedFile,
        stream: &StreamInfo,
        case: Case,
    ) -> Result<Box<dyn Muxer + 'a>, MediaError> {
        let wav = Box::new(ruviform_io_wav::open_muxer(
            staged,
            std::slice::from_ref(stream),
        )?);
        Ok(Box::new(CheckedMux { wav, case }))
    }
    if case == Case::WrongStream {
        stream.stream.id = StreamId(2);
    }
    move |staged| build(staged, &stream, case)
}

fn signal(i: usize) -> f32 {
    f32::from(u8::try_from(i + 1).unwrap()) / 16.
}

fn input(blocks: &[usize], case: Case) -> Vec<Result<AudioFrame, MediaError>> {
    let mut start = 0;
    let spec = wire();
    let base = spec.sample_rate.time_base();
    blocks
        .iter()
        .map(|&frames| {
            if case == Case::InputError {
                return Err(failure());
            }
            let mut data = AudioBuffer::new(BufferSpec {
                sample_rate: spec.sample_rate,
                layout: spec.layout,
                frames,
            });
            for i in 0..frames {
                data.channel_mut(0).unwrap()[i] = signal(start + i);
                data.channel_mut(1).unwrap()[i] = -signal(start + i);
            }
            let tick = i64::try_from(start).unwrap() + i64::from(case == Case::Gap);
            let mut frame =
                AudioFrame::new(data, MediaTimestamp::derived(MediaTime::new(tick, base)));
            if case == Case::Duration {
                frame.set_duration(Some(MediaDuration::new(12, base)));
            }
            start += frames;
            Ok(frame)
        })
        .collect()
}

fn check_readback(bytes: &[u8], facts: &OutputFacts) {
    let frames = usize::try_from(facts.frames_emitted).unwrap();
    assert_eq!(bytes.len(), 44 + 8 * frames);
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..16], b"WAVEfmt ");
    assert_eq!(&bytes[20..24], &[3, 0, 2, 0]);
    assert_eq!(&bytes[24..28], &48000u32.to_le_bytes());
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(
        &bytes[40..44],
        &u32::try_from(8 * frames).unwrap().to_le_bytes()
    );
    for (i, pair) in bytes[44..].as_chunks::<8>().0.iter().enumerate() {
        assert_eq!(&pair[..4], &signal(i).to_le_bytes());
        assert_eq!(&pair[4..], &(-signal(i)).to_le_bytes());
    }
}

fn run(blocks: &[usize], case: Case) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!(
        "rvf-frames-{}-{case:?}-{}",
        std::process::id(),
        blocks.len()
    ));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("out.wav");
    std::fs::write(&path, b"old").unwrap();
    let mut spec = FrameWriteSpec {
        stream: wire().stream_info(),
        total_frames: blocks.iter().sum::<usize>() as u64,
        max_block_frames: 6,
        max_packets: 3,
    };
    match case {
        Case::Short => spec.total_frames += 1,
        Case::Extra => spec.total_frames -= 2,
        Case::PacketLimit => spec.max_packets -= 1,
        Case::TooLarge => spec.max_block_frames = 2,
        _ => {}
    }
    // Classic stereo F32 RIFF, 44-byte header, size field excludes first 8.
    assert!(spec.pcm_bytes().unwrap() <= u64::from(u32::MAX) - 36);
    let progress = Progress::new();
    let cancel = CancellationToken::new();
    if case == Case::Cancel {
        cancel.cancel();
    }
    let calls = Cell::new(0);
    let verify = |file: &mut SealedFile, facts: &OutputFacts| {
        let mut bytes = vec![];
        file.open_readback()
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        check_readback(&bytes, facts);
        match case {
            Case::CancelAfterVerify => cancel.cancel(),
            Case::Verify => return Err(failure()),
            Case::Swap => *file = StagedFile::create(dir.join("swap.wav")).unwrap().seal(),
            _ => {}
        }
        Ok(())
    };
    let output = RenderOutput {
        staged: StagedFile::create(&path).unwrap(),
        encoder: Box::new(CheckedEncoder {
            case,
            wav: ruviform_io_wav::make_encoder(&spec.stream).unwrap(),
            drained: false,
        }),
        make_muxer: make_muxer(case, spec.stream.clone()),
        publish_options: PublishOptions::new(PublishMode::Replace, Durability::FileSync),
        verify: Some(verify),
        publish: |file: SealedFile, options| {
            calls.set(calls.get() + 1);
            file.publish(options)
        },
    };
    let result = write_frames(&spec, input(blocks, case), output, &progress, &cancel);
    let bytes = std::fs::read(&path).unwrap();
    if matches!(case, Case::Delayed | Case::Immediate) {
        let (facts, _) = result.unwrap();
        assert_eq!(facts.frames_emitted, spec.total_frames);
        assert_eq!(progress.completed(), spec.total_frames);
        assert_eq!(calls.get(), 1);
        check_readback(&bytes, &facts);
    } else {
        let Err(error) = result else {
            panic!("unexpected success: {case:?}")
        };
        assert!(
            match case {
                Case::Finish => matches!(error, RenderError::Finalize { .. }),
                Case::Drain => matches!(error, RenderError::Drain { .. }),
                Case::Verify | Case::Swap => matches!(error, RenderError::Verify { .. }),
                Case::Cancel | Case::CancelAfterVerify =>
                    matches!(error, RenderError::Cancelled { .. }),
                _ => matches!(error, RenderError::Output { .. }),
            },
            "{case:?}: {error}"
        );
        assert_eq!(calls.get(), 0);
        assert_eq!(bytes, b"old");
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    bytes
}

#[test]
fn write_frames_wav_and_deferred_packets() {
    run(&[], Case::Immediate);
    let data = run(&[1, 3, 2], Case::Immediate);
    assert_eq!(data, run(&[6], Case::Immediate));
    assert_eq!(data, run(&[1, 3, 2], Case::Delayed));
}

#[test]
fn write_frames_rejects_before_publish() {
    run(&[0], Case::Empty);
    for case in [
        Case::Short,
        Case::Extra,
        Case::Gap,
        Case::TooLarge,
        Case::Duration,
        Case::WrongStream,
        Case::PacketLimit,
        Case::InputError,
        Case::Send,
        Case::Receive,
        Case::Write,
        Case::Drain,
        Case::Finish,
        Case::Verify,
        Case::Swap,
        Case::Cancel,
        Case::CancelAfterVerify,
        Case::WrongPacket,
        Case::Trim,
        Case::Corrupt,
        Case::PacketPts,
        Case::Length,
        Case::Zero,
        Case::Missing,
    ] {
        run(&[1, 3, 2], case);
    }
}

#[test]
fn write_frames_declaration_bounds() {
    let mut spec = FrameWriteSpec {
        stream: wire().stream_info(),
        total_frames: 536_870_907,
        max_block_frames: 1,
        max_packets: 1,
    };
    let max = u64::from(u32::MAX) - 36;
    assert!(spec.pcm_bytes().unwrap() <= max);
    spec.total_frames += 1;
    assert!(spec.pcm_bytes().unwrap() > max);
    spec.total_frames = i64::MAX.unsigned_abs();
    assert!(spec.pcm_bytes().is_err());
    spec.total_frames = 0;
    spec.stream.codec.native_format = WavOutputSpec {
        sample_format: SampleFormat::S16,
        ..wire()
    }
    .stream_info()
    .codec
    .native_format;
    assert!(matches!(
        spec.pcm_bytes(),
        Err(RenderError::Unsupported { .. })
    ));
}
