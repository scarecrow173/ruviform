//! Issue #316 Slice 8 — feedback plan contracts:
//! [`FeedbackRingSpec::closing`] derives the post-producer-feed ring
//! each `Closing` `Explicit` edge needs under block-quantized
//! scheduling, [`FeedbackPlan`] is the storage payload
//! `PreparedPlan::feedback` carries, and the compile path keeps
//! rejecting every non-zero-delay edge (`UnsupportedEdgeDelay`).

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::{MockDsp, MockFactory, alloc, config, conn, node, port, pref, stereo};
use ruviform_audio::typed::{
    ClippingPolicy, Compiler, FeedbackContract, FeedbackPlan, FeedbackResourceBudget,
    FeedbackRingSpec, FeedbackRingSpecError, GainBound, GraphProcessor, LoopAssessment,
    LoopAssessmentOutcome, LoopAssessor, NodeIo, StabilityClaim, StabilityScope,
};
use ruviform_graph::{
    ConnectionId, DelayAmount, Direction, EdgeDelay, FeedbackCapabilities, FeedbackClass,
    FeedbackValidator, GraphBuilder, GraphSpec, NodeId, NodeKind, PortFormat, PortId, PortRole,
    SignalDomain, ValidatedGraph,
};
use ruviform_rt::RtContext;

const MAX_FRAMES: u64 = 512;

fn explicit(quanta: u64) -> EdgeDelay {
    EdgeDelay::Explicit(DelayAmount::new(quanta).expect("test quanta >= 1"))
}

fn audio_caps() -> FeedbackCapabilities {
    FeedbackCapabilities::new().permit(SignalDomain::Audio, FeedbackClass::DspFeedback)
}

fn validate_feedback(spec: &GraphSpec) -> ValidatedGraph {
    FeedbackValidator::new(audio_caps())
        .validate(spec)
        .expect("fixture feedback spec validates")
}

/// A two-node feedback pair added to `b`: `a.out → c.in` (`fwd`)
/// and `c.out → a.in` (`back`) — intra-region order is `a` then `c`,
/// so `back` is the closing edge.
struct FeedbackPair {
    a: NodeId,
    c: NodeId,
    a_ports: Vec<PortId>,
    c_ports: Vec<PortId>,
    back: ConnectionId,
}

fn add_pair(b: &mut GraphBuilder, fwd_delay: EdgeDelay, back_delay: EdgeDelay) -> FeedbackPair {
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let (a, a_ports) = b.add_node(&node(NodeKind::Processor, io()));
    let (c, c_ports) = b.add_node(&node(NodeKind::Processor, io()));
    let mut fwd = conn(pref(a, a_ports[1]), pref(c, c_ports[0]));
    fwd.delay = fwd_delay;
    b.connect(&fwd);
    let mut back = conn(pref(c, c_ports[1]), pref(a, a_ports[0]));
    back.delay = back_delay;
    let back_id = b.connect(&back);
    FeedbackPair {
        a,
        c,
        a_ports,
        c_ports,
        back: back_id,
    }
}

/// The built spec plus its pair — member ids and the closing-edge
/// `ConnectionId` for ring/contract assertions.
fn pair_spec(fwd_delay: EdgeDelay, back_delay: EdgeDelay) -> (GraphSpec, FeedbackPair) {
    let mut b = GraphBuilder::new();
    let pair = add_pair(&mut b, fwd_delay, back_delay);
    (b.build(), pair)
}

/// Processor carrying a fixed declared feedback contract — the
/// `Stable`-assessment fixture (non-ZST so the contract map stays a
/// real map).
struct ContractDsp {
    contract: FeedbackContract,
}

impl GraphProcessor for ContractDsp {
    fn feedback_contract(&self) -> FeedbackContract {
        self.contract
    }
    fn process(&mut self, _io: &mut NodeIo<'_>, _ctx: &RtContext) {}
}

fn verified_contract() -> FeedbackContract {
    FeedbackContract::Declared {
        class: FeedbackClass::DspFeedback,
        gain: GainBound::bounded(0.5).expect("0.5 is a valid bound"),
        clipping: ClippingPolicy::None,
        stability: StabilityClaim::Verified {
            scope: StabilityScope { id: 1 },
        },
    }
}

#[test]
fn closing_derives_one_ring_per_closing_explicit_edge() {
    // `a→c` is `Zero`, `c→a` is `Explicit(1024)` — the only closing
    // edge, so exactly one ring: the bound input port's stereo
    // layout fixes `channels`, and capacity is `delay + max_frames`.
    let (spec, pair) = pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec);

    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings.len(), 1);
    let ring = &rings[0];
    assert_eq!(ring.connection, pair.back);
    assert_eq!(ring.input, pair.a_ports[0]);
    assert_eq!(ring.channels, 2);
    assert_eq!(ring.delay_frames, 1024);
    assert_eq!(ring.capacity_frames, 1024 + MAX_FRAMES);
}

#[test]
fn closing_skips_forward_explicit_edges() {
    // Both edges `Explicit`: `a→c` is the region's forward edge and
    // `c→a` closes. Only the closing edge gets a ring — forward
    // edges execute through the existing inline-feed delay line.
    let (spec, pair) = pair_spec(explicit(8), explicit(1024));
    let graph = validate_feedback(&spec);

    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings.len(), 1);
    assert_eq!(rings[0].connection, pair.back);
    assert_eq!(rings[0].delay_frames, 1024);
}

#[test]
fn closing_ignores_non_audio_domains() {
    // A Control-domain feedback pair validates and assesses, but
    // its quantum has no frame binding — no audio ring is derived.
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ]
    };
    let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
    let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
    b.connect(&conn(pref(a, ap[1]), pref(c, cp[0])));
    let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
    back.delay = explicit(1024);
    b.connect(&back);
    let spec = b.build();

    let caps =
        FeedbackCapabilities::new().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    let graph = FeedbackValidator::new(caps)
        .validate(&spec)
        .expect("control feedback spec validates");

    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings, Vec::new());
}

#[test]
fn closing_ignores_inter_region_edges() {
    // Two disjoint feedback pairs plus a forward `Explicit` bridge
    // `c→e` between their regions: the bridge is DAG-class and needs
    // no ring — only the two intra-region closing edges derive specs,
    // in connection declaration order.
    let mut b = GraphBuilder::new();
    let first = add_pair(&mut b, EdgeDelay::Zero, explicit(1024));
    let second = add_pair(&mut b, EdgeDelay::Zero, explicit(2048));
    let mut bridge = conn(
        pref(first.c, first.c_ports[1]),
        pref(second.a, second.a_ports[0]),
    );
    bridge.delay = explicit(333);
    b.connect(&bridge);
    let spec = b.build();
    let graph = validate_feedback(&spec);

    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings.len(), 2);
    assert_eq!(rings[0].connection, first.back);
    assert_eq!(rings[0].delay_frames, 1024);
    assert_eq!(rings[1].connection, second.back);
    assert_eq!(rings[1].delay_frames, 2048);
}

#[test]
fn closing_capacity_overflow_is_defined_failure() {
    // `delay_frames + max_frames` beyond `u64` cannot be represented —
    // a defined `CapacityOverflow`, never a saturated capacity that
    // could satisfy a `u64::MAX` budget while the true demand is
    // larger.
    let (spec, _) = pair_spec(EdgeDelay::Zero, explicit(u64::MAX));
    let graph = validate_feedback(&spec);

    let err =
        FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect_err("overflowing capacity must fail");
    assert_eq!(err, FeedbackRingSpecError::CapacityOverflow);
}

#[test]
fn acyclic_spec_derives_no_rings() {
    // No SCCs → no closing edges → empty ring list.
    let chain = common::chain();
    let graph = common::validate(&chain.spec);
    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings, Vec::new());
}

#[test]
fn prepared_plan_carries_empty_feedback_while_path_closed() {
    // The storage field exists ahead of the execution-path slice:
    // an ordinary compiled plan carries the default (empty)
    // `FeedbackPlan`, and the same admitted feedback spec that
    // derives rings still fails compile with the defined delay
    // error — nothing about storage opens execution.
    let chain = common::chain();
    let graph = common::validate(&chain.spec);
    let mut factory = MockFactory::default();
    factory.pending.insert(
        chain.proc,
        Box::new(MockDsp::new(0, 1.0, Arc::new(Mutex::new(vec![])))),
    );
    let registry = BTreeMap::new();
    let allocator = alloc(16);
    let compiled = Compiler::new(config(256))
        .compile(&graph, &mut factory, &registry, &allocator, 1)
        .expect("acyclic chain compiles");
    assert_eq!(compiled.plan.feedback, FeedbackPlan::default());

    let (spec, _) = pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec);
    let mut factory = MockFactory::default();
    let err = Compiler::new(config(256))
        .compile(&graph, &mut factory, &registry, &allocator, 1)
        .err()
        .expect("cyclic spec must not compile");
    assert!(matches!(
        err,
        ruviform_audio::typed::CompileError::UnsupportedEdgeDelay { .. }
    ));
}

#[test]
fn rings_derive_for_a_stable_assessed_graph() {
    // End-to-end contract shape: the same spec that assesses `Stable`
    // yields exactly the ring the plan will allocate — assessment and
    // ring derivation share the region scope.
    let (spec, pair) = pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec);

    // Every member declares a verified bounded contract → Stable.
    let contract = verified_contract();
    let processors = BTreeMap::from([
        (pair.a, ContractDsp { contract }),
        (pair.c, ContractDsp { contract }),
    ]);
    let contract_of = |id: NodeId| {
        processors.get(&id).map_or(
            FeedbackContract::UNSPECIFIED,
            GraphProcessor::feedback_contract,
        )
    };
    let caps = audio_caps();
    let budget = FeedbackResourceBudget::new(4, 8, 8, 1 << 20, 1 << 22);
    let outcome = LoopAssessor::new(caps, budget, MAX_FRAMES).assess(&graph, contract_of);
    let LoopAssessmentOutcome::Assessed { assessments } = outcome else {
        panic!("expected Assessed, got {outcome:?}");
    };
    assert_eq!(assessments.len(), 1);
    assert!(matches!(assessments[0], LoopAssessment::Stable { .. }));

    let rings = FeedbackRingSpec::closing(&graph, MAX_FRAMES).expect("consistent graph");
    assert_eq!(rings.len(), 1);
    assert_eq!(rings[0].connection, pair.back);
    assert_eq!(rings[0].input, pair.a_ports[0]);
}

mod execution {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    use ruviform_audio::typed::{
        ActivationError, AudioFeedbackOptions, AudioLoopDeclaration, CompileError, GraphRuntime,
        LoopLatency, OfflineRenderSupport, RtRuntime,
    };
    use ruviform_graph::ChannelMap;
    use ruviform_media_core::{ClockDomainId, ClockEpochId, EngineFrame};
    #[cfg(debug_assertions)]
    #[global_allocator]
    static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
    const BLOCK: usize = 64;

    /// Two ports prevent confusing signal delay with compensation on the external input.
    struct AddEcho {
        contract: FeedbackContract,
        latency: u32,
    }
    impl GraphProcessor for AddEcho {
        fn feedback_contract(&self) -> FeedbackContract {
            self.contract
        }
        fn latency(&self) -> u32 {
            self.latency
        }
        fn offline_support(&self) -> OfflineRenderSupport {
            OfflineRenderSupport::Verified
        }
        fn process(&mut self, io: &mut NodeIo<'_>, _: &RtContext) {
            let main = io.input(0).unwrap();
            let feedback = io.input(1);
            let mut out = io.output(0).unwrap();
            for ch in 0..2 {
                let dry = main.channel(ch).unwrap();
                let wet = feedback.as_ref().and_then(|p| p.channel(ch));
                for (i, dst) in out.channel_mut(ch).unwrap().iter_mut().enumerate() {
                    *dst = if let Some(wet) = wet {
                        dry[i] + 0.5 * wet[i]
                    } else {
                        dry[i]
                    };
                }
            }
        }
    }

    struct Fixture {
        graph: ValidatedGraph,
        first: NodeId,
        src: PortId,
        sink: PortId,
        options: AudioFeedbackOptions,
    }

    fn fixture(delay: u64, forward: Option<EdgeDelay>, swap: bool) -> Fixture {
        build_loop(delay, forward, swap, false)
    }

    fn build_loop(delay: u64, forward: Option<EdgeDelay>, swap: bool, branched: bool) -> Fixture {
        let mut b = GraphBuilder::new();
        let main = || port(Direction::Input, PortRole::Main, stereo());
        let output = || port(Direction::Output, PortRole::Main, stereo());
        let (src, sp) = b.add_node(&node(NodeKind::Source, vec![output()]));
        let (first, pins) = b.add_node(&node(
            NodeKind::Processor,
            vec![
                main(),
                port(Direction::Input, PortRole::Sidechain, stereo()),
                output(),
            ],
        ));
        let (sink, dst) = b.add_node(&node(NodeKind::Sink, vec![main()]));
        b.connect(&conn(pref(src, sp[0]), pref(first, pins[0])));
        b.connect(&conn(pref(first, pins[2]), pref(sink, dst[0])));
        let from = if let Some(d) = forward {
            let (second, p) = b.add_node(&node(NodeKind::Processor, vec![main(), output()]));
            let mut step = conn(pref(first, pins[2]), pref(second, p[0]));
            step.delay = d;
            b.connect(&step);
            if matches!(d, EdgeDelay::Explicit(_)) {
                let (third, q) = b.add_node(&node(NodeKind::Processor, vec![main(), output()]));
                b.connect(&conn(pref(second, p[1]), pref(third, q[0])));
                pref(third, q[1])
            } else {
                pref(second, p[1])
            }
        } else {
            pref(first, pins[2])
        };
        let mut back = conn(from, pref(first, pins[1]));
        back.delay = explicit(delay);
        if swap {
            back.channel_map = Some(ChannelMap {
                entries: vec![(0, 1), (1, 0)],
            });
        }
        b.connect(&back);
        if branched {
            let mut other = conn(pref(first, pins[2]), pref(first, pins[0]));
            other.delay = explicit(delay);
            b.connect(&other);
        }
        let graph = validate_feedback(&b.build());
        let epoch = ClockEpochId::new(2);
        let options = AudioFeedbackOptions {
            capabilities: audio_caps(),
            budget: FeedbackResourceBudget::new(1, 1, 2, 8192, 16384),
            max_payload_bytes: 65536,
            clock: ClockDomainId::SAMPLE_CLOCK,
            epoch,
            groups: vec![AudioLoopDeclaration {
                members: graph.feedback_sccs()[0].members.clone(),
                epoch,
                latency: LoopLatency::Declared { frames: 7 },
            }],
        };
        Fixture {
            graph,
            first,
            src: sp[0],
            sink: dst[0],
            options,
        }
    }

    impl Fixture {
        fn factory(&self) -> MockFactory {
            let mut factory = MockFactory::default();
            for &id in &self.graph.feedback_sccs()[0].members {
                let mut contract = verified_contract();
                if id != self.first
                    && let FeedbackContract::Declared { ref mut gain, .. } = contract
                {
                    *gain = GainBound::bounded(1.).unwrap();
                }
                factory.pending.insert(
                    id,
                    Box::new(AddEcho {
                        contract,
                        latency: if id == self.first { 3 } else { 4 },
                    }),
                );
            }
            factory
        }

        fn publish(&self, owner: &mut GraphRuntime) {
            let plan = Compiler::new(config(BLOCK))
                .compile_feedback(&self.graph, &mut self.factory(), owner, &self.options)
                .unwrap();
            assert_eq!(plan.plan.total_latency, 7);
            assert_eq!(plan.plan.feedback.rings.len(), 1);
            assert_eq!(plan.plan.feedback.reports.len(), 1);
            assert_eq!(
                plan.plan.feedback.reports[0].latency,
                LoopLatency::Declared { frames: 7 }
            );
            owner.publish(plan).unwrap();
        }

        fn drive(
            &self,
            owner: &mut GraphRuntime,
            rt: &mut RtRuntime,
            start: EngineFrame,
            left: &[f32],
        ) -> Vec<Vec<f32>> {
            let right = [0.; BLOCK];
            assert_no_alloc(|| {
                common::feed(rt, self.src, &[left, &right[..left.len()]]);
                rt.process_at(start, left.len(), &RtContext::mint())
                    .unwrap();
            });
            let output = common::drain(rt, self.sink);
            owner.collect();
            output
        }
    }

    #[test]
    fn actual_self_forward_mapped_loops_match_recurrence() {
        for delay in [64, 65] {
            for forward in [None, Some(EdgeDelay::Zero), Some(explicit(1))] {
                for swap in [false, true] {
                    let fixture = fixture(delay, forward, swap);
                    let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
                    fixture.publish(&mut owner);
                    let lag = usize::try_from(delay).unwrap()
                        + usize::from(matches!(forward, Some(EdgeDelay::Explicit(_))));
                    let mut oracle = [[0f32; 700]; 2];
                    let mut cursor = 0;
                    for frames in [1, 63, 7, 57, 64, 31, 4, 57, 2, 64, 12, 59, 60, 64, 64, 64]
                        .into_iter()
                        .cycle()
                    {
                        let n = frames.min(700 - cursor);
                        let mut input = [0.; BLOCK];
                        for (i, x) in input[..n].iter_mut().enumerate() {
                            let t = cursor + i;
                            if t == 0 || t == 147 {
                                *x = 1.;
                            }
                            for ch in 0..2 {
                                let wet = if t >= lag {
                                    oracle[ch ^ usize::from(swap)][t - lag]
                                } else {
                                    0.
                                };
                                oracle[ch][t] = if ch == 0 { *x } else { 0. } + wet * 0.5;
                            }
                        }
                        let start = EngineFrame::new(fixture.options.epoch, cursor as u64);
                        let actual = fixture.drive(&mut owner, &mut rt, start, &input[..n]);
                        for ch in 0..2 {
                            assert_eq!(
                                &actual[ch][..n],
                                &oracle[ch][cursor..cursor + n],
                                "D={delay}, forward={forward:?}, swap={swap}, offset={cursor}"
                            );
                        }
                        cursor += n;
                        if cursor == 700 {
                            break;
                        }
                    }
                    drop(rt);
                    owner.collect();
                    let stats = owner.status().snapshot();
                    assert_eq!(
                        stats.fault_flags | stats.retire_overflows | stats.plan_retire_overflows,
                        0
                    );
                }
            }
        }
    }

    #[test]
    fn generation_seek_epoch_and_reuse_clear_history() {
        let test = fixture(64, None, false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        test.publish(&mut owner);
        let compiler = Compiler::new(config(BLOCK));
        for (generation, epoch, base) in [(1, 2, 0), (1, 2, 256), (1, 3, 320), (2, 3, 384)] {
            if generation == 2 {
                let mut reuse = MockFactory {
                    reuse: true,
                    ..MockFactory::default()
                };
                let replacement = compiler
                    .compile_feedback(&test.graph, &mut reuse, &owner, &test.options)
                    .unwrap();
                assert!(replacement.installs.is_empty());
                owner.publish(replacement).unwrap();
            }
            let start = EngineFrame::new(ClockEpochId::new(epoch), base);
            let result = test.drive(&mut owner, &mut rt, start, &[1.; 64]);
            assert_eq!(&result[0][..64], &[1.; 64]);
            assert_eq!(owner.status().snapshot().active_generation, generation);
        }
    }

    #[test]
    fn failed_admission_and_queue_pressure_keep_last_good() {
        let base = fixture(64, None, false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 1, 8);
        base.publish(&mut owner);
        base.drive(
            &mut owner,
            &mut rt,
            EngineFrame::new(base.options.epoch, 0),
            &[1.; 64],
        );
        let compiler = Compiler::new(config(BLOCK));
        for case in 0..8 {
            let mut f = fixture(if case == 0 { 63 } else { 64 }, None, false);
            let mut factory = f.factory();
            match case {
                1 => f.options.groups[0].latency = LoopLatency::Undetermined,
                2 => f.options.max_payload_bytes = 1023,
                3 => f.options.groups[0].epoch = ClockEpochId::new(3),
                4 => f.options.budget.max_segments = 0,
                5 => f.options.budget.max_loop_passes = 0,
                6 => f.options.capabilities = FeedbackCapabilities::new(),
                7 => {
                    factory.pending.insert(
                        f.first,
                        Box::new(ContractDsp {
                            contract: FeedbackContract::UNSPECIFIED,
                        }),
                    );
                }
                _ => {}
            }
            let result = compiler.compile_feedback(&f.graph, &mut factory, &owner, &f.options);
            assert!(
                matches!(result, Err(CompileError::Inconsistent { .. })),
                "case {case}"
            );
        }
        let mut limit = base.options.clone();
        limit.max_payload_bytes = 1024;
        let valid = compiler
            .compile_feedback(&base.graph, &mut base.factory(), &owner, &limit)
            .unwrap();
        assert_eq!(valid.plan.feedback.rings[0].capacity_frames, 128);
        let pair = fixture(64, Some(EdgeDelay::Zero), false);
        let over = compiler
            .compile_feedback(&pair.graph, &mut pair.factory(), &owner, &pair.options)
            .unwrap();
        assert!(matches!(
            owner.publish(over),
            Err(ActivationError::CommandChannelFull)
        ));
        assert_eq!(owner.generation(), 1);
        let next = base.drive(
            &mut owner,
            &mut rt,
            EngineFrame::new(base.options.epoch, 64),
            &[0.; 64],
        );
        assert_eq!(&next[0][..64], &[0.5; 64]);
        let mut reuse = MockFactory {
            reuse: true,
            ..Default::default()
        };
        let retried = compiler
            .compile_feedback(&base.graph, &mut reuse, &owner, &base.options)
            .unwrap();
        assert_eq!(retried.plan.generation, 3);
        owner.publish(retried).unwrap();
        base.drive(
            &mut owner,
            &mut rt,
            EngineFrame::new(base.options.epoch, 128),
            &[0.; 64],
        );
        assert_eq!(owner.status().snapshot().stale_commands, 1);
    }

    #[test]
    fn isolated_offline_job_checks_actual_recurrence() {
        use ruviform_audio::render::{
            FeedContext, InputFeeder, PreparedRender, RenderError, TailSpec, TapRenderSpec,
            TapSink, TapSpec, TapView, render_taps,
        };
        use ruviform_audio::typed::Slot;
        use ruviform_audio_core::{ChannelLayout, SampleRate};
        use ruviform_media_core::MediaTime;
        struct Impulse;
        impl InputFeeder for Impulse {
            fn feed(&mut self, _: PortId, ctx: &FeedContext, slot: &mut Slot) {
                for ch in 0..2 {
                    let data = slot.data.channel_mut(ch).unwrap();
                    data[..ctx.frames].fill(0.);
                    if ctx.engine_frame == 0 {
                        data[0] = 1.;
                    }
                }
            }
        }
        #[derive(Default)]
        struct Capture(Vec<f32>);
        impl TapSink for Capture {
            fn write_group(
                &mut self,
                start: MediaTime,
                _: u32,
                taps: &[TapView<'_>],
            ) -> Result<(), RenderError> {
                assert_eq!(usize::try_from(start.value()).unwrap(), self.0.len());
                self.0.extend_from_slice(taps[0].channel(0).unwrap());
                Ok(())
            }
        }
        let mut f = fixture(64, None, false);
        f.options.groups[0].latency = LoopLatency::Declared { frames: 0 };
        let plan = PreparedRender::compile_feedback(
            &f.graph,
            &mut f.factory(),
            config(BLOCK),
            8,
            8,
            &f.options,
        )
        .unwrap();
        let mut sink = Capture::default();
        let taps = [TapSpec {
            port: f.sink,
            layout: ChannelLayout::Stereo,
        }];
        let spec = TapRenderSpec {
            sample_rate: SampleRate::new(48000).unwrap(),
            range_start: 0,
            range_end: 129,
            tail: TailSpec::None,
            job_start: 0,
            job_end: 129,
            block_frames: 19,
            scratch_budget: 152,
            taps: &taps,
        };
        render_taps(
            plan,
            &spec,
            &mut Impulse,
            &mut sink,
            &ruviform_exec::CancellationToken::new(),
        )
        .unwrap();
        let mut expected = [0f32; 129];
        expected[0] = 1.;
        expected[64] = 0.5;
        expected[128] = 0.25;
        assert_eq!(sink.0, expected);
    }

    #[test]
    fn branched_cycles_are_not_proved_by_a_gain_product() {
        let f = build_loop(64, Some(EdgeDelay::Zero), false, true);
        let (owner, _rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let result = Compiler::new(config(BLOCK)).compile_feedback(
            &f.graph,
            &mut f.factory(),
            &owner,
            &f.options,
        );
        assert!(matches!(
            result,
            Err(CompileError::Inconsistent {
                reason: "branched feedback SCC requires a stronger stability proof"
            })
        ));
    }
}
