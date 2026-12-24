//! Issue #316 Slice 8 — feedback plan contracts:
//! [`FeedbackRingSpec::closing`] derives the post-producer-feed ring
//! each `Closing` `Explicit` edge needs under block-quantized
//! scheduling, [`FeedbackPlan`] is the storage payload
//! `PreparedPlan::feedback` carries, and the default path keeps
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
fn default_compilation_carries_empty_feedback_and_rejects_nonzero_delays() {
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
    use ruviform_audio::typed::control::{ControlError, ControlLimits, ControlPort};
    use ruviform_audio::typed::mixed::{MixedError, MixedOwner};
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
        offline: OfflineRenderSupport,
    }
    impl GraphProcessor for AddEcho {
        fn feedback_contract(&self) -> FeedbackContract {
            self.contract
        }
        fn latency(&self) -> u32 {
            self.latency
        }
        fn offline_support(&self) -> OfflineRenderSupport {
            self.offline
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

    fn audio_builder(
        delay: u64,
        forward: Option<EdgeDelay>,
        swap: bool,
        branched: bool,
    ) -> (GraphBuilder, NodeId, PortId, PortId) {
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
        (b, first, sp[0], dst[0])
    }

    fn build_loop(delay: u64, forward: Option<EdgeDelay>, swap: bool, branched: bool) -> Fixture {
        let (b, first, src, sink) = audio_builder(delay, forward, swap, branched);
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
            src,
            sink,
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
                        offline: OfflineRenderSupport::Verified,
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

    fn compile_continuity(
        fixture: &Fixture,
        owner: &GraphRuntime,
        retain: impl IntoIterator<Item = ConnectionId>,
        reuse: bool,
    ) -> ruviform_audio::typed::ContinuityCompiledPlan {
        let mut factory = fixture.factory();
        factory.reuse = reuse;
        owner
            .compile_with_delay_continuity(
                &Compiler::new(config(BLOCK)),
                &fixture.graph,
                &mut factory,
                owner.next_generation().unwrap(),
                common::continuity_intent(fixture.graph.spec(), 91, 2, retain),
                Some(&fixture.options),
            )
            .unwrap()
    }

    #[test]
    fn continuity_retains_unchanged_feedback_ring_and_rejects_changed_scc() {
        use ruviform_audio::typed::{DelayContinuityError, PrecommitPublishError};

        let fixture = fixture(64, None, false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let (mut oracle_owner, mut oracle) = GraphRuntime::new(&config(BLOCK), 8, 8);
        for owner in [&mut owner, &mut oracle_owner] {
            let seed = compile_continuity(&fixture, owner, [], false);
            owner
                .publish_with_precommit_retaining_delays(seed, || Ok::<_, ()>(()))
                .unwrap();
        }
        let start = |frame| EngineFrame::new(ClockEpochId::new(2), frame);
        let first = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let second = [0.0; 57];
        for (frame, input) in [(0, first.as_slice()), (7, second.as_slice())] {
            let actual = fixture.drive(&mut owner, &mut rt, start(frame), input);
            let expected = fixture.drive(&mut oracle_owner, &mut oracle, start(frame), input);
            assert_eq!(actual, expected);
        }
        let edge = owner.published_plan().feedback.rings[0].connection;
        let candidate = compile_continuity(&fixture, &owner, [edge], true);
        owner
            .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
            .unwrap();
        // The first echo crosses the exact publication boundary.
        let zero = [0.0; 17];
        let block = fixture.drive(&mut owner, &mut rt, start(64), &zero);
        let oracle_block = fixture.drive(&mut oracle_owner, &mut oracle, start(64), &zero);
        assert_eq!(block, oracle_block);
        assert_eq!(block[0][0].to_bits(), 0.5f32.to_bits());
        assert!(block[0][1..17].iter().all(|v| v.to_bits() == 0));

        let changed = build_loop(64, None, true, false);
        let candidate = compile_continuity(&changed, &owner, [edge], true);
        assert!(matches!(
            owner.publish_with_precommit_retaining_delays(candidate, || -> Result<(), ()> { panic!("changed closing map must refuse before precommit") }),
            Err(PrecommitPublishError::Activation(ActivationError::DelayContinuity(DelayContinuityError::SignalChanged { connection }))) if connection == edge
        ));
        // The untouched recurrence survives rejection.
        let zero = [0.0; 64];
        let actual = fixture.drive(&mut owner, &mut rt, start(81), &zero);
        let expected = fixture.drive(&mut oracle_owner, &mut oracle, start(81), &zero);
        assert_eq!(actual, expected);
        assert_eq!(actual[0][47].to_bits(), 0.25f32.to_bits());

        let mut changed_epoch = build_loop(64, None, false, false);
        changed_epoch.options.epoch = ClockEpochId::new(3);
        for group in &mut changed_epoch.options.groups {
            group.epoch = ClockEpochId::new(3);
        }
        let candidate = compile_continuity(&changed_epoch, &owner, [edge], true);
        assert!(matches!(
            owner.publish_with_precommit_retaining_delays(candidate, || -> Result<(), ()> {
                panic!("changed feedback epoch must refuse")
            }),
            Err(PrecommitPublishError::Activation(
                ActivationError::DelayContinuity(DelayContinuityError::ScopeChanged)
            ))
        ));
    }

    #[test]
    fn feedback_continuity_requires_every_upstream_positive_ring() {
        use ruviform_audio::typed::{DelayContinuityError, PrecommitPublishError};
        let fixture = fixture(64, Some(explicit(1)), false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let seed = compile_continuity(&fixture, &owner, [], false);
        owner
            .publish_with_precommit_retaining_delays(seed, || Ok::<_, ()>(()))
            .unwrap();
        let _ = fixture.drive(
            &mut owner,
            &mut rt,
            EngineFrame::new(ClockEpochId::new(2), 0),
            &[1.0; 64],
        );
        let closing = owner.published_plan().feedback.rings[0].connection;
        let candidate = compile_continuity(&fixture, &owner, [closing], true);
        assert!(matches!(
            owner.publish_with_precommit_retaining_delays(candidate, || -> Result<(), ()> { panic!("partial upstream retention must refuse") }),
            Err(PrecommitPublishError::Activation(ActivationError::DelayContinuity(DelayContinuityError::UpstreamNotRetained { connection, upstream }))) if connection == closing && upstream != closing
        ));
        let all = fixture
            .graph
            .spec()
            .connections()
            .iter()
            .filter(|e| e.delay() != EdgeDelay::Zero)
            .map(ruviform_graph::Connection::id);
        let candidate = compile_continuity(&fixture, &owner, all, true);
        owner
            .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
            .unwrap();
        let _ = fixture.drive(
            &mut owner,
            &mut rt,
            EngineFrame::new(ClockEpochId::new(2), 64),
            &[0.0; 64],
        );
    }

    struct RelocationFixture {
        graph: ValidatedGraph,
        lanes: [(PortId, PortId, NodeId, ConnectionId); 2],
        options: AudioFeedbackOptions,
    }

    impl RelocationFixture {
        fn new(first_closing: bool, remap_second: bool) -> Self {
            let mut builder = GraphBuilder::new();
            let output = || port(Direction::Output, PortRole::Main, stereo());
            let main = || port(Direction::Input, PortRole::Main, stereo());
            let lanes = std::array::from_fn(|index| {
                let (src, sp) = builder.add_node(&node(NodeKind::Source, vec![output()]));
                let (processor, p) = builder.add_node(&node(
                    NodeKind::Processor,
                    vec![
                        main(),
                        port(Direction::Input, PortRole::Sidechain, stereo()),
                        output(),
                    ],
                ));
                let (sink, dp) = builder.add_node(&node(NodeKind::Sink, vec![main()]));
                builder.connect(&conn(pref(src, sp[0]), pref(processor, p[0])));
                builder.connect(&conn(pref(processor, p[2]), pref(sink, dp[0])));
                // Keep IDs and declaration order identical in both graphs.
                // Only the unrelated first loop loses its closing edge.
                let mut back = if index == 0 && !first_closing {
                    conn(pref(src, sp[0]), pref(processor, p[1]))
                } else {
                    let mut edge = conn(pref(processor, p[2]), pref(processor, p[1]));
                    edge.delay = explicit(64);
                    edge
                };
                if index == 1 && remap_second {
                    back.channel_map = Some(ChannelMap {
                        entries: vec![(0, 1), (1, 0)],
                    });
                }
                (sp[0], dp[0], processor, builder.connect(&back))
            });
            let graph = validate_feedback(&builder.build());
            let epoch = ClockEpochId::new(2);
            let options = AudioFeedbackOptions {
                capabilities: audio_caps(),
                budget: FeedbackResourceBudget::new(1, 1, 2, 8192, 16384),
                max_payload_bytes: 65536,
                clock: ClockDomainId::SAMPLE_CLOCK,
                epoch,
                groups: graph
                    .feedback_sccs()
                    .iter()
                    .map(|scc| AudioLoopDeclaration {
                        members: scc.members.clone(),
                        epoch,
                        latency: LoopLatency::Declared { frames: 0 },
                    })
                    .collect(),
            };
            Self {
                graph,
                lanes,
                options,
            }
        }

        fn compile(
            &self,
            owner: &GraphRuntime,
            retain: impl IntoIterator<Item = ConnectionId>,
            reuse: bool,
        ) -> ruviform_audio::typed::ContinuityCompiledPlan {
            let mut factory = MockFactory {
                reuse,
                ..MockFactory::default()
            };
            for &(_, _, id, _) in &self.lanes {
                factory.pending.insert(
                    id,
                    Box::new(AddEcho {
                        contract: verified_contract(),
                        latency: 0,
                        offline: OfflineRenderSupport::Verified,
                    }),
                );
            }
            owner
                .compile_with_delay_continuity(
                    &Compiler::new(config(BLOCK)),
                    &self.graph,
                    &mut factory,
                    owner.next_generation().unwrap(),
                    common::continuity_intent(self.graph.spec(), 91, 2, retain),
                    Some(&self.options),
                )
                .unwrap()
        }

        fn process(
            &self,
            owner: &mut GraphRuntime,
            rt: &mut RtRuntime,
            base: u64,
            frames: usize,
        ) -> [Vec<Vec<f32>>; 2] {
            let mut input = [[[0.0; BLOCK]; 2]; 2];
            if base == 0 {
                input[0][0][0] = 4.0;
                input[0][1][0] = 8.0;
                input[1][0][0] = 1.0;
                input[1][1][0] = 2.0;
            }
            assert_no_alloc(|| {
                for (i, &(src, _, _, _)) in self.lanes.iter().enumerate() {
                    common::feed(rt, src, &[&input[i][0][..frames], &input[i][1][..frames]]);
                }
                rt.process_at(
                    EngineFrame::new(self.options.epoch, base),
                    frames,
                    &RtContext::mint(),
                )
                .unwrap();
            });
            owner.collect();
            let result = self.lanes.map(|(_, sink, _, _)| {
                let mut output = common::drain(rt, sink);
                // Boundary slots have max-frame storage, but only the
                // current callback's frame prefix is defined.
                for plane in &mut output {
                    plane.truncate(frames);
                }
                output
            });
            owner.collect();
            result
        }
    }

    #[test]
    fn continuity_moves_closing_ring_with_exact_stereo_recurrence() {
        use ruviform_audio::typed::{DelayContinuityError, PrecommitPublishError};
        let f = RelocationFixture::new(true, false);
        let moved = RelocationFixture::new(false, false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let (mut oracle_owner, mut oracle) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let edge = f.lanes[1].3;
        for state in [&mut owner, &mut oracle_owner] {
            state
                .publish_with_precommit_retaining_delays(f.compile(state, [], false), || {
                    Ok::<_, ()>(())
                })
                .unwrap();
        }
        assert_eq!(owner.published_plan().feedback.rings[1].connection, edge);
        for (base, n) in [(0, 7), (7, 57)] {
            assert_eq!(
                f.process(&mut owner, &mut rt, base, n),
                f.process(&mut oracle_owner, &mut oracle, base, n)
            );
        }
        let changed = RelocationFixture::new(false, true);
        let candidate = changed.compile(&owner, [edge], true);
        assert!(
            matches!(owner.publish_with_precommit_retaining_delays(candidate, || -> Result<(), ()> {
            panic!("changed closing channel map must reject")
        }), Err(PrecommitPublishError::Activation(ActivationError::DelayContinuity(
            DelayContinuityError::SignalChanged { connection }
        ))) if connection == edge)
        );
        let candidate = moved.compile(&owner, [edge], true);
        assert_eq!(candidate.plan().feedback.rings.len(), 1);
        assert_eq!(candidate.plan().feedback.rings[0].connection, edge);
        owner
            .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
            .unwrap();
        let mut base = 64;
        for (which, n) in [(false, 1), (false, 63), (true, 7), (true, 57), (true, 64)] {
            if base == 128 {
                // Relocate B back from slot 0 to 1. A's newly created
                // closing ring must contain silence, not its old tail.
                let candidate = f.compile(&owner, [edge], true);
                assert_eq!(candidate.plan().feedback.rings[1].connection, edge);
                owner
                    .publish_with_precommit_retaining_delays(candidate, || Ok::<_, ()>(()))
                    .unwrap();
            }
            let target = if which { &f } else { &moved };
            let actual = target.process(&mut owner, &mut rt, base, n);
            let no_edit = f.process(&mut oracle_owner, &mut oracle, base, n);
            assert_eq!(actual[1], no_edit[1]);
            assert!(actual[0].iter().flatten().all(|&x| x.to_bits() == 0));
            for (ch, samples) in actual[1].iter().enumerate() {
                for (i, sample) in samples.iter().enumerate() {
                    let frame = base + u64::try_from(i).unwrap();
                    let amplitude = if ch == 0 { 1.0 } else { 2.0 };
                    let echo = if frame % 64 == 0 {
                        amplitude * [1.0f32, 0.5, 0.25, 0.125][usize::try_from(frame / 64).unwrap()]
                    } else {
                        0.0
                    };
                    assert_eq!(
                        sample.to_bits(),
                        echo.to_bits(),
                        "channel {ch} frame {frame}"
                    );
                }
            }
            base += u64::try_from(n).unwrap();
        }
        assert_eq!(base, 256);
        assert_eq!(owner.status().snapshot().fault_flags, 0);
    }

    #[test]
    fn same_validated_loop_requires_explicit_admission_and_separates_delay_from_latency() {
        let fixture = fixture(64, Some(explicit(1)), false);
        assert!(!fixture.graph.is_node_dag());
        let compiler = Compiler::new(config(BLOCK));
        let (owner, _rt) = GraphRuntime::new(&config(BLOCK), 8, 8);
        let mut factory = fixture.factory();
        let standard = compiler.compile(
            &fixture.graph,
            &mut factory,
            owner.registry(),
            owner.allocator(),
            1,
        );
        assert!(matches!(
            standard,
            Err(CompileError::UnsupportedEdgeDelay { .. })
        ));

        let plan = compiler
            .compile_feedback(&fixture.graph, &mut factory, &owner, &fixture.options)
            .unwrap()
            .plan;
        assert_eq!(plan.feedback.reports.len(), 1);
        assert_eq!(plan.feedback.rings.len(), 1);
        assert_eq!(plan.feedback.rings[0].delay_frames, 64);
        assert_eq!(plan.delays[0].delay, 64);
        assert!(plan.delays[1..].iter().any(|d| d.delay == 1));
        assert_eq!(plan.total_latency, 7);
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
    fn offline_rejects_each_unverified_feedback_member_even_if_stable() {
        use ruviform_audio::render::{PreflightError, PreparedRender, RenderError};
        let f = fixture(64, Some(EdgeDelay::Zero), false);
        for &member in &f.options.groups[0].members {
            for claim in [
                OfflineRenderSupport::Unknown,
                OfflineRenderSupport::Declared,
            ] {
                let mut factory = f.factory();
                factory.pending.insert(
                    member,
                    Box::new(AddEcho {
                        latency: if member == f.first { 3 } else { 4 },
                        contract: verified_contract(),
                        offline: claim,
                    }),
                );
                let result = PreparedRender::compile_feedback(
                    &f.graph,
                    &mut factory,
                    config(BLOCK),
                    8,
                    8,
                    &f.options,
                );
                assert!(matches!(result, Err(RenderError::Preflight(
                    PreflightError::OfflineUnsupported{node,support}
                )) if node == member && support == claim));
            }
        }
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
    fn mixed_fixture() -> (Fixture, GraphSpec, [ControlPort; 2], [NodeId; 2]) {
        let mut base = fixture(64, Some(EdgeDelay::Zero), false);
        let (mut builder, _, _, _) = audio_builder(64, Some(EdgeDelay::Zero), false, false);
        let control = || {
            node(
                NodeKind::Processor,
                vec![
                    port(Direction::Input, PortRole::Main, PortFormat::Control),
                    port(Direction::Output, PortRole::Main, PortFormat::Control),
                ],
            )
        };
        let (a, p) = builder.add_node(&control());
        let (c, q) = builder.add_node(&control());
        builder.connect(&conn(pref(a, p[1]), pref(c, q[0])));
        let mut back = conn(pref(c, q[1]), pref(a, p[0]));
        back.delay = explicit(16);
        builder.connect(&back);
        base.options.capabilities =
            audio_caps().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
        let ports = [p[0], q[0]].map(|input| ControlPort {
            input,
            clock: ClockDomainId::SAMPLE_CLOCK,
            origin: EngineFrame::new(base.options.epoch, 0),
            frames_per_tick: 4,
            initial: 0.,
        });
        (base, builder.build(), ports, [a, c])
    }

    const LIMITS: ControlLimits = ControlLimits {
        max_frames: 64,
        max_nodes: 2,
        max_connections: 2,
        max_history_bytes: 64,
    };

    #[test]
    fn rt_fb_d_one_handoff_and_independent_echoes() {
        let (f, spec, ports, ids) = mixed_fixture();
        let (mut owner, mut rt) = MixedOwner::new(config(BLOCK));
        let at = |n| EngineFrame::new(f.options.epoch, n);
        let first = owner
            .publish(&spec, &mut f.factory(), &f.options, &ports, LIMITS)
            .unwrap();
        assert_eq!(first.get(), 1);
        assert_eq!(rt.generation(), None);
        assert!(matches!(
            owner.publish(&spec, &mut f.factory(), &f.options, &ports, LIMITS),
            Err(MixedError::Busy)
        ));
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(first));
        assert_eq!(rt.control_nodes(), Some(ids.as_slice()));
        let ctx = RtContext::mint();
        let mut cursor = 0;
        let mut ticks = 0;
        let mut audio = [0f32; 136];
        let mut held = [0f32; 136];
        for n in [3usize, 14, 2, 35, 17, 51, 14] {
            // Reject each invalid edit without splitting publication or resetting
            // the already sounding independent loops.
            if cursor == 17 {
                for caps in [
                    FeedbackCapabilities::new(),
                    audio_caps(),
                    FeedbackCapabilities::new()
                        .permit(SignalDomain::Control, FeedbackClass::ControlModulation),
                ] {
                    let mut opts = f.options.clone();
                    opts.capabilities = caps;
                    assert!(matches!(
                        owner.publish(&spec, &mut f.factory(), &opts, &ports, LIMITS),
                        Err(MixedError::Capability)
                    ));
                }
                let small = ControlLimits {
                    max_history_bytes: 63,
                    ..LIMITS
                };
                assert!(matches!(
                    owner.publish(&spec, &mut f.factory(), &f.options, &ports, small),
                    Err(MixedError::Control(ControlError::Budget))
                ));
                let mut opts = f.options.clone();
                opts.max_payload_bytes = 0;
                assert!(matches!(
                    owner.publish(&spec, &mut f.factory(), &opts, &ports, LIMITS),
                    Err(MixedError::Audio(_))
                ));
                let mut wrong = ports;
                wrong[0].origin = EngineFrame::new(ClockEpochId::new(9), 0);
                assert!(matches!(
                    owner.publish(&spec, &mut f.factory(), &f.options, &wrong, LIMITS),
                    Err(MixedError::Control(ControlError::Clock))
                ));
            }
            assert_no_alloc(|| {
                assert_eq!(rt.activate(), Some(first));
                {
                    let mut slot = rt.input_writer(f.src, n).unwrap();
                    for ch in 0..2 {
                        let x = &mut slot.data.channel_mut(ch).unwrap()[..n];
                        x.fill(0.);
                        if cursor == 0 && ch == 0 {
                            x[0] = 1.;
                        }
                    }
                }
                ticks += rt
                    .process_at(
                        at(cursor as u64),
                        u32::try_from(n).unwrap(),
                        &ctx,
                        |id, tick, input| {
                            if id == ids[0] {
                                if tick == 0 { 1. } else { input * 0.5 }
                            } else {
                                input
                            }
                        },
                        |pos, values| {
                            assert_eq!(values[0].to_bits(), values[1].to_bits());
                            held[usize::try_from(pos.frame()).unwrap()] = values[0];
                        },
                    )
                    .unwrap();
                let out = rt.output_reader(f.sink).unwrap();
                audio[cursor..cursor + n].copy_from_slice(&out.data.channel(0).unwrap()[..n]);
                assert_eq!(&out.data.channel(1).unwrap()[..n], &[0.; 64][..n]);
            });
            cursor += n;
        }
        assert_eq!(ticks, 34);
        for i in 0..136 {
            let amplitude = [1f32, 0.5, 0.25][i / 64];
            let echo = if i % 64 == 0 { amplitude } else { 0. };
            let expected_control = if i % 64 < 4 { amplitude } else { 0. };
            assert_eq!(audio[i].to_bits(), echo.to_bits());
            assert_eq!(held[i].to_bits(), expected_control.to_bits());
        }
    }

    #[test]
    fn rt_fb_d_reset_fault_and_bounded_retirement() {
        let (f, spec, ports, _) = mixed_fixture();
        let (mut owner, mut rt) = MixedOwner::new(config(BLOCK));
        let limits = ControlLimits {
            max_history_bytes: 65,
            ..LIMITS
        };
        let publish = |owner: &mut MixedOwner| {
            owner
                .publish(&spec, &mut f.factory(), &f.options, &ports, limits)
                .unwrap()
        };
        let first = publish(&mut owner);
        let origin = ports[0].origin;
        let changed = EngineFrame::new(ClockEpochId::new(9), 64);
        let ctx = RtContext::mint();
        assert_no_alloc(|| {
            assert_eq!(rt.activate(), Some(first));
            let mut slot = rt.input_writer(f.src, BLOCK).unwrap();
            slot.data.channel_mut(0).unwrap().fill(1.);
            slot.data.channel_mut(1).unwrap().fill(1.);
            drop(slot);
            assert_eq!(
                rt.process_at(origin, 64, &ctx, |_, _, _| 1., |_, _| {})
                    .unwrap(),
                16
            );
            assert!(matches!(
                rt.process_at(changed, 64, &ctx, |_, _, _| 0., |_, _| {}),
                Err(MixedError::Control(ControlError::Discontinuity))
            ));
            rt.reset(changed).unwrap();
            assert!(matches!(
                rt.process_at(changed, 64, &ctx, |_, _, _| f32::NAN, |_, _| {}),
                Err(MixedError::Control(ControlError::Nonfinite))
            ));
            assert!(matches!(
                rt.process_at(changed, 64, &ctx, |_, _, _| 0., |_, _| {}),
                Err(MixedError::Control(ControlError::Discontinuity))
            ));
            rt.reset(changed).unwrap();
            let mut slot = rt.input_writer(f.src, BLOCK).unwrap();
            slot.data.channel_mut(0).unwrap().fill(0.);
            slot.data.channel_mut(1).unwrap().fill(0.);
            drop(slot);
            assert_eq!(
                rt.process_at(
                    changed,
                    64,
                    &ctx,
                    |_, _, x| x,
                    |_, y| assert_eq!(y, &[0., 0.])
                )
                .unwrap(),
                16
            );
            assert_eq!(
                &rt.output_reader(f.sink).unwrap().data.channel(0).unwrap()[..BLOCK],
                &[0.; BLOCK]
            );
        });
        let second = publish(&mut owner);
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(second));
        let third = publish(&mut owner);
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(third));
        let fourth = publish(&mut owner);
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(third));
        assert!(owner.collect());
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(fourth));
        assert!(owner.collect());
        assert_eq!(assert_no_alloc(|| rt.activate()), Some(fourth));
        assert!(owner.collect());
        assert!(!owner.collect());
    }
    // Synthetic plugin: the declared seven frames are real DSP latency,
    // not a second contribution of the 64-frame closing signal delay.
    struct LatentEcho {
        history: [[f32; 7]; 2],
        cursor: usize,
    }
    impl GraphProcessor for LatentEcho {
        fn latency(&self) -> u32 {
            7
        }
        fn feedback_contract(&self) -> FeedbackContract {
            verified_contract()
        }
        fn process(&mut self, io: &mut NodeIo<'_>, _: &RtContext) {
            let dry = io.input(0).unwrap();
            let wet = io.input(1).unwrap();
            let frames = io.frames();
            let mut out = io.output(0).unwrap();
            for (ch, history) in self.history.iter_mut().enumerate() {
                let input = dry.channel(ch).unwrap();
                let feedback = wet.channel(ch).unwrap();
                for (i, y) in out.channel_mut(ch).unwrap().iter_mut().enumerate() {
                    let slot = &mut history[(self.cursor + i) % 7];
                    *y = *slot;
                    *slot = input[i] + 0.5 * feedback[i];
                }
            }
            self.cursor = (self.cursor + frames) % 7;
        }
    }

    #[test]
    fn rt_feedback_plugin_latency_and_dry_fan_in_are_independent_of_signal_delay() {
        let mut f = fixture(64, None, false);
        let (mut b, first, src, sink) = audio_builder(64, None, false, false);
        let source_id = f.graph.spec().port(src).unwrap().owner();
        let sink_id = f.graph.spec().port(sink).unwrap().owner();
        b.connect(&conn(pref(source_id, src), pref(sink_id, sink)));
        f.graph = validate_feedback(&b.build());
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 2, 2);
        let mut factory = MockFactory::default();
        factory.pending.insert(
            first,
            Box::new(LatentEcho {
                history: [[0.; 7]; 2],
                cursor: 0,
            }),
        );
        let compiled = Compiler::new(config(BLOCK))
            .compile_feedback(&f.graph, &mut factory, &owner, &f.options)
            .unwrap();
        assert_eq!(compiled.plan.total_latency, 7);
        assert_eq!(
            compiled
                .plan
                .delays
                .iter()
                .map(|d| d.delay)
                .collect::<Vec<_>>(),
            [64, 7]
        );
        owner.publish(compiled).unwrap();
        let mut offset = 0;
        let mut reference = [0f32; 256];
        for i in 7..reference.len() {
            reference[i] = if i == 7 {
                1.
            } else if i >= 71 {
                0.5 * reference[i - 71]
            } else {
                0.
            };
        }
        for n in [3, 57, 17, 1, 63, 64, 51] {
            let mut dry = [0.; BLOCK];
            if offset == 0 {
                dry[0] = 1.;
            }
            let got = f.drive(
                &mut owner,
                &mut rt,
                EngineFrame::new(f.options.epoch, offset as u64),
                &dry[..n],
            );
            for i in 0..n {
                let expected = reference[offset + i] + if offset + i == 7 { 1. } else { 0. };
                assert_eq!(got[0][i].to_bits(), expected.to_bits());
                assert_eq!(got[1][i].to_bits(), 0);
            }
            offset += n;
        }
        assert_eq!(offset, reference.len());
        assert_eq!(owner.status().snapshot().fault_flags, 0);
    }

    #[test]
    fn rt_feedback_retire_pressure_counts_without_crossing_generations() {
        use ruviform_audio::typed::RuntimeFault;
        let f = fixture(64, None, false);
        let (mut owner, mut rt) = GraphRuntime::new(&config(BLOCK), 1, 1);
        for generation in 1..=6 {
            f.publish(&mut owner);
            assert_no_alloc(|| {
                let input = if generation == 1 { 1. } else { 0. };
                common::feed(&mut rt, f.src, &[&[input; BLOCK], &[0.; BLOCK]]);
                rt.process(BLOCK, &RtContext::mint()).unwrap();
                let out = rt.output_reader(f.sink).unwrap();
                assert_eq!(&out.data.channel(0).unwrap()[..BLOCK], &[input; BLOCK]);
            });
            assert_eq!(owner.generation(), generation);
            assert_eq!(owner.status().snapshot().active_generation, generation);
        }
        owner.collect();
        let s = owner.status().snapshot();
        assert_eq!(s.retire_overflows, 1); // five replacements, four retire slots
        assert_eq!(s.plan_retire_overflows, 14); // 6 × 3 guards, four retire slots
        assert_eq!(s.stale_commands, 0);
        assert_eq!(
            s.fault_flags,
            RuntimeFault::RetireOverflow as u64 | RuntimeFault::PlanRetireOverflow as u64
        );
    }
}
