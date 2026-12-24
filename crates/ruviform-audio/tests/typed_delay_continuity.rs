//! Verified delay continuity with independent numerical and unchanged
//! graph oracles. No physical audio device or third-party processor.

mod common;

use std::cell::Cell;

use common::{conn, continuity_intent, node, port, pref, stereo, validate};
use ruviform_audio::typed::{
    ActivationError, Compiler, CompilerConfig, ContinuityCompiledPlan, DelayContinuityError,
    DelayContinuityIntent, FactoryError, GraphProcessor, GraphRuntime, InstalledInfo, NodeIo,
    PrecommitPublishError, PrepareOutcome, RtRuntime, RuntimeFault,
};
use ruviform_graph::{
    ConnectionId, Direction, GraphBuilder, GraphSpec, NodeId, NodeKind, NodeSpec, PortId, PortRole,
};
use ruviform_media_core::{ClockEpochId, EngineFrame};
use ruviform_rt::RtContext;

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const MAX: usize = 8;

fn config() -> CompilerConfig {
    CompilerConfig {
        max_frames: MAX,
        max_slots: 24,
        max_channels: 2,
        max_delay_lines: 4,
        max_delay_frames: 16,
        max_processors: 8,
        ..CompilerConfig::default()
    }
}

struct Gain {
    gain: f32,
    latency: u32,
}

impl GraphProcessor for Gain {
    fn latency(&self) -> u32 {
        self.latency
    }

    fn process(&mut self, io: &mut NodeIo<'_>, _: &RtContext) {
        let input = io.input(0).unwrap();
        let mut output = io.output(0).unwrap();
        for ch in 0..2 {
            for (dst, src) in output
                .channel_mut(ch)
                .unwrap()
                .iter_mut()
                .zip(input.channel(ch).unwrap())
            {
                *dst = *src * self.gain;
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Branch {
    source: PortId,
    silent_source: PortId,
    fast: NodeId,
    slow: NodeId,
    sink: PortId,
    compensated: ConnectionId,
    delay: u32,
}

fn branch(b: &mut GraphBuilder, delay: u32) -> Branch {
    let out = || port(Direction::Output, PortRole::Main, stereo());
    let input = || port(Direction::Input, PortRole::Main, stereo());
    let (source, sp) = b.add_node(&node(NodeKind::Source, vec![out()]));
    let (silence, zp) = b.add_node(&node(NodeKind::Source, vec![out()]));
    let (fast, fp) = b.add_node(&node(NodeKind::Processor, vec![input(), out()]));
    let (slow, lp) = b.add_node(&node(NodeKind::Processor, vec![input(), out()]));
    let (sink, kp) = b.add_node(&node(NodeKind::Sink, vec![input()]));
    b.connect(&conn(pref(source, sp[0]), pref(fast, fp[0])));
    b.connect(&conn(pref(silence, zp[0]), pref(slow, lp[0])));
    let compensated = b.connect(&conn(pref(fast, fp[1]), pref(sink, kp[0])));
    b.connect(&conn(pref(slow, lp[1]), pref(sink, kp[0])));
    Branch {
        source: sp[0],
        silent_source: zp[0],
        fast,
        slow,
        sink: kp[0],
        compensated,
        delay,
    }
}

struct Fixture {
    graph: GraphSpec,
    branches: [Branch; 2],
}

impl Fixture {
    fn new() -> Self {
        let mut builder = GraphBuilder::new();
        let branches = [branch(&mut builder, 3), branch(&mut builder, 5)];
        Self {
            graph: builder.build(),
            branches,
        }
    }

    fn shared_slow() -> Self {
        Self::shared_slow_with_moved_ring(false)
    }

    fn shared_slow_with_moved_ring(remove_a_delay: bool) -> Self {
        let mut builder = GraphBuilder::new();
        let output = || port(Direction::Output, PortRole::Main, stereo());
        let input = || port(Direction::Input, PortRole::Main, stereo());
        let (silence, zp) = builder.add_node(&node(NodeKind::Source, vec![output()]));
        let (slow, lp) = builder.add_node(&node(NodeKind::Processor, vec![input(), output()]));
        builder.connect(&conn(pref(silence, zp[0]), pref(slow, lp[0])));
        let branches = std::array::from_fn(|index| {
            let (source, sp) = builder.add_node(&node(NodeKind::Source, vec![output()]));
            let (sink, kp) = builder.add_node(&node(NodeKind::Sink, vec![input()]));
            let compensated = builder.connect(&conn(pref(source, sp[0]), pref(sink, kp[0])));
            let dry = remove_a_delay && index == 0;
            let silent = if dry {
                pref(silence, zp[0])
            } else {
                pref(slow, lp[1])
            };
            builder.connect(&conn(silent, pref(sink, kp[0])));
            Branch {
                source: sp[0],
                silent_source: zp[0],
                fast: source,
                slow,
                sink: kp[0],
                compensated,
                delay: if dry { 0 } else { 3 },
            }
        });
        Self {
            graph: builder.build(),
            branches,
        }
    }

    fn compile(
        &self,
        owner: &GraphRuntime,
        intent: DelayContinuityIntent,
        replace: Option<(NodeId, f32, u32)>,
    ) -> ContinuityCompiledPlan {
        let mut factory = |node: &NodeSpec,
                           old: Option<&InstalledInfo>|
         -> Result<PrepareOutcome, FactoryError> {
            if node.kind() != NodeKind::Processor {
                return Ok(PrepareOutcome::Boundary);
            }
            if let Some((id, gain, latency)) = replace
                && id == node.id()
            {
                return Ok(PrepareOutcome::New(Box::new(Gain { gain, latency })));
            }
            if old.is_some() {
                return Ok(PrepareOutcome::Reuse);
            }
            let latency = self
                .branches
                .iter()
                .find(|b| b.slow == node.id())
                .map_or(0, |b| b.delay);
            Ok(PrepareOutcome::New(Box::new(Gain { gain: 1.0, latency })))
        };
        owner
            .compile_with_delay_continuity(
                &Compiler::new(config()),
                &validate(&self.graph),
                &mut factory,
                owner.next_generation().unwrap(),
                intent,
                None,
            )
            .unwrap()
    }

    fn intent(&self, retain: impl IntoIterator<Item = ConnectionId>) -> DelayContinuityIntent {
        continuity_intent(&self.graph, 17, 1, retain)
    }

    fn runtime(&self, capacity: usize) -> (GraphRuntime, RtRuntime) {
        let (mut owner, rt) = GraphRuntime::new(&config(), capacity, 8);
        let plan = self.compile(&owner, self.intent([]), None);
        assert_eq!(plan.plan().delays.len(), 2);
        owner
            .publish_with_precommit_retaining_delays(plan, || Ok::<_, ()>(()))
            .unwrap();
        (owner, rt)
    }
}

fn sample(branch: usize, channel: usize, frame: u64) -> f32 {
    let b = u16::try_from(branch + 1).unwrap();
    let c = u16::try_from(channel + 1).unwrap();
    let f = u16::try_from(frame + 1).unwrap();
    f32::from(100 * b + 10 * c + f)
}

type Output = [[[f32; MAX]; 2]; 2];

fn drive(f: &Fixture, rt: &mut RtRuntime, start: u64, frames: usize, epoch: u64) -> Output {
    drive_with_collection(f, rt, start, frames, epoch, None)
}

// A non-RT collector interleaved between measured operations avoids
// saturating the independent four-entry snapshot-retire queue solely
// because this test calls multiple boundary API guards per block.
fn drive_with_collection(
    f: &Fixture,
    rt: &mut RtRuntime,
    start: u64,
    frames: usize,
    epoch: u64,
    mut owner: Option<&mut GraphRuntime>,
) -> Output {
    let mut input = [[[0.0; MAX]; 2]; 2];
    for (b, planes) in input.iter_mut().enumerate() {
        for (ch, plane) in planes.iter_mut().enumerate() {
            for (i, value) in plane[..frames].iter_mut().enumerate() {
                *value = sample(b, ch, start + u64::try_from(i).unwrap());
            }
        }
    }
    let zero = [0.0; MAX];
    for (b, branch) in f.branches.iter().enumerate() {
        assert_no_alloc::assert_no_alloc(|| {
            common::feed(
                rt,
                branch.source,
                &[&input[b][0][..frames], &input[b][1][..frames]],
            );
            common::feed(
                rt,
                branch.silent_source,
                &[&zero[..frames], &zero[..frames]],
            );
        });
        if let Some(owner) = owner.as_deref_mut() {
            owner.collect();
        }
    }
    assert_no_alloc::assert_no_alloc(|| {
        rt.process_at(
            EngineFrame::new(ClockEpochId::new(epoch), start),
            frames,
            &RtContext::mint(),
        )
        .unwrap();
    });
    if let Some(owner) = owner.as_deref_mut() {
        owner.collect();
    }
    let mut output = [[[0.0; MAX]; 2]; 2];
    for (b, branch) in f.branches.iter().enumerate() {
        let block = rt.output_reader(branch.sink).unwrap();
        for (ch, plane) in output[b].iter_mut().enumerate() {
            plane[..frames].copy_from_slice(&block.data.channel(ch).unwrap()[..frames]);
        }
    }
    if let Some(owner) = owner {
        owner.collect();
    }
    output
}

fn assert_pcm(a: &Output, b: &Output) {
    assert_eq!(
        a.map(|planes| planes.map(|p| p.map(f32::to_bits))),
        b.map(|planes| planes.map(|p| p.map(f32::to_bits)))
    );
}

fn expected(
    f: &Fixture,
    output: &Output,
    start: u64,
    frames: usize,
    resets: [u64; 2],
    gains: [f32; 2],
) {
    for (b, planes) in output.iter().enumerate() {
        let delay = u64::from(f.branches[b].delay);
        for (ch, plane) in planes.iter().enumerate() {
            for (i, &actual) in plane[..frames].iter().enumerate() {
                let frame = start + u64::try_from(i).unwrap();
                let want = frame
                    .checked_sub(delay)
                    .filter(|&source| source >= resets[b])
                    .map_or(0.0, |source| sample(b, ch, source) * gains[b]);
                assert_eq!(
                    actual.to_bits(),
                    want.to_bits(),
                    "branch {b} channel {ch} frame {frame}"
                );
            }
        }
    }
}

fn warm(
    f: &Fixture,
    owner: &mut GraphRuntime,
    active: &mut RtRuntime,
    reference_owner: &mut GraphRuntime,
    reference: &mut RtRuntime,
) -> u64 {
    let mut cursor = 0;
    for frames in [1, 7, 3, 8, 2, 8, 7] {
        let block = drive_with_collection(f, active, cursor, frames, 1, Some(&mut *owner));
        let no_edit =
            drive_with_collection(f, reference, cursor, frames, 1, Some(&mut *reference_owner));
        assert_pcm(&block, &no_edit);
        expected(f, &block, cursor, frames, [0, 0], [1.0, 1.0]);
        owner.collect();
        reference_owner.collect();
        cursor += u64::try_from(frames).unwrap();
    }
    // Capacity 16 + 8, so the pre-publication stream wrapped the ring.
    assert!(cursor > 24);
    cursor
}

#[test]
fn delay_continuity_non_target_pcm_is_bit_exact_and_replaced_target_clears() {
    let f = Fixture::new();
    let (mut owner, mut active) = f.runtime(8);
    let (mut reference_owner, mut reference) = f.runtime(8);
    let mut cursor = warm(
        &f,
        &mut owner,
        &mut active,
        &mut reference_owner,
        &mut reference,
    );
    owner.collect();
    reference_owner.collect();
    let target = f.branches[1];
    let plan = f.compile(
        &owner,
        f.intent([f.branches[0].compensated]),
        Some((target.fast, 2.0, 0)),
    );
    let calls = Cell::new(0);
    owner
        .publish_with_precommit_retaining_delays(plan, || {
            calls.set(calls.get() + 1);
            // The old graph may keep processing during the external commit.
            let old = drive(&f, &mut active, cursor, 2, 1);
            let oracle = drive(&f, &mut reference, cursor, 2, 1);
            assert_pcm(&old, &oracle);
            cursor += 2;
            Ok::<_, ()>(())
        })
        .unwrap();
    assert_eq!(calls.get(), 1);
    let switch = cursor;
    for frames in [1, 3, 8, 2, 7] {
        let block = drive(&f, &mut active, cursor, frames, 1);
        let no_edit = drive(&f, &mut reference, cursor, frames, 1);
        assert_eq!(
            block[0].map(|p| p.map(f32::to_bits)),
            no_edit[0].map(|p| p.map(f32::to_bits))
        );
        expected(&f, &block, cursor, frames, [0, switch], [1.0, 2.0]);
        owner.collect();
        reference_owner.collect();
        cursor += u64::try_from(frames).unwrap();
    }
    assert_eq!(
        owner.status().snapshot().fault_flags & RuntimeFault::DelayContinuityLost as u64,
        0
    );
}

fn reject_callback() -> Result<(), ()> {
    panic!("invalid candidate must not reach precommit")
}

fn assert_signal_changed(error: &PrecommitPublishError<()>, connection: ConnectionId) {
    assert!(
        matches!(error, PrecommitPublishError::Activation(ActivationError::DelayContinuity(
        DelayContinuityError::SignalChanged { connection: actual }
    )) if *actual == connection),
        "{error:?}"
    );
}

#[test]
fn delay_continuity_scope_identity_processor_and_callback_rejections_preserve_old_ring() {
    let f = Fixture::new();
    let (mut owner, mut active) = f.runtime(8);
    let (mut reference_owner, mut reference) = f.runtime(8);
    let mut cursor = warm(
        &f,
        &mut owner,
        &mut active,
        &mut reference_owner,
        &mut reference,
    );
    owner.collect();
    reference_owner.collect();
    let a = f.branches[0];
    let b = f.branches[1];
    let mut intent = f.intent([a.compensated]);
    intent.clock_epoch = 2;
    let candidate = f.compile(&owner, intent, None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(candidate, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::DelayContinuity(DelayContinuityError::ScopeChanged)
        ))
    ));
    let mut intent = f.intent([a.compensated]);
    intent.owner = 18;
    let candidate = f.compile(&owner, intent, None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(candidate, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::DelayContinuity(DelayContinuityError::ScopeChanged)
        ))
    ));
    for (node_key, port_key, edge_key) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut intent = f.intent([a.compensated]);
        if node_key {
            *intent.nodes.get_mut(&a.fast).unwrap() += 10_000;
        }
        if port_key {
            *intent.ports.get_mut(&a.source).unwrap() += 10_000;
        }
        if edge_key {
            *intent.connections.get_mut(&a.compensated).unwrap() += 10_000;
        }
        let candidate = f.compile(&owner, intent, None);
        assert_signal_changed(
            &owner
                .publish_with_precommit_retaining_delays(candidate, reject_callback)
                .unwrap_err(),
            a.compensated,
        );
    }
    let candidate = f.compile(&owner, f.intent([a.compensated]), Some((a.fast, 3.0, 0)));
    assert_signal_changed(
        &owner
            .publish_with_precommit_retaining_delays(candidate, reject_callback)
            .unwrap_err(),
        a.compensated,
    );
    let candidate = f.compile(&owner, f.intent([a.compensated]), Some((a.slow, 1.0, 4)));
    assert_signal_changed(
        &owner
            .publish_with_precommit_retaining_delays(candidate, reject_callback)
            .unwrap_err(),
        a.compensated,
    );

    let candidate = f.compile(&owner, f.intent([a.compensated]), Some((b.fast, 4.0, 0)));
    let calls = Cell::new(0);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(candidate, || {
            calls.set(1);
            Err("abort")
        }),
        Err(PrecommitPublishError::Precommit("abort"))
    ));
    assert_eq!(calls.get(), 1);
    assert_eq!(owner.generation(), 1);
    assert_eq!(owner.registry().len(), 4);
    assert_eq!(owner.allocator().next, 4);
    assert_eq!(owner.status().snapshot().active_generation, 1);
    for frames in [5, 3] {
        assert_pcm(
            &drive(&f, &mut active, cursor, frames, 1),
            &drive(&f, &mut reference, cursor, frames, 1),
        );
        cursor += u64::try_from(frames).unwrap();
    }
    let retry = f.compile(&owner, f.intent([a.compensated, b.compensated]), None);
    owner
        .publish_with_precommit_retaining_delays(retry, || Ok::<_, ()>(()))
        .unwrap();
    assert_pcm(
        &drive(&f, &mut active, cursor, 7, 1),
        &drive(&f, &mut reference, cursor, 7, 1),
    );
}

#[test]
fn delay_continuity_legacy_and_clock_discontinuity_clear_and_foreign_candidate_refuses() {
    let f = Fixture::new();
    let (mut owner, mut active) = f.runtime(8);
    let (mut other, mut reference) = f.runtime(8);
    let cursor = warm(&f, &mut owner, &mut active, &mut other, &mut reference);
    owner.collect();
    other.collect();
    let [a, b] = f.branches;
    let foreign = f.compile(&other, f.intent([a.compensated]), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(foreign, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::DelayContinuity(DelayContinuityError::ForeignRuntime)
        ))
    ));

    // Same exact semantic set is structurally eligible, but an actual
    // clock epoch discontinuity resets the rings before activation.
    let candidate = f.compile(&owner, f.intent([a.compensated, b.compensated]), None);
    owner
        .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
        .unwrap();
    let block = drive(&f, &mut active, cursor, MAX, 2);
    expected(&f, &block, cursor, MAX, [cursor, cursor], [1., 1.]);
    owner.collect();

    // Ordinary publish uses existing zero-history initialization, and
    // invalidates the previous opt-in proof even when the same graph is reused.
    let mut factory = |node: &NodeSpec, _: Option<&InstalledInfo>| {
        Ok(if node.kind() == NodeKind::Processor {
            PrepareOutcome::Reuse
        } else {
            PrepareOutcome::Boundary
        })
    };
    let old = Compiler::new(config())
        .compile(
            &validate(&f.graph),
            &mut factory,
            owner.registry(),
            owner.allocator(),
            owner.next_generation().unwrap(),
        )
        .unwrap();
    owner.publish(old).unwrap();
    let start = cursor + u64::try_from(MAX).unwrap();
    let block = drive(&f, &mut active, start, MAX, 2);
    expected(&f, &block, start, MAX, [start, start], [1., 1.]);
    let candidate = f.compile(&owner, f.intent([a.compensated]), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(candidate, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::DelayContinuity(DelayContinuityError::NoPreviousProof)
        ))
    ));
}

#[test]
fn delay_continuity_full_batch_queue_refusal_and_fresh_retry() {
    // Only one real processor is installed at seed time, and the next
    // two ring-retention commands cannot fit a one-command queue.
    let f = Fixture::shared_slow();
    let (mut owner, mut active) = f.runtime(1);
    let (mut reference_owner, mut reference) = f.runtime(1);
    let mut cursor = warm(
        &f,
        &mut owner,
        &mut active,
        &mut reference_owner,
        &mut reference,
    );
    owner.collect();
    reference_owner.collect();
    let [a, b] = f.branches;
    let candidate = f.compile(&owner, f.intent([a.compensated, b.compensated]), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(candidate, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::CommandChannelFull
        ))
    ));
    assert_eq!(owner.generation(), 1);
    assert_eq!(owner.registry().len(), 1);
    assert_pcm(
        &drive(&f, &mut active, cursor, 7, 1),
        &drive(&f, &mut reference, cursor, 7, 1),
    );
    cursor += 7;
    owner.collect();
    reference_owner.collect();
    let retry = f.compile(&owner, f.intent([a.compensated]), None);
    owner
        .publish_with_precommit_retaining_delays(retry, || Ok::<_, ()>(()))
        .unwrap();
    let block = drive(&f, &mut active, cursor, MAX, 1);
    let oracle = drive(&f, &mut reference, cursor, MAX, 1);
    assert_eq!(
        block[0].map(|p| p.map(f32::to_bits)),
        oracle[0].map(|p| p.map(f32::to_bits))
    );
    expected(&f, &block, cursor, MAX, [0, cursor], [1.0, 1.0]);
}

#[test]
fn delay_continuity_moved_ring_and_removed_history_are_never_misretained() {
    let f = Fixture::new();
    let (mut owner, mut active) = f.runtime(8);
    let (mut oracle_owner, mut oracle) = f.runtime(8);
    let mut cursor = warm(&f, &mut owner, &mut active, &mut oracle_owner, &mut oracle);
    let [a, b] = f.branches;
    let moved = f.compile(&owner, f.intent([b.compensated]), Some((a.slow, 1.0, 0)));
    assert_eq!(moved.plan().delays.len(), 1);
    assert_eq!(moved.plan().delays[0].delay, b.delay);
    // Even a verified relocation is part of the external transaction.
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(moved, || Err("abort")),
        Err(PrecommitPublishError::Precommit("abort"))
    ));
    assert_eq!(owner.generation(), 1);
    assert_pcm(
        &drive_with_collection(&f, &mut active, cursor, 4, 1, Some(&mut owner)),
        &drive_with_collection(&f, &mut oracle, cursor, 4, 1, Some(&mut oracle_owner)),
    );
    cursor += 4;
    owner.collect();
    oracle_owner.collect();

    let mut invalid = f.intent([b.compensated]);
    *invalid.connections.get_mut(&b.compensated).unwrap() += 10_000;
    let candidate = f.compile(&owner, invalid, Some((a.slow, 1.0, 0)));
    assert_signal_changed(
        &owner
            .publish_with_precommit_retaining_delays(candidate, reject_callback)
            .unwrap_err(),
        b.compensated,
    );

    // Removing A's compensation moves B 1 -> 0, with the same physical
    // producer, signal, geometry and clock. A becomes immediate.
    let moved = f.compile(&owner, f.intent([b.compensated]), Some((a.slow, 1.0, 0)));
    owner
        .publish_with_precommit_retaining_delays(moved, || Ok::<_, ()>(()))
        .unwrap();
    for frames in [1, 7, 2, 8, 3, 6] {
        let block = drive_with_collection(&f, &mut active, cursor, frames, 1, Some(&mut owner));
        let reference =
            drive_with_collection(&f, &mut oracle, cursor, frames, 1, Some(&mut oracle_owner));
        assert_eq!(
            block[1].map(|p| p.map(f32::to_bits)),
            reference[1].map(|p| p.map(f32::to_bits))
        );
        for (ch, plane) in block[0].iter().enumerate() {
            for (i, value) in plane[..frames].iter().enumerate() {
                assert_eq!(
                    value.to_bits(),
                    sample(0, ch, cursor + u64::try_from(i).unwrap()).to_bits()
                );
            }
        }
        cursor += u64::try_from(frames).unwrap();
        owner.collect();
        oracle_owner.collect();
    }
    let recreate = f.compile(
        &owner,
        f.intent([a.compensated, b.compensated]),
        Some((a.slow, 1.0, a.delay)),
    );
    assert!(
        matches!(owner.publish_with_precommit_retaining_delays(recreate, reject_callback),
        Err(PrecommitPublishError::Activation(ActivationError::DelayContinuity(DelayContinuityError::NoDelay { connection }))) if connection == a.compensated)
    );
    // B returns 0 -> 1. The previously retired A storage must not
    // revive its old contents when configured for the new ring.
    let recreate = f.compile(
        &owner,
        f.intent([b.compensated]),
        Some((a.slow, 1.0, a.delay)),
    );
    owner
        .publish_with_precommit_retaining_delays(recreate, || Ok::<_, ()>(()))
        .unwrap();
    let switched = cursor;
    for frames in [2, 1, 8, 7, 3, 8] {
        let block = drive_with_collection(&f, &mut active, cursor, frames, 1, Some(&mut owner));
        let reference =
            drive_with_collection(&f, &mut oracle, cursor, frames, 1, Some(&mut oracle_owner));
        assert_eq!(
            block[1].map(|p| p.map(f32::to_bits)),
            reference[1].map(|p| p.map(f32::to_bits))
        );
        expected(&f, &block, cursor, frames, [switched, 0], [1.0, 1.0]);
        cursor += u64::try_from(frames).unwrap();
        owner.collect();
        oracle_owner.collect();
    }
    // A real transport epoch discontinuity clears all ring contents
    // before activation, even when the relocation proof itself is valid.
    let moved = f.compile(&owner, f.intent([b.compensated]), Some((a.slow, 1.0, 0)));
    owner
        .publish_with_precommit_retaining_delays(moved, || Ok::<_, ()>(()))
        .unwrap();
    let block = drive_with_collection(&f, &mut active, cursor, MAX, 2, Some(&mut owner));
    for (ch, plane) in block[1].iter().enumerate() {
        for (i, value) in plane.iter().enumerate() {
            let want = i
                .checked_sub(usize::try_from(b.delay).unwrap())
                .map_or(0.0, |index| {
                    sample(1, ch, cursor + u64::try_from(index).unwrap())
                });
            assert_eq!(value.to_bits(), want.to_bits());
        }
    }
    assert_eq!(owner.status().snapshot().fault_flags, 0);
}

#[test]
fn delay_continuity_pending_and_superseded_retention_cannot_authorize_later_plan() {
    let f = Fixture::new();
    let (mut owner, mut active) = f.runtime(8);
    let (mut oracle_owner, mut oracle) = f.runtime(8);
    let [a, b] = f.branches;
    let both = || f.intent([a.compensated, b.compensated]);
    // Published seed has not reached RT yet: the candidate must not
    // stage a future retention command or call the external commit.
    let pending = f.compile(&owner, both(), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(pending, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::PreviousGenerationPending {
                published: 1,
                active: 0
            }
        ))
    ));
    let mut cursor = warm(&f, &mut owner, &mut active, &mut oracle_owner, &mut oracle);
    let candidate = f.compile(&owner, both(), None);
    let stale = f.compile(&owner, both(), None);
    owner
        .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
        .unwrap();
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(stale, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::GenerationNotFresh { .. }
        ))
    ));
    let still_pending = f.compile(&owner, both(), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(still_pending, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::PreviousGenerationPending { .. }
        ))
    ));
    let block = drive(&f, &mut active, cursor, 4, 1);
    let expected_block = drive(&f, &mut oracle, cursor, 4, 1);
    assert_pcm(&block, &expected_block);
    cursor += 4;
    owner.collect();
    oracle_owner.collect();

    // The next opted-in plan is superseded without an RT activation.
    // Its queued retain commands must be stale, not authority to carry
    // history into a later ordinary publication.
    let candidate = f.compile(&owner, both(), None);
    owner
        .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
        .unwrap();
    let mut factory = |node: &NodeSpec, _: Option<&InstalledInfo>| {
        Ok(if node.kind() == NodeKind::Processor {
            PrepareOutcome::Reuse
        } else {
            PrepareOutcome::Boundary
        })
    };
    let later = Compiler::new(config())
        .compile(
            &validate(&f.graph),
            &mut factory,
            owner.registry(),
            owner.allocator(),
            owner.next_generation().unwrap(),
        )
        .unwrap();
    owner.publish(later).unwrap();
    let block = drive(&f, &mut active, cursor, MAX, 1);
    expected(&f, &block, cursor, MAX, [cursor, cursor], [1., 1.]);
    assert!(owner.status().snapshot().stale_commands >= 2);
    assert_eq!(
        owner.status().snapshot().fault_flags & RuntimeFault::DelayContinuityLost as u64,
        0
    );
}

#[test]
fn delay_continuity_moved_batch_capacity_pending_and_superseded_are_atomic() {
    let f = Fixture::shared_slow();
    let moved = Fixture::shared_slow_with_moved_ring(true);
    let b = f.branches[1].compensated;
    // One installation fits; the later relocation + swap does not.
    let (mut small, mut small_rt) = f.runtime(1);
    let (mut owner, mut rt) = f.runtime(8);
    let mut cursor = warm(&f, &mut small, &mut small_rt, &mut owner, &mut rt);
    let candidate = moved.compile(&small, moved.intent([b]), None);
    assert_eq!(candidate.plan().delays.len(), 1);
    assert!(matches!(
        small.publish_with_precommit_retaining_delays(candidate, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::CommandChannelFull
        ))
    ));
    assert_eq!(small.generation(), 1);
    assert_pcm(
        &drive(&f, &mut small_rt, cursor, 4, 1),
        &drive(&f, &mut rt, cursor, 4, 1),
    );
    cursor += 4;
    small.collect();
    owner.collect();
    let candidate = moved.compile(&owner, moved.intent([b]), None);
    let stale = moved.compile(&owner, moved.intent([b]), None);
    owner
        .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
        .unwrap();
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(stale, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::GenerationNotFresh { .. }
        ))
    ));
    let pending = moved.compile(&owner, moved.intent([b]), None);
    assert!(matches!(
        owner.publish_with_precommit_retaining_delays(pending, reject_callback),
        Err(PrecommitPublishError::Activation(
            ActivationError::PreviousGenerationPending { .. }
        ))
    ));
    // A legacy plan supersedes the queued relocation before RT sees it.
    let mut factory = |node: &NodeSpec, _: Option<&InstalledInfo>| {
        Ok(if node.kind() == NodeKind::Processor {
            PrepareOutcome::Reuse
        } else {
            PrepareOutcome::Boundary
        })
    };
    let next = Compiler::new(config())
        .compile(
            &validate(&f.graph),
            &mut factory,
            owner.registry(),
            owner.allocator(),
            owner.next_generation().unwrap(),
        )
        .unwrap();
    owner.publish(next).unwrap();
    let result = drive(&f, &mut rt, cursor, MAX, 1);
    expected(&f, &result, cursor, MAX, [cursor, cursor], [1.0, 1.0]);
    assert_eq!(owner.status().snapshot().stale_commands, 2);
    assert_eq!(
        owner.status().snapshot().fault_flags & RuntimeFault::DelayContinuityLost as u64,
        0
    );
}
