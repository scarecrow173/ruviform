//! Non-RT, process-local CPU image input. Pixels never form part of a view or IPC message.

use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

use crate::view::{A11ySpec, ComponentKey, ComponentVisualState};

/// Preserve the pixel aspect ratio, either letterboxing or clipping the excess.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ImageFit {
    /// Entire image visible, centered.
    Contain,
    /// Fill the box and crop around the center.
    Cover,
}

/// Noninteractive destination for a separately supplied image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImageSlotSpec {
    /// Stable slot name within this view.
    pub key: ComponentKey,
    /// Logical width and height; when absent use the available layout box.
    pub size: Option<[NonZeroU16; 2]>,
    /// Aspect ratio policy.
    pub fit: ImageFit,
    /// Visual state.
    pub visual: ComponentVisualState,
    /// Accessibility label/semantics.
    pub a11y: A11ySpec,
}

/// Rejected before allocating an adapter texture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ImageInputError {
    /// Empty dimensions, or a dimension above 8192.
    Dimensions,
    /// Row pitch is shorter than the active image row.
    Stride,
    /// The byte count does not exactly match height times pitch.
    Length,
    /// Payload including padding exceeds 64 MiB, or arithmetic overflowed.
    Capacity,
    /// The supplied format is not straight-alpha, sRGB RGBA8.
    UnsupportedFormat,
}

/// Input layout; unsupported layouts are rejected, not silently reinterpreted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ImagePixelFormat {
    /// Byte order R,G,B,A; sRGB color, straight (unassociated) alpha, top row first.
    StraightSrgbRgba8,
    /// Explicitly unsupported: premultiplied samples require conversion by the supplier.
    PremultipliedSrgbRgba8,
}

/// Validated immutable storage for one picture. Not serialized or shared with the audio thread.
#[derive(Debug)]
pub struct CpuImage {
    width: u32,
    height: u32,
    stride: usize,
    bytes: Box<[u8]>,
}

impl CpuImage {
    /// Take ownership of a complete CPU frame (including final-row padding).
    ///
    /// # Errors
    /// Returns the specific format, dimensions, pitch, capacity, or length error.
    pub fn new(
        width: u32,
        height: u32,
        stride: usize,
        format: ImagePixelFormat,
        bytes: Vec<u8>,
    ) -> Result<Self, ImageInputError> {
        if format != ImagePixelFormat::StraightSrgbRgba8 {
            return Err(ImageInputError::UnsupportedFormat);
        }
        if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) {
            return Err(ImageInputError::Dimensions);
        }
        if stride < width as usize * 4 {
            return Err(ImageInputError::Stride);
        }
        let total = stride
            .checked_mul(height as usize)
            .filter(|n| *n <= 64 * 1024 * 1024)
            .ok_or(ImageInputError::Capacity)?;
        if total != bytes.len() {
            return Err(ImageInputError::Length);
        }
        Ok(Self {
            width,
            height,
            stride,
            bytes: bytes.into_boxed_slice(),
        })
    }

    /// Horizontal, vertical pixel count.
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Only active RGBA samples in each row, excluding padding.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.bytes
            .chunks_exact(self.stride)
            .map(|row| &row[..self.width as usize * 4])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validated_rows_exclude_padding_and_reject_bad_layouts() {
        let rgba = ImagePixelFormat::StraightSrgbRgba8;
        let rows = CpuImage::new(1, 2, 6, rgba, (0..12).collect()).unwrap();
        assert_eq!(
            rows.rows().collect::<Vec<_>>(),
            [&[0, 1, 2, 3][..], &[6, 7, 8, 9]]
        );
        for (w, h, s, why) in [
            (0, 1, 4, ImageInputError::Dimensions),
            (8193, 1, 4, ImageInputError::Dimensions),
            (1, 1, 3, ImageInputError::Stride),
            (1, 1, 4, ImageInputError::Length),
            (1, 2, usize::MAX, ImageInputError::Capacity),
            (8192, 8192, 32768, ImageInputError::Capacity),
        ] {
            assert_eq!(CpuImage::new(w, h, s, rgba, vec![]).unwrap_err(), why);
        }
        assert_eq!(
            CpuImage::new(
                1,
                1,
                4,
                ImagePixelFormat::PremultipliedSrgbRgba8,
                vec![0; 4]
            )
            .unwrap_err(),
            ImageInputError::UnsupportedFormat
        );
    }
}
