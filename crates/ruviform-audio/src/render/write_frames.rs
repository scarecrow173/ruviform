//! Sequential output for precomputed PCM. No graph, transport, or implicit conversion.
use super::{
    AudioFrame, CancellationToken, Encoder, ErrorKind, Frame, MediaError, Muxer, OutputFacts,
    Progress, PublishFailure, PublishMode, PublishOptions, PublishReceipt, RenderError,
    RenderOutput, SealedFile, StagedFile, finish_muxer, seal_and_publish,
};
use ruviform_audio_core::{AudioFormat, SampleFormat};
use ruviform_media_core::{Fact, StreamKind};
use ruviform_media_io::{CodecFormat, CodecId, PacketFlags, StreamInfo};

/// One contiguous timeline in 1/rate units. Both per-call limits are positive.
#[derive(Clone, Debug)]
pub struct FrameWriteSpec {
    pub stream: StreamInfo,
    pub total_frames: u64,
    pub max_block_frames: usize,
    pub max_packets: u64,
}

fn invalid(reason: &'static str) -> RenderError {
    RenderError::Output {
        source: MediaError::with_source(
            ErrorKind::InvalidData,
            std::io::Error::new(std::io::ErrorKind::InvalidData, reason),
        ),
    }
}
fn output(source: MediaError) -> RenderError {
    RenderError::Output { source }
}
fn check(cancel: &CancellationToken, phase: &'static str) -> Result<(), RenderError> {
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled { phase });
    }
    Ok(())
}

impl FrameWriteSpec {
    fn format(&self) -> Result<AudioFormat, RenderError> {
        let info = &self.stream;
        if let CodecFormat::Audio(format) = info.codec.format
            && format.sample_format == SampleFormat::F32
            && info.stream.kind == StreamKind::Audio
            && info.codec.codec == CodecId::Pcm
            && info.codec.native_format == Fact::Known(info.codec.format)
            && info.stream.time_base == Fact::Known(format.sample_rate.time_base())
        {
            return Ok(format);
        }
        Err(RenderError::Unsupported {
            what: "requires canonical and native PCM F32 with a sample clock",
        })
    }
    /// Validated payload length, excluding container headers. Check the container's
    /// own size limit (including headers) before creating the staged file.
    pub fn pcm_bytes(&self) -> Result<u64, RenderError> {
        let format = self.format()?;
        if self.max_packets == 0
            || self.max_block_frames == 0
            || i64::try_from(self.total_frames).is_err()
        {
            return Err(invalid("invalid frame or packet limits"));
        }
        self.total_frames
            .checked_mul(u64::from(format.layout.channels()) * 4)
            .ok_or_else(|| invalid("PCM byte count overflow"))
    }
}

struct Writer<'a> {
    spec: &'a FrameWriteSpec,
    encoder: &'a mut dyn Encoder,
    muxer: &'a mut dyn Muxer,
    cancel: &'a CancellationToken,
    format: AudioFormat,
    sent: u64,
    received: u64,
    packets: u64,
}

impl Writer<'_> {
    fn send(&mut self, frame: AudioFrame) -> Result<u64, RenderError> {
        let pcm = frame.buffer();
        let pts = frame.pts().time;
        let base = self.format.sample_rate.time_base();
        let len = pcm.frames() as u64;
        if len == 0
            || pcm.frames() > self.spec.max_block_frames
            || len > self.spec.total_frames - self.sent
            || pcm.sample_rate() != self.format.sample_rate
            || pcm.layout() != self.format.layout
            || pts.base() != base
            || u64::try_from(pts.value()).ok() != Some(self.sent)
            || frame
                .duration()
                .is_some_and(|d| d.base() != base || u64::try_from(d.value()).ok() != Some(len))
        {
            return Err(invalid("PCM shape, PTS, duration or length mismatch"));
        }
        check(self.cancel, "process")?;
        self.encoder
            .send_frame(Frame::Audio(frame))
            .map_err(output)?;
        self.sent += len;
        self.pump("process")?;
        Ok(len)
    }

    fn pump(&mut self, phase: &'static str) -> Result<(), RenderError> {
        loop {
            check(self.cancel, phase)?;
            let Some(packet) = self.encoder.receive_packet().map_err(output)? else {
                return Ok(());
            };
            let len = packet
                .duration
                .ok_or_else(|| invalid("missing PCM packet duration"))?;
            let bytes = len.checked_mul(u64::from(self.format.layout.channels()) * 4);
            if self.packets >= self.spec.max_packets
                || len == 0
                || len > self.sent - self.received
                || packet.stream != self.spec.stream.stream.id
                || packet.pts.and_then(|p| u64::try_from(p.ticks).ok()) != Some(self.received)
                || packet.trim_start != 0
                || packet.trim_end != 0
                || packet.flags.contains(PacketFlags::CORRUPT)
                || bytes != Some(packet.data.len() as u64)
            {
                return Err(invalid("invalid PCM packet or packet budget exceeded"));
            }
            check(self.cancel, phase)?;
            self.muxer.write_packet(packet).map_err(output)?;
            // Limits above bound increments by max_packets and sent <= total_frames.
            self.packets += 1;
            self.received += len;
        }
    }
}

/// Non-RT: encode contiguous PCM once, finalize and require verified staged publication.
/// Progress counts accepted frames, not publication. Supply a matching encoder and
/// muxer: the encoder has no introspection and the readback hook must check content.
pub fn write_frames<I, Mk, V, Pb>(
    spec: &FrameWriteSpec,
    frames: I,
    output_config: RenderOutput<Mk, V, Pb>,
    progress: &Progress,
    cancel: &CancellationToken,
) -> Result<(OutputFacts, PublishReceipt), RenderError>
where
    I: IntoIterator<Item = Result<AudioFrame, MediaError>>,
    Mk: for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>,
    V: FnOnce(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>,
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    progress.reset(spec.total_frames);
    check(cancel, "process")?;
    spec.pcm_bytes()?;
    let format = spec.format()?;
    let RenderOutput {
        mut staged,
        make_muxer,
        mut encoder,
        publish_options,
        verify,
        publish,
    } = output_config;
    if verify.is_none() {
        return Err(RenderError::Unsupported {
            what: "readback verification required",
        });
    }
    if publish_options.mode == PublishMode::CreateNew && staged.destination().exists() {
        return Err(RenderError::DestinationExists {
            path: staged.destination().to_path_buf(),
        });
    }
    let mut muxer = make_muxer(&mut staged).map_err(output)?;
    let [stream] = muxer.streams() else {
        return Err(invalid("expected a single stream"));
    };
    if stream.stream.id != spec.stream.stream.id
        || stream.stream.kind != spec.stream.stream.kind
        || stream.codec != spec.stream.codec
        || stream.stream.time_base != spec.stream.stream.time_base
    {
        return Err(invalid("muxer stream mismatch"));
    }
    let mut writer = Writer {
        spec,
        encoder: &mut *encoder,
        muxer: &mut *muxer,
        cancel,
        format,
        sent: 0,
        received: 0,
        packets: 0,
    };
    let mut source = frames.into_iter();
    loop {
        check(cancel, "process")?;
        let Some(block) = source.next() else { break };
        let n = writer.send(block.map_err(output)?)?;
        progress.bump_by(n);
    }
    check(cancel, "drain")?;
    if writer.sent != spec.total_frames {
        return Err(invalid("short PCM input"));
    }
    writer
        .encoder
        .drain()
        .map_err(|source| RenderError::Drain { source })?;
    writer.pump("drain")?;
    if writer.received != writer.sent {
        return Err(invalid("short PCM output"));
    }
    finish_muxer(muxer, cancel)?;
    let facts = OutputFacts {
        sample_rate: format.sample_rate,
        layout: format.layout,
        frames_emitted: spec.total_frames,
        range_start: 0,
        range_end_with_tail: spec.total_frames,
    };
    let receipt = seal_and_publish(staged, &facts, cancel, publish_options, verify, publish)?;
    Ok((facts, receipt))
}
