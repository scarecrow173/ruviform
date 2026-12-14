//! Mono, uniform partitioned overlap-add. Preparation, reset and destruction are non-RT.
use crate::Fft;

/// Limits cover logical payload (including FFT tables), not allocator overhead.
/// MACs exclude one forward/inverse FFT pair per completed partition.
#[derive(Clone, Copy, Debug)]
pub struct PartitionSpec {
    pub partition_frames: usize,
    pub max_frames: usize,
    pub max_payload_bytes: usize,
    pub max_complex_macs_per_call: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PartitionError {
    Invalid(&'static str),
    Sample { input: &'static str, index: usize },
    Budget,
    Draining,
}

fn validate(input: &'static str, x: &[f32]) -> Result<(), PartitionError> {
    if let Some(index) = x.iter().position(|v| !v.is_finite() || v.abs() > 16.) {
        return Err(PartitionError::Sample { input, index });
    }
    Ok(())
}

struct Spectra {
    re: Vec<f32>,
    im: Vec<f32>,
}
impl Spectra {
    fn zeros(n: usize) -> Self {
        Self {
            re: vec![0.; n],
            im: vec![0.; n],
        }
    }
    fn transform(&mut self, fft: &mut Fft, partition: usize, input: &[f32]) {
        let n = fft.len();
        let range = partition * n..(partition + 1) * n;
        let re = &mut self.re[range.clone()];
        let im = &mut self.im[range];
        re[..input.len()].copy_from_slice(input);
        re[input.len()..].fill(0.);
        im.fill(0.);
        fft.process(re, im, false)
            .expect("prepared spectrum has FFT length");
    }
}

/// Callback cost depends on partition boundaries; no allocations in process/drain.
pub struct PartitionedFir {
    fft: Fft,
    h: Spectra,
    x: Spectra,
    work: Spectra,
    stage: Vec<f32>,
    ready: Vec<f32>,
    overlap: Vec<f32>,
    max_frames: usize,
    tail: usize,
    cursor: usize,
    index: usize,
    seen: bool,
    remaining: Option<usize>,
}

impl PartitionedFir {
    /// Non-RT; validates all dimensions and budgets before allocation.
    pub fn prepare(taps: &[f32], spec: PartitionSpec) -> Result<Self, PartitionError> {
        let p = spec.partition_frames;
        if !p.is_power_of_two() || !(4..=16384).contains(&p) {
            return Err(PartitionError::Invalid("partition_frames"));
        }
        if spec.max_frames == 0 {
            return Err(PartitionError::Invalid("max_frames"));
        }
        if !(1..=1 << 24).contains(&taps.len()) {
            return Err(PartitionError::Invalid("taps"));
        }
        // p<=2^14, L<=2^24 bound N, 24N+12P and the drain length.
        let n = p * 2;
        let kn = taps
            .len()
            .div_ceil(p)
            .checked_mul(n)
            .ok_or(PartitionError::Budget)?;
        let payload = kn
            .checked_mul(16)
            .and_then(|s| s.checked_add(24 * n + 12 * p))
            .ok_or(PartitionError::Budget)?;
        let macs = kn
            .checked_mul(spec.max_frames.div_ceil(p))
            .ok_or(PartitionError::Budget)?;
        if payload > spec.max_payload_bytes || macs > spec.max_complex_macs_per_call {
            return Err(PartitionError::Budget);
        }
        validate("taps", taps)?;
        let mut fft = Fft::new(n).map_err(|_| PartitionError::Invalid("fft"))?;
        let mut h = Spectra::zeros(kn);
        for (j, part) in taps.chunks(p).enumerate() {
            h.transform(&mut fft, j, part);
        }
        Ok(Self {
            fft,
            h,
            x: Spectra::zeros(kn),
            work: Spectra::zeros(n),
            stage: vec![0.; p],
            ready: vec![0.; p],
            overlap: vec![0.; p],
            max_frames: spec.max_frames,
            tail: taps.len() - 1,
            cursor: 0,
            index: 0,
            seen: false,
            remaining: None,
        })
    }

    #[must_use]
    pub fn latency_frames(&self) -> usize {
        self.stage.len()
    }
    #[must_use]
    pub fn tail_frames(&self) -> usize {
        self.tail
    }

    /// Clear the delay line and reopen the stream. O(KN), off the audio thread.
    pub fn reset(&mut self) {
        self.cursor = 0;
        self.index = 0;
        self.seen = false;
        self.remaining = None;
        self.x.re.fill(0.);
        self.x.im.fill(0.);
        self.stage.fill(0.);
        self.ready.fill(0.);
        self.overlap.fill(0.);
    }

    fn complete_partition(&mut self) {
        let n = self.fft.len();
        let k = self.h.re.len() / n;
        self.x.transform(&mut self.fft, self.cursor, &self.stage);
        let Spectra { re, im } = &mut self.work;
        re.fill(0.);
        im.fill(0.);
        for j in 0..k {
            let offset = ((self.cursor + k - j) % k) * n;
            for i in 0..n {
                let (hr, hi) = (self.h.re[j * n + i], self.h.im[j * n + i]);
                let (xr, xi) = (self.x.re[offset + i], self.x.im[offset + i]);
                re[i] += hr * xr - hi * xi;
                im[i] += hr * xi + hi * xr;
            }
        }
        self.fft
            .process(re, im, true)
            .expect("prepared work has FFT length");
        let p = self.stage.len();
        for i in 0..p {
            self.ready[i] = self.overlap[i] + re[i];
            self.overlap[i] = re[p + i];
        }
        self.cursor = (self.cursor + 1) % k;
        self.index = 0;
    }

    fn step(&mut self, sample: f32) -> f32 {
        let y = self.ready[self.index];
        self.stage[self.index] = sample;
        self.index += 1;
        if self.index == self.stage.len() {
            self.complete_partition();
        }
        y
    }

    /// Overwrite a block, rejecting invalid samples before consuming anything.
    pub fn process(&mut self, x: &[f32], out: &mut [f32]) -> Result<(), PartitionError> {
        if self.remaining.is_some() {
            return Err(PartitionError::Draining);
        }
        if x.is_empty() || x.len() > self.max_frames || x.len() != out.len() {
            return Err(PartitionError::Invalid("length"));
        }
        validate("x", x)?;
        self.seen = true;
        for (slot, &s) in out.iter_mut().zip(x) {
            *slot = self.step(s);
        }
        Ok(())
    }

    /// End input and consume up to one output buffer of latency and tail.
    /// Leaves the unused suffix untouched. Returns zero after completion.
    pub fn drain(&mut self, out: &mut [f32]) -> Result<usize, PartitionError> {
        if out.is_empty() || out.len() > self.max_frames {
            return Err(PartitionError::Invalid("length"));
        }
        let left = self.remaining.unwrap_or_else(|| {
            if self.seen {
                self.latency_frames() + self.tail
            } else {
                0
            }
        });
        let written = out.len().min(left);
        for slot in &mut out[..written] {
            *slot = self.step(0.);
        }
        self.remaining = Some(left - written);
        Ok(written)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    const SMALL: PartitionSpec = PartitionSpec {
        partition_frames: 4,
        max_frames: 5,
        max_payload_bytes: 496,
        max_complex_macs_per_call: 32,
    };
    const IR: [f32; 7] = [1., 0., -0.5, 0., 0.25, 0., -0.125];

    fn render(filter: &mut PartitionedFir, blocks: &[&[f32]]) -> Vec<f32> {
        let mut data = Vec::new();
        for block in blocks {
            let mut out = vec![12.; block.len()];
            assert_no_alloc(|| filter.process(block, &mut out)).unwrap();
            data.extend(out);
        }
        let mut counts = vec![];
        loop {
            let mut out = [99.; 3];
            let n = assert_no_alloc(|| filter.drain(&mut out)).unwrap();
            counts.push(n);
            assert!(out[n..].iter().all(|v| v.to_bits() == 99f32.to_bits()));
            data.extend_from_slice(&out[..n]);
            if n == 0 {
                break;
            }
        }
        if filter.tail_frames() == 6 && filter.latency_frames() == 4 {
            assert_eq!(counts, [3, 3, 3, 1, 0]);
        }
        assert_eq!(filter.drain(&mut [0.]).unwrap(), 0);
        assert_eq!(
            filter.process(&[1.], &mut [0.]),
            Err(PartitionError::Draining)
        );
        data
    }

    #[test]
    fn latency_tail_and_failure_rollback() {
        let mut filter = PartitionedFir::prepare(&IR, SMALL).unwrap();
        assert_eq!(filter.drain(&mut [0.]).unwrap(), 0);
        filter.reset();
        let first = render(&mut filter, &[&[1.], &[2., 3., 4., 5.]]);
        let expected = [
            0., 0., 0., 0., 1., 2., 2.5, 3., 3.75, -1.5, -1.875, 0.75, 0.875, -0.5, -0.625,
        ];
        assert_eq!(first.len(), expected.len());
        assert!(
            first
                .iter()
                .zip(expected)
                .all(|(&v, e)| (v - e).abs() < 1e-5)
        );
        filter.reset();
        let mut second = [0.; 3];
        filter.process(&[1., 2., 3.], &mut second).unwrap();
        let mut sentinel = [8.; 2];
        for invalid in [f32::INFINITY, f32::NAN, -16.25] {
            assert_eq!(
                assert_no_alloc(|| filter.process(&[8., invalid], &mut sentinel)),
                Err(PartitionError::Sample {
                    input: "x",
                    index: 1
                })
            );
        }
        assert_eq!(sentinel.map(f32::to_bits), [8f32.to_bits(); 2]);
        assert!(filter.drain(&mut []).is_err());
        assert!(filter.process(&[1.; 6], &mut [0.; 6]).is_err());
        let rest = render(&mut filter, &[&[4.], &[5.]]);
        assert_eq!(second.len() + rest.len(), first.len());
        assert!(
            second
                .into_iter()
                .chain(rest)
                .zip(&first)
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        filter.reset();
        assert!(
            render(&mut filter, &[&[0.; 5]])
                .into_iter()
                .all(|v| v == 0.)
        );
    }

    #[test]
    fn validates_both_cost_bounds() {
        for spec in [
            PartitionSpec {
                max_payload_bytes: 495,
                ..SMALL
            },
            PartitionSpec {
                max_complex_macs_per_call: 31,
                ..SMALL
            },
            PartitionSpec {
                max_frames: usize::MAX,
                ..SMALL
            },
            PartitionSpec {
                partition_frames: 5,
                ..SMALL
            },
            PartitionSpec {
                max_frames: 0,
                ..SMALL
            },
        ] {
            assert!(PartitionedFir::prepare(&IR, spec).is_err());
        }
        for taps in [&[][..], &[17.], &[0., f32::NAN]] {
            assert!(PartitionedFir::prepare(taps, SMALL).is_err());
        }
        let mut unit = PartitionedFir::prepare(&[1.], SMALL).unwrap();
        let y = render(&mut unit, &[&[1., 0., 2., -1., 16.]]);
        assert_eq!(y.len(), 9);
        assert!(
            y.iter()
                .zip([0., 0., 0., 0., 1., 0., 2., -1., 16.])
                .all(|(&v, e)| (v - e).abs() < 1e-5)
        );
    }

    #[test]
    fn direct_f64_oracle_75_cases() {
        let mut worst = 0.0_f64;
        for p in [4, 16, 64] {
            for frames in [1, p - 1, p, p + 1, 4 * p + 3] {
                for len in [1, p - 1, p, p + 1, 3 * p + 3] {
                    let pcm = (0..frames)
                        .map(|i| (f32::from(u8::try_from(i * 17 % 31).unwrap()) - 15.) / 16.)
                        .collect::<Vec<_>>();
                    let taps = (0..len)
                        .map(|i| (f32::from(u8::try_from(i * 13 % 23).unwrap()) - 11.) / 64.)
                        .collect::<Vec<_>>();
                    let spec = PartitionSpec {
                        partition_frames: p,
                        max_frames: frames.max(3),
                        max_payload_bytes: usize::MAX,
                        max_complex_macs_per_call: usize::MAX,
                    };
                    let mut filter = PartitionedFir::prepare(&taps, spec).unwrap();
                    let result = render(&mut filter, &[&pcm]);
                    let mut direct = vec![0f64; p + frames + len - 1];
                    for (i, &sample) in pcm.iter().enumerate() {
                        for (j, &tap) in taps.iter().enumerate() {
                            direct[p + i + j] += f64::from(sample) * f64::from(tap);
                        }
                    }
                    assert_eq!(result.len(), direct.len());
                    for (actual, expected) in result.into_iter().zip(direct) {
                        worst = worst.max((f64::from(actual) - expected).abs());
                    }
                }
            }
        }
        eprintln!("max_abs_error={worst}");
        assert!(worst <= 1e-5);
    }
}
