//! Independent, non-RT single-probe oracle. A peak by itself is not latency.
const VARIANCE_FLOOR: f64 = 1e-12;

/// The bounded test contract, not a device quality standard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProbeError {
    InvalidWindow,
    NonFinite,
    FlatReference,
    NoMatch,
    Ambiguous,
    InvalidAlignment,
}

/// One capture-relative start, preserving polarity.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ProbeMatch {
    pub start_frame: usize,
    pub signed_score: f64,
    pub runner_up_abs: f64,
}
impl ProbeMatch {
    /// Pass `Some` only for a send index already projected onto the same
    /// continuous capture-frame axis. Nominal rates and call order do not
    /// establish a shared origin. Pass `None` across a gap or epoch change.
    pub fn round_trip_frames(
        self,
        aligned_send: Option<usize>,
    ) -> Result<Option<usize>, ProbeError> {
        aligned_send
            .map(|send| {
                self.start_frame
                    .checked_sub(send)
                    .ok_or(ProbeError::InvalidAlignment)
            })
            .transpose()
    }
}

fn classify(best: ProbeMatch) -> Result<ProbeMatch, ProbeError> {
    if best.signed_score.abs() < 0.90 {
        Err(ProbeError::NoMatch)
    } else if best.signed_score.abs() - best.runner_up_abs < 0.10 {
        Err(ProbeError::Ambiguous)
    } else {
        Ok(best)
    }
}

/// Mean-free normalized correlation at every start in `0..=max_lag`.
/// **RT contract:** non-RT only. No FFT, resampling or rate inference.
/// Out-of-scan capture values are irrelevant.
pub fn locate_probe(
    reference: &[f32],
    capture: &[f32],
    max_lag: usize,
) -> Result<ProbeMatch, ProbeError> {
    let n = reference.len();
    if !(8..=4096).contains(&n)
        || max_lag > 262_144
        || max_lag
            .checked_add(1)
            .and_then(|m| m.checked_mul(n))
            .is_none_or(|work| work > 16_777_216)
    {
        return Err(ProbeError::InvalidWindow);
    }
    let limit = max_lag.checked_add(n).ok_or(ProbeError::InvalidWindow)?;
    let capture = capture.get(..limit).ok_or(ProbeError::InvalidWindow)?;
    if reference.iter().chain(capture).any(|x| !x.is_finite()) {
        return Err(ProbeError::NonFinite);
    }
    let count = f64::from(u16::try_from(n).map_err(|_| ProbeError::InvalidWindow)?);
    let mean = |s: &[f32]| s.iter().copied().map(f64::from).sum::<f64>() / count;
    let mx = mean(reference);
    let xx = reference
        .iter()
        .map(|&x| {
            let d = f64::from(x) - mx;
            d * d
        })
        .sum::<f64>();
    if xx / count <= VARIANCE_FLOOR {
        return Err(ProbeError::FlatReference);
    }
    let mut best = ProbeMatch {
        start_frame: 0,
        signed_score: 0.,
        runner_up_abs: 0.,
    };
    for (start, window) in capture.windows(n).enumerate() {
        let my = mean(window);
        let mut yy = 0.;
        let mut xy = 0.;
        for (&x, &y) in reference.iter().zip(window) {
            let d = f64::from(y) - my;
            yy += d * d;
            xy += (f64::from(x) - mx) * d;
        }
        if yy / count <= VARIANCE_FLOOR {
            continue;
        }
        let score = (xy / (xx * yy).sqrt()).clamp(-1., 1.);
        if score.abs() > best.signed_score.abs() {
            best.runner_up_abs = best.signed_score.abs();
            best.start_frame = start;
            best.signed_score = score;
        } else {
            best.runner_up_abs = best.runner_up_abs.max(score.abs());
        }
    }
    classify(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    const R: [f32; 13] = [1., 1., 1., 1., 1., -1., -1., 1., 1., -1., 1., -1., 1.];

    fn add(samples: &mut [f32], start: usize, scale: f32) {
        for (x, r) in samples[start..].iter_mut().zip(R) {
            *x += scale * r;
        }
    }

    #[test]
    fn polarity_offset_and_aligned_latency_are_distinct() {
        let mut capture = [0.125; 81];
        add(&mut capture, 37, -0.5);
        let m = locate_probe(&R, &capture, 68).unwrap();
        assert_eq!(m.start_frame, 37);
        assert!((m.signed_score + 1.).abs() <= 1e-12);
        assert!((m.runner_up_abs - 0.277_777_777_777_777_85).abs() <= 1e-12);
        assert_eq!(m.round_trip_frames(None), Ok(None));
        let frames = m.round_trip_frames(Some(10)).unwrap().unwrap();
        assert_eq!(frames, 27);
        assert_eq!(frames as u128 * 1_000_000_000 / 48_000, 562_500);
        assert_eq!(
            m.round_trip_frames(Some(38)),
            Err(ProbeError::InvalidAlignment)
        );
    }
    #[test]
    fn endpoints_ties_and_scan_limits() {
        let mut capture = [0.; 95];
        add(&mut capture, 82, 1.);
        capture[81] = f32::NAN;
        assert_eq!(locate_probe(&R, &capture, 68), Err(ProbeError::NoMatch));
        add(&mut capture, 68, 1.);
        let last = locate_probe(&R, &capture, 68).unwrap();
        assert_eq!(last.start_frame, 68);
        assert!((last.signed_score - 1.).abs() <= 1e-12);
        add(&mut capture, 0, 1.);
        assert_eq!(locate_probe(&R, &capture, 68), Err(ProbeError::Ambiguous));
        assert_eq!(locate_probe(&R, &capture, 0).unwrap().start_frame, 0);
        assert_eq!(locate_probe(&R, &capture, 69), Err(ProbeError::NonFinite));
        assert_eq!(
            locate_probe(&R, &capture[..80], 68),
            Err(ProbeError::InvalidWindow)
        );
        assert_eq!(
            locate_probe(&[0.; 8], &capture, 0),
            Err(ProbeError::FlatReference)
        );
        assert_eq!(
            locate_probe(&[f32::INFINITY; 8], &capture, 0),
            Err(ProbeError::NonFinite)
        );
    }

    #[test]
    fn budgets_and_thresholds() {
        for (n, lag) in [
            (7, 0),
            (4097, 0),
            (8, 262_145),
            (4096, 4096),
            (8, usize::MAX),
        ] {
            assert_eq!(
                locate_probe(&vec![1.; n], &[], lag),
                Err(ProbeError::InvalidWindow)
            );
        }
        assert_eq!(
            locate_probe(&[1.; 4096], &vec![0.; 8191], 4095),
            Err(ProbeError::FlatReference)
        );
        assert_eq!(
            locate_probe(&[1.; 8], &vec![0.; 262_152], 262_144),
            Err(ProbeError::FlatReference)
        );
        let score = |s, next| {
            classify(ProbeMatch {
                start_frame: 0,
                signed_score: s,
                runner_up_abs: next,
            })
        };
        assert_eq!(score(0.899_999, 0.), Err(ProbeError::NoMatch));
        assert!(score(-0.90, 0.799_999).is_ok());
        assert_eq!(score(-0.90, 0.800_001), Err(ProbeError::Ambiguous));
    }
}
