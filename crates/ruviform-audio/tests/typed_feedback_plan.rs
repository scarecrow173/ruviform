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

    let err = FeedbackRingSpec::closing(&graph, MAX_FRAMES)
        .expect_err("overflowing capacity must fail");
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
