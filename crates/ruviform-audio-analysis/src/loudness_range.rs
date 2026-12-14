//! Loudness range from 3 s short-term windows with a 100 ms hop.
use crate::loudness::{LoudnessState, Windows, gated_mean, level};
use ruviform_audio_core::{ChannelLayout, SampleRate};
use ruviform_media_core::{Error, Result};

const PADDING: u64 = 72_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessRangeReport {
    pub state: LoudnessState,
    pub windows: usize,
    pub absolute_count: usize,
    pub relative_count: usize,
    pub relative_threshold: Option<f64>,
    pub p10: Option<f64>,
    pub p95: Option<f64>,
    pub range_lu: Option<f64>,
    pub original_frames: u64,
    pub padding_frames: u64,
}

/// Shares the 48 kHz channel ordering and input contract of
/// [`crate::loudness::LoudnessMeter`]. Only push is intended for RT use.
#[derive(Debug)]
pub struct LoudnessRangeMeter {
    data: Windows<30>,
    scratch: Vec<f64>,
    finished: bool,
}

fn percentile_index(len: usize, q: u8) -> usize {
    // Called for a non-empty slice and q in 0..=100.
    usize::try_from(((len as u128 - 1) * u128::from(q) + 50) / 100).unwrap_or(len - 1)
}
impl LoudnessRangeMeter {
    pub fn prepare(
        rate: SampleRate,
        layout: ChannelLayout,
        max_push: usize,
        max_windows: usize,
    ) -> Result<Self> {
        let data = Windows::prepare(rate, layout, max_push, max_windows)?;
        let mut scratch = Vec::new();
        scratch
            .try_reserve_exact(max_windows)
            .map_err(|_| Error::InvalidValue("budget"))?;
        Ok(Self {
            data,
            scratch,
            finished: false,
        })
    }
    pub fn push(&mut self, planes: &[&[f64]]) -> Result<()> {
        if self.finished {
            return Err(Error::InvalidValue("finished"));
        }
        self.data.push(planes)
    }
    pub fn reset(&mut self) {
        self.data.reset();
        self.finished = false;
        self.scratch.clear();
    }
    /// (exclusive end frame, short-term LUFS or None for zero energy).
    pub fn short_term(&self) -> impl Iterator<Item = (u64, Option<f64>)> + '_ {
        self.data
            .powers
            .iter()
            .enumerate()
            .map(|(i, &p)| ((i as u64 + 30) * 4800, level(p)))
    }
    /// Sorted working values never replace the chronological window history.
    pub fn report(&mut self) -> LoudnessRangeReport {
        let p = &self.data.powers;
        let (absolute_count, mean) = gated_mean(p, |l| l >= -70.);
        let relative_threshold = mean.map(|l| l - 20.);
        let b = &mut self.scratch;
        b.clear();
        if let Some(g) = relative_threshold {
            for &power in p {
                if let Some(l) = level(power).filter(|&l| l >= -70. && l >= g) {
                    b.push(l);
                }
            }
        }
        b.sort_unstable_by(f64::total_cmp);
        let percentile = |q| (!b.is_empty()).then(|| b[percentile_index(b.len(), q)]);
        let (p10, p95) = (percentile(10), percentile(95));
        let padding_frames = if self.finished { PADDING } else { 0 };
        let state = if p.is_empty() {
            LoudnessState::Insufficient
        } else if b.is_empty() {
            LoudnessState::BelowGate
        } else {
            LoudnessState::Measured
        };
        LoudnessRangeReport {
            state,
            windows: p.len(),
            absolute_count,
            relative_count: b.len(),
            relative_threshold,
            p10,
            p95,
            range_lu: p95.zip(p10).map(|(hi, lo)| hi - lo),
            original_frames: self.data.frames - padding_frames,
            padding_frames,
        }
    }
    /// Append precisely 1.5 seconds of silence once, including filter tails.
    /// A budget error leaves the stream open and unmodified.
    pub fn finish_file(&mut self) -> Result<LoudnessRangeReport> {
        if !self.finished {
            self.data.pad(PADDING)?;
            self.finished = true;
        }
        Ok(self.report())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn meter(max: usize) -> LoudnessRangeMeter {
        LoudnessRangeMeter::prepare(
            SampleRate::new(48_000).unwrap(),
            ChannelLayout::Stereo,
            5_000_000,
            max,
        )
        .unwrap()
    }
    #[test]
    fn gated_short_term_reference() {
        for (levels, n, keep, gate, range) in [
            (&[-20., -30.][..], 386, 386, -42.738_449, 10.),
            (&[-20., -15.], 386, 386, -36.791_040, 5.),
            (&[-40., -20.], 386, 386, -42.884_741, 20.),
            (&[-50., -35., -20., -35., -50.], 986, 627, -46.647_635, 15.),
        ] {
            let mut m = meter(n);
            for &db in levels {
                let gain = 10f64.powf(db / 20.);
                let tone: Vec<_> = (0..960_000)
                    .map(|i| gain * (std::f64::consts::TAU * f64::from(i) / 48.).sin())
                    .collect();
                m.push(&[&tone, &tone]).unwrap();
            }
            let result = m.finish_file().unwrap();
            assert_eq!(
                (result.windows, result.absolute_count, result.relative_count),
                (n, n, keep)
            );
            assert!((result.relative_threshold.unwrap() - gate).abs() < 1e-5);
            assert!((result.range_lu.unwrap() - range).abs() < 1e-5);
            assert_eq!(result.original_frames, levels.len() as u64 * 960_000);
            assert_eq!(result.padding_frames, PADDING);
            assert_eq!(result, m.finish_file().unwrap());
            assert!(m.push(&[&[], &[]]).is_err());
        }
        assert_eq!(
            (percentile_index(20, 10), percentile_index(20, 95)),
            (2, 18)
        );
    }
    #[test]
    fn short_term_atomic_reset_and_partition() {
        let pcm = (0..150_000)
            .map(|i| (f64::from(i) / 31.).sin())
            .collect::<Vec<_>>();
        let mut m = meter(17);
        m.push(&[&pcm, &pcm]).unwrap();
        let expected = m.finish_file().unwrap();
        let series = m.short_term().collect::<Vec<_>>();
        for n in [1, 257, 4800] {
            m.reset();
            for block in pcm.chunks(n) {
                assert_no_alloc::assert_no_alloc(|| m.push(&[block, block])).unwrap();
            }
            assert_eq!(m.finish_file().unwrap(), expected);
            assert_eq!(m.short_term().collect::<Vec<_>>(), series);
        }
        let mut m = meter(1);
        let silence = vec![0.; 143_999];
        m.push(&[&silence, &silence]).unwrap();
        assert_eq!(m.report().state, LoudnessState::Insufficient);
        assert!(m.push(&[&[0.], &[f64::NAN]]).is_err());
        m.push(&[&[0.], &[0.]]).unwrap();
        assert_eq!(m.short_term().next(), Some((144_000, None)));
        let old = m.report();
        assert_eq!(old.state, LoudnessState::BelowGate);
        assert!(m.finish_file().is_err());
        assert_eq!(m.report(), old);
    }
}
