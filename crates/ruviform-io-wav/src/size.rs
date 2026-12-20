//! Shared preflight, header and append geometry.
use crate::{
    BextMetadata, BextTimeReference,
    encoder::validate_stream,
    wav::{self, Wire},
};
use ruviform_media_io::{Error, ErrorKind, Result, StreamInfo};

/// Explicit RIFF dialect. No automatic promotion.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WavContainer {
    /// 32-bit RIFF and payload sizes.
    Classic,
    /// RF64 with a single fixed-size ds64 chunk.
    Rf64,
}
/// Opt-in WAV output profile. Does not alter the legacy capability report.
#[derive(Clone, Debug)]
pub struct WavWriteOptions {
    pub(crate) container: WavContainer,
    bext: Option<BextMetadata>,
}
impl WavWriteOptions {
    /// Unadorned classic RIFF.
    #[must_use]
    pub const fn classic() -> Self {
        Self {
            container: WavContainer::Classic,
            bext: None,
        }
    }
    /// Always emit RF64, even for an empty input.
    #[must_use]
    pub const fn rf64() -> Self {
        Self {
            container: WavContainer::Rf64,
            bext: None,
        }
    }
    /// Set the explicit first-sample reference in the bounded bext metadata.
    /// Existing caller-approved fields are preserved; only the reference changes.
    /// Without existing metadata this creates an otherwise zero-filled v0 bext.
    /// The unsigned 64-bit value is preserved even when it is outside one
    /// day at the stream rate. Not a declaration of general BWF compliance.
    #[must_use]
    pub fn with_bext_time_reference(mut self, reference: BextTimeReference) -> Self {
        let metadata = self.bext.take().map_or_else(
            || BextMetadata::new(reference),
            |metadata| metadata.with_reference(reference),
        );
        self.bext = Some(metadata);
        self
    }
    /// Add one validated bext chunk carrying caller-approved fields.
    /// Arbitrary unvalidated chunk bytes are not accepted.
    #[must_use]
    pub fn with_bext_metadata(mut self, metadata: BextMetadata) -> Self {
        self.bext = Some(metadata);
        self
    }
    pub(crate) fn header(&self, wire: &Wire) -> (Vec<u8>, u64) {
        let (mut header, _) = wav::header(wire);
        header.truncate(header.len() - 8);
        let extended = self.container == WavContainer::Rf64;
        if extended {
            header[..8].copy_from_slice(b"RF64\xff\xff\xff\xff");
            let mut ds = [0_u8; 36];
            ds[..8].copy_from_slice(b"ds64\x1c\0\0\0");
            header.splice(12..12, ds);
        }
        if let Some(metadata) = &self.bext {
            let payload = metadata.payload();
            let len = u32::try_from(payload.len()).expect("approved bext length is validated");
            header.extend_from_slice(b"bext");
            header.extend_from_slice(&len.to_le_bytes());
            header.extend_from_slice(&payload);
            if payload.len() & 1 == 1 {
                header.push(0);
            }
        }
        header.extend_from_slice(b"data");
        let offset = header.len() as u64;
        header.extend_from_slice(&if extended { u32::MAX } else { 0 }.to_le_bytes());
        (header, offset)
    }
    pub(crate) fn plan(&self, wire: &Wire, frames: u64) -> Result<WavSizePlan> {
        let header_bytes = 44_u64
            + 24 * u64::from(wire.extensible)
            + 36 * u64::from(self.container == WavContainer::Rf64)
            + self.bext.as_ref().map_or(0, BextMetadata::chunk_len);
        let align = u64::from(wire.block_align);
        let ceiling = match self.container {
            WavContainer::Classic => u64::from(u32::MAX) + 8,
            WavContainer::Rf64 => u64::MAX,
        };
        // Header starts on an even boundary; reserve a pad for every odd payload.
        let even_capacity = ceiling
            .checked_sub(header_bytes)
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidData))?
            & !1;
        let max_frames = (even_capacity / align).min(i64::MAX as u64);
        if frames > max_frames {
            return Err(Error::from_kind(ErrorKind::InvalidData));
        }
        let data_bytes = frames
            .checked_mul(align)
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidData))?;
        let pad_bytes = data_bytes & 1;
        let file_len = header_bytes
            .checked_add(data_bytes)
            .and_then(|v| v.checked_add(pad_bytes))
            .ok_or_else(|| Error::from_kind(ErrorKind::InvalidData))?;
        Ok(WavSizePlan {
            container: self.container,
            header_bytes,
            data_bytes,
            pad_bytes,
            file_len,
            riff_size: file_len - 8,
            frames,
            max_frames,
            max_data_bytes: max_frames * align,
        })
    }
}
/// Exact non-RT file geometry for one validated PCM stream and profile.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WavSizePlan {
    /// Requested dialect.
    pub container: WavContainer,
    /// Offset of PCM relative to the beginning of the file.
    pub header_bytes: u64,
    /// Actual audio payload only.
    pub data_bytes: u64,
    /// Zero or one trailing alignment byte.
    pub pad_bytes: u64,
    /// Total including all headers and pad.
    pub file_len: u64,
    /// Total excluding first eight bytes.
    pub riff_size: u64,
    /// Sample frames per channel.
    pub frames: u64,
    /// Largest exact duration supported for this format.
    pub max_frames: u64,
    /// Largest aligned payload after accounting for all overhead.
    pub max_data_bytes: u64,
}
/// Compute exact capacity before writing. Non-RT; accepts the same stream
/// declarations as the PCM encoder.
///
/// # Errors
/// Invalid stream or unrepresentable size.
pub fn plan_wav(stream: &StreamInfo, frames: u64, opts: &WavWriteOptions) -> Result<WavSizePlan> {
    let (_, _, wire) = validate_stream(stream)?;
    opts.plan(&wire, frames)
}
