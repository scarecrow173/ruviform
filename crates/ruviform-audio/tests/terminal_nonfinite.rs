//! Issue #1237 — consumer-graph embedding evidence for the reusable
//! terminal non-finite boundary.

mod common;

use common::{MockFactory, chain, config, validate};
use ruviform_audio::typed::{Compiler, GraphRuntime, ProcessError, RtRuntime};
use ruviform_audio::{TerminalNonFiniteBoundary, TerminalNonFiniteConfig};
use ruviform_audio_core::{NonFiniteOutcome, NonFinitePolicy, NonFiniteSampleKind};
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
