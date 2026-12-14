//! Single-consumer, single-generation non-RT audio observation.
//! Limits apply to returned payloads and demux calls, not backend allocations,
//! elapsed time in foreign calls, or a queue built by the caller.
use crate::{SourceMetadata, stream_metadata};
use ruviform_media_core::{Fact, StreamId, StreamKind};
use ruviform_media_io::{DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Result};
use std::sync::atomic::{AtomicBool, Ordering};

/// All limits must be positive.
#[derive(Debug, Copy, Clone)]
pub struct PumpLimits {
    /// Includes discarded streams.
    pub max_packet_bytes: usize,
    /// Actual returned PCM (including all channels).
    pub max_pcm_payload_bytes: usize,
    /// Consecutive demuxed packets between outputs.
    pub max_packets_without_output: usize,
}

/// Where a backend or frame validation error arose.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PumpPhase {
    /// Read a packet.
    Read,
    /// Feed the selected codec.
    Send,
    /// Poll the codec.
    Receive,
    /// Signal end of input.
    Drain,
    /// Check decoded frame consistency.
    Validate,
}

/// Which bound stopped the pump.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PumpBudget {
    /// Raw packet length.
    PacketBytes,
    /// Sample storage.
    PcmBytes,
    /// Consecutive packets.
    WithoutOutput,
}

/// Terminal step failure. Recovery requires a new pump and generation.
#[derive(Debug)]
#[non_exhaustive]
pub enum PumpError {
    /// Preserves the actual media error at the failed phase.
    Media {
        /// Failed phase.
        phase: PumpPhase,
        /// Underlying error.
        source: Error,
    },
    /// Actual observation exceeded the inclusive bound.
    BudgetExceeded {
        /// Measured quantity.
        kind: PumpBudget,
        /// Measured value.
        actual: usize,
        /// Bound.
        limit: usize,
    },
    /// A cumulative count could not be represented.
    Overflow,
    /// A previous call already returned the underlying fault.
    Faulted,
}
impl std::fmt::Display for PumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Media { phase, source } => write!(f, "{phase:?}: {source}"),
            Self::BudgetExceeded {
                kind,
                actual,
                limit,
            } => write!(f, "{kind:?}: {actual} > {limit}"),
            Self::Overflow => f.write_str("audio observation counter overflow"),
            Self::Faulted => f.write_str("audio pump already failed"),
        }
    }
}
impl std::error::Error for PumpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        if let Self::Media { source, .. } = self {
            Some(source)
        } else {
            None
        }
    }
}

/// Observed counts; not derived from declared source duration.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct PumpTotals {
    /// Total packet count.
    pub packets: u64,
    /// Packets forwarded.
    pub selected: u64,
    /// Packets discarded.
    pub skipped: u64,
    /// Accepted sample frames per channel.
    pub frames: u64,
    /// Largest packet, including skipped streams.
    pub peak_packet_bytes: usize,
    /// Largest accepted PCM frame payload.
    pub peak_pcm_bytes: usize,
}

/// One poll result; caller must check the generation again before adopting a frame.
#[derive(Debug)]
#[non_exhaustive]
pub enum AudioStep {
    /// Supplied generation did not match. No state change.
    Stale,
    /// One packet handled, or drain requested.
    Progress,
    /// Exactly one verified output, preserving native/canonical PTS.
    Frame {
        /// Source generation.
        generation: u64,
        /// Selected stream.
        stream_id: StreamId,
        /// Original codec output.
        frame: Frame,
    },
    /// Normal completion; repeated calls return the same totals.
    End(PumpTotals),
    /// Cancellation; no more codec or demux calls.
    Cancelled,
}
#[derive(Clone, Copy)]
enum Stage {
    Running,
    Draining,
    Ended,
    Cancelled,
    Faulted,
}

/// Offline single-stream observation. Feed no more than one step per
/// consumer request. Choose the decode representation explicitly.
pub struct AudioPump<'a> {
    demux: Box<dyn Demuxer + 'a>,
    decoder: Box<dyn Decoder>,
    meta: SourceMetadata,
    limits: PumpLimits,
    generation: u64,
    stage: Stage,
    quiet: usize,
    totals: PumpTotals,
}
type StepResult<T> = std::result::Result<T, PumpError>;
fn media(phase: PumpPhase) -> impl FnOnce(Error) -> PumpError {
    move |source| PumpError::Media { phase, source }
}
fn within(kind: PumpBudget, actual: usize, limit: usize) -> StepResult<()> {
    if actual > limit {
        Err(PumpError::BudgetExceeded {
            kind,
            actual,
            limit,
        })
    } else {
        Ok(())
    }
}
fn increment(count: &mut u64, amount: u64) -> StepResult<()> {
    *count = count.checked_add(amount).ok_or(PumpError::Overflow)?;
    Ok(())
}
impl<'a> AudioPump<'a> {
    /// Select one unambiguous audio stream. A missing native format
    /// declaration does not prevent an explicit native decoder request.
    ///
    /// # Errors
    /// Invalid limits/stream declarations or metadata and codec errors.
    pub fn open(
        demux: Box<dyn Demuxer + 'a>,
        id: StreamId,
        mode: DecodeMode,
        generation: u64,
        limits: PumpLimits,
    ) -> Result<Self> {
        if limits.max_packet_bytes == 0
            || limits.max_pcm_payload_bytes == 0
            || limits.max_packets_without_output == 0
            || demux
                .streams()
                .iter()
                .filter(|row| row.stream.id == id)
                .count()
                != 1
        {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let meta = stream_metadata(demux.as_ref(), id, mode)?;
        if meta.stream.stream.kind != StreamKind::Audio
            || !matches!(meta.stream.facts.decodable, Fact::Known(()))
        {
            return Err(Error::from_kind(ErrorKind::Unsupported));
        }
        let decoder = demux.make_decoder(id, mode)?;
        Ok(Self {
            demux,
            decoder,
            meta,
            generation,
            limits,
            stage: Stage::Running,
            quiet: 0,
            totals: PumpTotals::default(),
        })
    }
    /// Poll receive once. Only if empty, read one packet and optionally
    /// feed it or drain once. Calls are synchronous, never RT-safe.
    ///
    /// # Errors
    /// A media error, budget violation or overflow terminates this generation.
    pub fn step(&mut self, generation: u64, cancel: &AtomicBool) -> StepResult<AudioStep> {
        if generation != self.generation {
            return Ok(AudioStep::Stale);
        }
        match self.stage {
            Stage::Cancelled => return Ok(AudioStep::Cancelled),
            Stage::Ended => return Ok(AudioStep::End(self.totals)),
            Stage::Faulted => return Err(PumpError::Faulted),
            Stage::Running | Stage::Draining => {}
        }
        let result = self.poll(cancel);
        if result.is_err() {
            self.stage = Stage::Faulted;
        }
        result
    }
    fn cancelled(&mut self) -> AudioStep {
        self.stage = Stage::Cancelled;
        AudioStep::Cancelled
    }
    fn poll(&mut self, cancel: &AtomicBool) -> StepResult<AudioStep> {
        let stop = || cancel.load(Ordering::Acquire);
        if stop() {
            return Ok(self.cancelled());
        }
        let output = self
            .decoder
            .receive_frame()
            .map_err(media(PumpPhase::Receive))?;
        if stop() {
            return Ok(self.cancelled());
        }
        let stream_id = self.meta.stream.stream.id;
        if let Some(frame) = output {
            let (n, bytes) = self.measure(&frame)?;
            within(
                PumpBudget::PcmBytes,
                bytes,
                self.limits.max_pcm_payload_bytes,
            )?;
            increment(&mut self.totals.frames, n as u64)?;
            self.quiet = 0;
            self.totals.peak_pcm_bytes = self.totals.peak_pcm_bytes.max(bytes);
            return Ok(AudioStep::Frame {
                generation: self.generation,
                stream_id,
                frame,
            });
        }
        if matches!(self.stage, Stage::Draining) {
            self.stage = Stage::Ended;
            return Ok(AudioStep::End(self.totals));
        }
        let packet = self.demux.read_packet().map_err(media(PumpPhase::Read))?;
        if stop() {
            return Ok(self.cancelled());
        }
        if let Some(packet) = packet {
            let len = packet.data.len();
            within(PumpBudget::PacketBytes, len, self.limits.max_packet_bytes)?;
            self.quiet = self.quiet.checked_add(1).ok_or(PumpError::Overflow)?;
            within(
                PumpBudget::WithoutOutput,
                self.quiet,
                self.limits.max_packets_without_output,
            )?;
            self.totals.peak_packet_bytes = self.totals.peak_packet_bytes.max(len);
            increment(&mut self.totals.packets, 1)?;
            if packet.stream == stream_id {
                self.decoder
                    .send_packet(packet)
                    .map_err(media(PumpPhase::Send))?;
                increment(&mut self.totals.selected, 1)?;
            } else {
                increment(&mut self.totals.skipped, 1)?;
            }
        } else {
            self.decoder.drain().map_err(media(PumpPhase::Drain))?;
            self.stage = Stage::Draining;
        }
        if stop() {
            return Ok(self.cancelled());
        }
        Ok(AudioStep::Progress)
    }
    fn measure(&self, frame: &Frame) -> StepResult<(usize, usize)> {
        let invalid = || media(PumpPhase::Validate)(Error::from_kind(ErrorKind::InvalidData));
        let expected = self.meta.canonical;
        let (frames, channels, bytes) = match (frame, self.meta.mode) {
            (Frame::Audio(audio), DecodeMode::Canonical) => {
                let buf = audio.buffer();
                if buf.layout() != expected.layout || buf.sample_rate() != expected.sample_rate {
                    return Err(invalid());
                }
                (buf.frames(), buf.channels(), size_of::<f32>())
            }
            (Frame::NativeAudio(audio), DecodeMode::Native) => {
                let format = audio.format();
                if let Fact::Known(declared) = &self.meta.stream.codec.native_format
                    && !matches!(declared, ruviform_media_io::CodecFormat::Audio(f) if *f==format)
                {
                    return Err(invalid());
                }
                let channels = format.layout.channels() as usize;
                if channels == 0
                    || format.layout != expected.layout
                    || format.sample_rate != expected.sample_rate
                    || !audio.samples().len().is_multiple_of(channels)
                {
                    return Err(invalid());
                }
                (audio.samples().len() / channels, channels, size_of::<f64>())
            }
            _ => return Err(invalid()),
        };
        if frames == 0 || channels == 0 {
            return Err(invalid());
        }
        let size = frames
            .checked_mul(channels)
            .and_then(|v| v.checked_mul(bytes))
            .ok_or(PumpError::Overflow)?;
        Ok((frames, size))
    }
}
