//! [`WavMuxer`] — the [`Packet`] → RIFF/WAVE half of the WAV backend.
//!
//! Construction writes the complete `RIFF/WAVE` header immediately
//! (`fmt ` + `data` with zeroed sizes); `write_packet` appends packet
//! payloads to the `data` chunk; [`WavMuxer::finalize`] seeks back and
//! patches both size fields, pads the data chunk to even alignment,
//! flushes, and returns a [`WavReceipt`] — the only completion
//! receipt this backend issues. `Drop` retries a best-effort finalize
//! but its result is unobservable and never claimed as completion.
//!
//! Classic by default. RF64 requires explicit options. A failed write
//! or finalize permanently rules out completion on this sink.

use crate::encoder::validate_stream;
use crate::wav::{self, Wire};
use crate::{WavContainer, WavWriteOptions};
use ruviform_media_core::{Fact, MediaDuration};
use ruviform_media_io::{Error, ErrorKind, MediaSink, Muxer, Packet, Result, StreamInfo};
use std::io::SeekFrom;

/// Checked-completion receipt for a finalized WAV file — returned by
/// [`WavMuxer::finalize`], the only path that may claim the output is
/// complete.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WavReceipt {
    /// Whole interleaved frames written to the `data` chunk
    /// (`data_bytes / block_align`).
    pub total_frames: u64,
    /// Bytes written to the `data` chunk (payload only, excluding
    /// header and pad).
    pub total_bytes: u64,
    /// Stream duration in the stream's time base (`1/rate` ticks =
    /// frames).
    pub duration: MediaDuration,
    /// First packet's pts in stream ticks, when any packet carried
    /// one — reported for diagnostics because plain WAV cannot
    /// represent a nonzero start offset.
    pub first_pts_ticks: Option<i64>,
}

/// PCM WAV muxer over a [`MediaSink`]: header at open, packet append,
/// size-backpatch finalize.
///
/// **RT contract:** non-RT only — every method may block on sink I/O.
#[derive(Debug)]
pub struct WavMuxer<S: MediaSink> {
    /// The output sink — `Option` only so `into_sink` can take it
    /// out of a `Drop`-implementing type.
    sink: Option<S>,
    /// The declared stream, normalized to the container's actual
    /// time base (`1/rate`).
    streams: Vec<StreamInfo>,
    /// Wire parameters from the declared stream.
    wire: Wire,
    /// Byte offset of the `data` chunk's size field.
    data_size_offset: u64,
    /// Bytes written to the `data` chunk.
    data_bytes: u64,
    /// First packet pts seen, for the receipt.
    first_pts_ticks: Option<i64>,
    /// Completion receipt once finalized.
    receipt: Option<WavReceipt>,
    options: WavWriteOptions,
    poisoned: bool,
}

impl<S: MediaSink> WavMuxer<S> {
    /// Opens a WAV file on `sink` for exactly one declared audio
    /// stream, writing the header immediately.
    ///
    /// The declared stream follows the same rules as
    /// [`WavEncoder::new`](crate::WavEncoder::new): `kind = Audio`,
    /// `codec = Pcm`, canonical `format` = `Audio(F32)`, wire encoding
    /// in `native_format`.
    ///
    /// **RT contract:** non-RT only — writes the header to the sink.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] — anything outside
    /// `wav_capabilities` (non-PCM codec, unsupported wire format,
    /// more than one stream).
    /// [`ErrorKind::InvalidValue`] — malformed stream declaration.
    /// [`ErrorKind::Io`] — header write failed.
    pub fn new(sink: S, streams: &[StreamInfo]) -> Result<Self> {
        Self::start(sink, streams, WavWriteOptions::classic(), false)
    }
    /// Non-RT. Open an empty seekable sink with an explicit container and metadata.
    ///
    /// # Errors
    /// Invalid stream or metadata, nonempty sink, or header I/O failure.
    pub fn with_options(sink: S, streams: &[StreamInfo], options: WavWriteOptions) -> Result<Self> {
        Self::start(sink, streams, options, true)
    }
    fn start(
        mut sink: S,
        streams: &[StreamInfo],
        options: WavWriteOptions,
        require_empty: bool,
    ) -> Result<Self> {
        if streams.len() != 1 {
            return Err(Error::with_source(
                ErrorKind::Unsupported,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "WAV carries exactly one audio stream, got {}",
                        streams.len()
                    ),
                ),
            ));
        }
        let (_, native, wire) = validate_stream(&streams[0])?;
        let mut declared = streams[0].clone();
        // The container's time base is `1/rate` — derived fact, not a
        // fabricated guess: PCM WAV units are interleaved frames.
        declared.stream.time_base = Fact::known(native.sample_rate.time_base());
        declared.facts.decodable = Fact::NotDeclared;
        let plan = options.plan(&wire, 0)?;
        if require_empty
            && sink
                .seek(SeekFrom::End(0))
                .map_err(|e| Error::with_source(ErrorKind::Io, e))?
                != 0
        {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let (header, data_size_offset) = options.header(&wire);
        debug_assert_eq!(header.len() as u64, plan.header_bytes);
        sink.write_all(&header)
            .map_err(|error| Error::with_source(ErrorKind::Io, error))?;
        Ok(Self {
            sink: Some(sink),
            streams: vec![declared],
            wire,
            data_size_offset,
            data_bytes: 0,
            first_pts_ticks: None,
            receipt: None,
            options,
            poisoned: false,
        })
    }

    /// Finalizes the file: pads the data chunk to even, backpatches
    /// the `RIFF` and `data` sizes, flushes the sink, and returns the
    /// completion receipt.
    ///
    /// This is the checked completion path — a `WavReceipt` exists
    /// only when every byte reached the sink. Durability (sync +
    /// atomic publish) is the caller's next step, e.g.
    /// `ruviform_io_file::SealedFile::publish`.
    ///
    /// **RT contract:** non-RT only — seeks and writes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidData`] — `finalize` was already called.
    /// [`ErrorKind::Io`] — seek/write/flush failed.
    pub fn finalize(&mut self) -> Result<WavReceipt> {
        if self.poisoned || self.receipt.is_some() {
            return Err(Error::with_source(
                ErrorKind::InvalidData,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "finalize already attempted or sink failed",
                ),
            ));
        }
        self.poisoned = true;
        let receipt = self.finalize_inner()?;
        self.poisoned = false;
        self.receipt = Some(receipt);
        Ok(receipt)
    }

    fn finalize_inner(&mut self) -> Result<WavReceipt> {
        let Some(sink) = self.sink.as_mut() else {
            return Err(Error::from_kind(ErrorKind::InvalidData));
        };
        let frames = self.data_bytes / u64::from(self.wire.block_align);
        let plan = self.options.plan(&self.wire, frames)?;
        if plan.pad_bytes == 1 {
            // RIFF chunks are even-aligned; pad with a zero byte.
            sink.write_all(&[0])
                .map_err(|error| Error::with_source(ErrorKind::Io, error))?;
        }
        let file_len = sink
            .seek(SeekFrom::End(0))
            .map_err(|error| Error::with_source(ErrorKind::Io, error))?;
        let invalid = || Error::from_kind(ErrorKind::InvalidData);
        if file_len != plan.file_len {
            return Err(invalid());
        }
        let io = |e| Error::with_source(ErrorKind::Io, e);
        match self.options.container {
            WavContainer::Classic => {
                let riff = u32::try_from(plan.riff_size).map_err(|_| invalid())?;
                let data = u32::try_from(plan.data_bytes).map_err(|_| invalid())?;
                sink.seek(SeekFrom::Start(wav::RIFF_SIZE_OFFSET))
                    .map_err(io)?;
                sink.write_all(&riff.to_le_bytes()).map_err(io)?;
                sink.seek(SeekFrom::Start(self.data_size_offset))
                    .map_err(io)?;
                sink.write_all(&data.to_le_bytes()).map_err(io)?;
            }
            WavContainer::Rf64 => {
                sink.seek(SeekFrom::Start(20)).map_err(io)?;
                for size in [plan.riff_size, plan.data_bytes, frames] {
                    sink.write_all(&size.to_le_bytes()).map_err(io)?;
                }
            }
        }
        sink.seek(SeekFrom::End(0)).map_err(io)?;
        sink.flush().map_err(io)?;
        Ok(WavReceipt {
            total_frames: frames,
            total_bytes: self.data_bytes,
            duration: MediaDuration::new(
                i64::try_from(frames).map_err(|_| invalid())?,
                self.streams[0]
                    .stream
                    .time_base
                    .get()
                    .copied()
                    .unwrap_or(ruviform_media_core::TimeBase::COMMON_90K),
            ),
            first_pts_ticks: self.first_pts_ticks,
        })
    }

    /// The completion receipt, once `finalize` has succeeded.
    ///
    /// **RT contract:** non-RT only — borrow.
    #[must_use]
    pub const fn receipt(&self) -> Option<&WavReceipt> {
        self.receipt.as_ref()
    }

    /// Unwraps into the sink — useful after `finalize` when the caller
    /// wants the sink back (e.g. a `Cursor` for byte inspection in
    /// tests). Not a completion path — completion evidence is the
    /// `WavReceipt` returned by [`finalize`](Self::finalize).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Panics
    ///
    /// Panics only if the sink was already taken — impossible through
    /// the public API (`into_sink` consumes `self`).
    pub fn into_sink(mut self) -> S {
        // `Drop` runs on `self` after this returns, with `sink` set to
        // `None` — the best-effort finalize inside `Drop` short-circuits
        // on the missing sink.
        self.sink.take().expect("sink present until into_sink")
    }
}

impl<S: MediaSink> Muxer for WavMuxer<S> {
    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn write_packet(&mut self, packet: Packet) -> Result<()> {
        if self.poisoned || self.receipt.is_some() {
            return Err(Error::with_source(
                ErrorKind::InvalidData,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "write_packet after finalize or sink failure",
                ),
            ));
        }
        let stream = self.streams[0].stream.id;
        if packet.stream != stream {
            return Err(Error::with_source(
                ErrorKind::InvalidData,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "packet stream {:?} does not match declared {:?}",
                        packet.stream, stream
                    ),
                ),
            ));
        }
        let length = packet.data.len() as u64;
        if !length.is_multiple_of(u64::from(self.wire.block_align)) {
            return Err(Error::with_source(
                ErrorKind::InvalidData,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "packet payload is not a whole number of frames",
                ),
            ));
        }
        let next = self
            .data_bytes
            .checked_add(length)
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidData))?;
        self.options
            .plan(&self.wire, next / u64::from(self.wire.block_align))?;
        let Some(sink) = self.sink.as_mut() else {
            return Err(Error::from_kind(ErrorKind::InvalidData));
        };
        self.poisoned = true;
        sink.write_all(&packet.data)
            .map_err(|error| Error::with_source(ErrorKind::Io, error))?;
        self.poisoned = false;
        if self.first_pts_ticks.is_none() {
            self.first_pts_ticks = packet.pts.map(|pts| pts.ticks);
        }
        self.data_bytes = next;
        Ok(())
    }

    fn finish(&mut self) -> Result<()> {
        self.finalize().map(|_| ())
    }
}

impl<S: MediaSink> Drop for WavMuxer<S> {
    /// Best-effort finalize — never a completion guarantee. The
    /// checked path is [`WavMuxer::finalize`]/[`Muxer::finish`].
    fn drop(&mut self) {
        if !self.poisoned && self.receipt.is_none() {
            let _ = self.finalize_inner();
        }
    }
}

/// Backwards-compatible alias for the concrete muxer over an owned
/// boxed sink.
pub type BoxedWavMuxer = WavMuxer<Box<dyn MediaSink>>;

/// Convenience for callers that hold their sink behind
/// `Box<dyn MediaSink>` — identical to
/// [`WavMuxer::new`] but keeps the concrete type nameable.
///
/// **RT contract:** non-RT only — writes the header to the sink.
///
/// # Errors
///
/// Same as [`WavMuxer::new`].
pub fn open_boxed_muxer(sink: Box<dyn MediaSink>, streams: &[StreamInfo]) -> Result<BoxedWavMuxer> {
    WavMuxer::new(sink, streams)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WavOutputSpec;
    use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};

    fn spec() -> WavOutputSpec {
        WavOutputSpec {
            sample_rate: SampleRate::new(48_000).unwrap(),
            layout: ChannelLayout::Stereo,
            sample_format: SampleFormat::S16,
        }
    }

    #[test]
    fn empty_file_finalizes_to_valid_header() {
        let info = spec().stream_info();
        let cursor = std::io::Cursor::new(Vec::new());
        let mut muxer = WavMuxer::new(cursor, &[info]).unwrap();
        let receipt = muxer.finalize().unwrap();
        assert_eq!(receipt.total_frames, 0);
        assert_eq!(receipt.total_bytes, 0);
        let bytes = muxer.into_sink().into_inner();
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        assert_eq!(&bytes[8..12], b"WAVE");
    }

    #[test]
    fn second_finalize_is_invalid_data() {
        let info = spec().stream_info();
        let cursor = std::io::Cursor::new(Vec::new());
        let mut muxer = WavMuxer::new(cursor, &[info]).unwrap();
        muxer.finalize().unwrap();
        assert_eq!(muxer.finalize().unwrap_err().kind(), ErrorKind::InvalidData);
    }
}

#[cfg(test)]
mod sparse_boundary {
    use super::*;
    use crate::WavOutputSpec;
    use ruviform_audio_core::{ChannelLayout, SampleFormat, SampleRate};
    use ruviform_media_io::PacketFlags;
    use std::io::{Cursor, Read, Seek, Write};
    #[derive(Default)]
    struct Counter {
        prefix: Cursor<Vec<u8>>,
        end: u64,
    }
    impl Seek for Counter {
        fn seek(&mut self, at: SeekFrom) -> std::io::Result<u64> {
            match at {
                SeekFrom::End(0) => self.prefix.seek(SeekFrom::Start(self.end)),
                _ => self.prefix.seek(at),
            }
        }
    }
    impl Write for Counter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let end = self.prefix.position() + b.len() as u64;
            if self.prefix.position() < 80 {
                self.prefix.write_all(b)?;
            } else {
                self.prefix.set_position(end);
            }
            self.end = self.end.max(end);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn append_crosses_four_gib_only_when_explicit() {
        for opts in [WavWriteOptions::classic(), WavWriteOptions::rf64()] {
            let info = WavOutputSpec {
                sample_rate: SampleRate::new(96_000).unwrap(),
                layout: ChannelLayout::Stereo,
                sample_format: SampleFormat::F32,
            }
            .stream_info();
            let id = info.stream.id;
            let mut m = WavMuxer::with_options(Counter::default(), &[info], opts).unwrap();
            // Model a completed prefix; no multi-gigabyte allocation or file creation.
            let init = 4_294_967_256;
            m.data_bytes = init;
            let sink = m.sink.as_mut().unwrap();
            sink.end += init;
            sink.prefix.set_position(sink.end);
            let next = m.write_packet(Packet {
                stream: id,
                index: 0,
                pts: None,
                dts: None,
                duration: None,
                trim_start: 0,
                trim_end: 0,
                flags: PacketFlags::KEYFRAME,
                data: vec![0; 40],
            });
            let rf = opts.container == WavContainer::Rf64;
            assert_eq!(next.is_ok(), rf);
            let receipt = m.finalize().unwrap();
            let mut sink = m.into_sink();
            if rf {
                assert_eq!(receipt.total_bytes, 1 << 32);
                sink.prefix.set_position(20);
                for expected in [4_294_967_368_u64, 1 << 32, 536_870_912] {
                    let mut raw = [0; 8];
                    sink.prefix.read_exact(&mut raw).unwrap();
                    assert_eq!(u64::from_le_bytes(raw), expected);
                }
            } else {
                assert_eq!(receipt.total_bytes, init);
                assert_eq!(sink.end, init + 44);
            }
        }
    }
}
