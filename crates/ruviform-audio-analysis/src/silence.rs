//! Strict amplitude-only silence (all channels simultaneously).
use ruviform_audio_core::PlanarBufferView;
use ruviform_media_core::{Error, Result};

/// Absolute, half-open frame interval.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct SilenceRun {
    pub start: u64,
    pub end: u64,
}

/// Continues a run across contiguous input blocks. Seeking discards the
/// pending interval unless the caller finishes it first.
#[derive(Clone, Debug, PartialEq)]
pub struct SilenceDetector {
    channels: usize,
    max_block: usize,
    min_frames: u64,
    threshold: f32,
    next: u64,
    start: Option<u64>,
    finished: bool,
}
impl SilenceDetector {
    pub fn prepare(
        channels: usize,
        max_block: usize,
        min_frames: u64,
        threshold: f32,
        origin: u64,
    ) -> Result<Self> {
        if channels == 0 {
            return Err(Error::InvalidValue("channels"));
        }
        if max_block == 0 {
            return Err(Error::InvalidValue("max_block"));
        }
        if min_frames == 0 {
            return Err(Error::InvalidValue("min_frames"));
        }
        if !threshold.is_finite() || threshold <= 0. {
            return Err(Error::InvalidValue("threshold"));
        }
        Ok(Self {
            channels,
            max_block,
            min_frames,
            threshold,
            next: origin,
            start: None,
            finished: false,
        })
    }
    pub fn reset(&mut self, origin: u64) {
        self.start = None;
        self.next = origin;
        self.finished = false;
    }
    fn scan(
        &self,
        pcm: &PlanarBufferView<'_, f32>,
        mut emit: impl FnMut(SilenceRun),
    ) -> Option<u64> {
        let mut start = self.start;
        for (j, t) in (0..pcm.frames()).zip(self.next..=u64::MAX) {
            let quiet = pcm.as_slice().iter().all(|c| c[j].abs() < self.threshold);
            match (quiet, start) {
                (true, None) => start = Some(t),
                (false, Some(a)) => {
                    if t - a >= self.min_frames {
                        emit(SilenceRun { start: a, end: t });
                    }
                    start = None;
                }
                _ => (),
            }
        }
        start
    }
    /// RT-safe; only writes complete runs. A rejected block changes
    /// neither the destination nor the detector, so it may be retried.
    pub fn process(
        &mut self,
        at: u64,
        pcm: &PlanarBufferView<'_, f32>,
        out: &mut [SilenceRun],
    ) -> Result<usize> {
        if self.finished {
            return Err(Error::InvalidValue("finished"));
        }
        if pcm.channels() != self.channels || pcm.frames() > self.max_block {
            return Err(Error::InvalidValue("shape"));
        }
        if at != self.next {
            return Err(Error::InvalidValue("discontinuity"));
        }
        let end = at
            .checked_add(pcm.frames() as u64)
            .ok_or(Error::InvalidValue("overflow"))?;
        if pcm
            .as_slice()
            .iter()
            .any(|c| c.iter().any(|v| !v.is_finite()))
        {
            return Err(Error::InvalidValue("nonfinite"));
        }
        let mut needed = 0;
        self.scan(pcm, |_| needed += 1);
        if needed > out.len() {
            return Err(Error::InvalidValue("output_capacity"));
        }
        let mut i = 0;
        self.start = self.scan(pcm, |run| {
            out[i] = run;
            i += 1;
        });
        self.next = end;
        Ok(i)
    }
    /// Close the pending run at EOF. Repeated successful calls emit nothing.
    pub fn finish(&mut self, out: &mut [SilenceRun]) -> Result<usize> {
        let pending = self
            .start
            .filter(|start| self.next - start >= self.min_frames);
        if let Some(start) = pending {
            *out.first_mut()
                .ok_or(Error::InvalidValue("output_capacity"))? = SilenceRun {
                start,
                end: self.next,
            };
        }
        self.start = None;
        self.finished = true;
        Ok(usize::from(pending.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    const MARK: SilenceRun = SilenceRun {
        start: 99,
        end: 101,
    };
    #[test]
    fn silence_boundary_and_eof() {
        let mut pcm = [0.; 385];
        pcm[..48].fill(1.);
        pcm[144] = 0.125;
        pcm[240] = -0.125;
        let planes = [&pcm[..]];
        let view = PlanarBufferView::new(&planes).unwrap();
        let mut d = SilenceDetector::prepare(1, 385, 96, 0.125, 0).unwrap();
        let mut out = [MARK; 3];
        assert_eq!(
            assert_no_alloc(|| d.process(0, &view, &mut out)).unwrap(),
            1
        );
        assert_eq!(assert_no_alloc(|| d.finish(&mut out[1..])).unwrap(), 1);
        assert_eq!(
            out,
            [
                SilenceRun {
                    start: 48,
                    end: 144
                },
                SilenceRun {
                    start: 241,
                    end: 385
                },
                MARK
            ]
        );
    }
    #[test]
    fn silence_partition_invariant() {
        for mask in 0_u16..256 {
            let pcm: [f32; 8] = std::array::from_fn(|i| if mask & (1 << i) == 0 { 0. } else { 1. });
            for min in [1, 2, 3, 8, 9] {
                let mut offset = 0;
                let mut expected = Vec::new();
                for run in pcm.split(|&v| v > 0.) {
                    let end = offset + run.len() as u64;
                    if end - offset >= min {
                        expected.push(SilenceRun { start: offset, end });
                    }
                    offset = end + 1;
                }
                for cuts in 0..128 {
                    let mut d = SilenceDetector::prepare(1, 8, min, 0.5, 0).unwrap();
                    let mut out = [MARK; 8];
                    let (mut start, mut count) = (0, 0);
                    for stop in 1..=8 {
                        if stop == 8 || cuts & (1 << (stop - 1)) != 0 {
                            let view = [&pcm[start..stop]];
                            count += d
                                .process(
                                    start as u64,
                                    &PlanarBufferView::new(&view).unwrap(),
                                    &mut out[count..],
                                )
                                .unwrap();
                            start = stop;
                        }
                    }
                    count += d.finish(&mut out[count..]).unwrap();
                    assert_eq!(expected, &out[..count]);
                }
            }
        }
    }
    #[test]
    fn silence_atomic_retry() {
        let mut d = SilenceDetector::prepare(2, 5, 1, 0.5, 100).unwrap();
        let p = [&[-0.; 5][..], &[0., 1., 0., 1., 0.]];
        let v = PlanarBufferView::new(&p).unwrap();
        let mut out = [MARK; 3];
        let old = d.clone();
        assert!(d.process(100, &v, &mut out[..1]).is_err());
        assert!(d.process(99, &v, &mut out).is_err());
        for bad in [f32::NAN, f32::INFINITY] {
            assert!(
                d.process(
                    100,
                    &PlanarBufferView::new(&[&[1.], &[bad]]).unwrap(),
                    &mut out
                )
                .is_err()
            );
        }
        assert_eq!(d, old);
        assert_eq!(out, [MARK; 3]);
        assert_eq!(d.process(100, &v, &mut out[..2]).unwrap(), 2);
        assert!(d.finish(&mut []).is_err());
        assert_eq!(d.finish(&mut out[2..]).unwrap(), 1);
        assert_eq!(d.finish(&mut []).unwrap(), 0);
        assert_eq!(
            out,
            [100, 102, 104].map(|start| SilenceRun {
                start,
                end: start + 1
            })
        );
        assert!(d.process(105, &v, &mut out).is_err());
        d.reset(u64::MAX);
        assert_eq!(
            d.process(
                u64::MAX,
                &PlanarBufferView::new(&[&[], &[]]).unwrap(),
                &mut []
            )
            .unwrap(),
            0
        );
        assert!(d.process(u64::MAX, &v, &mut out).is_err());
    }
}
