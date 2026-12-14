//! Independent mono f64 variable-step converter. No clock or device types.
//! Use a new plan on discontinuities. The finite ratio schedule and exact
//! initial phase are input-frame positions, not rounded sample-rate labels.
use crate::{Error, Result};
use std::f64::consts::PI;

const RADIUS: usize = 32;
const TAPS: usize = 2 * RADIUS;
const PHASES: usize = 1024;

/// The positive input/output step applies from the previous output end
/// (or zero) up to but excluding `output_end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatioSpan {
    pub output_end: u64,
    pub input_num: u64,
    pub input_den: u64,
}

#[derive(Clone, Copy)]
struct Segment {
    end: u64,
    step: u128,
}
#[derive(Clone, Copy)]
struct Cursor {
    segment: usize,
    output: u64,
    phase: u128,
}
impl Cursor {
    // End phase and all output indices were checked during preparation.
    fn advance(&mut self, s: Segment, n: u64) {
        self.output += n;
        self.phase += s.step * u128::from(n);
        if self.output == s.end {
            self.segment += 1;
        }
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

fn reduce(n: u64, d: u64) -> Result<(u64, u64)> {
    if d == 0 {
        return Err(Error::InvalidValue("denominator"));
    }
    let g = gcd(n, d);
    Ok((n / g, d / g))
}

// Fixed-size table, independent of ppm denominators. Interpolate adjacent
// phases rather than changing the integer phase accumulator.
#[expect(
    clippy::cast_precision_loss,
    reason = "phase and tap indices are bounded by 1024"
)]
fn coefficients(cutoff: f64) -> Result<Vec<f64>> {
    let mut table = Vec::new();
    table
        .try_reserve_exact((PHASES + 1) * TAPS)
        .map_err(|_| Error::InvalidValue("capacity"))?;
    for row in 0..=PHASES {
        let fraction = row as f64 / PHASES as f64;
        let mut sum = 0.;
        for j in 0..TAPS {
            let distance = j as f64 + 1. - RADIUS as f64 - fraction;
            let angle = PI * distance / RADIUS as f64;
            let window = 0.42 + 0.5 * angle.cos() + 0.08 * (2. * angle).cos();
            let sinc = if distance == 0. {
                cutoff
            } else {
                (PI * cutoff * distance).sin() / (PI * distance)
            };
            table.push(window * sinc);
            sum += window * sinc;
        }
        for v in &mut table[row * TAPS..] {
            *v /= sum;
        }
    }
    Ok(table)
}

/// Fixed 32-frame lookahead and 64-frame input history. Shift the
/// schedule only by the number actually emitted, never by the block size.
pub struct VariableResampler {
    segments: Vec<Segment>,
    table: Vec<f64>,
    history: [f64; TAPS],
    denominator: u128,
    initial: u128,
    terminal: u128,
    cursor: Cursor,
    max_input: usize,
    output_chunk: usize,
    total: u64,
    finished: bool,
}

impl VariableResampler {
    /// Prepare a bounded finite schedule with steps in [1/2, 2]. Exact
    /// denominators are combined once by checked LCM, not per sample.
    /// A schedule too wide to represent must be split or rejected; there
    /// is no approximate fallback. The table uses the worst-case cutoff.
    /// **RT contract:** non-RT only.
    #[expect(
        clippy::cast_precision_loss,
        reason = "f64 cutoff only; phase and scheduling remain integer"
    )]
    pub fn new(
        initial: (u64, u64),
        spans: &[RatioSpan],
        max_input: usize,
        output_chunk: usize,
    ) -> Result<Self> {
        if spans.is_empty() || spans.len() > 4096 {
            return Err(Error::InvalidValue("schedule"));
        }
        if max_input == 0 || max_input > 1 << 20 || output_chunk == 0 {
            return Err(Error::InvalidValue("block"));
        }
        let (start, base) = reduce(initial.0, initial.1)?;
        let mut denominator = base;
        let mut last = 0;
        let mut max_step = 1_f64;
        for span in spans {
            let (n, d) = reduce(span.input_num, span.input_den)?;
            if span.output_end <= last
                || 2 * u128::from(n) < u128::from(d)
                || u128::from(n) > 2 * u128::from(d)
            {
                return Err(Error::InvalidValue("step"));
            }
            last = span.output_end;
            max_step = max_step.max(n as f64 / d as f64);
            denominator = denominator
                .checked_mul(d / gcd(denominator, d))
                .ok_or(Error::InvalidValue("phase"))?;
        }
        let denominator = u128::from(denominator);
        let initial = u128::from(start) * (denominator / u128::from(base));
        let mut terminal = initial;
        let mut segments = Vec::new();
        segments
            .try_reserve_exact(spans.len())
            .map_err(|_| Error::InvalidValue("capacity"))?;
        last = 0;
        for span in spans {
            let (n, d) = reduce(span.input_num, span.input_den)?;
            let step = u128::from(n) * (denominator / u128::from(d));
            terminal = step
                .checked_mul(u128::from(span.output_end - last))
                .and_then(|delta| terminal.checked_add(delta))
                .ok_or(Error::InvalidValue("phase"))?;
            last = span.output_end;
            segments.push(Segment { end: last, step });
        }
        Ok(Self {
            segments,
            table: coefficients(0.94 / max_step)?,
            history: [0.; TAPS],
            denominator,
            initial,
            terminal,
            cursor: Cursor {
                segment: 0,
                output: 0,
                phase: initial,
            },
            max_input,
            output_chunk,
            total: 0,
            finished: false,
        })
    }
    /// Current exact position for the next output, as numerator/denominator.
    #[must_use]
    pub fn phase(&self) -> (u128, u128) {
        (self.cursor.phase, self.denominator)
    }
    #[must_use]
    pub fn output_len(&self) -> u64 {
        self.cursor.output
    }
    #[must_use]
    pub fn input_len(&self) -> u64 {
        self.total
    }
    /// Worst-case capacity for a single push or finish (not both).
    #[must_use]
    pub fn output_capacity(&self) -> usize {
        2 * self.max_input.max(RADIUS)
    }
    /// Coefficients, history and prepared schedule storage in bytes.
    #[must_use]
    pub fn memory_bytes(&self) -> usize {
        self.table.capacity() * size_of::<f64>()
            + size_of::<[f64; TAPS]>()
            + self.segments.capacity() * size_of::<Segment>()
    }

    fn required(&self, len: usize, finish: bool) -> Result<usize> {
        if self.finished {
            return Err(Error::InvalidValue("finished"));
        }
        if len > self.max_input {
            return Err(Error::InvalidValue("input"));
        }
        let end = self
            .total
            .checked_add(len as u64)
            .ok_or(Error::InvalidValue("phase"))?;
        if self.terminal < u128::from(end) * self.denominator {
            return Err(Error::InvalidValue("schedule"));
        }
        let limit = if finish {
            end
        } else {
            end.saturating_sub(RADIUS as u64)
        };
        let bound = u128::from(limit) * self.denominator;
        let mut c = self.cursor;
        while c.phase < bound {
            let s = self.segments[c.segment];
            let available = (bound - c.phase).div_ceil(s.step);
            let n = u64::try_from(available.min(u128::from(s.end - c.output)))
                .map_err(|_| Error::InvalidValue("phase"))?;
            c.advance(s, n);
        }
        usize::try_from(c.output - self.cursor.output).map_err(|_| Error::InvalidValue("capacity"))
    }
    /// Exact preflight; no frame consumed. **RT contract:** RT-suitable.
    pub fn push_needed(&self, len: usize) -> Result<usize> {
        self.required(len, false)
    }
    pub fn finish_needed(&self) -> Result<usize> {
        self.required(0, true)
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "only the sub-table interpolation fraction is converted to f64"
    )]
    fn sample(&self, input: &[f64]) -> f64 {
        let center = self.cursor.phase / self.denominator;
        let scaled = self.cursor.phase % self.denominator * PHASES as u128;
        let row = (scaled / self.denominator) as usize * TAPS;
        let frac = (scaled % self.denominator) as f64 / self.denominator as f64;
        let mut sum = 0.;
        for j in 0..TAPS {
            // Center and total are u64-sized positions. History is
            // right-aligned with implicit leading zeros at startup.
            let pos = center + j as u128 + (RADIUS + 1) as u128;
            let Some(delta) = pos
                .checked_sub(u128::from(self.total))
                .and_then(|k| usize::try_from(k).ok())
            else {
                continue;
            };
            let v = if delta < TAPS {
                self.history[delta]
            } else {
                input.get(delta - TAPS).copied().unwrap_or(0.)
            };
            let a = self.table[row + j];
            let b = self.table[row + j + TAPS];
            sum += v * (a + (b - a) * frac);
        }
        sum
    }
    fn write(&mut self, input: &[f64], out: &mut [f64], count: usize) -> Result<usize> {
        if count > out.len() {
            return Err(Error::InvalidValue("output"));
        }
        for chunk in out[..count].chunks_mut(self.output_chunk) {
            for dest in chunk {
                *dest = self.sample(input);
                self.cursor.advance(self.segments[self.cursor.segment], 1);
            }
        }
        Ok(count)
    }
    /// Emits only centers with a complete right window. All fallible
    /// checks precede the first write or state mutation.
    /// **RT contract:** RT-suitable, bounded by the prepared block.
    pub fn push(&mut self, input: &[f64], out: &mut [f64]) -> Result<usize> {
        let n = self.push_needed(input.len())?;
        // Conservative headroom for a finite 64-term FIR sum.
        if input
            .iter()
            .any(|x| !x.is_finite() || x.abs() > f64::MAX / 256.)
        {
            return Err(Error::InvalidValue("sample"));
        }
        self.write(input, out, n)?;
        let tail = input.len().min(TAPS);
        self.history.copy_within(tail.., 0);
        self.history[TAPS - tail..].copy_from_slice(&input[input.len() - tail..]);
        self.total += input.len() as u64;
        Ok(n)
    }
    /// Zero extends the right wing only. Never emits a center at or
    /// beyond the end of the input. **RT contract:** RT-suitable.
    pub fn finish(&mut self, out: &mut [f64]) -> Result<usize> {
        let n = self.finish_needed()?;
        self.write(&[], out, n)?;
        self.finished = true;
        Ok(n)
    }
    /// **RT contract:** RT-suitable, no deallocation.
    pub fn reset(&mut self) {
        self.history.fill(0.);
        self.cursor = Cursor {
            segment: 0,
            output: 0,
            phase: self.initial,
        };
        self.total = 0;
        self.finished = false;
    }
}
