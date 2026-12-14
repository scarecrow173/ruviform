//! Scalar 7×7 equally weighted luma SSIM, population moments, no extension.
use crate::frame_error::{Geometry, ScanLayout};
use ruviform_media_core::{Error, MediaTime, Result};
use ruviform_video_core::{ColorInfo, PixelFormat, Plane, VideoFrame};

/// All complete windows, in row-major order. Scores may be negative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LumaSsimReport {
    pub pts: MediaTime,
    pub color: ColorInfo,
    pub windows: u64,
    pub mean_ssim: f64,
}

/// Non-RT scalar reference: 49 products per window, constant additional space.
#[derive(Debug, Clone, Copy)]
pub struct LumaSsim7 {
    geometry: Geometry,
    windows: u64,
}
impl LumaSsim7 {
    /// Enforce geometry and checked sample budget before accessing a plane.
    pub fn prepare(format: PixelFormat, width: u32, height: u32, max_windows: u64) -> Result<Self> {
        let geometry = Geometry::new(format, width, height)?;
        if width < 7 || height < 7 {
            return Err(Error::InvalidValue("shape"));
        }
        let windows = u64::from(width - 6) * u64::from(height - 6);
        if windows > max_windows || windows.checked_mul(49).is_none() {
            return Err(Error::InvalidValue("budget"));
        }
        Ok(Self { geometry, windows })
    }
    /// Compute a Kahan sum in raster order, without chroma, padding or border extension.
    #[expect(clippy::cast_precision_loss)]
    pub fn measure(
        &self,
        a: &VideoFrame,
        b: &VideoFrame,
        scan: ScanLayout,
    ) -> Result<LumaSsimReport> {
        self.geometry.aligned(a, b, scan)?;
        let left = a.plane(0).ok_or(Error::InvalidValue("plane"))?;
        let right = b.plane(0).ok_or(Error::InvalidValue("plane"))?;
        let (mut sum, mut correction) = (0.0, 0.0);
        for y in 0..self.geometry.height - 6 {
            for x in 0..self.geometry.width - 6 {
                let value = score(&left, &right, x as usize, y)? - correction;
                let next = sum + value;
                correction = (next - sum) - value;
                sum = next;
            }
        }
        Ok(LumaSsimReport {
            pts: a.pts(),
            color: a.color(),
            windows: self.windows,
            mean_ssim: sum / self.windows as f64,
        })
    }
}

#[expect(clippy::cast_precision_loss)]
fn score(reference: &Plane<'_>, candidate: &Plane<'_>, x: usize, y: u32) -> Result<f64> {
    // All sums and products here are bounded by 2 * (49*255)^2 and exact in f64.
    let (mut sx, mut sy, mut xx, mut yy, mut xy) = (0i64, 0i64, 0i64, 0i64, 0i64);
    for row in y..y + 7 {
        let left = reference.row(row).ok_or(Error::InvalidValue("plane"))?;
        let right = candidate.row(row).ok_or(Error::InvalidValue("plane"))?;
        for col in x..x + 7 {
            let (u, v) = (i64::from(left[col]), i64::from(right[col]));
            sx += u;
            sy += v;
            xx += u * u;
            yy += v * v;
            xy += u * v;
        }
    }
    let stability_luma = 49.0 * 49.0 * 2.55 * 2.55;
    let stability_contrast = 49.0 * 49.0 * 7.65 * 7.65;
    let covariance = 49 * xy - sx * sy;
    let variance = 49 * (xx + yy) - sx * sx - sy * sy;
    Ok(
        ((2 * sx * sy) as f64 + stability_luma) * ((2 * covariance) as f64 + stability_contrast)
            / (((sx * sx + sy * sy) as f64 + stability_luma)
                * (variance as f64 + stability_contrast)),
    )
}
