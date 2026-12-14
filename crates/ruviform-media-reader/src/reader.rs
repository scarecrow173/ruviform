//! [`SourceReader`] — sequential, source-frame-addressed decode over a
//! [`Demuxer`]/[`Decoder`] pair.
//!
//! The reader owns both ports for one selected stream: it feeds the
//! stream's packets to the decoder, pulls decoded frames, and exposes
//! two consumption shapes — [`next_frame`](SourceReader::next_frame)
//! for frame observation (unread canonical tail or whole native per the open
//! [`DecodeMode`]) and [`read_planar`](SourceReader::read_planar) for
//! contiguous canonical `f32` windows.
//!
//! Positions are **source frames** — decoded-sample indices at the
//! stream's rate — anchored by frame timestamps: each emitted frame's
//! pts is converted into the canonical rate's base (`Estimated` is
//! reported when a frame carries no resolvable timestamp). Seeking is
//! the composed operation the boundary deliberately leaves to the
//! caller: demuxer seek → decoder flush → decode-discard forward to
//! the exact target, with the real landing reported by
//! [`SeekReceipt`].
//!
//! **RT contract:** non-RT only — every method may allocate, block on
//! source I/O and run unbounded codec work.

use ruviform_audio_core::{AudioBuffer, BufferSpec};
use ruviform_media_core::{
    Fact, MediaDuration, MediaTime, MediaTimestamp, Rounding, StreamId, TimeBase,
    TimestampProvenance,
};
use ruviform_media_io::{DecodeMode, Decoder, Demuxer, Error, ErrorKind, Frame, Result};

use crate::mapping::SourceFrame;
use crate::metadata::{SourceMetadata, stream_metadata};

/// The result of a [`SourceReader::read_planar`] window pull.
///
/// `frames` is the count of real decoded samples written per channel;
/// `eof` marks that the stream's end was reached inside this read —
/// a destination region beyond `frames` was left untouched so the
/// caller applies its own bounded fallback. EOF is a state report,
/// never an error and never content.
///
/// **RT contract:** non-RT only — produced by the non-RT pump.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadOutcome {
    /// Decoded samples written per channel.
    pub frames: usize,
    /// The stream's end was reached: no further content exists.
    pub eof: bool,
}

/// What a [`SourceReader::seek_source_frame`] actually landed on.
///
/// `landed` reports the first landing before canonical trimming.
/// Use `position()` for the next delivered sample. When the demuxer lands *past*
/// the request (`landed > requested`) the reader reports the gap
/// rather than pretending the request landed — positions are never
/// silently fabricated.
///
/// **RT contract:** non-RT only — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SeekReceipt {
    /// The requested target.
    pub requested: SourceFrame,
    /// Initial landing, or the later actual first sample if a gap crosses the target.
    pub landed: SourceFrame,
    /// Where `landed` came from: `Carried`/`Derived` when a frame
    /// timestamp anchored it, `Estimated` when extrapolated or when
    /// the stream ended before any frame landed.
    pub landing_provenance: TimestampProvenance,
}

/// Sequential source-frame-addressed reader over one stream.
///
/// Construct with [`SourceReader::open`]; the demuxer is held so the
/// reader drives the whole packet→frame pipeline itself — `'static`
/// ownership for the common case, or a shorter `'a` bound when the
/// boxed demuxer is a reborrow (e.g. `impl Demuxer for &mut D` inside
/// a scope-bound callback). The selected stream's metadata is
/// available through [`metadata`](Self::metadata) and never goes stale
/// — a [`reopen`](Self::reopen) rebuilds it under the caller's control.
///
/// **RT contract:** non-RT only — every method may allocate, block on
/// source I/O and run unbounded codec work.
pub struct SourceReader<'a> {
    demuxer: Box<dyn Demuxer + 'a>,
    decoder: Box<dyn Decoder>,
    stream: StreamId,
    mode: DecodeMode,
    meta: SourceMetadata,
    /// The currently-open decoded frame plus how much of it was
    /// already consumed — whole frames cross the boundary one at a
    /// time while callers consume sample windows.
    pending: Option<Pending>,
    /// Source frame index of the next sample `read_planar` delivers /
    /// the next pulled frame begins at.
    position: u64,
    /// Whether `position`'s last anchor came from a real timestamp.
    position_provenance: TimestampProvenance,
    /// Decoder was sent `drain` — end of input.
    drained: bool,
    /// Stream fully consumed.
    finished: bool,
}

/// A decoded frame held between `read_planar` calls.
struct Pending {
    frame: Frame,
    /// Source-frame index of the frame's first sample.
    anchor: u64,
    provenance: TimestampProvenance,
    /// Samples already consumed (per-channel frame units).
    cursor: usize,
}

impl Pending {
    // A decoded block can have a consumed prefix even on the first frame
    // pull after a seek. Copy just its unread planes, never a native frame.
    fn into_unread(mut self) -> Result<Frame> {
        let Frame::Audio(audio) = &mut self.frame else {
            return Ok(self.frame);
        };
        if self.cursor == 0 && audio.pts().provenance != TimestampProvenance::Estimated {
            return Ok(self.frame);
        }
        let overflow = || Error::from_kind(ErrorKind::TimeOverflow);
        let bad = || Error::from_kind(ErrorKind::InvalidData);
        let src = audio.buffer();
        let base = TimeBase::sample_rate(src.sample_rate().get()).map_err(|_| bad())?;
        let frames = src.frames().checked_sub(self.cursor).ok_or_else(bad)?;
        let start = self
            .anchor
            .checked_add(self.cursor as u64)
            .ok_or_else(overflow)?;
        let time = MediaTime::new(i64::try_from(start).map_err(|_| overflow())?, base);
        if self.cursor != 0 {
            let mut dst = AudioBuffer::try_new(BufferSpec {
                layout: src.layout(),
                sample_rate: src.sample_rate(),
                frames,
            })
            .map_err(|_| bad())?;
            for ch in 0..src.channels() {
                dst.channel_mut(ch)
                    .ok_or_else(bad)?
                    .copy_from_slice(&src.channel(ch).ok_or_else(bad)?[self.cursor..]);
            }
            *audio.buffer_mut() = dst;
        }
        audio.set_pts(if self.provenance == TimestampProvenance::Estimated {
            MediaTimestamp::estimated(time)
        } else {
            MediaTimestamp::derived(time)
        });
        if audio.duration().is_some() {
            audio.set_duration(Some(MediaDuration::new(
                i64::try_from(frames).map_err(|_| overflow())?,
                base,
            )));
        }
        Ok(self.frame)
    }
}

impl<'a> SourceReader<'a> {
    /// Opens a reader over `stream` of an already-probed `demuxer`,
    /// building the decoder in `mode` through
    /// [`Demuxer::make_decoder`].
    ///
    /// `demuxer` is `Box<dyn Demuxer + 'a>` — an owned `'static` box
    /// infers `SourceReader<'static>` as before, while a box built from
    /// a reborrow (`Box::new(&mut *d)` via `impl Demuxer for &mut D`)
    /// yields a `SourceReader` bound to that borrow's lifetime.
    ///
    /// **RT contract:** non-RT only — probes metadata, allocates codec
    /// state.
    ///
    /// # Errors
    ///
    /// * [`ErrorKind::InvalidValue`] — `stream` names no stream, or the
    ///   stream is not decodable (`StreamFacts::decodable`).
    /// * [`ErrorKind::Unsupported`] — the stream is not audio, or the
    ///   backend cannot build the requested decoder.
    pub fn open(
        demuxer: Box<dyn Demuxer + 'a>,
        stream: StreamId,
        mode: DecodeMode,
    ) -> Result<Self> {
        let meta = stream_metadata(demuxer.as_ref(), stream, mode)?;
        if !matches!(meta.stream.facts.decodable, Fact::Known(())) {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let decoder = demuxer.make_decoder(stream, mode)?;
        Ok(Self {
            demuxer,
            decoder,
            stream,
            mode,
            meta,
            pending: None,
            position: 0,
            position_provenance: TimestampProvenance::Estimated,
            drained: false,
            finished: false,
        })
    }

    /// The stream's metadata projection — fixed at open, refreshed on
    /// [`reopen`](Self::reopen).
    ///
    /// **RT contract:** non-RT only — borrow.
    #[must_use]
    pub fn metadata(&self) -> &SourceMetadata {
        &self.meta
    }

    /// The source-frame index of the next sample to be delivered —
    /// pts-anchored (`position_provenance` reports the anchor class).
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn position(&self) -> SourceFrame {
        SourceFrame(self.position)
    }

    /// Whether the next-position anchor is a real timestamp or an
    /// estimate.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn position_provenance(&self) -> TimestampProvenance {
        self.position_provenance
    }

    /// `true` once the stream's last sample has been delivered — the
    /// distinguishable EOF state.
    ///
    /// **RT contract:** non-RT only.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Pulls the next decoded [`Frame`] in open-mode order —
    /// `Frame::Audio` for [`DecodeMode::Canonical`],
    /// `Frame::NativeAudio` for [`DecodeMode::Native`].
    ///
    /// After a seek or a partial planar pull, canonical output includes
    /// only the unread samples. Trimmed timestamps and known durations
    /// use sample-rate units. Native frames retain the original raw PTS.
    ///
    /// `Ok(None)` is the normal end-of-stream report; the reader is
    /// then [`finished`](Self::finished) and stays empty until a seek
    /// or reopen.
    ///
    /// **RT contract:** non-RT only — demux + decode work.
    ///
    /// # Errors
    ///
    /// Propagates the boundary's classified errors: truncated input
    /// [`ErrorKind::UnexpectedEos`], corrupt data
    /// [`ErrorKind::InvalidData`], source failures [`ErrorKind::Io`].
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        let pending = if let Some(pending) = self.pending.take() {
            pending
        } else {
            let Some(frame) = self.decode_frame()? else {
                return Ok(None);
            };
            self.block(frame, self.position)
        };
        let count = match &pending.frame {
            Frame::Audio(audio) => audio.buffer().frames(),
            Frame::NativeAudio(audio) => audio.frames(),
            _ => return Err(Error::from_kind(ErrorKind::InvalidData)),
        };
        let end = pending
            .anchor
            .checked_add(count as u64)
            .ok_or_else(|| Error::from_kind(ErrorKind::TimeOverflow))?;
        let provenance = pending.provenance;
        let frame = pending.into_unread()?;
        self.position = end;
        self.position_provenance = provenance;
        Ok(Some(frame))
    }

    // Fetching a block is not delivery: only consumption advances position.
    fn decode_frame(&mut self) -> Result<Option<Frame>> {
        loop {
            if let Some(frame) = self.decoder.receive_frame()? {
                return Ok(Some(frame));
            }
            if self.drained {
                self.finished = true;
                return Ok(None);
            }
            match self.demuxer.read_packet()? {
                Some(packet) if packet.stream == self.stream => {
                    self.decoder.send_packet(packet)?;
                }
                Some(_) => {}
                None => {
                    self.decoder.drain()?;
                    self.drained = true;
                }
            }
        }
    }

    /// Reads up to `frames` contiguous canonical `f32` samples into
    /// `dst` (one slice per channel — planar output).
    ///
    /// `dst.len()` must equal the stream's channel count and every
    /// slice must be at least `frames` long; violations are
    /// [`ErrorKind::InvalidValue`]. The call may write fewer samples
    /// than requested only at end of stream — `ReadOutcome.eof` marks
    /// that case, and the unwritten tail of `dst` is left untouched.
    ///
    /// [`DecodeMode::Native`] readers report
    /// [`ErrorKind::Unsupported`] — the planar pull is the canonical
    /// representation only; native consumers pull whole frames.
    ///
    /// **RT contract:** non-RT only — may decode and allocate.
    ///
    /// # Errors
    ///
    /// Boundary errors plus [`ErrorKind::InvalidValue`] (bad `dst`
    /// shape) and [`ErrorKind::Unsupported`] (native mode).
    pub fn read_planar(&mut self, dst: &mut [&mut [f32]], frames: usize) -> Result<ReadOutcome> {
        if !matches!(self.mode, DecodeMode::Canonical) {
            return Err(Error::from_kind(ErrorKind::Unsupported));
        }
        let channels = usize::try_from(self.meta.canonical.layout.channels())
            .map_err(|_| Error::from_kind(ErrorKind::InvalidValue))?;
        if dst.len() != channels || dst.iter().any(|d| d.len() < frames) {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let mut written = 0usize;
        while written < frames {
            let Some(pending) = self.pending.as_mut() else {
                match self.decode_frame()? {
                    Some(frame @ Frame::Audio(_)) => {
                        self.pending = Some(self.block(frame, self.position));
                        continue;
                    }
                    Some(_other) => {
                        // A canonical decoder emitted a non-audio
                        // frame — contract violation, reported not
                        // silently skipped.
                        return Err(Error::from_kind(ErrorKind::InvalidData));
                    }
                    None => break,
                }
            };
            let Frame::Audio(audio) = &pending.frame else {
                return Err(Error::from_kind(ErrorKind::InvalidData));
            };
            let buffer = audio.buffer();
            if buffer.channels() != channels {
                return Err(Error::from_kind(ErrorKind::Unsupported));
            }
            if buffer.frames() == 0 {
                return Err(Error::from_kind(ErrorKind::InvalidData));
            }
            let available = buffer.frames() - pending.cursor;
            let take = available.min(frames - written);
            let end = pending
                .anchor
                .checked_add((pending.cursor + take) as u64)
                .ok_or_else(|| Error::from_kind(ErrorKind::TimeOverflow))?;
            for (channel, out) in dst.iter_mut().enumerate() {
                let src = buffer
                    .channel(channel)
                    .ok_or_else(|| Error::from_kind(ErrorKind::InvalidData))?;
                out[written..written + take]
                    .copy_from_slice(&src[pending.cursor..pending.cursor + take]);
            }
            pending.cursor += take;
            written += take;
            self.position = end;
            self.position_provenance = pending.provenance;
            if pending.cursor >= buffer.frames() {
                self.pending = None;
            }
        }
        Ok(ReadOutcome {
            frames: written,
            eof: self.finished && written < frames,
        })
    }

    /// Frame-accurate source-frame seek: demuxer seek → decoder flush
    /// → decode-discard forward to `target`.
    ///
    /// `metadata().seekable == Fact::Unsupported` reports
    /// [`ErrorKind::Unsupported`] without touching the position; a
    /// `NotDeclared` capability is attempted (not declared is not a
    /// refusal). The receipt reports the real landing — including
    /// `landed > requested` when the demuxer could not land early
    /// enough.
    ///
    /// **RT contract:** non-RT only — demuxer seek + decoder flush +
    /// a variable number of decode/discard steps.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] (unseekable),
    /// [`ErrorKind::InvalidValue`]/[`ErrorKind::Io`] (demuxer seek),
    /// [`ErrorKind::TimeOverflow`] (frame→time conversion).
    pub fn seek_source_frame(&mut self, target: SourceFrame) -> Result<SeekReceipt> {
        self.begin_seek(target)?;
        self.finish_seek(target)
    }

    // Preserve the distinction between a rejected command and a decode
    // failure after the demuxer already accepted the new generation.
    pub(crate) fn begin_seek(&mut self, target: SourceFrame) -> Result<()> {
        if matches!(self.meta.seekable, Fact::Unsupported) {
            return Err(Error::from_kind(ErrorKind::Unsupported));
        }
        let base = TimeBase::sample_rate(self.meta.canonical.sample_rate.get())
            .map_err(|_| Error::from_kind(ErrorKind::InvalidValue))?;
        let ticks =
            i64::try_from(target.0).map_err(|_| Error::from_kind(ErrorKind::TimeOverflow))?;
        self.demuxer.seek(MediaTime::new(ticks, base))?;
        self.pending = None;
        self.drained = false;
        self.finished = false;
        self.position = target.0;
        self.position_provenance = TimestampProvenance::Estimated;
        Ok(())
    }

    pub(crate) fn finish_seek(&mut self, target: SourceFrame) -> Result<SeekReceipt> {
        self.decoder.flush()?;
        let mut first = None;
        let mut previous_end = None;
        while let Some(frame) = self.decode_frame()? {
            let mut block = self.block(frame, previous_end.unwrap_or(target.0));
            let (start, provenance) = (block.anchor, block.provenance);
            let landing = *first.get_or_insert((start, provenance));
            let cursor = match (&block.frame, self.mode) {
                (Frame::Audio(audio), DecodeMode::Canonical) => {
                    let count = audio.buffer().frames();
                    if count == 0 || previous_end.is_some_and(|end| start < end) {
                        return Err(Error::from_kind(ErrorKind::InvalidData));
                    }
                    let end = start
                        .checked_add(count as u64)
                        .ok_or_else(|| Error::from_kind(ErrorKind::TimeOverflow))?;
                    if end <= target.0 {
                        previous_end = Some(end);
                        continue;
                    }
                    usize::try_from(target.0.saturating_sub(start))
                        .map_err(|_| Error::from_kind(ErrorKind::TimeOverflow))?
                }
                (Frame::NativeAudio(_), DecodeMode::Native) => 0,
                _ => return Err(Error::from_kind(ErrorKind::InvalidData)),
            };
            self.position = start + cursor as u64;
            self.position_provenance = provenance;
            block.cursor = cursor;
            self.pending = Some(block);
            let (landed, landing_provenance) = if start > target.0 {
                (start, provenance)
            } else {
                landing
            };
            return Ok(SeekReceipt {
                requested: target,
                landed: SourceFrame(landed),
                landing_provenance,
            });
        }
        self.position = target.0;
        self.position_provenance = TimestampProvenance::Estimated;
        Ok(SeekReceipt {
            requested: target,
            landed: target,
            landing_provenance: self.position_provenance,
        })
    }

    /// Re-opens the reader on a freshly-probed demuxer — the reopen
    /// path of the source-lifecycle contract: stream id and decode
    /// mode are retained, metadata is re-derived from the new probe,
    /// position resets to the stream start.
    ///
    /// **RT contract:** non-RT only — decoder rebuild.
    ///
    /// # Errors
    ///
    /// Same classes as [`open`](Self::open).
    pub fn reopen(&mut self, demuxer: Box<dyn Demuxer + 'a>) -> Result<()> {
        let meta = stream_metadata(demuxer.as_ref(), self.stream, self.mode)?;
        if !matches!(meta.stream.facts.decodable, Fact::Known(())) {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let decoder = demuxer.make_decoder(self.stream, self.mode)?;
        self.demuxer = demuxer;
        self.decoder = decoder;
        self.meta = meta;
        self.pending = None;
        self.position = 0;
        self.position_provenance = TimestampProvenance::Estimated;
        self.drained = false;
        self.finished = false;
        Ok(())
    }

    /// The pts-derived source-frame index of a frame's first sample —
    /// `None` when the frame carries no resolvable timestamp.
    fn frame_anchor(&self, frame: &Frame) -> Option<u64> {
        let rate_base = TimeBase::sample_rate(self.meta.canonical.sample_rate.get()).ok()?;
        let time = match frame {
            Frame::Audio(audio) => Some(audio.pts().time),
            Frame::NativeAudio(native) => self
                .meta
                .stream
                .stream
                .time_base
                .value()
                .map(|base| native.pts().at(base)),
            _ => None,
        }?;
        let converted = time.convert(rate_base, Rounding::Floor).ok()?;
        u64::try_from(converted.value()).ok()
    }

    /// The provenance of a frame's timestamp.
    fn frame_provenance(frame: &Frame) -> TimestampProvenance {
        match frame {
            Frame::Audio(audio) => audio.pts().provenance,
            Frame::NativeAudio(native) => native.pts().provenance,
            _ => TimestampProvenance::Estimated,
        }
    }

    // An unanchored decoder may synthesize zero on flush. For canonical
    // samples the request (then the previous decoded end) is our estimate;
    // never discard PCM on the authority of an estimated decoder clock.
    fn block(&self, frame: Frame, fallback: u64) -> Pending {
        let provenance = Self::frame_provenance(&frame);
        let anchor =
            if matches!(&frame, Frame::Audio(_)) && provenance == TimestampProvenance::Estimated {
                None
            } else {
                self.frame_anchor(&frame)
            };
        Pending {
            frame,
            anchor: anchor.unwrap_or(fallback),
            provenance: if anchor.is_some() {
                provenance
            } else {
                TimestampProvenance::Estimated
            },
            cursor: 0,
        }
    }
}
