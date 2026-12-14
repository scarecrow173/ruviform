//! Count-only channels and verbatim IEEE double bits, outside the f32 encoder.
use crate::WavReceipt;
use ruviform_audio_core::SampleRate;
use ruviform_media_core::MediaDuration;
use ruviform_media_io::{Error, ErrorKind, MediaSink, Result};
use std::io::SeekFrom;

fn io(e: std::io::Error) -> Error {
    Error::with_source(ErrorKind::Io, e)
}
fn invalid() -> Error {
    Error::from_kind(ErrorKind::InvalidValue)
}
fn size_error() -> Error {
    Error::from_kind(ErrorKind::InvalidData)
}
fn append_size(old: u32, samples: usize) -> Result<u32> {
    let next = u32::try_from(samples)
        .ok()
        .and_then(|n| n.checked_mul(8))
        .and_then(|d| old.checked_add(d))
        .ok_or_else(size_error)?;
    next.checked_add(36).ok_or_else(size_error)?;
    Ok(next)
}

/// Non-RT RIFF writer for interleaved f64 values. Records only channel count,
/// not speaker positions. Does not reinterpret sample scale, declare PTS or
/// guarantee compatibility with players requiring extended headers.
/// Call [`Self::finish`] for a receipt. Dropping never publishes or seals a file.
#[derive(Debug)]
pub struct NativeF64WavWriter<S: MediaSink> {
    sink: S,
    align: u16,
    rate: SampleRate,
    bytes: u32,
    poisoned: bool,
}
impl<S: MediaSink> NativeF64WavWriter<S> {
    /// Start an empty seekable sink with a 44-byte IEEE float header.
    ///
    /// # Errors
    /// Invalid channel count, byte rate, nonempty file or sink I/O error.
    pub fn new(mut sink: S, channels: u16, sample_rate: SampleRate) -> Result<Self> {
        let align = channels
            .checked_mul(8)
            .filter(|&a| a != 0)
            .ok_or_else(invalid)?;
        let byte_rate = sample_rate
            .get()
            .checked_mul(u32::from(align))
            .ok_or_else(invalid)?;
        if sink.seek(SeekFrom::End(0)).map_err(io)? != 0 {
            return Err(invalid());
        }
        let mut header =
            *b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\x40\0data\0\0\0\0";
        header[22..24].copy_from_slice(&channels.to_le_bytes());
        header[24..28].copy_from_slice(&sample_rate.get().to_le_bytes());
        header[28..32].copy_from_slice(&byte_rate.to_le_bytes());
        header[32..34].copy_from_slice(&align.to_le_bytes());
        sink.write_all(&header).map_err(io)?;
        Ok(Self {
            sink,
            align,
            rate: sample_rate,
            bytes: 0,
            poisoned: false,
        })
    }
    /// Append complete interleaved sample frames, preserving every bit.
    ///
    /// # Errors
    /// Partial frames and size overflows are rejected before writing.
    /// Any I/O failure permanently invalidates this output.
    pub fn write_interleaved(&mut self, samples: &[f64]) -> Result<()> {
        if self.poisoned {
            return Err(size_error());
        }
        if !samples.len().is_multiple_of(usize::from(self.align / 8)) {
            return Err(invalid());
        }
        let next = append_size(self.bytes, samples.len())?;
        let mut scratch = [0u8; 8192];
        for values in samples.chunks(1024) {
            for (dst, x) in scratch.as_chunks_mut::<8>().0.iter_mut().zip(values) {
                dst.copy_from_slice(&x.to_bits().to_le_bytes());
            }
            self.poisoned = true;
            self.sink
                .write_all(&scratch[..values.len() * 8])
                .map_err(io)?;
            self.poisoned = false;
        }
        self.bytes = next;
        Ok(())
    }
    /// Validate the length, patch both sizes and flush. Durability, independent
    /// readback and publication are the caller's responsibility.
    ///
    /// # Errors
    /// Failed prior write, size mismatch or I/O failure while finalizing.
    pub fn finish(mut self) -> Result<(S, WavReceipt)> {
        if self.poisoned
            || self.sink.seek(SeekFrom::End(0)).map_err(io)? != 44 + u64::from(self.bytes)
        {
            return Err(size_error());
        }
        self.sink.seek(SeekFrom::Start(4)).map_err(io)?;
        self.sink
            .write_all(&(36 + self.bytes).to_le_bytes())
            .map_err(io)?;
        self.sink.seek(SeekFrom::Start(40)).map_err(io)?;
        self.sink.write_all(&self.bytes.to_le_bytes()).map_err(io)?;
        self.sink.seek(SeekFrom::End(0)).map_err(io)?;
        self.sink.flush().map_err(io)?;
        let frames = self.bytes / u32::from(self.align);
        Ok((
            self.sink,
            WavReceipt {
                total_frames: frames.into(),
                total_bytes: self.bytes.into(),
                first_pts_ticks: None,
                duration: MediaDuration::new(frames.into(), self.rate.time_base()),
            },
        ))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_complete_stereo_frame() {
        let last = 4_294_967_248;
        assert_eq!(append_size(last - 16, 2).unwrap(), last);
        assert!(append_size(last, 2).is_err());
        assert!(append_size(0, usize::MAX).is_err());
    }
}
