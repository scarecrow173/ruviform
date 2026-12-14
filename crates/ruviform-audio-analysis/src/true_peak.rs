//! 48 kHz mono four-phase intersample-peak estimate, not a limiter.
use ruviform_audio_core::SampleRate;
use ruviform_media_core::{Error, Result};

// ITU-R BS.1770-5 Annex 2 §3, scaled exactly by 8192. Each row
// is a tap in newest-first order; columns are the four phases.
const TAPS: [[i16; 4]; 12] = [
    [14, -239, -155, -68],
    [90, 240, 271, 122],
    [-161, -424, -477, -218],
    [272, 730, 832, 390],
    [-487, -1364, -1641, -838],
    [1125, 3810, 6388, 7964],
    [7964, 6388, 3810, 1125],
    [-838, -1641, -1364, -487],
    [390, 832, 730, 272],
    [-218, -477, -424, -161],
    [122, 271, 240, 90],
    [-68, -155, -239, 14],
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TruePeakReport {
    pub frames: u64,
    pub sample: f64,
    pub filtered: f64,
    pub level: f64,
    pub dbtp: Option<f64>,
}

/// One instance per channel. Samples are linear, full-scale = 1.
#[derive(Clone, Debug, PartialEq)]
pub struct TruePeak4x {
    max_push: usize,
    frames: u64,
    history: [f64; 12],
    sample: f64,
    filtered: f64,
    finished: bool,
}
impl TruePeak4x {
    pub fn prepare(rate: SampleRate, max_push: usize) -> Result<Self> {
        if rate.get() != 48_000 {
            return Err(Error::InvalidValue("sample_rate"));
        }
        if max_push == 0 {
            return Err(Error::InvalidValue("budget"));
        }
        Ok(Self {
            max_push,
            frames: 0,
            history: [0.; 12],
            sample: 0.,
            filtered: 0.,
            finished: false,
        })
    }
    pub fn reset(&mut self) {
        self.frames = 0;
        self.history.fill(0.);
        self.sample = 0.;
        self.filtered = 0.;
        self.finished = false;
    }
    fn step(&mut self, x: f64) {
        self.history.copy_within(..11, 1);
        self.history[0] = x;
        let mut phase = [0.; 4];
        for (tap, s) in TAPS.iter().zip(self.history) {
            for (y, h) in phase.iter_mut().zip(tap) {
                *y += s * (f64::from(*h) / 8192.);
            }
        }
        for y in phase {
            self.filtered = self.filtered.max(y.abs());
        }
    }
    /// RT-safe. Invalid blocks, including non-finite samples or values
    /// outside ±16, are rejected before any history is advanced.
    pub fn push(&mut self, input: &[f64]) -> Result<()> {
        if self.finished {
            return Err(Error::InvalidValue("finished"));
        }
        if input.len() > self.max_push {
            return Err(Error::InvalidValue("budget"));
        }
        let end = self
            .frames
            .checked_add(input.len() as u64)
            .ok_or(Error::InvalidValue("overflow"))?;
        if input.iter().any(|x| !x.is_finite() || x.abs() > 16.) {
            return Err(Error::InvalidValue("sample"));
        }
        for &x in input {
            self.sample = self.sample.max(x.abs());
            self.step(x);
        }
        self.frames = end;
        Ok(())
    }
    /// Flush exactly 11 zeros once. Returns None for no original samples;
    /// measured digital silence has a zero level and no finite dB value.
    pub fn finish(&mut self) -> Option<TruePeakReport> {
        if !self.finished {
            for _ in 0..11 {
                self.step(0.);
            }
            self.finished = true;
        }
        if self.frames == 0 {
            return None;
        }
        let level = self.sample.max(self.filtered);
        Some(TruePeakReport {
            frames: self.frames,
            sample: self.sample,
            filtered: self.filtered,
            level,
            dbtp: (level > 0.).then(|| 20. * level.log10()),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    #[test]
    fn true_peak_flush_and_partition() {
        for (pcm, expected, db) in [
            (vec![1., 0.], 0.972_167_968_75_f64, Some(0.)),
            (vec![0., 1., 1., 0.], 1.244_873_046_875, Some(1.902_501_28)),
            (
                [0.75, 0.75, -0.75, -0.75].repeat(12_000),
                1.070_800_781_25,
                Some(0.594_173_59),
            ),
            (vec![0.; 48_000], 0., None),
        ] {
            for step in [1, 2, 3, 257, pcm.len()] {
                let mut m = TruePeak4x::prepare(SampleRate::new(48_000).unwrap(), step).unwrap();
                for block in pcm.chunks(step) {
                    m.push(block).unwrap();
                }
                let obs = m.finish().unwrap();
                assert_eq!(m.finish(), Some(obs));
                assert_eq!(obs.frames, pcm.len() as u64);
                assert_eq!(obs.filtered.to_bits(), expected.to_bits());
                assert_eq!(
                    obs.sample.to_bits(),
                    pcm.iter().map(|s| s.abs()).fold(0., f64::max).to_bits()
                );
                assert_eq!(obs.dbtp.is_some(), db.is_some());
                if let Some(v) = db {
                    assert!((obs.dbtp.unwrap() - v).abs() < 1e-7);
                }
            }
        }
    }

    #[test]
    fn rt_true_peak_push_no_alloc() {
        let mut m = TruePeak4x::prepare(SampleRate::new(48_000).unwrap(), 1).unwrap();
        assert_eq!(m.finish(), None);
        assert!(m.push(&[]).is_err());
        m.reset();
        let fresh = m.clone();
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 16.1] {
            assert!(assert_no_alloc(|| m.push(&[v])).is_err());
        }
        assert!(m.push(&[0., 1.]).is_err());
        assert_eq!(m, fresh);
        assert_no_alloc(|| m.push(&[])).unwrap();
        assert_no_alloc(|| m.push(&[1.])).unwrap();
        assert_eq!(m.finish().unwrap().level.to_bits(), 1.0f64.to_bits());
        m.reset();
        assert_eq!(m, fresh);
    }
}
