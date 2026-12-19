//! Static, explicitly weighted channel routing. The graph's ordinary
//! one-to-one channel-map rules are deliberately unchanged.
use super::{
    FactoryError, GraphProcessor, NodeIo, OfflineRenderSupport, PrepareOutcome, ProcessorIoGeometry,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat};
use ruviform_graph::{Direction, NodeSpec, PortFormat};
use ruviform_rt::RtContext;

#[derive(Clone, Copy, Debug)]
pub struct Tap {
    pub src: u16,
    pub gain: f64,
}
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum MatrixRow {
    Silence,
    Sum(Vec<Tap>),
}
#[derive(Debug, Clone, Copy)]
pub struct MatrixBudget {
    pub max_frames: usize,
    pub max_inputs: usize,
    pub max_outputs: usize,
    pub max_taps: usize,
    pub max_macs_per_block: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MatrixError {
    Format,
    Budget,
    RowCount,
    EmptySum,
    Source,
    NonFinite,
    Duplicate,
}

#[derive(Debug)]
pub struct ChannelMatrixProcessor {
    input: AudioFormat,
    output: AudioFormat,
    max_frames: usize,
    offsets: Vec<usize>,
    taps: Vec<Tap>,
}
impl ChannelMatrixProcessor {
    /// Prepare on the non-RT side. There is no inferred routing, clipping
    /// or normalization; each output must have an explicit row.
    pub fn prepare(
        input: AudioFormat,
        output: AudioFormat,
        rows: &[MatrixRow],
        budget: MatrixBudget,
    ) -> Result<Self, MatrixError> {
        if input.sample_rate != output.sample_rate
            || input.sample_format != SampleFormat::F32
            || output.sample_format != SampleFormat::F32
        {
            return Err(MatrixError::Format);
        }
        let n = input.layout.channels() as usize;
        let m = output.layout.channels() as usize;
        if rows.len() != m {
            return Err(MatrixError::RowCount);
        }
        if budget.max_frames == 0
            || budget.max_inputs < n
            || budget.max_outputs < m
            || budget.max_taps == 0
            || budget.max_macs_per_block == 0
        {
            return Err(MatrixError::Budget);
        }
        let mut count = 0usize;
        for row in rows {
            if let MatrixRow::Sum(taps) = row {
                if taps.is_empty() {
                    return Err(MatrixError::EmptySum);
                }
                if taps.len() > n {
                    return Err(MatrixError::Source);
                }
                count = count.checked_add(taps.len()).ok_or(MatrixError::Budget)?;
            }
        }
        if count > budget.max_taps
            || count
                .checked_mul(budget.max_frames)
                .is_none_or(|v| v > budget.max_macs_per_block)
        {
            return Err(MatrixError::Budget);
        }
        let mut taps = Vec::with_capacity(count);
        let mut offsets = vec![0];
        for row in rows {
            if let MatrixRow::Sum(src) = row {
                let first = taps.len();
                taps.extend_from_slice(src);
                let ordered = &mut taps[first..];
                ordered.sort_unstable_by_key(|t| t.src);
                if ordered.iter().any(|t| usize::from(t.src) >= n) {
                    return Err(MatrixError::Source);
                }
                if ordered.iter().any(|t| !t.gain.is_finite()) {
                    return Err(MatrixError::NonFinite);
                }
                if ordered.windows(2).any(|p| p[0].src == p[1].src) {
                    return Err(MatrixError::Duplicate);
                }
                // Charge and validate the entire declaration first. Then
                // compact this row in-place so ±0 never loads its source.
                let mut dst = first;
                for index in first..taps.len() {
                    if taps[index].gain != 0. {
                        taps[dst] = taps[index];
                        dst += 1;
                    }
                }
                taps.truncate(dst);
            }
            offsets.push(taps.len());
        }
        Ok(Self {
            input,
            output,
            max_frames: budget.max_frames,
            offsets,
            taps,
        })
    }
    /// Call from the node factory on *each* compilation. Immutable
    /// coefficients are installed afresh, never implicitly reused by id.
    pub fn for_node(self, node: &NodeSpec) -> Result<PrepareOutcome, FactoryError> {
        if !self.matches_node(node) {
            return Err(FactoryError("matrix port format mismatch".into()));
        }
        Ok(PrepareOutcome::New(Box::new(self)))
    }

    fn matches_node(&self, node: &NodeSpec) -> bool {
        let matching = |dir, fmt| {
            node.ports()
                .iter()
                .any(|p| p.direction() == dir && p.format() == PortFormat::Audio(fmt))
        };
        node.ports().len() == 2
            && matching(Direction::Input, self.input)
            && matching(Direction::Output, self.output)
    }
}
impl GraphProcessor for ChannelMatrixProcessor {
    // Non-RT: inspect the immutable, validated and canonicalized rows. No
    // default channel law is inferred. Keep other rates, rows and budgets
    // Unknown until their sequential render contract has its own evidence.
    fn offline_support(&self) -> OfflineRenderSupport {
        if self.input.sample_rate.get() != 48_000 || !(1..=4).contains(&self.max_frames) {
            return OfflineRenderSupport::Unknown;
        }
        let [a, b] = self.taps.as_slice() else {
            return OfflineRenderSupport::Unknown;
        };
        let gain: f64 = match (
            self.input.layout,
            self.output.layout,
            self.offsets.as_slice(),
            [a.src, b.src],
        ) {
            (ChannelLayout::Stereo, ChannelLayout::Mono, [0, 2], [0, 1]) => 0.5,
            (ChannelLayout::Mono, ChannelLayout::Stereo, [0, 1, 2], [0, 0]) => 1.0,
            _ => return OfflineRenderSupport::Unknown,
        };
        if a.gain.to_bits() == gain.to_bits() && b.gain.to_bits() == gain.to_bits() {
            OfflineRenderSupport::Verified
        } else {
            OfflineRenderSupport::Unknown
        }
    }

    fn matches_offline_node(&self, node: &NodeSpec) -> bool {
        self.matches_node(node)
    }

    fn io_geometry(&self) -> ProcessorIoGeometry {
        ProcessorIoGeometry::PlanarF32SingleInputSingleOutput {
            input_channels: self.input.layout.channels() as usize,
            output_channels: self.output.layout.channels() as usize,
            max_frames: self.max_frames,
        }
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "single final rounding to the negotiated f32 destination"
    )]
    fn process(&mut self, io: &mut NodeIo<'_>, _: &RtContext) {
        let input = io.input(0);
        let Some(mut output) = io.output(0) else {
            return;
        };
        for (ch, range) in self.offsets.windows(2).enumerate() {
            let Some(plane) = output.channel_mut(ch) else {
                continue;
            };
            let taps = &self.taps[range[0]..range[1]];
            let Some(view) = &input else {
                plane.fill(0.);
                continue;
            };
            for (i, y) in plane.iter_mut().enumerate() {
                let mut acc = 0.;
                for tap in taps {
                    if let Some(samples) = view.channel(usize::from(tap.src)) {
                        acc += f64::from(samples[i]) * tap.gain;
                    }
                }
                *y = acc as f32;
            }
        }
    }
}
