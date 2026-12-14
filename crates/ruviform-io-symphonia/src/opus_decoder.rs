//! One selected Opus stream and explicitly **untrimmed** 48 kHz audio.
//! Keep the native backend out of ordinary demux, capability and SDK paths.
use crate::{OpusHead, SymphoniaDemuxer, packet_frames_48k, parse_opus_head};
use opus_codec::{Channels, Decoder as Native};
use ruviform_audio_core::{
    AudioBuffer, AudioFormat, BufferSpec, ChannelLayout, SampleFormat, SampleRate,
};
use ruviform_media_core::{
    Fact, MediaDuration, MediaTime, MediaTimestamp, StreamId, StreamKind, TimeBase,
};
use ruviform_media_io::{
    AudioFrame, BackendInfo, CodecFormat, CodecId, ContainerInfo, ContainerObservation, DecodeMode,
    Decoder, Demuxer, Error, ErrorKind, Frame, Packet, Result, StreamInfo,
};

const RATE: u32 = 48_000;
const MAX_FRAMES: usize = 5760;

fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
fn overflow() -> Error {
    Error::from_kind(ErrorKind::TimeOverflow)
}
fn output(head: OpusHead) -> Result<AudioFormat> {
    Ok(AudioFormat {
        sample_rate: SampleRate::new(RATE).map_err(|_| invalid())?,
        layout: match head.channels {
            1 => ChannelLayout::Mono,
            2 => ChannelLayout::Stereo,
            _ => return Err(unsupported()),
        },
        sample_format: SampleFormat::F32,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Ready,
    Draining,
    Faulted,
}

/// Canonical, single-link decoder. Non-RT only. Every received frame
/// includes codec priming and padding. Timestamps are raw 48 kHz sample
/// offsets from the last flush, **not** container presentation timestamps.
/// Use a verified Ogg or Matroska packet window exactly once for trimming.
/// This decoder alone cannot certify the duration or integrity of an asset.
pub struct OpusCanonicalDecoder {
    codec: Native,
    stream: StreamId,
    head: OpusHead,
    scratch: Vec<f32>,
    pending: Option<Frame>,
    cursor: i64,
    next_packet: Option<u64>,
    phase: Phase,
}
impl OpusCanonicalDecoder {
    /// Codec and output modes of this factory only, before checking a header.
    #[must_use]
    pub const fn can_decode(codec: CodecId, mode: DecodeMode) -> bool {
        matches!((codec, mode), (CodecId::Opus, DecodeMode::Canonical))
    }

    /// Bind a fresh, **untrimmed** decoder to one link and one stream.
    /// A track or link change requires a new instance. Non-RT only.
    ///
    /// # Errors
    /// Rejects native mode, missing/malformed headers and unsupported mappings.
    pub fn new_untrimmed(stream: StreamId, mode: DecodeMode, header: &[u8]) -> Result<Self> {
        if !Self::can_decode(CodecId::Opus, mode) {
            return Err(unsupported());
        }
        let head = parse_opus_head(header)?;
        let layout = match head.channels {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            _ => return Err(unsupported()),
        };
        let mut codec = Native::new(RATE, layout).map_err(|_| unsupported())?;
        codec
            .set_gain(i32::from(head.gain_q8))
            .map_err(|_| unsupported())?;
        Ok(Self {
            codec,
            stream,
            head,
            scratch: vec![0.0; MAX_FRAMES * usize::from(head.channels)],
            pending: None,
            cursor: 0,
            next_packet: None,
            phase: Phase::Ready,
        })
    }

    /// Parsed header. Gain is already applied by the codec; pre-skip is not.
    #[must_use]
    pub const fn head(&self) -> OpusHead {
        self.head
    }
}
impl Decoder for OpusCanonicalDecoder {
    fn send_packet(&mut self, packet: Packet) -> Result<()> {
        if self.phase != Phase::Ready
            || self.pending.is_some()
            || packet.stream != self.stream
            || packet.flags.is_corrupt()
            || self.next_packet.is_some_and(|n| n != packet.index)
        {
            return Err(invalid());
        }
        let n = packet_frames_48k(&packet.data)?;
        // libopus 1.6.1 opus_decode_frame treats both 0- and 1-byte
        // frame bodies as PLC/DTX, even with in-band FEC disabled.
        if opus_codec::packet::parse(&packet.data)
            .map_err(|_| invalid())?
            .frames
            .iter()
            .any(|body| body.len() <= 1)
        {
            return Err(unsupported());
        }
        let frames = usize::try_from(n).map_err(|_| overflow())?;
        let next = self.cursor.checked_add(i64::from(n)).ok_or_else(overflow)?;
        let ordinal = packet.index.checked_add(1).ok_or_else(overflow)?;
        if self
            .codec
            .get_nb_samples(&packet.data)
            .map_err(|_| invalid())?
            != frames
        {
            return Err(invalid());
        }
        let format = output(self.head)?;
        let channels = usize::from(self.head.channels);
        let base = TimeBase::sample_rate(RATE).map_err(|_| invalid())?;
        // Native state may advance even on error. Do not reuse it until flush.
        self.phase = Phase::Faulted;
        let got = self
            .codec
            .decode_float(&packet.data, &mut self.scratch, false)
            .map_err(|_| invalid())?;
        if got != frames {
            return Err(invalid());
        }
        let used = &self.scratch[..got * channels];
        if !used.iter().all(|x| x.is_finite()) {
            return Err(invalid());
        }
        let mut buffer = AudioBuffer::new(BufferSpec {
            frames,
            layout: format.layout,
            sample_rate: format.sample_rate,
        });
        for c in 0..channels {
            let dst = buffer.channel_mut(c).ok_or_else(invalid)?;
            for (slot, group) in dst.iter_mut().zip(used.chunks_exact(channels)) {
                *slot = group[c];
            }
        }
        let pts = MediaTimestamp::derived(MediaTime::new(self.cursor, base));
        let mut frame = AudioFrame::new(buffer, pts);
        frame.set_duration(Some(MediaDuration::new(i64::from(n), base)));
        self.pending = Some(Frame::Audio(frame));
        self.cursor = next;
        self.next_packet = Some(ordinal);
        self.phase = Phase::Ready;
        Ok(())
    }
    fn receive_frame(&mut self) -> Result<Option<Frame>> {
        if self.phase == Phase::Faulted {
            return Err(invalid());
        }
        Ok(self.pending.take())
    }
    fn drain(&mut self) -> Result<()> {
        if self.phase == Phase::Faulted {
            return Err(invalid());
        }
        self.phase = Phase::Draining;
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.pending = None;
        self.phase = Phase::Faulted;
        self.cursor = 0;
        self.next_packet = None;
        self.codec
            .reset_state()
            .and_then(|()| self.codec.set_gain(i32::from(self.head.gain_q8)))
            .map_err(|_| Error::from_kind(ErrorKind::Io))?;
        self.phase = Phase::Ready;
        Ok(())
    }
}

/// Explicit single-track decoder factory for the bounded audio pump.
/// Demuxes all tracks for correct packet accounting but only the selected
/// stream advertises decode. Use one generation per selection. Non-RT only.
/// Container trim and ticks remain on packets; decoded PCM is raw.
pub struct UntrimmedOpusDemuxer {
    inner: SymphoniaDemuxer,
    selected: StreamId,
    streams: Vec<StreamInfo>,
    failed: bool,
}
impl UntrimmedOpusDemuxer {
    /// Bind an existing demuxer to a single supported Opus track.
    ///
    /// # Errors
    /// Rejects unknown or ambiguous IDs, wrong codecs, malformed or
    /// unsupported headers and failure to create the actual decoder.
    pub fn new(inner: SymphoniaDemuxer, selected: StreamId) -> Result<Self> {
        let mut streams = inner.streams().to_vec();
        if streams
            .iter()
            .filter(|row| row.stream.id == selected)
            .count()
            != 1
        {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        for row in &mut streams {
            row.facts.decodable = Fact::Unsupported;
            if row.stream.id == selected {
                if row.stream.kind != StreamKind::Audio || row.codec.codec != CodecId::Opus {
                    return Err(unsupported());
                }
                let decoder = OpusCanonicalDecoder::new_untrimmed(
                    selected,
                    DecodeMode::Canonical,
                    &row.codec.codec_private,
                )?;
                row.codec.format = CodecFormat::Audio(output(decoder.head())?);
                // Presentation duration does not describe raw PCM.
                row.stream.duration = None;
                row.facts.decodable = Fact::Known(());
            }
        }
        Ok(Self {
            inner,
            selected,
            streams,
            failed: false,
        })
    }
}

impl Demuxer for UntrimmedOpusDemuxer {
    fn container(&self) -> &ContainerInfo {
        self.inner.container()
    }
    fn container_observation(&self) -> Fact<&ContainerObservation> {
        self.inner.container_observation()
    }
    fn backend_info(&self) -> BackendInfo {
        self.inner.backend_info()
    }
    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }
    fn read_packet(&mut self) -> Result<Option<Packet>> {
        // A chained stream or corrupt input invalidates this selection;
        // retries must not read a new link through a stale stream table.
        if self.failed {
            return Err(invalid());
        }
        let packet = self.inner.read_packet();
        self.failed = packet.is_err();
        packet
    }
    // A container time is not a proved sample seek on the raw clock.
    fn seek(&mut self, _: MediaTime) -> Result<()> {
        Err(unsupported())
    }
    fn seekable(&self) -> Fact<()> {
        Fact::Unsupported
    }
    fn make_decoder(&self, id: StreamId, mode: DecodeMode) -> Result<Box<dyn Decoder>> {
        let row = self
            .stream(id)
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidValue))?;
        if id != self.selected {
            return Err(unsupported());
        }
        Ok(Box::new(OpusCanonicalDecoder::new_untrimmed(
            id,
            mode,
            &row.codec.codec_private,
        )?))
    }
}
