//! Non-RT paired source/target frame observations within one continuous epoch.
//! Absolute ticks are never converted to floating point.
use ruviform_media_core::{ClockEpochId, ClockEvidence, ClockRateModel, ClockRelation};

/// The caller supplies independently established correspondences and splits
/// at every discontinuity, missing observation interval or device change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPair {
    pub source: u64,
    pub target: u64,
    pub epoch: ClockEpochId,
}

#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitMethod {
    Cumulative,
    Batch,
    Forget512,
    Forget2048,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ClockCalibration {
    pub epoch: ClockEpochId,
    pub relation: ClockRelation,
    pub method: FitMethod,
    pub max_error_frames: f64,
}

struct Interval<'a> {
    points: &'a [ClockPair],
    source_rate: u32,
    target_rate: u32,
}
impl Interval<'_> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "integer anchor deltas are checked <= 2^48 before conversion"
    )]
    fn seconds(&self, p: ClockPair) -> (f64, f64) {
        let first = self.points[0];
        let dx = i128::from(p.source) - i128::from(first.source);
        let dy = i128::from(p.target) - i128::from(first.target);
        (
            dx as f64 / f64::from(self.source_rate),
            dy as f64 / f64::from(self.target_rate),
        )
    }
    fn train(&self, method: FitMethod) -> (f64, f64) {
        let training = &self.points[..self.points.len() / 2];
        let (mut mean_x, mut mean_y, mut xx, mut xy) = (0., 0., 0., 0.);
        if method == FitMethod::Batch {
            let mut n = 0.;
            for &p in training {
                let (x, y) = self.seconds(p);
                mean_x += x;
                mean_y += y;
                n += 1.;
            }
            mean_x /= n;
            mean_y /= n;
            for &p in training {
                let (x, y) = self.seconds(p);
                xx += (x - mean_x) * (x - mean_x);
                xy += (x - mean_x) * (y - mean_y);
            }
        } else {
            let lambda = match method {
                FitMethod::Forget512 => 511. / 512.,
                FitMethod::Forget2048 => 2047. / 2048.,
                _ => 1.,
            };
            let mut weight = 0.;
            for &p in training {
                let (x, y) = self.seconds(p);
                let dx = x - mean_x;
                weight = lambda * weight + 1.;
                mean_x += dx / weight;
                mean_y += (y - mean_y) / weight;
                xx = lambda * xx + dx * (x - mean_x);
                xy = lambda * xy + dx * (y - mean_y);
            }
        }
        let slope = xy / xx;
        (slope, mean_y - slope * mean_x)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "finite, bounded ppm, intercept and frame residuals; integer conversion after anchor subtraction"
    )]
    fn candidate(&self, method: FitMethod, limit: u32) -> Option<ClockCalibration> {
        let (slope, intercept) = self.train(method);
        let drift = ((slope - 1.) * 1e12).round_ties_even();
        let intercept_frames = intercept * f64::from(self.target_rate);
        if !drift.is_finite()
            || drift <= -1e12
            || drift > 9e18
            || !intercept_frames.is_finite()
            || intercept_frames.abs() > 1e16
        {
            return None;
        }
        let first = self.points[0];
        let last = *self.points.last()?;
        let until = last.source.checked_add(1)?;
        let mut a = self.target_rate;
        let mut b = self.source_rate;
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let model = |offset| {
            ClockRateModel::tracked(
                offset,
                u64::from(self.target_rate / a),
                u64::from(self.source_rate / a),
                drift as i64,
                1_000_000,
                first.source,
                until,
            )
            .ok()
        };
        let origin = model(0)?.map_ticks(first.source)?;
        let offset = i128::from(first.target)
            .checked_add(intercept_frames.round_ties_even() as i128)?
            .checked_sub(origin)?;
        let tracked = model(offset)?;
        // The second half was never passed to train. Check both the
        // continuous prediction and the actual integer model. A small
        // difference between methods never relaxes the acceptance limit.
        let mut worst = 0_f64;
        for &p in self.points {
            let (x, y) = self.seconds(p);
            let continuous = ((slope * x + intercept - y) * f64::from(self.target_rate)).abs();
            let mapped = u64::try_from(tracked.map_ticks(p.source)?).ok()?;
            let integer = mapped.abs_diff(p.target);
            if !continuous.is_finite()
                || continuous > f64::from(limit)
                || integer > u64::from(limit)
            {
                return None;
            }
            worst = worst.max(continuous).max(integer as f64);
        }
        let evidence = ClockEvidence::Measurement {
            observations: self.points.len() as u64,
            span_ticks: last.source - first.source,
        };
        let relation = ClockRelation::estimated(tracked, worst.ceil() as u64, evidence).ok()?;
        Some(ClockCalibration {
            epoch: first.epoch,
            relation,
            method,
            max_error_frames: worst,
        })
    }
}

/// Fit only a complete buffered interval, never extrapolating beyond its last
/// measured tick. The first half trains and the second half only validates.
/// Split gaps before calling. Very long spans require shorter intervals.
/// **RT contract:** non-RT only.
#[must_use]
pub fn calibrate(
    points: &[ClockPair],
    source_rate: u32,
    target_rate: u32,
    max_error_frames: u32,
) -> Option<ClockCalibration> {
    if points.len() < 4
        || source_rate == 0
        || target_rate == 0
        || points.windows(2).any(|w| {
            w[0].epoch != w[1].epoch || w[0].source >= w[1].source || w[0].target >= w[1].target
        })
    {
        return None;
    }
    let first = points[0];
    let last = *points.last()?;
    if last.source - first.source > 1 << 48 || last.target - first.target > 1 << 48 {
        return None;
    }
    let interval = Interval {
        points,
        source_rate,
        target_rate,
    };
    let mut best: Option<ClockCalibration> = None;
    for method in [
        FitMethod::Cumulative,
        FitMethod::Batch,
        FitMethod::Forget512,
        FitMethod::Forget2048,
    ] {
        if let Some(fit) = interval.candidate(method, max_error_frames)
            && best.is_none_or(|old| fit.max_error_frames + 1e-9 < old.max_error_frames)
        {
            best = Some(fit);
        }
    }
    best
}
