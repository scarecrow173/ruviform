//! `feedback_cost_poc` — Issue #316 feedback-loop cost-model
//! measurement scaffolding.
//!
//! `#[doc(hidden)]` measurement surface exercised by
//! `benches/feedback_cost_poc.rs` — the same containment shape as
//! `ruviform-rt`'s `observability_poc` and
//! `ruviform-audio-plugin-bridge`'s `control_delivery_poc`. It is
//! **not** part of the crate's public API contract and is **not**
//! covered by the production RT contract: the items here are
//! measurement scaffolding supplying the unit-cost coefficients the
//! Issue #316 `FeedbackResourceBudget` CPU model
//! (`max_loop_passes × |SCC member| × per-node process cost`,
//! design doc Slice-1 予算枠組み) and the bounded-scheduling ADR
//! need. `process_feedback` additionally measures the bounded
//! opt-in audio feedback path.
//!
//! - Every timed path is a production path: the chain / fan-in /
//!   PDC fixtures compile through [`Compiler`] and run on
//!   [`RtRuntime::process`]; the ring benches call the same
//!   [`crate::typed::DelayLine::process_add`] the merge path calls. No surrogate
//!   or re-implementation is timed.
//! - [`crate::typed::DelayLine::process_add`] measures the PDC ring's
//!   read+add+write traffic. A future feedback ring shares the same
//!   per-sample memory-access class (one ring read, one ring write,
//!   one destination accumulate per sample·channel) but its
//!   cursor/pass discipline is decided by the scheduling slice —
//!   the measurement bounds the bandwidth term only, never the
//!   pass/segment policy overhead.
//! - `FeedbackResourceBudget` stays caller-specified: the benches
//!   produce wall-clock medians for the design doc's Slice-5
//!   record, never asserted budget values.
//!
//! `unsafe` count: 0.

use std::collections::BTreeMap;

use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_graph::{
    Activation, Availability, ConnDef, DelayAmount, Direction, EdgeDelay, FeedbackCapabilities,
    FeedbackClass, GraphBuilder, GraphSpec, Multiplicity, NodeDef, NodeId, NodeKind, NodeSpec,
    PortDef, PortFormat, PortId, PortRef, PortRole, SignalDomain, ValidatedGraph,
};
use ruviform_rt::RtContext;

use crate::typed::{
    ClipKind, ClippingPolicy, Compiler, CompilerConfig, FactoryError, FeedbackContract,
    FeedbackResourceBudget, GainBound, GraphProcessor, GraphRuntime, InstalledInfo, NodeFactory,
    NodeIo, PrepareOutcome, ProcessError, RtRuntime, StabilityClaim, StabilityScope,
};

// ---------- graph fixtures (same conventions as tests/common) ----------

fn stereo() -> PortFormat {
    PortFormat::Audio(AudioFormat {
        sample_rate: SampleRate::new(48_000).expect("48 kHz is valid"),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    })
}

fn port(direction: Direction, role: PortRole, format: PortFormat) -> PortDef {
    PortDef {
        direction,
        role,
        format,
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    }
}

fn node(kind: NodeKind, ports: Vec<PortDef>) -> NodeDef {
    NodeDef { kind, ports }
}

fn conn(from: PortRef, to: PortRef) -> ConnDef {
    ConnDef {
        from,
        to,
        delay: EdgeDelay::Zero,
        channel_map: None,
    }
}

fn pref(node: NodeId, port: PortId) -> PortRef {
    PortRef { node, port }
}

fn processor_ports() -> Vec<PortDef> {
    vec![
        port(Direction::Input, PortRole::Main, stereo()),
        port(Direction::Output, PortRole::Main, stereo()),
    ]
}

fn source_node(b: &mut GraphBuilder) -> (NodeId, PortId) {
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    (src, sp[0])
}

fn sink_node(b: &mut GraphBuilder) -> (NodeId, PortId) {
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    (sink, kp[0])
}

/// Boundary ports a fixture exposes — the processor-less Source
/// output to feed and the processor-less Sink input to observe.
#[derive(Clone, Copy, Debug)]
pub struct BoundaryPorts {
    /// Graph-input port (caller-fed Source output).
    pub input: PortId,
    /// Graph-output port (drained Sink input).
    pub output: PortId,
}

/// `Source → processors… → Sink` chain spec: `processors` gain
/// nodes in series between one boundary input and one boundary
/// output. Every interior edge is a direct slot read — no merge
/// scratch — so the per-node slope isolates schedule+process cost.
#[must_use]
pub fn chain_spec(processors: usize) -> (GraphSpec, BoundaryPorts) {
    let mut b = GraphBuilder::new();
    let (src, src_out) = source_node(&mut b);
    let mut prev = (src, src_out);
    for _ in 0..processors {
        let (p, pp) = b.add_node(&node(NodeKind::Processor, processor_ports()));
        b.connect(&conn(pref(prev.0, prev.1), pref(p, pp[0])));
        prev = (p, pp[1]);
    }
    let (sink, sink_in) = sink_node(&mut b);
    b.connect(&conn(pref(prev.0, prev.1), pref(sink, sink_in)));
    (
        b.build(),
        BoundaryPorts {
            input: src_out,
            output: sink_in,
        },
    )
}

/// `Source → branches… → Sink` fan-in spec: `branches` parallel gain
/// processors whose outputs all land on the Sink's single input
/// port — one K-edge merge binding with scratch materialization.
#[must_use]
pub fn fanin_spec(branches: usize) -> (GraphSpec, BoundaryPorts) {
    let mut b = GraphBuilder::new();
    let (src, src_out) = source_node(&mut b);
    let mut branch_outs = Vec::with_capacity(branches);
    for _ in 0..branches {
        let (p, pp) = b.add_node(&node(NodeKind::Processor, processor_ports()));
        b.connect(&conn(pref(src, src_out), pref(p, pp[0])));
        branch_outs.push((p, pp[1]));
    }
    let (sink, sink_in) = sink_node(&mut b);
    for (node, out) in branch_outs {
        b.connect(&conn(pref(node, out), pref(sink, sink_in)));
    }
    (
        b.build(),
        BoundaryPorts {
            input: src_out,
            output: sink_in,
        },
    )
}

/// `Source → a,b → Sink` merge spec where branch `b` declares
/// `latency_frames` of own latency — the merge-point PDC pass puts a
/// `latency_frames`-deep [`crate::typed::DelayLine`] ring on branch
/// `a`'s edge and leaves `b`'s edge direct, giving an in-situ
/// ring-cost fixture.
pub struct MergePairFixture {
    /// The spec to validate.
    pub spec: GraphSpec,
    /// Boundary ports (single Source input, single Sink output).
    pub ports: BoundaryPorts,
    /// Zero-latency branch — its merge edge carries the PDC ring.
    pub fast_branch: NodeId,
    /// Latency-declaring branch — its merge edge stays direct.
    pub slow_branch: NodeId,
}

/// Builds the two-branch merge spec; `latency_frames` is stamped on
/// the factory via [`GainFactory::with_node_latency`], not in the
/// spec (latency is a processor property, not IR).
#[must_use]
pub fn merge_pair_spec() -> MergePairFixture {
    let mut b = GraphBuilder::new();
    let (src, src_out) = source_node(&mut b);
    let (a, ap) = b.add_node(&node(NodeKind::Processor, processor_ports()));
    let (bb, bp) = b.add_node(&node(NodeKind::Processor, processor_ports()));
    b.connect(&conn(pref(src, src_out), pref(a, ap[0])));
    b.connect(&conn(pref(src, src_out), pref(bb, bp[0])));
    let (sink, sink_in) = sink_node(&mut b);
    b.connect(&conn(pref(a, ap[1]), pref(sink, sink_in)));
    b.connect(&conn(pref(bb, bp[1]), pref(sink, sink_in)));
    MergePairFixture {
        spec: b.build(),
        ports: BoundaryPorts {
            input: src_out,
            output: sink_in,
        },
        fast_branch: a,
        slow_branch: bb,
    }
}

/// k-member Audio feedback cycle: `n0 → n1 → … → n{k-1} → n0` with
/// the closing edge `Explicit(quanta)` and every other edge `Zero` —
/// the minimal admissible SCC shape the assessor judges.
#[must_use]
pub fn feedback_cycle_spec(members: usize, quanta: u64) -> GraphSpec {
    let mut b = GraphBuilder::new();
    let nodes: Vec<(NodeId, Vec<PortId>)> = (0..members)
        .map(|_| b.add_node(&node(NodeKind::Processor, processor_ports())))
        .collect();
    for i in 0..members {
        let next = (i + 1) % members;
        let mut c = conn(
            pref(nodes[i].0, nodes[i].1[1]),
            pref(nodes[next].0, nodes[next].1[0]),
        );
        if next == 0 {
            c.delay = EdgeDelay::Explicit(DelayAmount::new(quanta).expect("fixture quanta >= 1"));
        }
        b.connect(&c);
    }
    b.build()
}

/// Fully declared, verified DSP-feedback contract — the fixture
/// that exercises the assessor's all-`Stable` path.
#[must_use]
pub fn verified_contract(gain: f32) -> FeedbackContract {
    FeedbackContract::Declared {
        class: FeedbackClass::DspFeedback,
        gain: GainBound::bounded(gain).expect("fixture gain is a valid bound"),
        clipping: ClippingPolicy::Defined {
            kind: ClipKind::Soft,
        },
        stability: StabilityClaim::Verified {
            scope: StabilityScope { id: 1 },
        },
    }
}

/// `(Audio, DspFeedback)`-permitting capabilities — the only pair
/// the Audio fixtures need.
#[must_use]
pub fn dsp_feedback_capabilities() -> FeedbackCapabilities {
    FeedbackCapabilities::new().permit(SignalDomain::Audio, FeedbackClass::DspFeedback)
}

/// Generous resource bounds — the assessment path under test is the
/// per-SCC work, not the budget gate.
#[must_use]
pub fn generous_budget() -> FeedbackResourceBudget {
    FeedbackResourceBudget::new(8, 16, 8, 1 << 20, 1 << 22)
}

// ---------- measured primitives ----------

/// Minimal per-channel gain — the measured DSP work unit. `latency`
/// feeds [`GraphProcessor::latency`] so merge fixtures can place PDC
/// delay lines on sibling edges.
pub struct GainProcessor {
    gain: f32,
    latency: u32,
}

impl GainProcessor {
    /// `out = in * gain` per channel; `latency` is the declared own
    /// latency in frames (0 for the common case).
    #[must_use]
    pub const fn new(gain: f32, latency: u32) -> Self {
        Self { gain, latency }
    }
}

impl GraphProcessor for GainProcessor {
    fn feedback_contract(&self) -> FeedbackContract {
        let Some(gain) = GainBound::bounded(self.gain.abs()) else {
            return FeedbackContract::UNSPECIFIED;
        };
        FeedbackContract::Declared {
            class: FeedbackClass::DspFeedback,
            gain,
            clipping: ClippingPolicy::None,
            stability: StabilityClaim::Verified {
                scope: StabilityScope { id: 1 },
            },
        }
    }
    fn latency(&self) -> u32 {
        self.latency
    }

    fn process(&mut self, io: &mut NodeIo<'_>, _ctx: &RtContext) {
        let gain = self.gain;
        let (Some(input), Some(mut output)) = (io.input(0), io.output(0)) else {
            return;
        };
        for ch in 0..input.channels().min(output.channels()) {
            let (Some(src), Some(dst)) = (input.channel(ch), output.channel_mut(ch)) else {
                continue;
            };
            for (d, s) in dst.iter_mut().zip(src.iter()) {
                *d = *s * gain;
            }
        }
    }
}

/// [`NodeFactory`] issuing [`GainProcessor`]s — every Processor node
/// gets `gain`/`latency`, with per-node latency overrides for the
/// PDC fixture; Source/Sink stay boundary.
pub struct GainFactory {
    gain: f32,
    latency: u32,
    overrides: BTreeMap<NodeId, u32>,
}

impl GainFactory {
    /// Uniform gain, zero declared latency.
    #[must_use]
    pub fn new(gain: f32) -> Self {
        Self {
            gain,
            latency: 0,
            overrides: BTreeMap::new(),
        }
    }

    /// Default own latency for every processor node.
    #[must_use]
    pub const fn with_latency(mut self, latency: u32) -> Self {
        self.latency = latency;
        self
    }

    /// Per-node own-latency override (PDC fixture).
    #[must_use]
    pub fn with_node_latency(mut self, node: NodeId, latency: u32) -> Self {
        self.overrides.insert(node, latency);
        self
    }
}

impl NodeFactory for GainFactory {
    fn prepare(
        &mut self,
        node: &NodeSpec,
        _existing: Option<&InstalledInfo>,
    ) -> Result<PrepareOutcome, FactoryError> {
        if node.kind() != NodeKind::Processor {
            return Ok(PrepareOutcome::Boundary);
        }
        let latency = self
            .overrides
            .get(&node.id())
            .copied()
            .unwrap_or(self.latency);
        Ok(PrepareOutcome::New(Box::new(GainProcessor::new(
            self.gain, latency,
        ))))
    }
}

/// Compiles `graph` and publishes it on a fresh
/// [`GraphRuntime`]/[`RtRuntime`] pair. `config` must cover the
/// fixture's `max_frames`, slot, channel, delay-line, and processor
/// bounds — the bench picks them per scenario.
///
/// **RT contract:** non-RT only — allocates the whole arena.
#[must_use]
pub fn activate(
    graph: &ValidatedGraph,
    factory: &mut dyn NodeFactory,
    config: &CompilerConfig,
) -> (GraphRuntime, RtRuntime) {
    let (mut runtime, rt) = GraphRuntime::new(config, 64, 8);
    let compiled = Compiler::new(config.clone())
        .compile(
            graph,
            factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("poc fixture must compile");
    runtime.publish(compiled).expect("poc fixture must publish");
    (runtime, rt)
}

/// Caller-side feed: writes `planes[ch][..frames]` into the boundary
/// input slot (stamps it for the next callback). `planes` must cover
/// the slot's logical channel count.
///
/// **RT contract:** RT-suitable — bounded `RefCell` borrows, no
/// allocation (same shape as `RtRuntime::input_writer` callers).
pub fn feed(rt: &mut RtRuntime, port: PortId, planes: &[Vec<f32>], frames: usize) {
    let mut slot = rt.input_writer(port, frames).expect("bound input port");
    for (ch, plane) in planes.iter().enumerate() {
        let dst = slot.data.channel_mut(ch).expect("channel within slot spec");
        dst[..frames].copy_from_slice(&plane[..frames]);
    }
}

/// Deterministic per-callback input value — a bounded non-zero ramp
/// so the measured multiply does real work and delayed rings see
/// varied content.
#[must_use]
#[expect(clippy::cast_precision_loss)]
pub fn pattern_value(frame: usize, channel: usize, input: usize) -> f32 {
    ((frame * 31 + channel * 17 + input * 7) % 251) as f32 * 0.004 - 0.5
}

/// One measured callback: refills `scratch[input][channel][..frames]`
/// in place with [`pattern_value`], feeds every boundary input, then
/// runs `process`. `scratch` is caller-owned and reused across
/// callbacks — the fill is caller-side feed work, included in the
/// timed region because every real callback pays it.
///
/// **RT contract:** RT-suitable — bounded in-place writes, the same
/// `RefCell` borrows as [`RtRuntime::input_writer`], no allocation.
pub fn drive_callback(
    rt: &mut RtRuntime,
    inputs: &[PortId],
    scratch: &mut [Vec<Vec<f32>>],
    frames: usize,
    ctx: &RtContext,
) -> Result<(), ProcessError> {
    for (i, port) in inputs.iter().enumerate() {
        for (ch, plane) in scratch[i].iter_mut().enumerate() {
            debug_assert!(plane.len() >= frames, "scratch plane too small");
            for (f, v) in plane[..frames].iter_mut().enumerate() {
                *v = pattern_value(f, ch, i);
            }
        }
        feed(rt, *port, &scratch[i], frames);
    }
    rt.process(frames, ctx)
}

/// Allocates the `inputs × channels × max_frames` feed scratch
/// [`drive_callback`] consumes.
#[must_use]
pub fn feed_scratch(inputs: usize, channels: usize, max_frames: usize) -> Vec<Vec<Vec<f32>>> {
    (0..inputs)
        .map(|_| (0..channels).map(|_| vec![0.0f32; max_frames]).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use ruviform_graph::{FeedbackValidator, Validator};

    use super::*;
    use crate::typed::{DelayLine, LoopAssessor};

    const MAX_FRAMES: usize = 512;

    fn bench_config(max_delay_frames: u32) -> CompilerConfig {
        CompilerConfig {
            max_frames: MAX_FRAMES,
            alignment: crate::typed::DEFAULT_ALIGNMENT,
            max_slots: 64,
            max_channels: 2,
            max_delay_lines: 4,
            max_delay_frames,
            max_processors: 16,
        }
    }

    fn ctx() -> RtContext {
        RtContext::mint()
    }

    fn unit_planes(frames: usize) -> Vec<Vec<f32>> {
        vec![vec![1.0f32; frames], vec![1.0f32; frames]]
    }

    fn assert_output(rt: &RtRuntime, port: PortId, frames: usize, expected: f32) {
        let view = rt.output_reader(port).expect("output bound");
        for ch in 0..usize::from(view.channels) {
            let plane = view.data.channel(ch).expect("channel");
            for &v in &plane[..frames] {
                assert!(
                    (v - expected).abs() < f32::EPSILON,
                    "ch{ch} v{v} expected {expected}"
                );
            }
        }
    }

    #[test]
    fn chain_fixture_produces_gain_pow_n() {
        let (spec, ports) = chain_spec(3);
        let graph = Validator::validate(&spec).expect("chain validates");
        let mut factory = GainFactory::new(0.5);
        let (_runtime, mut rt) = activate(&graph, &mut factory, &bench_config(4096));
        let frames = 64;
        feed(&mut rt, ports.input, &unit_planes(frames), frames);
        rt.process(frames, &ctx()).expect("process");
        // 3 series gains of 0.5 → 0.125.
        assert_output(&rt, ports.output, frames, 0.125);
    }

    #[test]
    fn fanin_fixture_merges_branch_sum() {
        let (spec, ports) = fanin_spec(3);
        let graph = Validator::validate(&spec).expect("fanin validates");
        let mut factory = GainFactory::new(0.5);
        let (_runtime, mut rt) = activate(&graph, &mut factory, &bench_config(4096));
        let frames = 64;
        feed(&mut rt, ports.input, &unit_planes(frames), frames);
        rt.process(frames, &ctx()).expect("process");
        // 3 branches × gain 0.5 summed at the merge → 1.5.
        assert_output(&rt, ports.output, frames, 1.5);
    }

    #[test]
    fn merge_pair_fixture_compiles_one_pdc_ring() {
        let fixture = merge_pair_spec();
        let graph = Validator::validate(&fixture.spec).expect("merge pair validates");
        let mut factory = GainFactory::new(0.5).with_node_latency(fixture.slow_branch, 64);
        let (runtime, mut rt) = activate(&graph, &mut factory, &bench_config(4096));
        // Exactly one PDC ring of 64 frames on the fast branch's edge.
        let delays = &runtime.published_plan().delays;
        assert_eq!(delays.len(), 1, "one compensated edge");
        assert_eq!(delays[0].delay, 64);
        let frames = 64;
        // Warm the 64-frame ring — each callback needs its own feed
        // (the input stamp is per-callback).
        for _ in 0..3 {
            feed(&mut rt, fixture.ports.input, &unit_planes(frames), frames);
            rt.process(frames, &ctx()).expect("process");
        }
        // 2 branches × gain 0.5 summed at the merge → 1.0.
        assert_output(&rt, fixture.ports.output, frames, 1.0);
    }

    #[test]
    fn feedback_cycle_validates_and_assesses_stable() {
        let caps = dsp_feedback_capabilities();
        // Closing-edge quanta at the scheduling quantum — below it the
        // assessor's block-quantized gate reports `Unsupported`.
        let spec = feedback_cycle_spec(4, MAX_FRAMES as u64);
        let graph = FeedbackValidator::new(caps.clone())
            .validate(&spec)
            .expect("admissible cycle validates");
        assert_eq!(graph.feedback_sccs().len(), 1);
        let assessor = LoopAssessor::new(caps, generous_budget(), MAX_FRAMES as u64);
        let outcome = assessor.assess(&graph, |_| verified_contract(0.5));
        let crate::typed::LoopAssessmentOutcome::Assessed { assessments } = outcome else {
            panic!("expected per-SCC assessments");
        };
        assert!(
            matches!(assessments[0], crate::typed::LoopAssessment::Stable { .. }),
            "all-verified contracts assess Stable: {assessments:?}"
        );
    }

    #[test]
    fn drive_callback_feeds_and_processes() {
        let (spec, ports) = chain_spec(1);
        let graph = Validator::validate(&spec).expect("chain validates");
        let mut factory = GainFactory::new(0.5);
        let (_runtime, mut rt) = activate(&graph, &mut factory, &bench_config(4096));
        let mut scratch = feed_scratch(1, 2, MAX_FRAMES);
        for _ in 0..4 {
            drive_callback(&mut rt, &[ports.input], &mut scratch, 64, &ctx()).expect("callback");
        }
        // Pattern mean is nonzero — spot-check the output is finite
        // and non-zero rather than an uninitialized-read zero fill.
        let view = rt.output_reader(ports.output).expect("output bound");
        let plane = view.data.channel(0).expect("channel");
        assert!(plane[..64].iter().any(|&v| v != 0.0));
    }

    #[test]
    fn delay_line_process_add_honors_declared_delay() {
        let mut line = DelayLine::new(1, 16, crate::typed::DEFAULT_ALIGNMENT);
        line.configure(1, 4);
        let frames = 8;
        let src = [1.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut dst = [0.0f32; 8];
        // Impulse written at sample 0 is read 4 samples later — the
        // same read+add+write traffic the bench times.
        line.process_add(0, &src, &mut dst, frames);
        assert_eq!(dst[4], 1.0);
        assert!(dst.iter().enumerate().all(|(i, &v)| i == 4 || v == 0.0));
    }
}
