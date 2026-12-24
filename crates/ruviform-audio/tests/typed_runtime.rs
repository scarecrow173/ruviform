//! G2-03/G2-06 — runtime evidence: measured PDC behavior, variable
//! callback sizes (64/128/256 + non-power-of-two), bounds, tail and
//! zero-frame behavior, uninitialized-read rejection, and the
//! RT no-allocation audit.

mod common;

use std::sync::{Arc, Mutex};

use common::{MockDsp, MockFactory, chain, config, merge, validate};
use ruviform_audio::typed::{
    ActivationError, CompiledPlan, Compiler, GraphRuntime, PrecommitPublishError, ProcessError,
    RtRuntime, RuntimeFault,
};
use ruviform_rt::RtContext;

#[cfg(debug_assertions)]
mod alloc_probe {
    #[global_allocator]
    static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
}

fn build_chain_runtime(
    max_frames: usize,
) -> (
    GraphRuntime,
    ruviform_audio::typed::RtRuntime,
    common::Chain,
    Arc<Mutex<Vec<String>>>,
) {
    let c = chain();
    let g = validate(&c.spec);
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut factory = MockFactory::default();
    factory
        .pending
        .insert(c.proc, Box::new(MockDsp::new(0, 1.0, Arc::clone(&log))));
    let (mut runtime, rt) = GraphRuntime::new(&config(max_frames), 8, 8);
    let compiled = Compiler::new(config(max_frames))
        .compile(
            &g,
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("chain compiles");
    runtime.publish(compiled).expect("publish");
    (runtime, rt, c, log)
}

#[test]
#[expect(clippy::cast_precision_loss)]
fn g2_06_end_to_end_chain_at_64_128_256() {
    for frames in [64usize, 128, 256] {
        let (_runtime, mut rt, c, _log) = build_chain_runtime(256);
        let ctx = RtContext::mint();
        let data: Vec<Vec<f32>> = (0..2)
            .map(|ch| (0..frames).map(|f| (f + ch) as f32 * 0.5).collect())
            .collect();
        let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        common::feed(&mut rt, c.src_out, &refs);
        rt.process(frames, &ctx).expect("process");
        let out = common::drain(&mut rt, c.sink_in);
        assert_eq!(out.len(), 2);
        // gain = 1.0, state = 1.0 (first callback) → out = in + 1.
        for (ch, plane) in out.iter().enumerate() {
            for (f, &v) in plane.iter().enumerate().take(frames) {
                assert!(
                    (v - ((f + ch) as f32 * 0.5 + 1.0)).abs() < f32::EPSILON,
                    "ch{ch} f{f}"
                );
            }
        }
    }
}

#[test]
fn g2_06_variable_and_odd_frame_counts() {
    let (_runtime, mut rt, c, _log) = build_chain_runtime(256);
    let ctx = RtContext::mint();
    for frames in [1usize, 13, 96, 200, 255] {
        let data = [vec![0.25f32; frames], vec![0.5f32; frames]];
        let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
        common::feed(&mut rt, c.src_out, &refs);
        rt.process(frames, &ctx).expect("process");
        let out = common::drain(&mut rt, c.sink_in);
        for plane in &out {
            assert_eq!(plane.len(), 256, "slot capacity, not frames");
            for v in &plane[..frames] {
                assert!(*v > 0.0, "valid prefix written");
            }
        }
    }
}

#[test]
fn g2_06_frames_above_max_rejected_and_zero_is_noop() {
    let (_runtime, mut rt, c, _log) = build_chain_runtime(256);
    let ctx = RtContext::mint();
    let err = rt.process(257, &ctx).unwrap_err();
    assert!(matches!(
        err,
        ProcessError::FramesExceedMax { got: 257, max: 256 }
    ));
    // Zero frames: defined no-op — no stamps advance, no fault.
    rt.process(0, &ctx).expect("zero frames");
    let data = [vec![1.0f32; 64], vec![1.0f32; 64]];
    let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
    common::feed(&mut rt, c.src_out, &refs);
    rt.process(64, &ctx).expect("64 frames");
    let out = common::drain(&mut rt, c.sink_in);
    assert!((out[0][0] - 2.0).abs() < f32::EPSILON); // in*1 + state(1)
}

#[test]
fn g2_06_channels_gated_feed_before_first_process_lands() {
    // `input_writer` hands out a slot whose logical `channels` is
    // configured from the pending plan — feeds that iterate
    // `slot.channels` (the pattern the API documents) must reach the
    // graph even on the very first callback, before
    // `activate_generation` has run inside `process`.
    let (_runtime, mut rt, c, _log) = build_chain_runtime(256);
    let ctx = RtContext::mint();
    {
        let mut slot = rt.input_writer(c.src_out, 64).expect("bound");
        assert_eq!(slot.channels, 2, "planned channels before activation");
        for ch in 0..usize::from(slot.channels) {
            slot.data.channel_mut(ch).unwrap()[..64].fill(0.5);
        }
    }
    rt.process(64, &ctx).expect("process");
    let out = common::drain(&mut rt, c.sink_in);
    for plane in &out {
        for v in &plane[..64] {
            assert!(*v > 0.0, "first-callback feed reached the graph");
        }
    }
}

#[test]
fn g2_06_unwritten_input_triggers_uninitialized_read_fault() {
    let (runtime, mut rt, c, _log) = build_chain_runtime(256);
    let ctx = RtContext::mint();
    // First callback WITHOUT feeding the boundary input: the source
    // slot was never stamped for seq 1 → uninitialized read rejected.
    rt.process(64, &ctx).expect("process");
    // A second callback still unfed — stamps are stale.
    rt.process(64, &ctx).expect("process");
    let snap = runtime.status().snapshot();
    assert!(
        snap.uninit_reads >= 1,
        "unfed producer must be rejected, got {snap:?}"
    );
    assert!(snap.fault_flags & RuntimeFault::UninitializedRead as u64 != 0);
    let out = common::drain(&mut rt, c.sink_in);
    let _ = out;
}

#[test]
fn g2_03_pdc_compensates_latency_difference_at_merge() {
    // Path A: latency 3. Path B: latency 0. The merge must delay B
    // by D = max - B = 3 so both arrive aligned.
    let m = merge();
    let g = validate(&m.spec);
    let mut factory = MockFactory::default();
    factory.pending.insert(
        m.a,
        Box::new(MockDsp::new(3, 1.0, Arc::new(Mutex::new(vec![])))),
    );
    factory.pending.insert(
        m.b,
        Box::new(MockDsp::new(0, 1.0, Arc::new(Mutex::new(vec![])))),
    );
    let (mut runtime, mut rt) = GraphRuntime::new(&config(256), 8, 8);
    let compiled = Compiler::new(config(256))
        .compile(&g, &mut factory, runtime.registry(), runtime.allocator(), 1)
        .expect("merge compiles");
    // The slow path's edge gets delay 0; the fast path gets 3.
    let sink = compiled
        .plan
        .schedule
        .iter()
        .find(|n| n.node == m.sink)
        .expect("sink scheduled");
    let delays: Vec<u32> = sink.inputs[0]
        .edges
        .iter()
        .map(|e| e.delay_frames)
        .collect();
    assert!(
        delays.contains(&3) && delays.contains(&0),
        "compensation delays {delays:?}"
    );
    assert_eq!(compiled.plan.total_latency, 3);
    assert_eq!(compiled.plan.delays.len(), 1);
    assert_eq!(compiled.plan.delays[0].delay, 3);
    runtime.publish(compiled).expect("publish");

    // Measured behavior: the fast path's edge delays its samples by
    // exactly 3 — merged output shows A-only for frames 0..3, then
    // the aligned A+delayed-B sum.
    let ctx = RtContext::mint();
    let a_in = [vec![1.0f32; 64], vec![0.0; 64]];
    let b_in = [vec![10.0f32; 64], vec![0.0; 64]];
    common::feed(
        &mut rt,
        m.src_a_out,
        &[a_in[0].as_slice(), a_in[1].as_slice()],
    );
    common::feed(
        &mut rt,
        m.src_b_out,
        &[b_in[0].as_slice(), b_in[1].as_slice()],
    );
    rt.process(64, &ctx).expect("process");
    let out = common::drain(&mut rt, m.sink_in);
    // a: state=1 → a_out = 1*1 + 1 = 2. b: state=1 → b_out = 10*1 + 1 = 11.
    assert!((out[0][0] - 2.0).abs() < 0.001, "frame0: {}", out[0][0]);
    assert!((out[0][2] - 2.0).abs() < 0.001, "frame2: {}", out[0][2]);
    assert!(
        (out[0][3] - 13.0).abs() < 0.001,
        "frame3 = A(2) + B delayed 3 (11): {}",
        out[0][3]
    );
}

/// G2-06 — the whole RT callback path (feed + schedule + drain)
/// allocates nothing after warm-up. Uses the same
/// `assert_no_alloc` global-allocator disabler pattern as the
/// legacy `rt_callback_path_no_alloc` unit test.
#[test]
fn rt_typed_process_no_alloc() {
    let (_runtime, mut rt, c, _log) = build_chain_runtime(256);
    let ctx = RtContext::mint();
    // Warm-up: first `SnapshotReader::read` may allocate an internal
    // debt node — contract allows it outside the audited interval.
    let data = [vec![1.0f32; 64], vec![1.0f32; 64]];
    let refs: Vec<&[f32]> = data.iter().map(Vec::as_slice).collect();
    common::feed(&mut rt, c.src_out, &refs);
    rt.process(64, &ctx).expect("warm-up process");
    common::feed(&mut rt, c.src_out, &refs);
    assert_no_alloc::assert_no_alloc(|| {
        rt.process(64, &ctx).expect("audited process");
    });
    let out = common::drain(&mut rt, c.sink_in);
    assert!(out[0][0] > 0.0);
}

#[derive(Default)]
struct Events([std::sync::atomic::AtomicUsize; 4]);
impl Events {
    fn record(&self, event: usize) {
        self.0[event].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    fn snapshot(&self) -> [usize; 4] {
        self.0
            .each_ref()
            .map(|v| v.load(std::sync::atomic::Ordering::Relaxed))
    }
}
struct Tracked(Arc<Events>);
impl Drop for Tracked {
    fn drop(&mut self) {
        self.0.record(3);
    }
}
impl ruviform_audio::typed::GraphProcessor for Tracked {
    fn activate(&mut self, _: &RtContext) {
        self.0.record(0);
    }
    fn process(&mut self, io: &mut ruviform_audio::typed::NodeIo<'_>, _: &RtContext) {
        self.0.record(1);
        let input = io.input(0).unwrap();
        let mut output = io.output(0).unwrap();
        for ch in 0..2 {
            output
                .channel_mut(ch)
                .unwrap()
                .copy_from_slice(input.channel(ch).unwrap());
        }
    }
    fn deactivate(&mut self, _: &RtContext) {
        self.0.record(2);
    }
}

#[test]
fn rt_stale_install_defers_drop() {
    let c = chain();
    let g = validate(&c.spec);
    let compiler = Compiler::new(config(256));
    let (mut graph, mut rt) = GraphRuntime::new(&config(256), 2, 8);
    let mut factory = MockFactory::default();
    factory
        .pending
        .insert(c.proc, Box::new(Tracked(Arc::default())));
    let input = [&[0.25; 64][..], &[-0.25; 64][..]];
    let ctx = RtContext::mint();
    let one = compiler
        .compile(&g, &mut factory, graph.registry(), graph.allocator(), 1)
        .unwrap();
    graph.publish(one).unwrap();
    common::feed(&mut rt, c.src_out, &input);
    rt.process(64, &ctx).unwrap();
    graph.collect();
    let m = merge();
    let probes = [Arc::<Events>::default(), Arc::default()];
    for (node, probe) in [m.a, m.b].into_iter().zip(&probes) {
        factory
            .pending
            .insert(node, Box::new(Tracked(Arc::clone(probe))));
    }
    let two = compiler
        .compile(
            &validate(&m.spec),
            &mut factory,
            graph.registry(),
            graph.allocator(),
            2,
        )
        .unwrap();
    assert_eq!(two.installs.len(), 2);
    assert_eq!(two.removes.len(), 1);
    assert!(matches!(
        graph.publish(two),
        Err(ruviform_audio::typed::ActivationError::CommandChannelFull)
    ));
    assert_eq!(graph.generation(), 1);
    factory.reuse = true;
    let three = compiler
        .compile(&g, &mut factory, graph.registry(), graph.allocator(), 3)
        .unwrap();
    assert!(three.installs.is_empty() && three.removes.is_empty());
    graph.publish(three).unwrap();
    common::feed(&mut rt, c.src_out, &input);
    assert_no_alloc::assert_no_alloc(|| rt.process(64, &ctx)).unwrap();
    let snap = graph.status().snapshot();
    assert_eq!(
        (
            snap.active_generation,
            snap.stale_commands,
            snap.retire_overflows
        ),
        (3, 2, 0)
    );
    assert_ne!(snap.fault_flags & RuntimeFault::StaleDiscarded as u64, 0);
    for (plane, expected) in common::drain(&mut rt, c.sink_in).iter().zip(input) {
        assert_eq!(&plane[..64], expected);
    }
    for probe in &probes {
        assert_eq!(probe.snapshot(), [0; 4]);
    }
    for _ in 0..2 {
        graph.collect();
        for probe in &probes {
            assert_eq!(probe.snapshot(), [0, 0, 0, 1]);
        }
    }
}

#[test]
fn invalid_install_defers_drop() {
    let c = chain();
    let (mut graph, mut rt) = GraphRuntime::new(&config(256), 2, 8);
    let probe = Arc::<Events>::default();
    let mut factory = MockFactory::default();
    factory
        .pending
        .insert(c.proc, Box::new(Tracked(Arc::clone(&probe))));
    let mut compiled = Compiler::new(config(256))
        .compile(
            &validate(&c.spec),
            &mut factory,
            graph.registry(),
            graph.allocator(),
            1,
        )
        .unwrap();
    compiled.installs[0].pslot = config(256).max_processors;
    graph.publish(compiled).unwrap();
    common::feed(&mut rt, c.src_out, &[&[1.; 64], &[1.; 64]]);
    rt.process(64, &RtContext::mint()).unwrap();
    let snap = graph.status().snapshot();
    assert_eq!(snap.stale_commands, 0);
    assert_ne!(snap.fault_flags & RuntimeFault::MissingProcessor as u64, 0);
    assert_eq!(probe.snapshot(), [0; 4]);
    graph.collect();
    assert_eq!(probe.snapshot(), [0, 0, 0, 1]);
}


struct TransactionGain {
    events: Arc<Events>,
    gain: f32,
}

impl Drop for TransactionGain {
    fn drop(&mut self) {
        self.events.record(3);
    }
}

impl ruviform_audio::typed::GraphProcessor for TransactionGain {
    fn activate(&mut self, _: &RtContext) {
        self.events.record(0);
    }

    fn process(&mut self, io: &mut ruviform_audio::typed::NodeIo<'_>, _: &RtContext) {
        self.events.record(1);
        let input = io.input(0).unwrap();
        let mut output = io.output(0).unwrap();
        for ch in 0..2 {
            for (out, sample) in output
                .channel_mut(ch)
                .unwrap()
                .iter_mut()
                .zip(input.channel(ch).unwrap())
            {
                *out = *sample * self.gain;
            }
        }
    }

    fn deactivate(&mut self, _: &RtContext) {
        self.events.record(2);
    }
}

fn transaction_plan(
    graph: &GraphRuntime,
    chain: &common::Chain,
    generation: u64,
    gain: f32,
    events: &Arc<Events>,
) -> CompiledPlan {
    let mut factory = MockFactory::default();
    factory.pending.insert(
        chain.proc,
        Box::new(TransactionGain {
            events: Arc::clone(events),
            gain,
        }),
    );
    Compiler::new(config(256))
        .compile(
            &validate(&chain.spec),
            &mut factory,
            graph.registry(),
            graph.allocator(),
            generation,
        )
        .unwrap()
}

fn transaction_pcm(rt: &mut RtRuntime, chain: &common::Chain, gain: f32, warmup: bool) {
    let input = [&[0.25; 32][..], &[-0.5; 32][..]];
    common::feed(rt, chain.src_out, &input);
    let ctx = RtContext::mint();
    if warmup {
        rt.process(32, &ctx).unwrap();
    } else {
        assert_no_alloc::assert_no_alloc(|| rt.process(32, &ctx)).unwrap();
    }
    let output = common::drain(rt, chain.sink_in);
    for (plane, expected) in output.iter().zip(input) {
        for (sample, input) in plane[..32].iter().zip(expected) {
            assert_eq!(sample.to_bits(), (input * gain).to_bits());
        }
    }
}

fn registry_signature(
    graph: &GraphRuntime,
) -> Vec<(
    ruviform_graph::NodeId,
    usize,
    u32,
    ruviform_audio::typed::ProcessorIoGeometry,
)> {
    graph
        .registry()
        .iter()
        .map(|(node, info)| (*node, info.pslot, info.latency, info.io_geometry))
        .collect()
}

fn allocator_signature(graph: &GraphRuntime) -> (std::collections::BTreeSet<usize>, usize, usize) {
    let alloc = graph.allocator();
    (alloc.free.clone(), alloc.next, alloc.max)
}

#[test]
fn rt_transaction_pending_predecessor_is_rejected_then_fresh_success() {
    let chain = chain();
    let (mut graph, mut rt) = GraphRuntime::new(&config(256), 2, 8);
    let old = Arc::<Events>::default();
    let first = transaction_plan(&graph, &chain, 1, 2.0, &old);
    graph.publish(first).unwrap();
    assert_eq!(graph.status().snapshot().active_generation, 0);
    let pending = Arc::<Events>::default();
    let candidate = transaction_plan(&graph, &chain, 2, 3.0, &pending);
    assert!(matches!(
        graph.publish_with_precommit(candidate, || -> Result<(), ()> {
            panic!("previous pending generation must reject before callback");
        }),
        Err(PrecommitPublishError::Activation(
            ActivationError::PreviousGenerationPending {
                published: 1,
                active: 0
            }
        ))
    ));
    assert_eq!(pending.snapshot(), [0, 0, 0, 1]);
    assert_eq!(graph.generation(), 1);
    assert_eq!(graph.next_generation(), Some(3));

    // The previous snapshot still activates correctly; no candidate command
    // was delivered or lost by its old-generation drain.
    transaction_pcm(&mut rt, &chain, 2.0, true);
    assert_eq!(old.snapshot(), [1, 1, 0, 0]);
    graph.collect();
    assert_eq!(graph.status().snapshot().stale_commands, 0);

    let new = Arc::<Events>::default();
    let candidate = transaction_plan(&graph, &chain, 3, 3.0, &new);
    let mut commits = 0;
    graph
        .publish_with_precommit(candidate, || {
            commits += 1;
            // The independent RT owner can run the old plan while the
            // reservation exists; the candidate is still inaccessible.
            transaction_pcm(&mut rt, &chain, 2.0, false);
            assert_eq!(new.snapshot(), [0; 4]);
            Ok::<(), ()>(())
        })
        .unwrap();
    assert_eq!(commits, 1);
    assert_eq!(graph.published_plan().generation, 3);
    assert_eq!(graph.status().snapshot().active_generation, 1);
    assert_eq!(old.snapshot(), [1, 2, 0, 0]);
    graph.collect();
    transaction_pcm(&mut rt, &chain, 3.0, false);
    assert_eq!(graph.status().snapshot().active_generation, 3);
    assert_eq!(new.snapshot(), [1, 1, 0, 0]);
    assert_eq!(old.snapshot(), [1, 2, 1, 0]);
    graph.collect();
    assert_eq!(old.snapshot(), [1, 2, 1, 1]);
    assert_eq!(graph.status().snapshot().stale_commands, 0);
}

#[test]
fn rt_transaction_callback_rejection_preserves_old_pcm_mirror_and_tag() {
    let chain = chain();
    let (mut graph, mut rt) = GraphRuntime::new(&config(256), 1, 8);
    let old = Arc::<Events>::default();
    let first = transaction_plan(&graph, &chain, 1, 2.0, &old);
    graph.publish(first).unwrap();
    transaction_pcm(&mut rt, &chain, 2.0, true);
    graph.collect();

    let before = Arc::clone(graph.published_plan());
    let registry = registry_signature(&graph);
    let alloc = allocator_signature(&graph);
    let rejected = Arc::<Events>::default();
    let candidate = transaction_plan(&graph, &chain, 2, 4.0, &rejected);
    let mut commits = 0;
    assert!(matches!(
        graph.publish_with_precommit(candidate, || {
            commits += 1;
            transaction_pcm(&mut rt, &chain, 2.0, false);
            assert_eq!(rejected.snapshot(), [0; 4]);
            Err("external state rejected")
        }),
        Err(PrecommitPublishError::Precommit("external state rejected"))
    ));
    assert_eq!(commits, 1);
    assert!(Arc::ptr_eq(&before, graph.published_plan()));
    assert_eq!(registry_signature(&graph), registry);
    assert_eq!(allocator_signature(&graph), alloc);
    assert_eq!(graph.next_generation(), Some(3));
    assert_eq!(rejected.snapshot(), [0, 0, 0, 1]);
    graph.collect();

    let replay = Arc::<Events>::default();
    let same_tag = transaction_plan(&graph, &chain, 2, 8.0, &replay);
    assert!(matches!(
        graph.publish(same_tag),
        Err(ActivationError::GenerationNotFresh {
            attempted: 2,
            last_attempt: 2
        })
    ));
    assert_eq!(replay.snapshot(), [0, 0, 0, 1]);
    assert_eq!(graph.generation(), 1);

    let new = Arc::<Events>::default();
    let fresh = transaction_plan(&graph, &chain, 3, 3.0, &new);
    graph
        .publish_with_precommit(fresh, || Ok::<(), ()>(()))
        .unwrap();
    // Capacity was exactly one, so success proves the rejected transaction
    // never occupied it. No stale candidate command reached RT.
    transaction_pcm(&mut rt, &chain, 3.0, false);
    assert_eq!(new.snapshot(), [1, 1, 0, 0]);
    assert_eq!(graph.status().snapshot().stale_commands, 0);
    assert_eq!(old.snapshot(), [1, 2, 1, 0]);
    graph.collect();
    assert_eq!(old.snapshot(), [1, 2, 1, 1]);
}

#[test]
fn rt_transaction_batch_capacity_failure_has_no_partial_enqueue() {
    let chain = chain();
    let (mut graph, mut rt) = GraphRuntime::new(&config(256), 2, 8);
    let old = Arc::<Events>::default();
    let first = transaction_plan(&graph, &chain, 1, 2.0, &old);
    let mut initial_commits = 0;
    graph
        .publish_with_precommit(first, || {
            initial_commits += 1;
            assert_eq!(old.snapshot(), [0; 4]);
            Ok::<(), ()>(())
        })
        .unwrap();
    assert_eq!(initial_commits, 1);
    assert_eq!(graph.status().snapshot().active_generation, 0);
    transaction_pcm(&mut rt, &chain, 2.0, true);
    graph.collect();

    let before = Arc::clone(graph.published_plan());
    let registry = registry_signature(&graph);
    let alloc = allocator_signature(&graph);
    let merge = merge();
    let candidates = [Arc::<Events>::default(), Arc::default()];
    let mut factory = MockFactory::default();
    for (node, events) in [merge.a, merge.b].into_iter().zip(&candidates) {
        factory.pending.insert(
            node,
            Box::new(TransactionGain {
                events: Arc::clone(events),
                gain: 4.0,
            }),
        );
    }
    let delta = Compiler::new(config(256))
        .compile(
            &validate(&merge.spec),
            &mut factory,
            graph.registry(),
            graph.allocator(),
            2,
        )
        .unwrap();
    assert_eq!((delta.installs.len(), delta.removes.len()), (2, 1));
    assert!(matches!(
        graph.publish_with_precommit(delta, || -> Result<(), ()> {
            panic!("the complete delta cannot fit");
        }),
        Err(PrecommitPublishError::Activation(
            ActivationError::CommandChannelFull
        ))
    ));
    assert!(Arc::ptr_eq(&before, graph.published_plan()));
    assert_eq!(registry_signature(&graph), registry);
    assert_eq!(allocator_signature(&graph), alloc);
    assert_eq!(graph.next_generation(), Some(3));
    for events in &candidates {
        assert_eq!(events.snapshot(), [0, 0, 0, 1]);
    }
    transaction_pcm(&mut rt, &chain, 2.0, false);
    graph.collect();

    let new = Arc::<Events>::default();
    let fresh = transaction_plan(&graph, &chain, 3, 3.0, &new);
    graph
        .publish_with_precommit(fresh, || Ok::<(), ()>(()))
        .unwrap();
    transaction_pcm(&mut rt, &chain, 3.0, false);
    assert_eq!(new.snapshot(), [1, 1, 0, 0]);
    assert_eq!(graph.status().snapshot().stale_commands, 0);
    assert_eq!(old.snapshot(), [1, 2, 1, 0]);
    graph.collect();
    assert_eq!(old.snapshot(), [1, 2, 1, 1]);
}
