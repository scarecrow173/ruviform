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

/// LRA statistics over a composed energy sequence. Frame counts are absent
/// because the distribution does not store input positions or gaps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoudnessRangeDistributionReport {
    pub state: LoudnessState,
    pub windows: usize,
    pub absolute_count: usize,
    pub relative_count: usize,
    pub relative_threshold: Option<f64>,
    pub p10: Option<f64>,
    pub p95: Option<f64>,
    pub range_lu: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
struct GatedRange {
    state: LoudnessState,
    absolute_count: usize,
    relative_count: usize,
    relative_threshold: Option<f64>,
    p10: Option<f64>,
    p95: Option<f64>,
    range_lu: Option<f64>,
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

fn evaluate_range(powers: &[f64], scratch: &mut Vec<f64>) -> GatedRange {
    let (absolute_count, mean) = gated_mean(powers, |l| l >= -70.);
    let relative_threshold = mean.map(|l| l - 20.);
    scratch.clear();
    if let Some(gate) = relative_threshold {
        for &power in powers {
            if let Some(l) = level(power).filter(|&l| l >= -70. && l >= gate) {
                scratch.push(l);
            }
        }
    }
    scratch.sort_unstable_by(f64::total_cmp);
    let percentile = |q| (!scratch.is_empty()).then(|| scratch[percentile_index(scratch.len(), q)]);
    let (p10, p95) = (percentile(10), percentile(95));
    let state = if powers.is_empty() {
        LoudnessState::Insufficient
    } else if scratch.is_empty() {
        LoudnessState::BelowGate
    } else {
        LoudnessState::Measured
    };
    GatedRange {
        state,
        absolute_count,
        relative_count: scratch.len(),
        relative_threshold,
        p10,
        p95,
        range_lu: p95.zip(p10).map(|(hi, lo)| hi - lo),
    }
}

/// Append-only distribution of completed 3 s window energies.
///
/// Energies are linear weighted mean-square values in chronological order,
/// not LUFS. Zero is a real silent window and is retained. The distribution
/// stores no timestamps and never invents values for gaps or incomplete
/// windows. [`LoudnessRangeDistribution::append_distribution`] places another
/// distribution after the values already present. These methods are not RT
/// audio callback APIs.
#[derive(Debug)]
pub struct LoudnessRangeDistribution {
    powers: Vec<f64>,
    scratch: Vec<f64>,
    max: usize,
}

impl LoudnessRangeDistribution {
    /// Reserve space for at most `max_windows` completed window energies.
    pub fn prepare(max_windows: usize) -> Result<Self> {
        if max_windows == 0 {
            return Err(Error::InvalidValue("budget"));
        }
        let mut powers = Vec::new();
        powers
            .try_reserve_exact(max_windows)
            .map_err(|_| Error::InvalidValue("budget"))?;
        let mut scratch = Vec::new();
        scratch
            .try_reserve_exact(max_windows)
            .map_err(|_| Error::InvalidValue("budget"))?;
        Ok(Self {
            powers,
            scratch,
            max: max_windows,
        })
    }
    /// Append finite, non-negative energies after the existing sequence.
    /// Capacity and every value are checked before the distribution changes.
    pub fn append_completed_energies(&mut self, energies: &[f64]) -> Result<()> {
        let end = self
            .powers
            .len()
            .checked_add(energies.len())
            .ok_or(Error::InvalidValue("budget"))?;
        if end > self.max {
            return Err(Error::InvalidValue("budget"));
        }
        if energies.iter().any(|e| !e.is_finite() || *e < 0.) {
            return Err(Error::InvalidValue("energy"));
        }
        self.powers.extend_from_slice(energies);
        Ok(())
    }
    /// Append another distribution after the existing sequence.
    pub fn append_distribution(&mut self, other: &Self) -> Result<()> {
        self.append_completed_energies(other.completed_window_energies())
    }
    /// Completed window energies in the order they were appended.
    #[must_use]
    pub fn completed_window_energies(&self) -> &[f64] {
        &self.powers
    }
    pub fn reset(&mut self) {
        self.powers.clear();
        self.scratch.clear();
    }
    /// Evaluate the absolute gate, relative gate, and percentiles over the
    /// complete appended sequence.
    pub fn report(&mut self) -> LoudnessRangeDistributionReport {
        let values = evaluate_range(&self.powers, &mut self.scratch);
        LoudnessRangeDistributionReport {
            state: values.state,
            windows: self.powers.len(),
            absolute_count: values.absolute_count,
            relative_count: values.relative_count,
            relative_threshold: values.relative_threshold,
            p10: values.p10,
            p95: values.p95,
            range_lu: values.range_lu,
        }
    }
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
    /// Completed 3 s window energies in chronological order. These are
    /// linear weighted mean-square values, not LUFS; zero denotes a complete
    /// silent window. Reading this history does not pad or synthesize values.
    /// After [`LoudnessRangeMeter::finish_file`], it includes the windows
    /// completed by that explicit trailing padding.
    #[must_use]
    pub fn completed_window_energies(&self) -> &[f64] {
        &self.data.powers
    }
    /// Sorted working values never replace the chronological window history.
    pub fn report(&mut self) -> LoudnessRangeReport {
        let values = evaluate_range(&self.data.powers, &mut self.scratch);
        let padding_frames = if self.finished { PADDING } else { 0 };
        LoudnessRangeReport {
            state: values.state,
            windows: self.data.powers.len(),
            absolute_count: values.absolute_count,
            relative_count: values.relative_count,
            relative_threshold: values.relative_threshold,
            p10: values.p10,
            p95: values.p95,
            range_lu: values.range_lu,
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

    fn continuous_fixture() -> &'static (LoudnessRangeReport, Vec<f64>) {
        static FIXTURE: std::sync::OnceLock<(LoudnessRangeReport, Vec<f64>)> =
            std::sync::OnceLock::new();
        FIXTURE.get_or_init(|| {
            let mut m = meter(128);
            for &db in &[-20., -35., -15.] {
                let gain = 10f64.powf(db / 20.);
                let tone: Vec<_> = (0..192_000)
                    .map(|i| gain * (std::f64::consts::TAU * f64::from(i) / 48.).sin())
                    .collect();
                m.push(&[&tone, &tone]).unwrap();
            }
            let report = m.finish_file().unwrap();
            (report, m.completed_window_energies().to_vec())
        })
    }

    #[test]
    fn split_energy_series_composes_to_continuous_report() {
        let (expected, energies) = continuous_fixture();
        assert_eq!(energies.len(), expected.windows);
        let mut runner = proptest::test_runner::TestRunner::new(proptest::test_runner::Config {
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        });
        runner
            .run(
                &proptest::collection::vec(0..=energies.len(), 1..8),
                |mut cuts| {
                    cuts.sort_unstable();
                    let mut distribution =
                        LoudnessRangeDistribution::prepare(energies.len()).unwrap();
                    let mut start = 0;
                    for cut in cuts {
                        distribution
                            .append_completed_energies(&energies[start..cut])
                            .unwrap();
                        start = cut;
                    }
                    distribution
                        .append_completed_energies(&energies[start..])
                        .unwrap();
                    proptest::prop_assert_eq!(
                        distribution.completed_window_energies(),
                        energies.as_slice()
                    );
                    let actual = distribution.report();
                    proptest::prop_assert_eq!(actual.state, expected.state);
                    proptest::prop_assert_eq!(actual.windows, expected.windows);
                    proptest::prop_assert_eq!(actual.absolute_count, expected.absolute_count);
                    proptest::prop_assert_eq!(actual.relative_count, expected.relative_count);
                    proptest::prop_assert_eq!(
                        actual.relative_threshold,
                        expected.relative_threshold
                    );
                    proptest::prop_assert_eq!(actual.p10, expected.p10);
                    proptest::prop_assert_eq!(actual.p95, expected.p95);
                    proptest::prop_assert_eq!(actual.range_lu, expected.range_lu);
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn segmented_windows_append_in_order_without_inventing_gap_values() {
        let tone: Vec<_> = (0..144_000)
            .map(|i| 0.1 * (std::f64::consts::TAU * f64::from(i) / 48.).sin())
            .collect();
        let silence = vec![0.; 148_800];
        let mut first = meter(2);
        first.push(&[&tone, &tone]).unwrap();
        let mut second = meter(3);
        second.push(&[&silence, &silence]).unwrap();
        assert_eq!(first.completed_window_energies().len(), 1);
        assert_eq!(second.completed_window_energies(), &[0., 0.]);

        let mut trailing = LoudnessRangeDistribution::prepare(2).unwrap();
        trailing
            .append_completed_energies(second.completed_window_energies())
            .unwrap();
        let mut distribution = LoudnessRangeDistribution::prepare(3).unwrap();
        distribution
            .append_completed_energies(first.completed_window_energies())
            .unwrap();
        distribution.append_distribution(&trailing).unwrap();
        let expected = [
            first.completed_window_energies(),
            second.completed_window_energies(),
        ]
        .concat();
        assert_eq!(distribution.completed_window_energies(), expected);

        let mut partial = meter(1);
        partial.push(&[&tone[..143_999], &tone[..143_999]]).unwrap();
        assert_eq!(partial.completed_window_energies(), []);
        distribution
            .append_completed_energies(partial.completed_window_energies())
            .unwrap();
        assert_eq!(distribution.completed_window_energies(), expected);
    }

    #[test]
    fn distribution_states_cover_empty_below_gate_and_repetition() {
        assert_eq!(
            LoudnessRangeDistribution::prepare(0).unwrap_err(),
            Error::InvalidValue("budget")
        );
        let mut distribution = LoudnessRangeDistribution::prepare(20).unwrap();
        assert_eq!(distribution.report().state, LoudnessState::Insufficient);

        distribution
            .append_completed_energies(&[1e-12, 1e-12])
            .unwrap();
        let below = distribution.report();
        assert_eq!(
            (
                below.state,
                below.windows,
                below.absolute_count,
                below.relative_count
            ),
            (LoudnessState::BelowGate, 2, 0, 0)
        );
        assert_eq!(below.p10, None);

        distribution.reset();
        distribution.append_completed_energies(&[0.01; 20]).unwrap();
        let repeated = distribution.report();
        assert_eq!(repeated.state, LoudnessState::Measured);
        assert_eq!(repeated.absolute_count, 20);
        assert_eq!(repeated.relative_count, 20);
        assert_eq!(repeated.p10, repeated.p95);
        assert_eq!(repeated.range_lu, Some(0.));
    }

    #[test]
    fn distribution_append_validates_before_mutating() {
        let mut distribution = LoudnessRangeDistribution::prepare(4).unwrap();
        distribution.append_completed_energies(&[1.]).unwrap();
        for bad in [f64::NAN, f64::INFINITY, -1.] {
            assert_eq!(
                distribution.append_completed_energies(&[0.5, bad]),
                Err(Error::InvalidValue("energy"))
            );
        }
        assert_eq!(distribution.completed_window_energies(), &[1.]);
        assert_eq!(
            distribution.append_completed_energies(&[2., 3., 4., 5.]),
            Err(Error::InvalidValue("budget"))
        );
        assert_eq!(distribution.completed_window_energies(), &[1.]);
        distribution
            .append_completed_energies(&[2., 3., 4.])
            .unwrap();
        assert_eq!(distribution.completed_window_energies(), &[1., 2., 3., 4.]);
    }
}
