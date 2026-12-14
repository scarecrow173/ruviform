//! Spatial luma deltas against a fixed caller-selected anchor, without time matching.
use crate::frame_error::{ScanLayout, matched_color};
use crate::{LumaRect, LumaStats, RowSelection};
use ruviform_media_core::{Error, MediaTime, Result};
use ruviform_video_core::{ColorRange, PixelFormat, VideoFrame};

/// Raw and range-clipped sums. Normalized error is `clipped_sad / denominator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LumaDelta {
    pub anchor_pts: MediaTime,
    pub current_pts: MediaTime,
    pub roi: LumaRect,
    pub rows: RowSelection,
    pub range: ColorRange,
    pub count: u64,
    pub raw_sad: u64,
    pub clipped_sad: u64,
    pub denominator: u64,
    pub out_of_range_pairs: u64,
}

/// Non-RT plan, independent of the lifetime and timing of both frames.
#[derive(Debug, Clone, Copy)]
pub struct LumaDeltaPlan(LumaStats);
impl LumaDeltaPlan {
    /// Validate the same absolute-row region and pixel budget as the histogram.
    pub fn prepare(
        format: PixelFormat,
        width: u32,
        height: u32,
        roi: LumaRect,
        rows: RowSelection,
        max_pixels: u64,
    ) -> Result<Self> {
        LumaStats::prepare(format, width, height, roi, rows, max_pixels).map(Self)
    }
    /// The caller explicitly declares scan layout. No implicit anchor update or PTS conversion.
    pub fn measure(
        &self,
        anchor: &VideoFrame,
        current: &VideoFrame,
        scan: ScanLayout,
    ) -> Result<LumaDelta> {
        self.0.geometry.check(anchor)?;
        self.0.geometry.check(current)?;
        if scan != ScanLayout::Progressive {
            return Err(Error::InvalidValue("scan"));
        }
        let range = matched_color(anchor, current)?.range;
        let (lo, hi) = if range == ColorRange::Limited {
            (16, 235)
        } else {
            (0, 255)
        };
        let left = anchor.plane(0).ok_or(Error::InvalidValue("plane"))?;
        let right = current.plane(0).ok_or(Error::InvalidValue("plane"))?;
        let (mut raw_sad, mut clipped_sad, mut out_of_range_pairs) = (0, 0, 0);
        for y in self.0.lines() {
            for (&u, &v) in self.0.row(&left, y)?.iter().zip(self.0.row(&right, y)?) {
                let a = u.clamp(lo, hi);
                let b = v.clamp(lo, hi);
                raw_sad += u64::from(u.abs_diff(v));
                clipped_sad += u64::from(a.abs_diff(b));
                out_of_range_pairs += u64::from(a != u || b != v);
            }
        }
        Ok(LumaDelta {
            anchor_pts: anchor.pts(),
            current_pts: current.pts(),
            roi: self.0.roi,
            rows: self.0.rows,
            range,
            count: self.0.count,
            raw_sad,
            clipped_sad,
            denominator: self.0.count * u64::from(hi - lo),
            out_of_range_pairs,
        })
    }
}
