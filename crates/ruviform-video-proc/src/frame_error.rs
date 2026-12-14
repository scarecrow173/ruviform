//! Raw planar 8-bit YUV error measurements. No conversion or implicit alignment.
use ruviform_media_core::{Error, MediaTime, Result};
use ruviform_video_core::{
    ColorInfo, ColorPrimaries, ColorRange, MatrixCoefficients, PixelFormat,
    TransferCharacteristics, VideoFrame,
};

/// Scan layout is external to the frame. Only progressive input is supported.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanLayout {
    Progressive,
    Interlaced,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    format: PixelFormat,
    pub width: u32,
    pub height: u32,
}

impl Geometry {
    pub(crate) fn new(format: PixelFormat, width: u32, height: u32) -> Result<Self> {
        if !matches!(
            format,
            PixelFormat::Yuv420p | PixelFormat::Yuv422p | PixelFormat::Yuv444p
        ) {
            return Err(Error::InvalidValue("format"));
        }
        if width == 0 || height == 0 {
            return Err(Error::InvalidValue("shape"));
        }
        Ok(Self {
            format,
            width,
            height,
        })
    }

    pub(crate) fn check(self, f: &VideoFrame) -> Result<()> {
        if f.format() != self.format {
            return Err(Error::InvalidValue("format"));
        }
        if (f.width(), f.height()) != (self.width, self.height) {
            return Err(Error::InvalidValue("shape"));
        }
        Ok(())
    }

    pub(crate) fn aligned(self, a: &VideoFrame, b: &VideoFrame, scan: ScanLayout) -> Result<()> {
        self.check(a)?;
        self.check(b)?;
        if scan != ScanLayout::Progressive {
            return Err(Error::InvalidValue("scan"));
        }
        let duration = |f: &VideoFrame| f.duration().map(|d| (d.value(), d.base()));
        if a.pts().value() != b.pts().value()
            || a.pts().base() != b.pts().base()
            || duration(a) != duration(b)
        {
            return Err(Error::InvalidValue("timing"));
        }
        let color = matched_color(a, b)?;
        if color.primaries != ColorPrimaries::Bt709
            || color.transfer != TransferCharacteristics::Bt709
            || color.matrix != MatrixCoefficients::Bt709
        {
            return Err(Error::InvalidValue("unsupported_color"));
        }
        Ok(())
    }
}

pub(crate) fn matched_color(a: &VideoFrame, b: &VideoFrame) -> Result<ColorInfo> {
    let c = a.color();
    if c != b.color() {
        return Err(Error::InvalidValue("color_mismatch"));
    }
    if c.hdr.is_some()
        || !matches!(c.range, ColorRange::Full | ColorRange::Limited)
        || matches!(
            c.transfer,
            TransferCharacteristics::Pq | TransferCharacteristics::Hlg
        )
    {
        return Err(Error::InvalidValue("unsupported_color"));
    }
    Ok(c)
}

/// Peak is always 255, including Limited. Identity is not serialized as infinity.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Psnr {
    Identical,
    Db(f64),
}

/// Sum of squared code differences and sample-weighted metrics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaneError {
    pub count: u64,
    pub sse: u64,
    pub mse: f64,
    pub psnr: Psnr,
}

impl PlaneError {
    #[expect(clippy::cast_precision_loss)]
    fn new(count: u64, sse: u64) -> Self {
        let mse = sse as f64 / count as f64;
        let psnr = if sse == 0 {
            Psnr::Identical
        } else {
            Psnr::Db(10.0 * (65025.0 / mse).log10())
        };
        Self {
            count,
            sse,
            mse,
            psnr,
        }
    }
}

/// Planes are ordered Y, U, V. Total is computed from pooled raw sums.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameErrorReport {
    pub pts: MediaTime,
    pub color: ColorInfo,
    pub planes: [PlaneError; 3],
    pub total: PlaneError,
}

/// Non-RT scalar reference; no frame retention or scratch allocation.
#[derive(Debug, Clone, Copy)]
pub struct FrameErrorPlan {
    geometry: Geometry,
    counts: [u64; 3],
}

impl FrameErrorPlan {
    /// Checks combined count and worst-case SSE before reading any image.
    pub fn prepare(format: PixelFormat, width: u32, height: u32, max_samples: u64) -> Result<Self> {
        let geometry = Geometry::new(format, width, height)?;
        let (sx, sy) = format
            .chroma_subsampling()
            .ok_or(Error::InvalidValue("format"))?;
        let y = u64::from(width) * u64::from(height);
        let c = u64::from(width.div_ceil(sx)) * u64::from(height.div_ceil(sy));
        let n = y
            .checked_add(c)
            .and_then(|s| s.checked_add(c))
            .ok_or(Error::InvalidValue("budget"))?;
        if n > max_samples || n.checked_mul(65025).is_none() {
            return Err(Error::InvalidValue("budget"));
        }
        Ok(Self {
            geometry,
            counts: [y, c, c],
        })
    }

    /// Requires explicitly progressive frames, identical raw timing, and matched SDR BT.709.
    pub fn measure(
        &self,
        reference: &VideoFrame,
        candidate: &VideoFrame,
        scan: ScanLayout,
    ) -> Result<FrameErrorReport> {
        self.geometry.aligned(reference, candidate, scan)?;
        let mut planes = [PlaneError::new(1, 0); 3];
        let mut sum = 0;
        for (i, plane) in planes.iter_mut().enumerate() {
            let a = reference.plane(i).ok_or(Error::InvalidValue("plane"))?;
            let b = candidate.plane(i).ok_or(Error::InvalidValue("plane"))?;
            let mut sse = 0u64;
            for row in 0..a.height() {
                let left = a.row(row).ok_or(Error::InvalidValue("plane"))?;
                let right = b.row(row).ok_or(Error::InvalidValue("plane"))?;
                for (&x, &y) in left.iter().zip(right) {
                    sse += u64::from(x.abs_diff(y)).pow(2);
                }
            }
            sum += sse;
            *plane = PlaneError::new(self.counts[i], sse);
        }
        Ok(FrameErrorReport {
            pts: reference.pts(),
            color: reference.color(),
            planes,
            total: PlaneError::new(self.counts.iter().sum(), sum),
        })
    }
}
