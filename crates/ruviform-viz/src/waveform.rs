//! Waveform LOD pyramid and viewport-driven decimation.
//!
//! [`WaveformLod`] is a precomputed pyramid of [`LodBucket`]s —
//! `min`/`max`/`rms`/`count` per bucket — built from chunked
//! [`WaveformSource`] reads (the full PCM is never held at once).
//! [`WaveformSeries::view`] serves a `[start, end)` range decimated to
//! `bins` drawing bins: at coarse resolutions it merges pyramid
//! buckets, and at extreme zoom-in (`samples_per_bin < base_bucket`)
//! it falls through to bounded direct source reads. Without a pyramid
//! ([`WaveformSeries::on_demand`]) every view reduces the source
//! directly — the "on-demand" half of the Issue #157 contract.
//!
//! Precision: buckets keep `f64` statistics and an exact
//! sum-of-squares so coarser levels never re-approximate RMS. `NaN`
//! marks missing samples (skipped, tracked by `count`) and empty
//! bins/buckets ([`LodBucket::EMPTY`]).

use std::sync::Arc;

use ruviform_exec::CancellationToken;

use crate::source::{PcmBlock, WaveformInfo, WaveformSource};
use crate::{Result, VizError};

/// One LOD bucket: statistics over a covered sample range.
///
/// `count` is the number of *finite* samples aggregated; an
/// all-missing range yields [`LodBucket::EMPTY`]. `rms` is exact over
/// the covered samples — coarser levels propagate the sum-of-squares
/// internally instead of re-approximating.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LodBucket {
    /// Minimum finite sample (`NaN` when empty).
    pub min: f64,
    /// Maximum finite sample (`NaN` when empty).
    pub max: f64,
    /// Root-mean-square over finite samples (`NaN` when empty).
    pub rms: f64,
    /// Finite samples aggregated (`0` = nothing covered / all missing).
    pub count: u64,
}

impl LodBucket {
    /// Empty bucket: `NaN` statistics, zero count.
    pub const EMPTY: Self = Self {
        min: f64::NAN,
        max: f64::NAN,
        rms: f64::NAN,
        count: 0,
    };

    /// `max(|min|, |max|)` — `0.0` for an empty bucket.
    #[must_use]
    pub fn peak(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.min.abs().max(self.max.abs())
        }
    }

    /// Fraction of `covered` samples that were finite (`0..=1`).
    #[must_use]
    #[expect(clippy::cast_precision_loss)]
    pub fn coverage(&self, covered: u64) -> f64 {
        if covered == 0 {
            0.0
        } else {
            self.count as f64 / covered as f64
        }
    }
}

/// Internal accumulator carrying the exact sum-of-squares that lets
/// levels merge without re-approximating RMS.
#[derive(Copy, Clone, Default)]
struct Acc {
    min: f64,
    max: f64,
    sum_sq: f64,
    count: u64,
}

impl Acc {
    fn push(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        if self.count == 0 {
            self.min = v;
            self.max = v;
        } else {
            self.min = self.min.min(v);
            self.max = self.max.max(v);
        }
        self.sum_sq += v * v;
        self.count += 1;
    }

    fn merge(&mut self, o: &Self) {
        if o.count == 0 {
            return;
        }
        if self.count == 0 {
            *self = *o;
            return;
        }
        self.min = self.min.min(o.min);
        self.max = self.max.max(o.max);
        self.sum_sq += o.sum_sq;
        self.count += o.count;
    }

    #[expect(clippy::cast_precision_loss)]
    fn bucket(&self) -> LodBucket {
        if self.count == 0 {
            LodBucket::EMPTY
        } else {
            LodBucket {
                min: self.min,
                max: self.max,
                rms: (self.sum_sq / self.count as f64).sqrt(),
                count: self.count,
            }
        }
    }

    /// Rebuilds the accumulator from a stored bucket — `sum_sq` is
    /// recovered as `rms² · count` so merged statistics stay exact to
    /// the stored precision.
    #[expect(clippy::cast_precision_loss)]
    fn from_bucket(b: &LodBucket) -> Self {
        if b.count == 0 {
            Self::default()
        } else {
            Self {
                min: b.min,
                max: b.max,
                sum_sq: b.rms * b.rms * b.count as f64,
                count: b.count,
            }
        }
    }
}

/// One pyramid level: `base_bucket << level` samples per bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct LodLevel {
    /// Samples aggregated per bucket at this level.
    pub samples_per_bucket: u64,
    /// `channels[c]` = bucket series for channel `c`.
    pub channels: Vec<Vec<LodBucket>>,
}

/// Build parameters for [`WaveformLod`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LodConfig {
    /// Samples per bucket at the finest level (`>= 1`).
    pub base_bucket: u64,
    /// Number of levels; each level is 2× coarser (`>= 1`).
    pub levels: usize,
    /// Frames read per `WaveformSource::read` call during the build.
    pub read_chunk: u64,
}

impl Default for LodConfig {
    /// `256` base samples/bucket, `10` levels (coarsest bucket ≈ 131k
    /// samples — covers day-scale inputs), `1<<16` frames per read.
    fn default() -> Self {
        Self {
            base_bucket: 256,
            levels: 10,
            read_chunk: 1 << 16,
        }
    }
}

fn level_width(base: u64, index: usize) -> Result<u64> {
    let scale = 1_u64
        .checked_shl(u32::try_from(index).map_err(|_| VizError::Invalid("levels"))?)
        .ok_or(VizError::Invalid("levels"))?;
    base.checked_mul(scale).ok_or(VizError::Invalid("levels"))
}

// Called only for checked [start, start + span], i <= bins, bins > 0.
// Products of u64 and 32/64-bit usize fit u128, and the quotient <= span.
#[expect(clippy::cast_possible_truncation)]
fn edge(start: u64, span: u64, i: usize, bins: usize) -> u64 {
    start + ((u128::from(span) * i as u128).div_ceil(bins as u128) as u64)
}

fn bin_index(offset: u64, span: u64, bins: usize) -> usize {
    // offset < span, so even at u64::MAX the result is strictly below bins.
    (u128::from(offset) * bins as u128 / u128::from(span)) as usize
}

fn capacity<T>(n: usize) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(n)
        .map_err(|_| VizError::Invalid("capacity"))?;
    Ok(values)
}

fn read_block(
    source: &dyn WaveformSource,
    at: u64,
    len: usize,
    channels: usize,
) -> Result<PcmBlock> {
    let total = len
        .checked_mul(channels)
        .ok_or(VizError::Invalid("samples"))?;
    std::alloc::Layout::array::<f64>(total).map_err(|_| VizError::Invalid("samples"))?;
    let block = source.read(at, len)?;
    if block.start != at || block.frames != len || block.samples.len() != total {
        return Err(VizError::Source("inconsistent PCM block".into()));
    }
    Ok(block)
}

impl LodConfig {
    /// Validates the parameters.
    ///
    /// # Errors
    /// [`VizError::Invalid`] on `base_bucket == 0`, `levels == 0` or
    /// `read_chunk == 0`, or a non-representable level width.
    pub fn validate(&self) -> Result<()> {
        if self.base_bucket == 0 {
            return Err(VizError::Invalid("base_bucket"));
        }
        if self.levels == 0 {
            return Err(VizError::Invalid("levels"));
        }
        if self.read_chunk == 0 {
            return Err(VizError::Invalid("read_chunk"));
        }
        level_width(self.base_bucket, self.levels - 1)?;
        Ok(())
    }

    /// A config whose coarsest level keeps at most `top_target` buckets
    /// for `frames` — level count grows with input length instead of
    /// being fixed. Best effort: stop at the largest representable width.
    #[must_use]
    pub fn fit(frames: u64, top_target: u64) -> Self {
        let mut cfg = Self::default();
        let target = top_target.max(1);
        while let Ok(width) = level_width(cfg.base_bucket, cfg.levels - 1) {
            if frames.div_ceil(width) <= target || width.checked_mul(2).is_none() {
                break;
            }
            cfg.levels += 1;
        }
        cfg
    }
}

/// Precomputed waveform LOD pyramid.
///
/// `levels[0]` aggregates `base_bucket` samples per bucket; each
/// further level merges adjacent pairs. Built by streaming the source
/// in `read_chunk` blocks — memory stays proportional to the pyramid,
/// never the input.
///
/// **RT contract:** non-RT only.
#[derive(Clone, Debug)]
pub struct WaveformLod {
    info: WaveformInfo,
    levels: Vec<LodLevel>,
    origin: Option<std::sync::Weak<dyn WaveformSource>>,
    read_chunk: u64,
}

impl WaveformLod {
    /// As [`Self::build`], retaining a weak source identity for
    /// [`WaveformSeries::view_exact`]. Rebuild when the source content
    /// changes; a shared allocation identifies an immutable generation.
    /// **RT contract:** non-RT only.
    pub fn build_shared(
        src: &Arc<dyn WaveformSource>,
        cfg: &LodConfig,
        cancel: Option<&CancellationToken>,
        progress: Option<&dyn Fn(u64, u64)>,
    ) -> Result<Self> {
        let mut lod = Self::build(src.as_ref(), cfg, cancel, progress)?;
        lod.origin = Some(Arc::downgrade(src));
        Ok(lod)
    }

    /// Streams `src` into the pyramid. `cancel` is observed at every
    /// read boundary (`Err(Cancelled)` aborts); `progress(done, total)`
    /// reports completed reads when given.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    /// [`VizError`] on invalid config/source reads, or cancellation.
    #[expect(clippy::cast_possible_truncation)]
    pub fn build(
        src: &dyn WaveformSource,
        cfg: &LodConfig,
        cancel: Option<&CancellationToken>,
        progress: Option<&dyn Fn(u64, u64)>,
    ) -> Result<Self> {
        cfg.validate()?;
        let info = src.info();
        if info.channels == 0 {
            return Err(VizError::Invalid("channels"));
        }
        let base = cfg.base_bucket;
        let n_base =
            usize::try_from(info.frames.div_ceil(base)).map_err(|_| VizError::Invalid("frames"))?;
        let elements = n_base
            .checked_mul(info.channels)
            .ok_or(VizError::Invalid("frames"))?;
        std::alloc::Layout::array::<Acc>(elements).map_err(|_| VizError::Invalid("frames"))?;
        let mut accs = capacity(info.channels)?;
        for _ in 0..info.channels {
            let mut channel = capacity(n_base)?;
            channel.resize(n_base, Acc::default());
            accs.push(channel);
        }

        let mut start = 0u64;
        let total_reads = info.frames.div_ceil(cfg.read_chunk).max(1);
        let mut done = 0u64;
        while start < info.frames {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(VizError::Cancelled);
            }
            let want =
                usize::try_from((info.frames - start).min(cfg.read_chunk)).unwrap_or(usize::MAX);
            let ch = info.channels;
            let block = read_block(src, start, want, ch)?;
            for (i, &v) in block.samples.iter().enumerate() {
                let frame = block.start + (i / ch) as u64;
                accs[i % ch][(frame / base) as usize].push(v);
            }
            start += block.frames as u64;
            done += 1;
            if let Some(p) = progress {
                p(done, total_reads);
            }
        }

        // Coarser levels merge adjacent bucket pairs.
        let mut levels = Vec::with_capacity(cfg.levels);
        let mut current = accs;
        for index in 0..cfg.levels {
            levels.push(LodLevel {
                samples_per_bucket: level_width(base, index)?,
                channels: current
                    .iter()
                    .map(|c| c.iter().map(Acc::bucket).collect())
                    .collect(),
            });
            if index + 1 == cfg.levels {
                break;
            }
            current = current
                .iter()
                .map(|c| {
                    c.chunks(2)
                        .map(|pair| {
                            let mut m = pair[0];
                            if let Some(b) = pair.get(1) {
                                m.merge(b);
                            }
                            m
                        })
                        .collect()
                })
                .collect();
        }
        Ok(Self {
            info,
            levels,
            origin: None,
            read_chunk: cfg.read_chunk,
        })
    }

    /// Source layout the pyramid was built from.
    #[must_use]
    pub fn info(&self) -> &WaveformInfo {
        &self.info
    }

    /// All levels, finest first.
    #[must_use]
    pub fn levels(&self) -> &[LodLevel] {
        &self.levels
    }

    /// Samples per bucket at `level`.
    #[must_use]
    pub fn samples_per_bucket(&self, level: usize) -> u64 {
        self.levels[level].samples_per_bucket
    }

    /// The coarsest level whose bucket still fits inside
    /// `samples_per_bin` — `None` when even level 0 is coarser than the
    /// bin (caller reads the source directly).
    #[expect(clippy::cast_precision_loss)]
    fn best_level(&self, samples_per_bin: f64) -> Option<usize> {
        let mut best = None;
        for (i, l) in self.levels.iter().enumerate() {
            if (l.samples_per_bucket as f64) <= samples_per_bin {
                best = Some(i);
            } else {
                break;
            }
        }
        best
    }
}

/// One drawing bin from [`WaveformSeries::view`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ViewBin {
    /// First sample the bin covers (inclusive).
    pub start: u64,
    /// Last sample the bin covers (exclusive; `> start` except for
    /// clamped tail bins).
    pub end: u64,
    /// Aggregated statistics (`EMPTY` = no finite data in range).
    pub bucket: LodBucket,
}

/// Channel-addressable waveform facade — LOD-accelerated when a
/// pyramid is attached, on-demand otherwise.
///
/// **RT contract:** non-RT only.
pub struct WaveformSeries {
    source: Arc<dyn WaveformSource>,
    lod: Option<WaveformLod>,
    read_chunk: u64,
}

/// Frames read per source call on the direct-read path.
const VIEW_CHUNK: u64 = 1 << 16;

impl WaveformSeries {
    /// On-demand series: every [`view`](Self::view) reduces the source
    /// directly (bounded reads; no pyramid memory).
    #[must_use]
    pub fn on_demand(source: Arc<dyn WaveformSource>) -> Self {
        Self {
            source,
            lod: None,
            read_chunk: VIEW_CHUNK,
        }
    }

    /// LOD-accelerated series (build with [`WaveformLod::build`]).
    #[must_use]
    pub fn with_lod(source: Arc<dyn WaveformSource>, lod: WaveformLod) -> Self {
        Self {
            source,
            lod: Some(lod),
            read_chunk: VIEW_CHUNK,
        }
    }

    /// The backing source.
    #[must_use]
    pub fn source(&self) -> &Arc<dyn WaveformSource> {
        &self.source
    }

    /// Attached pyramid, when built.
    #[must_use]
    pub fn lod(&self) -> Option<&WaveformLod> {
        self.lod.as_ref()
    }

    /// Source layout.
    #[must_use]
    pub fn info(&self) -> WaveformInfo {
        self.source.info()
    }

    /// Decimates `[start, end)` of `channel` into `bins` drawing bins.
    ///
    /// Each [`ViewBin`] reports its exact sample range and the
    /// aggregated [`LodBucket`]. The range is clamped to
    /// `info().frames`; bins past end-of-data are `EMPTY` (pan beyond
    /// the edge shows gaps, not errors).
    ///
    /// Resolution selection: the coarsest pyramid level with
    /// `samples_per_bucket <= samples_per_bin` serves the query;
    /// below `base_bucket` per bin the source is read directly
    /// (bounded by `bins * base_bucket` samples).
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    /// [`VizError::Invalid`] on `channel >= channels` or `bins == 0`;
    /// [`VizError::Source`] on read failures.
    #[expect(clippy::cast_precision_loss)]
    pub fn view(&self, channel: usize, start: u64, end: u64, bins: usize) -> Result<Vec<ViewBin>> {
        let info = self.source.info();
        if channel >= info.channels {
            return Err(VizError::Invalid("channel"));
        }
        if bins == 0 {
            return Err(VizError::Invalid("bins"));
        }
        std::alloc::Layout::array::<ViewBin>(bins).map_err(|_| VizError::Invalid("bins"))?;
        let frames = info.frames;
        let end = end.min(frames);
        let start = start.min(end);
        let span = end - start;
        if span == 0 {
            return Ok((0..bins)
                .map(|_| ViewBin {
                    start,
                    end: start,
                    bucket: LodBucket::EMPTY,
                })
                .collect());
        }
        let spp = span as f64 / bins as f64;
        if let Some(lod) = &self.lod
            && lod.info() == &info
            && let Some(i) = lod.best_level(spp)
        {
            return Ok(Self::view_lod(channel, start, span, bins, &lod.levels()[i]));
        }
        self.view_direct(channel, start, span, bins)
    }

    /// Pyramid path: merge the buckets overlapping each bin's range.
    /// Boundary buckets are merged whole — edges are approximate to
    /// bucket resolution (that is the LOD trade-off).
    #[expect(clippy::cast_possible_truncation)]
    fn view_lod(
        channel: usize,
        start: u64,
        span: u64,
        bins: usize,
        level: &LodLevel,
    ) -> Vec<ViewBin> {
        let spb = level.samples_per_bucket;
        let series = &level.channels[channel];
        (0..bins)
            .map(|i| {
                // Ceil edges match the direct path's sample→bin rule
                // `floor((f-start)*bins/span)` even when span < bins.
                let s = edge(start, span, i, bins);
                let e = edge(start, span, i + 1, bins);
                let mut acc = Acc::default();
                if s < e {
                    let first = (s / spb) as usize;
                    let last = ((e - 1) / spb) as usize;
                    if let Some(slice) =
                        series.get(first..=last.min(series.len().saturating_sub(1)))
                    {
                        for b in slice {
                            acc.merge(&Acc::from_bucket(b));
                        }
                    }
                }
                ViewBin {
                    start: s,
                    end: e,
                    bucket: acc.bucket(),
                }
            })
            .collect()
    }

    /// Direct path: stream the range in `read_chunk` blocks and fold
    /// every sample into its output bin.
    fn view_direct(
        &self,
        channel: usize,
        start: u64,
        span: u64,
        bins: usize,
    ) -> Result<Vec<ViewBin>> {
        let channels = self.source.info().channels;
        let mut accs = capacity(bins)?;
        accs.resize(bins, Acc::default());
        let end = start + span;
        let mut at = start;
        while at < end {
            let want = usize::try_from((end - at).min(self.read_chunk)).unwrap_or(usize::MAX);
            let block = read_block(self.source.as_ref(), at, want, channels)?;
            for i in 0..block.frames {
                let frame = block.start + i as u64;
                let b = bin_index(frame - start, span, bins);
                accs[b].push(block.samples[i * channels + channel]);
            }
            at = block.start + block.frames as u64;
        }
        Ok((0..bins)
            .map(|i| ViewBin {
                start: edge(start, span, i, bins),
                end: edge(start, span, i + 1, bins),
                bucket: accs[i].bucket(),
            })
            .collect())
    }
}

/// Non-RT exact view limits. PCM frames are totaled across the request;
/// bytes cover the result and the largest live interleaved PCM block,
/// excluding the source backend and an already resident pyramid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExactViewBudget {
    pub max_bins: usize,
    pub max_pcm_frames: u64,
    pub max_bytes: usize,
}

// Emit a nonoverlapping partition in time order. None requests direct PCM;
// a missing base bucket falls back to a single direct interval at that level.
fn pieces(
    mut at: u64,
    end: u64,
    channel: usize,
    lod: Option<&WaveformLod>,
    mut visit: impl FnMut(u64, u64, Option<&LodBucket>) -> Result<()>,
) -> Result<()> {
    let Some(levels) = lod.map(WaveformLod::levels).filter(|ls| !ls.is_empty()) else {
        return if at == end {
            Ok(())
        } else {
            visit(at, end - at, None)
        };
    };
    let base = levels[0].samples_per_bucket;
    while at < end {
        let remaining = end - at;
        let mut len = (base - at % base).min(remaining);
        let mut found = None;
        for level in levels.iter().rev() {
            let width = level.samples_per_bucket;
            if width <= remaining
                && at.is_multiple_of(width)
                && let Ok(index) = usize::try_from(at / width)
                && let Some(bucket) = level.channels.get(channel).and_then(|c| c.get(index))
            {
                found = Some(bucket);
                len = width;
                break;
            }
        }
        visit(at, len, found)?;
        at += len;
    }
    Ok(())
}

impl WaveformSeries {
    /// Exact half-open bins. Only whole buckets from [`WaveformLod::build_shared`]
    /// on the same immutable source are used; borrowed or mismatched pyramids
    /// take the budgeted direct path. Counts and extrema do not include any
    /// outside samples. RMS reconstructs bucket sums as `rms² × count`, so
    /// rounding can differ from direct sample order.
    /// **RT contract:** non-RT only.
    pub fn view_exact(
        &self,
        channel: usize,
        start: u64,
        end: u64,
        bins: usize,
        budget: ExactViewBudget,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<ViewBin>> {
        let check = || {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                Err(VizError::Cancelled)
            } else {
                Ok(())
            }
        };
        let info = self.info();
        if channel >= info.channels {
            return Err(VizError::Invalid("channel"));
        }
        if bins == 0 || bins > budget.max_bins {
            return Err(VizError::Invalid("bins"));
        }
        let bytes = std::alloc::Layout::array::<ViewBin>(bins)
            .map_err(|_| VizError::Invalid("max_bytes"))?
            .size();
        if bytes > budget.max_bytes {
            return Err(VizError::Invalid("max_bytes"));
        }
        check()?;
        let chunk = self
            .lod
            .as_ref()
            .map_or(self.read_chunk, |lod| lod.read_chunk.min(self.read_chunk));
        let lod = self.lod.as_ref().filter(|lod| {
            lod.info == info
                && lod
                    .origin
                    .as_ref()
                    .is_some_and(|origin| origin.ptr_eq(&Arc::downgrade(&self.source)))
        });
        let end = end.min(info.frames);
        let start = start.min(end);
        let span = end - start;
        let bounds = |i: usize| (edge(start, span, i, bins), edge(start, span, i + 1, bins));

        // Preflight without a read, a per-sample reverse map or a plan allocation.
        let mut frames = 0_u64;
        let mut peak = 0_u64;
        for i in 0..bins {
            let (lo, hi) = bounds(i);
            pieces(lo, hi, channel, lod, |_, len, bucket| {
                check()?;
                if bucket.is_none() {
                    frames = frames
                        .checked_add(len)
                        .filter(|&n| n <= budget.max_pcm_frames)
                        .ok_or(VizError::Invalid("max_pcm_frames"))?;
                    peak = peak.max(len.min(chunk));
                }
                Ok(())
            })?;
        }
        let block = usize::try_from(peak)
            .ok()
            .and_then(|n| n.checked_mul(info.channels))
            .and_then(|n| std::alloc::Layout::array::<f64>(n).ok())
            .ok_or(VizError::Invalid("max_bytes"))?;
        if block.size() > budget.max_bytes - bytes {
            return Err(VizError::Invalid("max_bytes"));
        }
        let mut output = capacity(bins)?;
        for i in 0..bins {
            let (lo, hi) = bounds(i);
            let mut acc = Acc::default();
            pieces(lo, hi, channel, lod, |mut at, len, bucket| {
                check()?;
                if let Some(b) = bucket {
                    acc.merge(&Acc::from_bucket(b));
                } else {
                    let until = at + len;
                    while at < until {
                        check()?;
                        let n = usize::try_from((until - at).min(chunk))
                            .map_err(|_| VizError::Invalid("read_chunk"))?;
                        let read = read_block(self.source.as_ref(), at, n, info.channels)?;
                        check()?;
                        for frame in read.samples.chunks_exact(info.channels) {
                            acc.push(frame[channel]);
                        }
                        at += n as u64;
                    }
                }
                Ok(())
            })?;
            output.push(ViewBin {
                start: lo,
                end: hi,
                bucket: acc.bucket(),
            });
        }
        check()?;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceWaveform;

    fn mono(samples: Vec<f64>) -> Arc<dyn WaveformSource> {
        Arc::new(SliceWaveform::new(48_000, 1, samples).unwrap())
    }

    #[test]
    fn lod_buckets_aggregate_and_merge() {
        let mut a = Acc::default();
        for v in [1.0, -2.0, 3.0] {
            a.push(v);
        }
        let mut b = Acc::default();
        for v in [0.5, -0.5] {
            b.push(v);
        }
        a.merge(&b);
        let bucket = a.bucket();
        assert_eq!(bucket.min, -2.0);
        assert_eq!(bucket.max, 3.0);
        assert_eq!(bucket.count, 5);
        let expect = ((1.0 + 4.0 + 9.0 + 0.25 + 0.25) / 5.0_f64).sqrt();
        assert!((bucket.rms - expect).abs() < 1e-12);
    }

    #[test]
    fn lod_bucket_nan_is_skipped_and_empty_is_nan() {
        let mut a = Acc::default();
        a.push(f64::NAN);
        a.push(1.0);
        let b = a.bucket();
        assert_eq!(b.count, 1);
        assert_eq!(b.min, 1.0);
        assert!(LodBucket::EMPTY.min.is_nan());
        assert_eq!(LodBucket::EMPTY.peak(), 0.0);
        assert_eq!(b.coverage(4), 0.25);
    }

    #[test]
    fn build_small_input_matches_direct_stats() {
        // 8 samples, base bucket 4 → 2 base buckets; level 1 merges both.
        let src = mono(vec![1.0, -1.0, 2.0, -2.0, 4.0, -4.0, 8.0, -8.0]);
        let cfg = LodConfig {
            base_bucket: 4,
            levels: 2,
            read_chunk: 4,
        };
        let lod = WaveformLod::build(src.as_ref(), &cfg, None, None).unwrap();
        let l0 = &lod.levels()[0].channels[0];
        assert_eq!(l0.len(), 2);
        assert_eq!(l0[0].min, -2.0); // {1,-1,2,-2}
        assert_eq!(l0[0].max, 2.0);
        assert_eq!(l0[1].min, -8.0); // {4,-4,8,-8}
        assert_eq!(l0[1].max, 8.0);
        let l1 = &lod.levels()[1].channels[0];
        assert_eq!(l1[0].min, -8.0);
        assert_eq!(l1[0].max, 8.0);
        assert_eq!(l1[0].count, 8);
    }

    #[test]
    fn view_coarse_uses_pyramid_and_zoom_reads_source() {
        // base 4, one channel of 32 known samples.
        let samples: Vec<f64> = (0..32).map(|i| f64::from(i) - 16.0).collect();
        let src = mono(samples);
        let cfg = LodConfig {
            base_bucket: 4,
            levels: 3,
            read_chunk: 8,
        };
        let lod = WaveformLod::build(src.as_ref(), &cfg, None, None).unwrap();
        let series = WaveformSeries::with_lod(src.clone(), lod);

        // Coarse: 32 samples → 4 bins (8 samples/bin, level-1 buckets).
        let v = series.view(0, 0, 32, 4).unwrap();
        assert_eq!(v.len(), 4);
        assert_eq!(v[0].bucket.min, -16.0);
        assert_eq!(v[3].bucket.max, 15.0);
        assert!(v.iter().all(|b| b.bucket.count > 0));

        // Extreme zoom-in: 8 samples → 16 bins < base_bucket → direct.
        let z = series.view(0, 8, 16, 16).unwrap();
        let filled: Vec<_> = z.iter().filter(|b| b.bucket.count > 0).collect();
        assert_eq!(filled.len(), 8); // one bin per sample
        assert_eq!(filled[0].bucket.min, -8.0);
    }

    #[test]
    fn on_demand_and_pan_past_end() {
        let src = mono(vec![1.0, 2.0, 3.0, 4.0]);
        let series = WaveformSeries::on_demand(src);
        let v = series.view(0, 0, 4, 2).unwrap();
        assert_eq!(v[0].bucket.min, 1.0);
        assert_eq!(v[1].bucket.max, 4.0);
        // Pan beyond end: range clamps to [2,4) (span 2 < 4 bins) —
        // ceil edges give bins [2,3),[3,3),[3,4),[4,4): samples land in
        // bins 0 and 2, the rest are EMPTY.
        let v = series.view(0, 2, 100, 4).unwrap();
        assert_eq!(v[0].bucket.count, 1);
        assert_eq!(v[1].bucket.count, 0);
        assert_eq!(v[2].bucket.count, 1);
        assert_eq!(v[3].bucket.count, 0);
        assert!(v[3].bucket.min.is_nan());
        // Zero-span → all EMPTY.
        assert_eq!(series.view(0, 4, 4, 2).unwrap()[0].bucket.count, 0);
        assert!(series.view(0, 0, 10, 0).is_err());
        assert!(series.view(1, 0, 10, 2).is_err());
    }

    #[test]
    fn build_cancels_at_chunk_boundary() {
        let src = mono(vec![1.0; 100]);
        let token = CancellationToken::new();
        token.cancel();
        let cfg = LodConfig {
            base_bucket: 4,
            levels: 1,
            read_chunk: 8,
        };
        assert!(matches!(
            WaveformLod::build(src.as_ref(), &cfg, Some(&token), None),
            Err(VizError::Cancelled)
        ));
    }
}

#[cfg(test)]
mod limits {
    use super::*;

    #[test]
    fn fit_reaches_only_representable_widths() {
        for target in 0..=2 {
            let cfg = LodConfig::fit(u64::MAX, target);
            assert_eq!(cfg.levels, 56);
            assert_eq!(cfg.base_bucket << (cfg.levels - 1), 1 << 63);
            cfg.validate().unwrap();
        }
        assert_eq!(LodConfig::fit(0, 0), LodConfig::default());
        for (base_bucket, levels) in [(256, 57), (1 << 63, 2), (3, 64), (1, usize::MAX)] {
            assert!(matches!(
                LodConfig {
                    base_bucket,
                    levels,
                    read_chunk: 1
                }
                .validate(),
                Err(VizError::Invalid("levels"))
            ));
        }
        let src = crate::SliceWaveform::new(48_000, 1, vec![1.0; 9]).unwrap();
        let levels = WaveformLod::build(
            &src,
            &LodConfig {
                base_bucket: 3,
                levels: 4,
                read_chunk: 2,
            },
            None,
            None,
        )
        .unwrap();
        assert!(
            levels
                .levels()
                .iter()
                .map(|l| l.samples_per_bucket)
                .eq([3, 6, 12, 24])
        );
    }

    #[test]
    fn wide_edges_agree_with_assignment() {
        let e = [
            0,
            6_148_914_691_236_517_205,
            12_297_829_382_473_034_410,
            u64::MAX,
        ];
        for i in 0..3 {
            assert_eq!(edge(0, u64::MAX, i, 3), e[i]);
            assert_eq!(edge(0, u64::MAX, i + 1, 3), e[i + 1]);
            assert_eq!(bin_index(e[i], u64::MAX, 3), i);
            assert_eq!(bin_index(e[i + 1] - 1, u64::MAX, 3), i);
        }
        let src = Arc::new(crate::SliceWaveform::new(1, 1, vec![0.0]).unwrap());
        assert!(
            WaveformSeries::on_demand(src)
                .view(0, 0, 1, usize::MAX)
                .is_err()
        );
    }

    #[test]
    fn missing_bucket_falls_back_inside_budget_and_malformed_pcm_never_succeeds() {
        struct Bad(PcmBlock);
        impl WaveformSource for Bad {
            fn info(&self) -> WaveformInfo {
                WaveformInfo {
                    frames: 2,
                    channels: 1,
                    sample_rate: 1,
                }
            }
            fn read(&self, _: u64, _: usize) -> Result<PcmBlock> {
                Ok(self.0.clone())
            }
        }
        let src: Arc<dyn WaveformSource> =
            Arc::new(crate::SliceWaveform::new(48000, 1, vec![2.; 8]).unwrap());
        let mut lod = WaveformLod::build_shared(
            &src,
            &LodConfig {
                base_bucket: 4,
                levels: 1,
                read_chunk: 2,
            },
            None,
            None,
        )
        .unwrap();
        lod.levels[0].channels[0].pop();
        let series = WaveformSeries::with_lod(src, lod);
        let budget = ExactViewBudget {
            max_bins: 1,
            max_bytes: 1024,
            max_pcm_frames: 4,
        };
        assert_eq!(
            series.view_exact(0, 0, 8, 1, budget, None).unwrap()[0]
                .bucket
                .count,
            8
        );
        assert!(matches!(
            series.view_exact(
                0,
                0,
                8,
                1,
                ExactViewBudget {
                    max_pcm_frames: 3,
                    ..budget
                },
                None
            ),
            Err(VizError::Invalid("max_pcm_frames"))
        ));
        for (start, frames, n) in [(1, 2, 2), (0, 0, 0), (0, 3, 3), (0, 2, 1)] {
            let bad = WaveformSeries::on_demand(Arc::new(Bad(PcmBlock {
                start,
                frames,
                samples: vec![1.; n],
            })));
            assert!(matches!(
                bad.view_exact(0, 0, 2, 1, budget, None),
                Err(VizError::Source(_))
            ));
        }
    }
}
