//! Synchronous, aligned boundary PCM. Non-RT, one fresh graph, one continuous epoch.
use super::{
    CancellationToken, ChannelLayout, FeedContext, InputFeeder, MediaTime, PortId, PreflightError,
    PreparedRender, RenderError, SampleRate, TailSpec,
};
use ruviform_audio_core::SampleFormat;
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapSpec {
    pub port: PortId,
    pub layout: ChannelLayout,
}

/// One uninterrupted playing interval, with engine frame equal to media position.
/// No transport commands (including seeks, loops or plan switches) are accepted.
#[derive(Debug)]
pub struct TapRenderSpec<'a> {
    pub sample_rate: SampleRate,
    pub range_start: u64,
    pub range_end: u64,
    pub tail: TailSpec,
    pub job_start: u64,
    pub job_end: u64,
    pub block_frames: u32,
    /// Budget for PCM delay rings and output blocks (metadata excluded).
    pub scratch_budget: usize,
    pub taps: &'a [TapSpec],
}

pub struct TapView<'a> {
    pub spec: TapSpec,
    data: &'a [f32],
    stride: usize,
    offset: usize,
    frames: usize,
}

impl TapView<'_> {
    /// The contiguous emitted interval within one channel plane.
    #[must_use]
    pub fn channel(&self, index: usize) -> Option<&[f32]> {
        if index >= self.spec.layout.channels() as usize {
            return None;
        }
        let start = index * self.stride + self.offset;
        self.data.get(start..start + self.frames)
    }
}

pub trait TapSink {
    /// Accept all requested taps in declaration order, or fail the whole job.
    fn write_group(
        &mut self,
        start: MediaTime,
        frames: u32,
        planes: &[TapView<'_>],
    ) -> Result<(), RenderError>;
}

fn reject(detail: &'static str) -> RenderError {
    RenderError::Preflight(PreflightError::Range { detail })
}

fn alignment(prepared: &PreparedRender, tap: TapSpec) -> Result<usize, RenderError> {
    let plan = prepared.plan();
    let slot = plan
        .output_slot(tap.port)
        .ok_or_else(|| reject("not a boundary output"))?;
    let format = prepared
        .formats
        .get(&tap.port)
        .ok_or_else(|| reject("tap has no audio format"))?;
    if format.layout != tap.layout
        || plan
            .slots
            .get(slot)
            .is_none_or(|s| u32::from(s.channels) != tap.layout.channels())
    {
        return Err(reject("tap layout mismatch"));
    }
    let mut inputs = plan
        .schedule
        .iter()
        .filter(|n| n.pslot.is_none())
        .flat_map(|n| &n.inputs)
        .filter(|i| i.port == tap.port);
    let binding = inputs.next().ok_or_else(|| reject("unbound tap"))?;
    if inputs.next().is_some() || binding.effective_slot() != Some(slot) {
        return Err(reject("ambiguous tap"));
    }
    let mut resolved = None;
    for edge in &binding.edges {
        let mut producers = plan
            .schedule
            .iter()
            .filter(|node| node.outputs.iter().any(|&(_, s)| s == edge.slot));
        let producer = producers.next().ok_or_else(|| reject("no tap producer"))?;
        if producers.next().is_some() {
            return Err(reject("ambiguous tap producer"));
        }
        if edge
            .delay_line
            .and_then(|i| plan.delays.get(i))
            .map_or(0, |d| d.delay)
            != edge.delay_frames
        {
            return Err(reject("unknown path compensation"));
        }
        let latency = producer
            .latency_accum
            .checked_add(edge.delay_frames)
            .ok_or_else(|| reject("latency overflow"))?;
        if resolved
            .replace(latency)
            .is_some_and(|prev| prev != latency)
        {
            return Err(reject("unaligned tap inputs"));
        }
    }
    let path = resolved.ok_or_else(|| reject("empty tap"))?;
    let delay = plan
        .total_latency
        .checked_sub(path)
        .ok_or_else(|| reject("invalid path latency"))?;
    Ok(delay as usize)
}

struct AlignedTap {
    spec: TapSpec,
    ring: Vec<f32>,
    output: Vec<f32>,
    delay: usize,
    cursor: usize,
}

impl AlignedTap {
    fn read(
        &mut self,
        prepared: &mut PreparedRender,
        frames: usize,
        stride: usize,
    ) -> Result<(), RenderError> {
        let copied = (|| {
            let view = prepared
                .rt
                .output_reader(self.spec.port)
                .ok_or_else(|| reject("tap retired"))?;
            for ch in 0..self.spec.layout.channels() as usize {
                let source = view
                    .data
                    .channel(ch)
                    .and_then(|p| p.get(..frames))
                    .ok_or_else(|| reject("missing tap plane"))?;
                let dst = &mut self.output[ch * stride..ch * stride + frames];
                if self.delay == 0 {
                    dst.copy_from_slice(source);
                } else {
                    let ring = &mut self.ring[ch * self.delay..(ch + 1) * self.delay];
                    for (i, &sample) in source.iter().enumerate() {
                        dst[i] =
                            std::mem::replace(&mut ring[(self.cursor + i) % self.delay], sample);
                    }
                }
            }
            Ok(())
        })();
        prepared.graph.collect();
        copied?;
        if self.delay > 0 {
            self.cursor = (self.cursor + frames) % self.delay;
        }
        Ok(())
    }
}

fn prepare(
    prepared: &PreparedRender,
    spec: &TapRenderSpec<'_>,
) -> Result<(Vec<AlignedTap>, u64), RenderError> {
    prepared.validate_offline_capabilities()?;
    let block = spec.block_frames as usize;
    if spec.taps.is_empty()
        || block == 0
        || block > prepared.plan.max_frames
        || matches!(spec.tail, TailSpec::Estimated(_))
    {
        return Err(reject("invalid taps, block or tail"));
    }
    if prepared.graph.status().snapshot().active_generation != 0
        || prepared.plan.total_latency == u32::MAX
    {
        return Err(reject("requires fresh plan and unsaturated latency"));
    }
    if prepared.formats.values().any(|format| {
        format.sample_rate != spec.sample_rate || format.sample_format != SampleFormat::F32
    }) {
        return Err(reject("tap job requires a single F32 clock"));
    }
    let end = spec
        .range_end
        .checked_add(spec.tail.frames())
        .and_then(|end| end.checked_add(prepared.total_latency()))
        .ok_or_else(|| reject("range overflow"))?;
    if spec.job_start > spec.range_start
        || spec.range_start >= spec.range_end
        || spec.job_end < end
        || i64::try_from(spec.job_end).is_err()
    {
        return Err(reject("job does not cover the requested range and flush"));
    }
    let mut ports = BTreeSet::new();
    let mut costs = Vec::new();
    let mut budget = spec.scratch_budget;
    for &tap in spec.taps {
        if !ports.insert(tap.port) {
            return Err(reject("duplicate tap"));
        }
        let delay = alignment(prepared, tap)?;
        let width = tap.layout.channels() as usize;
        let cost = block
            .checked_add(delay)
            .and_then(|v| v.checked_mul(width))
            .and_then(|v| v.checked_mul(size_of::<f32>()))
            .filter(|&v| isize::try_from(v).is_ok())
            .ok_or_else(|| reject("scratch overflow"))?;
        budget = budget
            .checked_sub(cost)
            .ok_or_else(|| reject("tap scratch budget exceeded"))?;
        costs.push((tap, width, delay));
    }
    let taps = costs
        .into_iter()
        .map(|(spec, width, delay)| AlignedTap {
            spec,
            ring: vec![0.; delay * width],
            output: vec![0.; block * width],
            cursor: 0,
            delay,
        })
        .collect();
    Ok((taps, end))
}

/// Process a fresh isolated plan once per block and emit complete aligned groups.
/// The job consumes its plan so a failed or completed pass cannot be resumed in
/// a different epoch. No seek, loop, plan install or transport automation in v1.
/// A feeder must supply all inputs, including silence for exhausted sources.
pub fn render_taps(
    mut prepared: PreparedRender,
    spec: &TapRenderSpec<'_>,
    feeder: &mut dyn InputFeeder,
    sink: &mut dyn TapSink,
    cancel: &CancellationToken,
) -> Result<u64, RenderError> {
    let (mut taps, end) = prepare(&prepared, spec)?;
    let latency = prepared.total_latency();
    let start = spec.range_start + latency;
    let mut emitted = 0;
    let mut cursor = spec.job_start;
    let check = || {
        if cancel.is_cancelled() {
            Err(RenderError::Cancelled { phase: "process" })
        } else {
            Ok(())
        }
    };
    while cursor < spec.job_end {
        check()?;
        let frames = (spec.job_end - cursor).min(u64::from(spec.block_frames));
        let ctx = FeedContext {
            engine_frame: cursor,
            position_ticks: i64::try_from(cursor).map_err(|_| reject("position overflow"))?,
            frames: usize::try_from(frames).map_err(|_| reject("frames overflow"))?,
        };
        prepared.feed_process(feeder, &ctx)?;
        let stride = spec.block_frames as usize;
        for tap in &mut taps {
            tap.read(&mut prepared, ctx.frames, stride)?;
        }
        let status = prepared.graph.status().snapshot();
        if status.active_generation != prepared.plan.generation
            || status.fault_flags != 0
            || status.retire_overflows != 0
            || status.plan_retire_overflows != 0
        {
            return Err(RenderError::Process {
                detail: "tap runtime fault or generation change".into(),
            });
        }
        let lo = cursor.max(start);
        let hi = (cursor + frames).min(end);
        if lo < hi {
            let count = u32::try_from(hi - lo).map_err(|_| reject("group size overflow"))?;
            let offset = usize::try_from(lo - cursor).map_err(|_| reject("offset overflow"))?;
            let views = taps
                .iter()
                .map(|tap| TapView {
                    spec: tap.spec,
                    data: &tap.output,
                    stride,
                    offset,
                    frames: count as usize,
                })
                .collect::<Vec<_>>();
            let ticks = i64::try_from(lo - latency).map_err(|_| reject("tap PTS overflow"))?;
            check()?;
            sink.write_group(
                MediaTime::new(ticks, spec.sample_rate.time_base()),
                count,
                &views,
            )?;
            emitted += hi - lo;
        }
        cursor += frames;
    }
    check()?;
    if emitted != end - start {
        return Err(RenderError::Process {
            detail: "incomplete tap group".into(),
        });
    }
    Ok(emitted)
}
