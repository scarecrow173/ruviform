//! BS.1770-5 Annex 1 programme loudness for 48 kHz linear PCM.
//! No conversion from integer counts or automatic gain adjustment.
use ruviform_audio_core::{ChannelLayout, SampleRate};
use ruviform_media_core::{Error, Result};
const HOP: usize = 4800;
const WEIGHTS: [f64; 6] = [1., 1., 1., 0., 1.41, 1.41];

#[derive(Debug, Clone, Copy, Default)]
struct Stage {
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
}
impl Stage {
    fn filter(&mut self, x: f64, [b0, b1, b2, a1, a2]: [f64; 5]) -> f64 {
        let y = b0 * x + b1 * self.x1 + b2 * self.x2 - a1 * self.y1 - a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}
#[derive(Debug, Clone, Copy, Default)]
struct KWeight {
    shelf: Stage,
    high_pass: Stage,
}
impl KWeight {
    fn process(&mut self, x: f64) -> f64 {
        // ITU-R BS.1770-5 Tables 1 and 2, specifically at 48 kHz.
        let y = self.shelf.filter(
            x,
            [
                1.535_124_859_586_97,
                -2.691_696_189_406_38,
                1.198_392_810_852_85,
                -1.690_659_293_182_41,
                0.732_480_774_215_85,
            ],
        );
        self.high_pass.filter(
            y,
            [1., -2., 1., -1.990_047_454_833_98, 0.990_072_250_366_21],
        )
    }
}
#[derive(Debug)]
pub(crate) struct Windows<const N: usize> {
    channels: usize,
    limit: usize,
    max: usize,
    filters: [KWeight; 6],
    ring: [f64; N],
    sum: f64,
    count: usize,
    pub(crate) powers: Vec<f64>,
    pub(crate) frames: u64,
}
impl<const N: usize> Windows<N> {
    pub(crate) fn prepare(
        rate: SampleRate,
        layout: ChannelLayout,
        limit: usize,
        max: usize,
    ) -> Result<Self> {
        if rate.get() != 48_000 {
            return Err(Error::InvalidValue("sample_rate"));
        }
        let channels = match layout {
            ChannelLayout::Mono => 1,
            ChannelLayout::Stereo => 2,
            ChannelLayout::FivePointOne => 6,
            _ => return Err(Error::InvalidValue("layout")),
        };
        if limit == 0 || max == 0 {
            return Err(Error::InvalidValue("budget"));
        }
        let mut powers = Vec::new();
        powers
            .try_reserve_exact(max)
            .map_err(|_| Error::InvalidValue("budget"))?;
        Ok(Self {
            channels,
            limit,
            max,
            filters: [KWeight::default(); 6],
            ring: [0.; N],
            sum: 0.,
            count: 0,
            powers,
            frames: 0,
        })
    }
    pub(crate) fn reset(&mut self) {
        self.filters.fill(KWeight::default());
        self.ring.fill(0.);
        self.powers.clear();
        self.frames = 0;
        self.count = 0;
        self.sum = 0.;
    }
    fn check_end(&self, frames: u64) -> Result<()> {
        let end = self
            .frames
            .checked_add(frames)
            .ok_or(Error::InvalidValue("overflow"))?;
        if (end / HOP as u64).saturating_sub((N - 1) as u64) > self.max as u64 {
            return Err(Error::InvalidValue("budget"));
        }
        Ok(())
    }
    #[expect(clippy::cast_precision_loss, reason = "N is 4 or 30, HOP is 4800")]
    fn step(&mut self, mut sample: impl FnMut(usize) -> f64) {
        let mut frame = 0.;
        for (i, filter) in self.filters[..self.channels].iter_mut().enumerate() {
            let k = filter.process(sample(i));
            frame += WEIGHTS[i] * k * k;
        }
        self.sum += frame;
        self.count += 1;
        self.frames += 1;
        if self.count == HOP {
            self.ring.rotate_left(1);
            self.ring[N - 1] = self.sum;
            self.sum = 0.;
            self.count = 0;
            if self.frames >= (N * HOP) as u64 {
                self.powers
                    .push(self.ring.iter().sum::<f64>() / (N * HOP) as f64);
            }
        }
    }
    pub(crate) fn push(&mut self, planes: &[&[f64]]) -> Result<()> {
        if planes.len() != self.channels {
            return Err(Error::InvalidValue("channels"));
        }
        let len = planes[0].len();
        if len > self.limit || planes.iter().any(|p| p.len() != len) {
            return Err(Error::InvalidValue("shape"));
        }
        self.check_end(len as u64)?;
        if planes
            .iter()
            .any(|p| p.iter().any(|x| !x.is_finite() || x.abs() > 16.))
        {
            return Err(Error::InvalidValue("sample"));
        }
        for (j, _) in planes[0].iter().enumerate() {
            self.step(|i| planes[i][j]);
        }
        Ok(())
    }
    pub(crate) fn pad(&mut self, frames: u64) -> Result<()> {
        self.check_end(frames)?;
        for _ in 0..frames {
            self.step(|_| 0.);
        }
        Ok(())
    }
}

pub(crate) fn level(p: f64) -> Option<f64> {
    (p > 0.).then(|| -0.691 + 10. * p.log10())
}
#[expect(clippy::cast_precision_loss, reason = "mean of bounded window powers")]
pub(crate) fn gated_mean(powers: &[f64], keep: impl Fn(f64) -> bool) -> (usize, Option<f64>) {
    let mut count = 0;
    let mut sum = 0.;
    for &p in powers {
        if level(p).is_some_and(&keep) {
            count += 1;
            sum += p;
        }
    }
    (
        count,
        if count == 0 {
            None
        } else {
            level(sum / count as f64)
        },
    )
}

/// A silent, complete measurement is distinct from insufficient input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoudnessState {
    Insufficient,
    BelowGate,
    Measured,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoudnessReport {
    pub state: LoudnessState,
    pub blocks: usize,
    pub absolute_count: usize,
    pub relative_count: usize,
    pub last_lkfs: Option<f64>,
    pub relative_threshold: Option<f64>,
    pub integrated_lkfs: Option<f64>,
}

/// Four overlapping 100 ms subblocks per 400 ms window. Channel order
/// is C, L/R, or L/R/C/LFE/Ls/Rs. Full scale is 1; values up to ±16
/// are accepted. Only push is intended for real-time use.
#[derive(Debug)]
pub struct LoudnessMeter(Windows<4>);
impl LoudnessMeter {
    pub fn prepare(
        rate: SampleRate,
        layout: ChannelLayout,
        max_frames_per_push: usize,
        max_blocks: usize,
    ) -> Result<Self> {
        Windows::prepare(rate, layout, max_frames_per_push, max_blocks).map(Self)
    }
    pub fn push(&mut self, planes: &[&[f64]]) -> Result<()> {
        self.0.push(planes)
    }
    pub fn reset(&mut self) {
        self.0.reset();
    }
    /// Truncated windows are never padded. Both gates are strict.
    #[must_use]
    pub fn report(&self) -> LoudnessReport {
        let p = &self.0.powers;
        let (absolute_count, mean) = gated_mean(p, |l| l > -70.);
        let relative_threshold = mean.map(|l| l - 10.);
        let (relative_count, integrated_lkfs) =
            relative_threshold.map_or((0, None), |g| gated_mean(p, |l| l > -70. && l > g));
        let state = if p.is_empty() {
            LoudnessState::Insufficient
        } else if absolute_count == 0 {
            LoudnessState::BelowGate
        } else {
            LoudnessState::Measured
        };
        LoudnessReport {
            state,
            blocks: p.len(),
            absolute_count,
            relative_count,
            last_lkfs: p.last().copied().and_then(level),
            relative_threshold,
            integrated_lkfs,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    fn meter(layout: ChannelLayout, blocks: usize) -> LoudnessMeter {
        LoudnessMeter::prepare(SampleRate::new(48_000).unwrap(), layout, 100_000, blocks).unwrap()
    }
    fn tone(gain: f64) -> Vec<f64> {
        (0..48_000)
            .map(|i| gain * (std::f64::consts::TAU * 997. * f64::from(i) / 48_000.).sin())
            .collect()
    }
    #[test]
    fn programme_loudness_reference() {
        for (pcm, blocks, kept, lkfs) in [
            (tone(1.), 7, 7, -3.010_203_553_6),
            (tone(0.1), 7, 7, -23.010_203_553_6),
            ([tone(0.1), tone(0.001)].concat(), 17, 10, -23.716_089_315_2),
        ] {
            let mut m = meter(ChannelLayout::Mono, blocks);
            m.push(&[&pcm]).unwrap();
            let expected = m.report();
            assert_eq!(
                (
                    expected.blocks,
                    expected.absolute_count,
                    expected.relative_count
                ),
                (blocks, blocks, kept)
            );
            assert!((expected.integrated_lkfs.unwrap() - lkfs).abs() < 1e-5);
            m.push(&[&vec![0.; 4799]]).unwrap();
            assert_eq!(m.report(), expected);
            for step in [1, 511, 4800] {
                m.reset();
                for block in pcm.chunks(step) {
                    m.push(&[block]).unwrap();
                }
                assert_eq!(m.report(), expected);
            }
        }
    }
    #[test]
    fn rt_loudness_push_no_alloc() {
        let x = tone(1.);
        let mut m = meter(ChannelLayout::Mono, 7);
        assert_no_alloc(|| m.push(&[&x[..19_199]])).unwrap();
        assert_eq!(m.report().state, LoudnessState::Insufficient);
        assert_no_alloc(|| m.push(&[&x[19_199..19_200]])).unwrap();
        let old = m.report();
        assert_eq!(old.blocks, 1);
        for bad in [f64::NAN, f64::INFINITY, 16.01] {
            assert!(assert_no_alloc(|| m.push(&[&[0., bad]])).is_err());
        }
        assert!(m.push(&[&x, &x]).is_err());
        assert!(m.push(&[&x]).is_err());
        assert_eq!(m.report(), old);
        m.push(&[&x[19_200..]]).unwrap();
        let mut s = meter(ChannelLayout::Stereo, 7);
        s.push(&[&x, &x]).unwrap();
        assert!(
            (s.report().integrated_lkfs.unwrap()
                - m.report().integrated_lkfs.unwrap()
                - 10. * 2.0f64.log10())
            .abs()
                < 1e-9
        );
        let z = vec![0.; 48_000];
        m.reset();
        m.push(&[&z]).unwrap();
        let mut surround = meter(ChannelLayout::FivePointOne, 7);
        surround.push(&[&z, &z, &z, &x, &z, &z]).unwrap();
        assert_eq!(m.report().state, LoudnessState::BelowGate);
        assert_eq!(m.report(), surround.report());
    }
}
