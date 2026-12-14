//! Y′ code counts over a half-open rectangle. No RGB or luminance conversion.
use crate::frame_error::Geometry;
use ruviform_media_core::{Error, MediaTime, Result};
use ruviform_video_core::{ColorInfo, ColorRange, PixelFormat, Plane, VideoFrame};

/// Half-open pixel rectangle. The origin is the top left of the full frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LumaRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Select absolute raster rows. This is not a field order declaration.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowSelection {
    All,
    Even,
    Odd,
}
impl RowSelection {
    fn selects(self, y: u32) -> bool {
        match self {
            Self::All => true,
            Self::Even => y.is_multiple_of(2),
            Self::Odd => !y.is_multiple_of(2),
        }
    }
}

/// A new histogram and exact raw-code totals for one source.
#[derive(Debug, Clone, PartialEq)]
pub struct LumaReport {
    pub pts: MediaTime,
    pub color: ColorInfo,
    pub roi: LumaRect,
    pub rows: RowSelection,
    pub count: u64,
    pub sum: u64,
    pub min: u8,
    pub max: u8,
    pub mean: f64,
    pub bins: [u64; 256],
    pub under: Option<u64>,
    pub over: Option<u64>,
}

/// Validated, non-RT measurement plan, without frame ownership.
#[derive(Debug, Clone, Copy)]
pub struct LumaStats {
    pub(crate) geometry: Geometry,
    pub(crate) roi: LumaRect,
    pub(crate) rows: RowSelection,
    pub(crate) count: u64,
}

impl LumaStats {
    /// Rejects clipping, missing rows, and unrepresentable or over-budget scans.
    pub fn prepare(
        format: PixelFormat,
        width: u32,
        height: u32,
        roi: LumaRect,
        rows: RowSelection,
        max_pixels: u64,
    ) -> Result<Self> {
        let geometry = Geometry::new(format, width, height)?;
        if roi.width == 0
            || roi.height == 0
            || roi.x.checked_add(roi.width).is_none_or(|x| x > width)
            || roi.y.checked_add(roi.height).is_none_or(|y| y > height)
        {
            return Err(Error::InvalidValue("roi"));
        }
        let n = if rows == RowSelection::All {
            roi.height
        } else {
            roi.height / 2 + u32::from(!roi.height.is_multiple_of(2) && rows.selects(roi.y))
        };
        if n == 0 {
            return Err(Error::InvalidValue("rows"));
        }
        let count = u64::from(n) * u64::from(roi.width);
        if count > max_pixels || count.checked_mul(255).is_none() {
            return Err(Error::InvalidValue("budget"));
        }
        Ok(Self {
            geometry,
            roi,
            rows,
            count,
        })
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = u32> {
        (self.roi.y..self.roi.y + self.roi.height).filter(|&y| self.rows.selects(y))
    }

    pub(crate) fn row<'a>(&self, plane: &Plane<'a>, y: u32) -> Result<&'a [u8]> {
        let r = self.roi;
        plane
            .row(y)
            .and_then(|row| row.get(r.x as usize..(r.x + r.width) as usize))
            .ok_or(Error::InvalidValue("plane"))
    }

    /// Counts visible Y′ samples only. Studio-range excursions are given only for Limited.
    #[expect(clippy::cast_precision_loss)]
    pub fn process(&self, src: &VideoFrame) -> Result<LumaReport> {
        self.geometry.check(src)?;
        let plane = src.plane(0).ok_or(Error::InvalidValue("plane"))?;
        let mut bins = [0u64; 256];
        let (mut min, mut max, mut sum) = (u8::MAX, 0, 0u64);
        for y in self.lines() {
            for &code in self.row(&plane, y)? {
                bins[usize::from(code)] += 1;
                sum += u64::from(code);
                min = min.min(code);
                max = max.max(code);
            }
        }
        let limited = src.color().range == ColorRange::Limited;
        Ok(LumaReport {
            pts: src.pts(),
            color: src.color(),
            roi: self.roi,
            rows: self.rows,
            count: self.count,
            min,
            max,
            sum,
            mean: sum as f64 / self.count as f64,
            under: limited.then(|| bins[..16].iter().sum()),
            over: limited.then(|| bins[236..].iter().sum()),
            bins,
        })
    }
}
