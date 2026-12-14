//! Opt-in single-stream native FLAC integrity evidence (RFC 9639 §8.2).
//! MD5 concerns the decoded interleaved signed PCM, not container identity.
use crate::{SymphoniaDecoder, SymphoniaDemuxer, decoder::Mode, open_demuxer};
use ruviform_audio_core::SampleFormat;
use ruviform_media_core::{Fact, StreamId};
use ruviform_media_io::{
    CodecFormat, CodecId, Decoder, Demuxer, Error, ErrorKind, Frame, MediaSource, NativeAudioFrame,
    Result,
};
use std::io::SeekFrom;

/// Raw STREAMINFO declarations for the supported FLAC profile.
#[derive(Debug, Copy, Clone)]
#[non_exhaustive]
pub struct FlacFacts {
    /// Declared sample rate.
    pub rate: u32,
    /// Channel count.
    pub channels: u8,
    /// Declared source precision, never inferred from the S32 buffer.
    pub original_bits: u8,
    /// Raw 36-bit total, including zero.
    pub raw_total: u64,
    /// Total when declared.
    pub total: Fact<u64>,
    /// Raw 16-byte checksum, including all-zero sentinel.
    pub raw_md5: [u8; 16],
    /// Declared checksum only.
    pub md5: Fact<[u8; 16]>,
}
/// One unchanged native block plus the exact source representation.
#[derive(Debug)]
#[non_exhaustive]
pub struct FlacBlock {
    /// Original native output including PTS.
    pub frame: NativeAudioFrame,
    /// Bits per original signed PCM sample.
    pub original_bits: u8,
    /// Arithmetic right shift from decoded S32 to the source integer.
    shift: u8,
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn unsupported() -> Error {
    Error::from_kind(ErrorKind::Unsupported)
}
fn overflow() -> Error {
    Error::from_kind(ErrorKind::TimeOverflow)
}
fn io(e: std::io::Error) -> Error {
    Error::with_source(ErrorKind::Io, e)
}
impl FlacBlock {
    /// Arithmetic shift guaranteed to be eight or sixteen.
    #[must_use]
    pub const fn shift(&self) -> u8 {
        self.shift
    }
    /// Recover signed source integers in interleaved order, without f32.
    /// The reader has already verified the range and alignment of every word.
    pub fn integers(&self) -> impl ExactSizeIterator<Item = i32> + '_ {
        self.frame.samples().iter().map(|s| word(*s) >> self.shift)
    }
}
#[allow(clippy::cast_possible_truncation)] // Caller checks finite integral S32 before conversion.
fn word(value: f64) -> i32 {
    value as i32
}
fn aligned(value: f64, shift: u8) -> bool {
    value.is_finite()
        && value.fract() == 0.0
        && value >= f64::from(i32::MIN)
        && value <= f64::from(i32::MAX)
        && word(value) & ((1i32 << shift) - 1) == 0
}
/// MD5 result independent of the declared sample count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlacIntegrity {
    /// No checksum in STREAMINFO.
    Unspecified,
    /// Verification disabled or no decision from the decoder.
    NotChecked,
    /// PCM checksum matched.
    Verified,
    /// PCM checksum differed.
    Mismatch,
}
/// Comparison of measured frames with the declared total.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlacLength {
    /// Total was zero (unknown).
    Unspecified,
    /// Actual count matched.
    Matched,
    /// Count differed.
    Mismatch,
}
/// Evidence only after normal demux EOF, drain and complete consumption.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct FlacReceipt {
    /// Unmodified source declarations.
    pub facts: FlacFacts,
    /// Decoded PCM frames per channel.
    pub measured_frames: u64,
    /// Measured count vs. header.
    pub length: FlacLength,
    /// Independent checksum result.
    pub integrity: FlacIntegrity,
}
fn header(source: &mut impl MediaSource) -> Result<FlacFacts> {
    let start = source.stream_position().map_err(|_| unsupported())?;
    let mut bytes = [0; 42];
    let read = source.read_exact(&mut bytes);
    if source.seek(SeekFrom::Start(start)).map_err(io)? != start {
        return Err(Error::from_kind(ErrorKind::Io));
    }
    read.map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            Error::with_source(ErrorKind::UnexpectedEos, e)
        } else {
            io(e)
        }
    })?;
    if &bytes[..4] != b"fLaC" {
        return Err(unsupported());
    }
    if bytes[4] & 0x7f != 0 || bytes[5..8] != [0, 0, 34] {
        return Err(invalid());
    }
    let packed = u64::from_be_bytes(bytes[18..26].try_into().map_err(|_| invalid())?);
    let rate = u32::try_from(packed >> 44).map_err(|_| invalid())?;
    let channels = u8::try_from(((packed >> 41) & 7) + 1).map_err(|_| invalid())?;
    let original_bits = u8::try_from(((packed >> 36) & 31) + 1).map_err(|_| invalid())?;
    let raw_total = packed & ((1 << 36) - 1);
    let raw_md5 = bytes[26..42].try_into().map_err(|_| invalid())?;
    if rate == 0 || original_bits < 4 {
        return Err(invalid());
    }
    if channels > 2 || !matches!(original_bits, 16 | 24) {
        return Err(unsupported());
    }
    Ok(FlacFacts {
        rate,
        channels,
        original_bits,
        raw_total,
        total: Fact::from_option((raw_total != 0).then_some(raw_total)),
        raw_md5,
        md5: Fact::from_option((raw_md5 != [0; 16]).then_some(raw_md5)),
    })
}
// The backend uses an over-declared sample count as a truncation hint.
// Check physical coverage independently: all bytes after the final metadata
// block must belong to complete, CRC-checked frames. No resync gaps, extra
// trailers, or error-to-EOF conversions.
fn payload_bytes(source: &mut impl MediaSource) -> Result<u64> {
    let start = source.stream_position().map_err(io)?;
    let end = source.seek(SeekFrom::End(0)).map_err(|_| unsupported())?;
    let mut pos = start.checked_add(4).ok_or_else(overflow)?;
    for index in 0..65_536 {
        if end.saturating_sub(pos) < 4 {
            return Err(Error::from_kind(ErrorKind::UnexpectedEos));
        }
        source.seek(SeekFrom::Start(pos)).map_err(io)?;
        let mut h = [0; 4];
        source.read_exact(&mut h).map_err(io)?;
        let ty = h[0] & 0x7f;
        if ty == 127 || index > 0 && ty == 0 {
            return Err(invalid());
        }
        let size = u32::from_be_bytes([0, h[1], h[2], h[3]]);
        pos = pos.checked_add(4 + u64::from(size)).ok_or_else(overflow)?;
        if pos > end {
            return Err(Error::from_kind(ErrorKind::UnexpectedEos));
        }
        if h[0] & 0x80 != 0 {
            if source.seek(SeekFrom::Start(start)).map_err(io)? != start {
                return Err(Error::from_kind(ErrorKind::Io));
            }
            return Ok(end - pos);
        }
    }
    Err(unsupported())
}
fn valid_frame(bytes: &[u8]) -> bool {
    if bytes.len() < 8 {
        return false;
    }
    let mut crc = 0u16;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc == 0
}
#[derive(PartialEq)]
enum Stage {
    Reading,
    Draining,
    Done,
    Failed,
}
/// Non-RT native FLAC reader. No seek or packet injection. Drop to cancel.
/// The budget limits accepted decoded frames, not codec-internal allocation.
pub struct FlacCheckedReader {
    demux: SymphoniaDemuxer,
    decoder: SymphoniaDecoder,
    id: StreamId,
    facts: FlacFacts,
    verify: bool,
    limit: usize,
    stage: Stage,
    measured: u64,
    remaining: u64,
}
impl FlacCheckedReader {
    /// Open seekable standalone 16/24-bit, mono/stereo FLAC. Does not alter
    /// default decoder verification policy.
    ///
    /// # Errors
    /// Zero budget, unsupported profile, header/stream conflict, probe or I/O failure.
    pub fn open(
        mut source: impl MediaSource + 'static,
        verify: bool,
        max_frames_per_packet: usize,
    ) -> Result<Self> {
        if max_frames_per_packet == 0 {
            return Err(Error::from_kind(ErrorKind::InvalidValue));
        }
        let facts = header(&mut source)?;
        let remaining = payload_bytes(&mut source)?;
        let demux = open_demuxer(source)?;
        let [stream] = demux.streams() else {
            return Err(unsupported());
        };
        let CodecFormat::Audio(format) = &stream.codec.format else {
            return Err(unsupported());
        };
        if stream.codec.codec != CodecId::Flac
            || format.sample_rate.get() != facts.rate
            || format.layout.channels() != u32::from(facts.channels)
        {
            return Err(invalid());
        }
        let id = stream.stream.id;
        let verify = verify && matches!(facts.md5, Fact::Known(_));
        let decoder = demux.make_decoder_in(id, Mode::Native, verify)?;
        Ok(Self {
            demux,
            decoder,
            id,
            facts,
            verify,
            limit: max_frames_per_packet,
            stage: Stage::Reading,
            measured: 0,
            remaining,
        })
    }
    /// Header facts, independent of whether verification was requested.
    #[must_use]
    pub const fn facts(&self) -> &FlacFacts {
        &self.facts
    }
    /// Consume one verified native block; stable EOF only after draining.
    ///
    /// # Errors
    /// Demux, decoder, alignment, budget or count errors invalidate the receipt.
    pub fn decode_next(&mut self) -> Result<Option<FlacBlock>> {
        if self.stage == Stage::Done {
            return Ok(None);
        }
        if self.stage == Stage::Failed {
            return Err(invalid());
        }
        let result = self.poll();
        if result.is_err() {
            self.stage = Stage::Failed;
        }
        result
    }
    fn poll(&mut self) -> Result<Option<FlacBlock>> {
        loop {
            if let Some(output) = self.decoder.receive_frame()? {
                let Frame::NativeAudio(frame) = output else {
                    return Err(invalid());
                };
                let channels = usize::from(self.facts.channels);
                let format = frame.format();
                let shift = 32 - self.facts.original_bits;
                let values = frame.samples();
                let n = values.len() / channels;
                if format.sample_format != SampleFormat::S32
                    || format.sample_rate.get() != self.facts.rate
                    || format.layout.channels() != u32::from(self.facts.channels)
                    || n == 0
                    || n > self.limit
                    || !values.len().is_multiple_of(channels)
                    || !values.iter().all(|s| aligned(*s, shift))
                {
                    return Err(invalid());
                }
                self.measured = self.measured.checked_add(n as u64).ok_or_else(overflow)?;
                return Ok(Some(FlacBlock {
                    frame,
                    original_bits: self.facts.original_bits,
                    shift,
                }));
            }
            if self.stage == Stage::Draining {
                self.stage = Stage::Done;
                return Ok(None);
            }
            if self.remaining == 0 {
                self.decoder.drain()?;
                self.stage = Stage::Draining;
                continue;
            }
            let packet = self
                .demux
                .read_packet()?
                .ok_or_else(|| Error::from_kind(ErrorKind::UnexpectedEos))?;
            if packet.stream != self.id || !valid_frame(&packet.data) {
                return Err(invalid());
            }
            self.remaining = self
                .remaining
                .checked_sub(packet.data.len() as u64)
                .ok_or_else(invalid)?;
            self.decoder.send_packet(packet)?;
        }
    }
    /// Finalize exactly once. A completed receipt is not necessarily a match.
    ///
    /// # Errors
    /// Reader failed or was not consumed through the final EOF.
    pub fn finish(self) -> Result<FlacReceipt> {
        if self.stage != Stage::Done {
            return Err(invalid());
        }
        let length = match self.facts.total {
            Fact::Known(n) if n == self.measured => FlacLength::Matched,
            Fact::Known(_) => FlacLength::Mismatch,
            _ => FlacLength::Unspecified,
        };
        let decision = self.decoder.final_verification();
        let integrity = match (self.facts.md5, self.verify, decision) {
            (Fact::NotDeclared, _, _) => FlacIntegrity::Unspecified,
            (_, true, Some(true)) => FlacIntegrity::Verified,
            (_, true, Some(false)) => FlacIntegrity::Mismatch,
            _ => FlacIntegrity::NotChecked,
        };
        Ok(FlacReceipt {
            facts: self.facts,
            measured_frames: self.measured,
            length,
            integrity,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn left_aligned_s32_only() {
        for x in [1.0, -257.0, 0.5, f64::INFINITY, f64::NAN, 2_147_483_648.0] {
            assert!(!aligned(x, 8));
        }
        for x in [-2_147_483_648.0, -256.0, 0.0, 256.0, 2_147_483_392.0] {
            assert!(aligned(x, 8));
        }
    }
}
