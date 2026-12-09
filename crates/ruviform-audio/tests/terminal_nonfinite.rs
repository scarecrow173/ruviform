//! Issue #1237 — consumer-graph embedding evidence for the reusable
//! terminal non-finite boundary.

mod common;

use common::{MockFactory, chain, config, validate};
use ruviform_audio::typed::{
    CompileError, CompiledPlan, Compiler, GraphRuntime, ProcessError, RtRuntime,
};
use ruviform_audio::{TerminalNonFiniteBoundary, TerminalNonFiniteConfig};
use ruviform_audio_core::{
    AudioFormat, ChannelLayout, NonFiniteOutcome, NonFinitePolicy, NonFiniteSampleKind,
    SampleFormat,
};
use ruviform_graph::{Direction, GraphBuilder, NodeKind, PortFormat, PortRole};
use ruviform_rt::RtContext;

#[cfg(debug_assertions)]
mod alloc_probe {
    #[global_allocator]
    static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
}

fn terminal_config(policy: NonFinitePolicy, capacity: usize) -> TerminalNonFiniteConfig {
    TerminalNonFiniteConfig {
        policy,
        replacement: 0.0,
        notification_capacity: capacity,
    }
}

fn publish_processor(
    runtime: &mut GraphRuntime,
    c: &common::Chain,
    max_frames: usize,
    processor: ruviform_audio::TerminalNonFiniteProcessor,
) {
    let mut factory = MockFactory::default();
    factory.pending.insert(c.proc, Box::new(processor));
    let compiled = Compiler::new(config(max_frames))
        .compile(
            &validate(&c.spec),
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("terminal chain compiles");
    runtime.publish(compiled).expect("publish");
}

fn publish_terminal(
    runtime: &mut GraphRuntime,
    c: &common::Chain,
    max_frames: usize,
    policy: NonFinitePolicy,
    notification_capacity: usize,
) -> TerminalNonFiniteBoundary {
    let (boundary, processor) = TerminalNonFiniteBoundary::prepare_processor(
        terminal_config(policy, notification_capacity),
        2,
        max_frames,
    )
    .expect("terminal processor prepares");
    publish_processor(runtime, c, max_frames, processor);
    boundary
}

fn chain_with_formats(input_format: AudioFormat, output_format: AudioFormat) -> common::Chain {
    let input_format = PortFormat::Audio(input_format);
    let output_format = PortFormat::Audio(output_format);
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&common::node(
        NodeKind::Source,
        vec![common::port(
            Direction::Output,
            PortRole::Main,
            input_format,
        )],
    ));
    let (proc, pp) = b.add_node(&common::node(
        NodeKind::Processor,
        vec![
            common::port(Direction::Input, PortRole::Main, input_format),
            common::port(Direction::Output, PortRole::Main, output_format),
        ],
    ));
    let (sink, kp) = b.add_node(&common::node(
        NodeKind::Sink,
        vec![common::port(
            Direction::Input,
            PortRole::Main,
            output_format,
        )],
    ));
    b.connect(&common::conn(
        common::pref(src, sp[0]),
        common::pref(proc, pp[0]),
    ));
    b.connect(&common::conn(
        common::pref(proc, pp[1]),
        common::pref(sink, kp[0]),
    ));
    common::Chain {
        spec: b.build(),
        src,
        proc,
        sink,
        src_out: sp[0],
        proc_in: pp[0],
        proc_out: pp[1],
        sink_in: kp[0],
    }
}

fn chain_with_layouts(input_layout: ChannelLayout, output_layout: ChannelLayout) -> common::Chain {
    chain_with_formats(
        common::fmt(48_000, input_layout),
        common::fmt(48_000, output_layout),
    )
}

fn expect_compile_err(result: Result<CompiledPlan, CompileError>, message: &str) -> CompileError {
    match result {
        Ok(_) => panic!("{message}"),
        Err(err) => err,
    }
}

fn compile_terminal_processor(
    c: &common::Chain,
    compiler_max_frames: usize,
    processor_channels: usize,
    processor_max_frames: usize,
) -> (
    Result<CompiledPlan, CompileError>,
    TerminalNonFiniteBoundary,
) {
    let (boundary, processor) = TerminalNonFiniteBoundary::prepare_processor(
        terminal_config(NonFinitePolicy::Replace, 4),
        processor_channels,
        processor_max_frames,
    )
    .expect("terminal processor prepares");
    let (runtime, _rt) = GraphRuntime::new(&config(compiler_max_frames), 8, 8);
    let mut factory = MockFactory::default();
    factory.pending.insert(c.proc, Box::new(processor));
    let result = Compiler::new(config(compiler_max_frames)).compile(
        &validate(&c.spec),
        &mut factory,
        runtime.registry(),
        runtime.allocator(),
        1,
    );
    (result, boundary)
}

fn build_terminal_runtime(
    max_frames: usize,
    notification_capacity: usize,
) -> (
    GraphRuntime,
    RtRuntime,
    common::Chain,
    TerminalNonFiniteBoundary,
) {
    let c = chain();
    let (mut runtime, rt) = GraphRuntime::new(&config(max_frames), 8, 8);
    let boundary = publish_terminal(
        &mut runtime,
        &c,
        max_frames,
        NonFinitePolicy::Replace,
        notification_capacity,
    );
    (runtime, rt, c, boundary)
}

fn nonfinite_input() -> [Vec<f32>; 2] {
    // Stereo, two frames: +Inf at ch0/frame1 and NaN at ch1/frame1.
    [vec![0.5f32, f32::INFINITY], vec![0.25f32, f32::NAN]]
}

fn feed_input(rt: &mut RtRuntime, port: ruviform_graph::PortId, data: &[Vec<f32>; 2]) {
    let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
    common::feed(rt, port, &refs);
}

#[test]
fn terminal_nonfinite_processor_embeds_in_consumer_graph() {
    let (_runtime, mut rt, c, boundary) = build_terminal_runtime(8, 4);
    let ctx = RtContext::mint();

    let err = rt.process(9, &ctx).unwrap_err();
    assert!(matches!(
        err,
        ProcessError::FramesExceedMax { got: 9, max: 8 }
    ));
    assert_eq!(boundary.output_frames(), 0);

    let finite = [vec![0.25f32; 2], vec![0.5f32; 2]];
    feed_input(&mut rt, c.src_out, &finite);
    rt.process(2, &ctx).expect("finite block");
    assert_eq!(boundary.output_frames(), 2);
    assert_eq!(boundary.drain_events().len(), 0);

    let nonfinite = nonfinite_input();
    feed_input(&mut rt, c.src_out, &nonfinite);
    rt.process(2, &ctx).expect("non-finite block");
    let out = common::drain(&mut rt, c.sink_in);

    assert_eq!(out[0][0], 0.5);
    assert_eq!(out[1][0], 0.25);
    assert_eq!(out[0][1].to_bits(), 0.0f32.to_bits());
    assert_eq!(out[1][1].to_bits(), 0.0f32.to_bits());
    assert_eq!(boundary.output_frames(), 4);

    let events = boundary.drain_events();
    assert_eq!(events.len(), 1);
    let event = events[0];
    assert_eq!(event.first_frame, 2);
    assert_eq!(event.frames, 2);
    assert_eq!(event.channels, 2);
    assert_eq!(event.affected_samples, 2);
    assert_eq!(event.outcome, NonFiniteOutcome::Replaced);
    let first = event.first_sample.expect("first affected sample");
    assert_eq!((first.frame, first.channel), (1, 0));
    assert_eq!(first.kind, NonFiniteSampleKind::PositiveInfinity);

    let stats = boundary.stats();
    assert_eq!(stats.affected_blocks, 1);
    assert_eq!(stats.affected_samples, 2);
    assert_eq!(stats.dropped_notifications, 0);
    let geometry = boundary.geometry_stats();
    assert_eq!(geometry.valid_output_frames, 4);
    assert_eq!(geometry.fault_blocks, 0);
    assert_eq!(boundary.output_frames(), geometry.valid_output_frames);
}

#[test]
fn terminal_processor_positive_geometry_compiles() {
    let c = chain();
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 8);
    result.expect("matching terminal geometry compiles");
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_input_channel_mismatch_is_rejected_at_compile() {
    let c = chain_with_layouts(ChannelLayout::Mono, ChannelLayout::Stereo);
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 8);
    let err = expect_compile_err(
        result,
        "mono input must not satisfy stereo terminal geometry",
    );
    match err {
        CompileError::InputChannelMismatch {
            node,
            port,
            required,
            actual,
        } => {
            assert_eq!(node, c.proc);
            assert_eq!(port, c.proc_in);
            assert_eq!(required, 2);
            assert_eq!(actual, 1);
        }
        other => panic!("unexpected compile error: {other}"),
    }
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_output_channel_mismatch_is_rejected_at_compile() {
    let c = chain_with_layouts(ChannelLayout::Stereo, ChannelLayout::Mono);
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 8);
    let err = expect_compile_err(
        result,
        "mono output must not satisfy stereo terminal geometry",
    );
    match err {
        CompileError::OutputChannelMismatch {
            node,
            port,
            required,
            actual,
        } => {
            assert_eq!(node, c.proc);
            assert_eq!(port, c.proc_out);
            assert_eq!(required, 2);
            assert_eq!(actual, 1);
        }
        other => panic!("unexpected compile error: {other}"),
    }
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_sample_rate_mismatch_is_rejected_at_compile() {
    let c = chain_with_formats(
        common::fmt(48_000, ChannelLayout::Stereo),
        common::fmt(44_100, ChannelLayout::Stereo),
    );
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 8);
    let err = expect_compile_err(
        result,
        "pass-through terminal geometry must not bridge sample rates",
    );
    match err {
        CompileError::ProcessorGeometryMismatch { node, reason } => {
            assert_eq!(node, c.proc);
            assert!(reason.contains("matching input and output sample rates"));
        }
        other => panic!("unexpected compile error: {other}"),
    }
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_non_f32_format_is_rejected_at_compile() {
    let mut input = common::fmt(48_000, ChannelLayout::Stereo);
    input.sample_format = SampleFormat::F64;
    let output = input;
    let c = chain_with_formats(input, output);
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 8);
    let err = expect_compile_err(result, "f64 ports must not satisfy planar-f32 geometry");
    match err {
        CompileError::ProcessorGeometryMismatch { node, reason } => {
            assert_eq!(node, c.proc);
            assert!(reason.contains("requires f32 input and output formats"));
        }
        other => panic!("unexpected compile error: {other}"),
    }
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_frames_bound_mismatch_is_rejected_at_compile() {
    let c = chain();
    let (result, boundary) = compile_terminal_processor(&c, 8, 2, 4);
    let err = expect_compile_err(result, "compiler frames must not exceed terminal scratch");
    match err {
        CompileError::FramesBoundMismatch {
            node,
            processor_max,
            compiler_max,
        } => {
            assert_eq!(node, c.proc);
            assert_eq!(processor_max, 4);
            assert_eq!(compiler_max, 8);
        }
        other => panic!("unexpected compile error: {other}"),
    }
    assert_eq!(boundary.output_frames(), 0);
    assert_eq!(boundary.geometry_stats().fault_blocks, 0);
}

#[test]
fn terminal_processor_reuse_revalidates_stored_geometry() {
    let valid = chain();
    let (mut runtime, _rt) = GraphRuntime::new(&config(8), 8, 8);
    let (_boundary, processor) = TerminalNonFiniteBoundary::prepare_processor(
        terminal_config(NonFinitePolicy::Replace, 4),
        2,
        8,
    )
    .expect("terminal processor prepares");
    publish_processor(&mut runtime, &valid, 8, processor);

    let mismatched = chain_with_layouts(ChannelLayout::Mono, ChannelLayout::Stereo);
    let mut factory = MockFactory {
        reuse: true,
        ..Default::default()
    };
    let result = Compiler::new(config(8)).compile(
        &validate(&mismatched.spec),
        &mut factory,
        runtime.registry(),
        runtime.allocator(),
        runtime.generation() + 1,
    );
    let err = expect_compile_err(result, "reuse must revalidate stored terminal geometry");
    assert!(matches!(
        err,
        CompileError::InputChannelMismatch {
            required: 2,
            actual: 1,
            ..
        }
    ));
}

#[test]
fn terminal_processor_runtime_geometry_fault_is_observable_and_not_valid_output() {
    let c = chain();
    let (mut runtime, mut rt) = GraphRuntime::new(&config(8), 8, 8);
    let (boundary, processor) = TerminalNonFiniteBoundary::prepare_processor(
        terminal_config(NonFinitePolicy::Replace, 4),
        2,
        8,
    )
    .expect("terminal processor prepares");
    let mut factory = MockFactory::default();
    factory.pending.insert(c.proc, Box::new(processor));
    let mut compiled = Compiler::new(config(8))
        .compile(
            &validate(&c.spec),
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            1,
        )
        .expect("unmutated terminal chain compiles");
    let output_slot = compiled
        .plan
        .schedule
        .iter()
        .find(|node| node.node == c.proc)
        .expect("terminal processor is scheduled")
        .outputs[0]
        .1;
    compiled.plan.slots[output_slot].channels = 1;
    runtime.publish(compiled).expect("publish mutated plan");

    let finite = [vec![0.25f32; 2], vec![0.5f32; 2]];
    feed_input(&mut rt, c.src_out, &finite);
    rt.process(2, &RtContext::mint())
        .expect("fault fallback block");

    assert_eq!(boundary.output_frames(), 2);
    let geometry = boundary.geometry_stats();
    assert_eq!(geometry.valid_output_frames, 0);
    assert_eq!(geometry.fault_blocks, 1);
    assert_eq!(geometry.fault_frames, 2);
    assert_eq!(geometry.input_mismatch_blocks, 0);
    assert_eq!(geometry.output_mismatch_blocks, 1);
    assert_eq!(geometry.frames_bound_mismatch_blocks, 0);
}

#[test]
fn terminal_nonfinite_processor_reconfigures_through_non_rt_republish() {
    let (mut runtime, mut rt, c, replace_boundary) = build_terminal_runtime(8, 4);
    let ctx = RtContext::mint();
    let nonfinite = nonfinite_input();

    feed_input(&mut rt, c.src_out, &nonfinite);
    rt.process(2, &ctx).expect("replace-generation block");
    let replaced = common::drain(&mut rt, c.sink_in);
    assert_eq!(replaced[0][0], 0.5);
    assert_eq!(replaced[0][1].to_bits(), 0.0f32.to_bits());
    assert_eq!(
        replace_boundary.drain_events()[0].outcome,
        NonFiniteOutcome::Replaced
    );

    let (reject_boundary, reject_processor) = replace_boundary
        .prepare_processor_branch(terminal_config(NonFinitePolicy::Reject, 4), 2, 8)
        .expect("reject branch prepares");
    publish_processor(&mut runtime, &c, 8, reject_processor);
    feed_input(&mut rt, c.src_out, &nonfinite);
    rt.process(2, &ctx).expect("reject-generation block");
    let rejected = common::drain(&mut rt, c.sink_in);

    assert!(rejected.iter().all(|plane| {
        plane[..2]
            .iter()
            .all(|sample| sample.to_bits() == 0.0f32.to_bits())
    }));
    let events = reject_boundary.drain_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].first_frame, 2);
    assert_eq!(events[0].frames, 2);
    assert_eq!(events[0].outcome, NonFiniteOutcome::Rejected);

    assert_eq!(replace_boundary.output_frames(), 4);
    assert_eq!(reject_boundary.output_frames(), 4);
    let replace_stats = replace_boundary.stats();
    let reject_stats = reject_boundary.stats();
    assert_eq!(replace_stats, reject_stats);
    assert_eq!(reject_stats.affected_blocks, 2);
    assert_eq!(reject_stats.affected_samples, 4);
    let replace_geometry = replace_boundary.geometry_stats();
    let reject_geometry = reject_boundary.geometry_stats();
    assert_eq!(replace_geometry, reject_geometry);
    assert_eq!(reject_geometry.valid_output_frames, 4);
    assert_eq!(reject_geometry.fault_blocks, 0);
}

/// RT contract: graph input copy into prepare-time scratch, scan/apply,
/// output writeback, counters, and bounded event push allocate nothing after
/// warm-up.
#[test]
fn rt_terminal_nonfinite_processor_no_alloc() {
    let (_runtime, mut rt, c, boundary) = build_terminal_runtime(8, 4);
    let ctx = RtContext::mint();

    let warm = [vec![0.25f32; 2], vec![0.5f32; 2]];
    feed_input(&mut rt, c.src_out, &warm);
    rt.process(2, &ctx).expect("warm-up process");

    let nonfinite = nonfinite_input();
    feed_input(&mut rt, c.src_out, &nonfinite);
    assert_no_alloc::assert_no_alloc(|| {
        rt.process(2, &ctx).expect("audited process");
    });

    let out = common::drain(&mut rt, c.sink_in);
    assert!(
        out.iter()
            .all(|plane| plane[..2].iter().all(|s| s.is_finite()))
    );
    assert_eq!(boundary.stats().affected_blocks, 1);
}
