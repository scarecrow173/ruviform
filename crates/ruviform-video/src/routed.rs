//! Non-RT one-step multiplexed input. A caller must transfer or discard each
//! returned packet before polling again and invalidate old generations on seek.
use crate::{FramePipeline, FrameScheduler, SyncDecision};
use ruviform_media_core::{Fact, MediaTime, StreamId, StreamKind};
use ruviform_media_io::{DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Packet, Result};
use ruviform_rt::MasterClock;
use ruviform_video_core::VideoFrame;

/// At most one result for each consumer request.
#[derive(Debug)]
#[non_exhaustive]
pub enum VideoStep {
    /// One selected, pipeline-processed video frame.
    Frame {
        /// Seek generation of this frame.
        generation: u64,
        /// Output in decoder order.
        frame: VideoFrame,
    },
    /// An unconsumed packet, including other video streams.
    OtherPacket {
        /// Seek generation of this packet.
        generation: u64,
        /// Original payload and metadata for caller-managed routing.
        packet: Packet,
    },
    /// One selected packet sent or drain requested.
    Progress,
    /// All delayed output consumed. Stable until a successful seek.
    End,
}
#[derive(PartialEq)]
enum Stage {
    Reading,
    Draining,
    Ended,
    Faulted,
}
/// Single selected video stream in a multiplex. No implicit queue or
/// cross-stream fallback. Non-RT: backend calls may block and allocate.
pub struct RoutedVideoSession<D: Demuxer> {
    demux: D,
    id: StreamId,
    decoder: Box<dyn Decoder>,
    pipeline: FramePipeline,
    scheduler: FrameScheduler,
    generation: u64,
    stage: Stage,
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
impl<D: Demuxer> RoutedVideoSession<D> {
    /// Select one unique video ID, with an explicit canonical decoder request.
    ///
    /// # Errors
    /// Unknown, ambiguous, non-video or unsupported stream, or decoder error.
    pub fn open(
        demux: D,
        id: StreamId,
        pipeline: FramePipeline,
        scheduler: FrameScheduler,
    ) -> Result<Self> {
        let mut matches = demux.streams().iter().filter(|i| i.stream.id == id);
        let stream = matches
            .next()
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidValue))?;
        if matches.next().is_some() {
            return Err(invalid());
        }
        if stream.stream.kind != StreamKind::Video {
            return Err(Error::from_kind(ErrorKind::Unsupported));
        }
        let decoder = demux.make_decoder(id, DecodeMode::Canonical)?;
        Ok(Self {
            demux,
            id,
            decoder,
            pipeline,
            scheduler,
            generation: 0,
            stage: Stage::Reading,
        })
    }
    /// Current seek generation, including movement attempts that faulted.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }
    /// Poll once. One receive, then at most one read and send or drain.
    /// Move other-stream packets onward before calling again for backpressure.
    ///
    /// # Errors
    /// Original demux/codec/pipeline error, or wrong frame kind. Failure
    /// permanently faults this session without resending a packet.
    pub fn step(&mut self) -> Result<VideoStep> {
        match self.stage {
            Stage::Ended => return Ok(VideoStep::End),
            Stage::Faulted => return Err(invalid()),
            Stage::Reading | Stage::Draining => (),
        }
        let step = self.poll();
        if step.is_err() {
            self.stage = Stage::Faulted;
        }
        step
    }
    fn poll(&mut self) -> Result<VideoStep> {
        let generation = self.generation;
        match self.decoder.receive_frame()? {
            Some(Frame::Video(frame)) => {
                return Ok(VideoStep::Frame {
                    generation,
                    frame: self.pipeline.run(frame)?,
                });
            }
            Some(_) => return Err(invalid()),
            None => (),
        }
        if self.stage == Stage::Draining {
            self.stage = Stage::Ended;
            return Ok(VideoStep::End);
        }
        if let Some(packet) = self.demux.read_packet()? {
            if packet.stream != self.id {
                return Ok(VideoStep::OtherPacket { generation, packet });
            }
            self.decoder.send_packet(packet)?;
        } else {
            self.decoder.drain()?;
            self.stage = Stage::Draining;
        }
        Ok(VideoStep::Progress)
    }
    /// Advance generation, seek, flush, then establish a new presentation floor.
    /// The caller must also invalidate queued other-stream packets.
    ///
    /// # Errors
    /// Generation overflow or explicit nonseekability leaves state unchanged.
    /// Failed movement or flush permanently faults the session.
    pub fn seek(&mut self, position: MediaTime) -> Result<()> {
        if self.stage == Stage::Faulted {
            return Err(invalid());
        }
        let next = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::from_kind(ErrorKind::TimeOverflow))?;
        if matches!(self.demux.seekable(), Fact::Unsupported) {
            return Err(Error::from_kind(ErrorKind::Unsupported));
        }
        self.generation = next;
        self.stage = Stage::Faulted;
        self.demux.seek(position)?;
        self.decoder.flush()?;
        self.scheduler.resync_at(position);
        self.stage = Stage::Reading;
        Ok(())
    }
    /// Apply the scheduler only to frames still belonging to this generation.
    #[must_use]
    pub fn decide(&self, generation: u64, frame: &VideoFrame, clock: &MasterClock) -> SyncDecision {
        if self.stage == Stage::Faulted || generation != self.generation {
            return SyncDecision::Drop;
        }
        self.scheduler
            .decide(frame.pts(), FrameScheduler::master_time(clock))
    }
}
