//! Issue #316 — `LoopAssessor` decision-matrix evidence: an
//! admissible explicit-delay cyclic spec yields per-SCC
//! `LoopAssessment`s as pure analysis, while the compile path keeps
//! rejecting every non-zero-delay edge (`UnsupportedEdgeDelay`).

mod common;

use std::collections::BTreeMap;

use common::{MockFactory, alloc, config, conn, node, port, pref, stereo};
use ruviform_audio::typed::{
    ClipKind, ClippingPolicy, CompileError, Compiler, FeedbackContract, FeedbackResourceBudget,
    GainBound, GraphProcessor, LoopAssessment, LoopAssessmentOutcome, LoopAssessor,
    LoopDecisionReason, LoopLatency, NodeIo, StabilityClaim, StabilityScope,
};
use ruviform_graph::{
    DelayAmount, Direction, EdgeDelay, FeedbackCapabilities, FeedbackClass, FeedbackValidator,
    GraphBuilder, GraphSpec, NodeId, NodeKind, PortFormat, PortRole, SignalDomain, ValidatedGraph,
    Validator,
};
use ruviform_rt::RtContext;

// ---------- fixtures ----------

/// Two processors `a`, `c` wired `a.out → c.in` (`fwd_delay`) and
/// `c.out → a.in` (`fb_delay`) — returns the spec and member ids.
fn feedback_pair_spec(fwd_delay: EdgeDelay, fb_delay: EdgeDelay) -> (GraphSpec, NodeId, NodeId) {
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
    let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
    let mut fwd = conn(pref(a, ap[1]), pref(c, cp[0]));
    fwd.delay = fwd_delay;
    b.connect(&fwd);
    let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
    back.delay = fb_delay;
    b.connect(&back);
    (b.build(), a, c)
}

/// Control-domain pair — same shape, `PortFormat::Control` ports.
fn control_pair_spec() -> (GraphSpec, NodeId, NodeId) {
    control_pair_delay(explicit(8))
}

fn control_pair_delay(delay: EdgeDelay) -> (GraphSpec, NodeId, NodeId) {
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
    back.delay = delay;
    b.connect(&back);
    (b.build(), a, c)
}

fn explicit(quanta: u64) -> EdgeDelay {
    EdgeDelay::Explicit(DelayAmount::new(quanta).expect("test quanta >= 1"))
}

fn audio_caps() -> FeedbackCapabilities {
    FeedbackCapabilities::new().permit(SignalDomain::Audio, FeedbackClass::DspFeedback)
}

fn validate_feedback(spec: &GraphSpec, caps: &FeedbackCapabilities) -> ValidatedGraph {
    FeedbackValidator::new(caps.clone())
        .validate(spec)
        .expect("fixture feedback spec validates")
}

/// Generous bounds — individual tests tighten the field under test.
fn budget() -> FeedbackResourceBudget {
    FeedbackResourceBudget::new(4, 8, 8, 1 << 20, 1 << 22)
}

const MAX_FRAMES: u64 = 512;

fn assessor(caps: FeedbackCapabilities) -> LoopAssessor {
    LoopAssessor::new(caps, budget(), MAX_FRAMES)
}

fn declared(
    class: FeedbackClass,
    gain: GainBound,
    clipping: ClippingPolicy,
    stability: StabilityClaim,
) -> FeedbackContract {
    FeedbackContract::Declared {
        class,
        gain,
        clipping,
        stability,
    }
}

/// Fully declared, verified DSP-feedback contract with a bounded gain.
fn verified(gain: f32) -> FeedbackContract {
    declared(
        FeedbackClass::DspFeedback,
        GainBound::bounded(gain).expect("test gain is a valid bound"),
        ClippingPolicy::Defined {
            kind: ClipKind::Soft,
        },
        StabilityClaim::Verified {
            scope: StabilityScope { id: 1 },
        },
    )
}

/// Fully verified contract carrying an arbitrary gain bound.
fn verified_gain(gain: GainBound) -> FeedbackContract {
    declared(
        FeedbackClass::DspFeedback,
        gain,
        ClippingPolicy::None,
        StabilityClaim::Verified {
            scope: StabilityScope { id: 1 },
        },
    )
}

fn lookup(
    contracts: &BTreeMap<NodeId, FeedbackContract>,
) -> impl Fn(NodeId) -> FeedbackContract + '_ {
    move |id| {
        contracts
            .get(&id)
            .copied()
            .unwrap_or(FeedbackContract::UNSPECIFIED)
    }
}

fn assessed(outcome: LoopAssessmentOutcome) -> Vec<LoopAssessment> {
    match outcome {
        LoopAssessmentOutcome::Assessed { assessments } => assessments,
        other => panic!("expected Assessed, got {other:?}"),
    }
}

fn stable_report(assessment: &LoopAssessment) -> &ruviform_audio::typed::LoopReport {
    match assessment {
        LoopAssessment::Stable { report } => report,
        other => panic!("expected Stable, got {other:?}"),
    }
}

// ---------- verdict matrix ----------

#[test]
fn assess_fully_declared_pair_is_stable_with_composed_report() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.25))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    assert_eq!(assessments.len(), 1);
    let report = stable_report(&assessments[0]);
    let mut members = vec![a, c];
    members.sort_unstable();
    assert_eq!(report.members, members);
    assert_eq!(report.domain, SignalDomain::Audio);
    assert_eq!(report.class, FeedbackClass::DspFeedback);
    assert_eq!(report.min_explicit_quanta, 1024);
    // Provisional product composition: 0.5 * 0.25.
    assert_eq!(
        report.gain,
        GainBound::bounded(0.125).expect("0.125 is valid")
    );
    assert_eq!(report.latency, LoopLatency::Undetermined);
}

#[test]
fn assess_unspecified_member_requires_user_decision() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    // Only `a` declares — `c` resolves to the trait default
    // (`Unspecified`), which can never read as stable.
    let contracts = BTreeMap::from([(a, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::RequiresUserDecision { report, reasons } => {
            assert_eq!(reasons.len(), 1);
            assert!(matches!(
                reasons[0],
                LoopDecisionReason::ContractUnspecified { node } if node == c
            ));
            // An unproven member collapses the composed gain bound.
            assert_eq!(report.gain, GainBound::Unbounded);
            assert_eq!(report.class, FeedbackClass::DspFeedback);
        }
        other => panic!("expected RequiresUserDecision, got {other:?}"),
    }
}

#[test]
fn assess_unverified_declarations_require_user_decision() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([
        (
            a,
            declared(
                FeedbackClass::DspFeedback,
                GainBound::ParameterDependent,
                ClippingPolicy::Undeclared,
                StabilityClaim::Declared,
            ),
        ),
        (
            c,
            declared(
                FeedbackClass::DspFeedback,
                GainBound::Unbounded,
                ClippingPolicy::None,
                StabilityClaim::Unknown,
            ),
        ),
    ]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::RequiresUserDecision { report, reasons } => {
            // Deterministic per-member order (sorted NodeId), fields
            // in gain → stability → clipping sequence.
            assert_eq!(reasons.len(), 5);
            assert!(matches!(
                reasons[0],
                LoopDecisionReason::GainParameterDependent { node } if node == a
            ));
            assert!(matches!(
                reasons[1],
                LoopDecisionReason::StabilityUnverified { node } if node == a
            ));
            assert!(matches!(
                reasons[2],
                LoopDecisionReason::ClippingUndeclared { node } if node == a
            ));
            assert!(matches!(
                reasons[3],
                LoopDecisionReason::GainUnbounded { node } if node == c
            ));
            assert!(matches!(
                reasons[4],
                LoopDecisionReason::StabilityUnverified { node } if node == c
            ));
            // Any unbounded member collapses the composed bound.
            assert_eq!(report.gain, GainBound::Unbounded);
        }
        other => panic!("expected RequiresUserDecision, got {other:?}"),
    }
}

#[test]
fn assess_parameter_dependent_gain_keeps_tri_state() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([
        (
            a,
            declared(
                FeedbackClass::DspFeedback,
                GainBound::ParameterDependent,
                ClippingPolicy::Defined {
                    kind: ClipKind::Hard,
                },
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 7 },
                },
            ),
        ),
        (c, verified(0.5)),
    ]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::RequiresUserDecision { report, reasons } => {
            assert_eq!(reasons.len(), 1);
            assert!(matches!(
                reasons[0],
                LoopDecisionReason::GainParameterDependent { node } if node == a
            ));
            assert_eq!(report.gain, GainBound::ParameterDependent);
        }
        other => panic!("expected RequiresUserDecision, got {other:?}"),
    }
}

#[test]
fn assess_gain_composition_overflow_requires_user_decision() {
    // Every member declares a finite `Bounded` gain, but the product
    // overflows the representable `f32` bound — the composed gain is
    // `Unbounded` and the loop must never read as `Stable`.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let huge = GainBound::bounded(f32::MAX).expect("f32::MAX is a valid bound");
    let contracts = BTreeMap::from([(a, verified_gain(huge)), (c, verified_gain(huge))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::RequiresUserDecision { report, reasons } => {
            assert_eq!(reasons.len(), 1);
            assert!(matches!(
                reasons[0],
                LoopDecisionReason::GainCompositionOverflow
            ));
            assert_eq!(report.gain, GainBound::Unbounded);
        }
        other => panic!("expected RequiresUserDecision, got {other:?}"),
    }

    // Boundary contrast: a product that still fits `f32::MAX` stays
    // `Stable` — the gate is representability, not magnitude.
    let contracts_fit = BTreeMap::from([
        (a, verified_gain(huge)),
        (
            c,
            verified_gain(GainBound::bounded(1.0).expect("1.0 is valid")),
        ),
    ]);
    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts_fit)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.gain, huge);
}

#[test]
fn assess_inconsistent_member_classes_unsupported() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    // Same Audio-domain SCC, but members declare different classes —
    // a mixed-class loop cannot be assessed as one safety domain.
    let contracts = BTreeMap::from([
        (
            a,
            declared(
                FeedbackClass::DspFeedback,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
        (
            c,
            declared(
                FeedbackClass::ControlModulation,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
    ]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(
                *reason,
                "feedback loop members declare inconsistent classes"
            );
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn assess_declared_class_is_rechecked_against_capabilities() {
    // Both members declare `ControlModulation` on Audio ports. The
    // validator admitted the SCC under the *canonical*
    // `(Audio, DspFeedback)` pair; the assessor must re-check the
    // declared pair — `(Audio, ControlModulation)` is not permitted.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let caps = audio_caps();
    let graph = validate_feedback(&spec, &caps);
    let contracts = BTreeMap::from([
        (
            a,
            declared(
                FeedbackClass::ControlModulation,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
        (
            c,
            declared(
                FeedbackClass::ControlModulation,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
    ]);

    let assessments = assessed(assessor(caps.clone()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(
                *reason,
                "declared feedback class is not permitted for the domain"
            );
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }

    // Permitting the declared pair as well admits the same loop —
    // and the report records the *declared* class, not the canonical.
    let caps_both = caps.permit(SignalDomain::Audio, FeedbackClass::ControlModulation);
    let graph_both = validate_feedback(&spec, &caps_both);
    let assessments = assessed(assessor(caps_both).assess(&graph_both, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.class, FeedbackClass::ControlModulation);
}

#[test]
fn assess_non_audio_domain_is_unsupported() {
    // Control-domain pair, `(Control, ControlModulation)` permitted,
    // fully verified contracts — the domain quantum still has no
    // frame binding (design doc D2), so `Unsupported` is the honest
    // answer, never `Stable`.
    let (spec, a, c) = control_pair_spec();
    let caps =
        FeedbackCapabilities::new().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    let graph = validate_feedback(&spec, &caps);
    assert_eq!(graph.feedback_sccs().len(), 1);
    let contracts = BTreeMap::from([
        (
            a,
            declared(
                FeedbackClass::ControlModulation,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
        (
            c,
            declared(
                FeedbackClass::ControlModulation,
                GainBound::bounded(0.5).expect("valid"),
                ClippingPolicy::None,
                StabilityClaim::Verified {
                    scope: StabilityScope { id: 1 },
                },
            ),
        ),
    ]);

    let assessments = assessed(assessor(caps).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(*reason, "feedback domain has no bound delay quantum");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

// ---------- scheduling-quantum gate (ADR D2/D3) ----------

#[test]
fn assess_closing_edge_below_quantum_is_unsupported() {
    // `c→a` is the region's closing edge; `Explicit(256) < max_frames`
    // cannot be honored by block-quantized scheduling — a defined
    // `Unsupported` even with fully verified contracts (the gate
    // precedes contract evaluation).
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(256));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(*reason, "feedback delay below the block scheduling quantum");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn assess_closing_edge_at_quantum_boundary_is_allowed() {
    // `quanta == max_frames` meets the quantum exactly — the boundary
    // is inclusive (`quanta >= max_frames`, ADR D3).
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(MAX_FRAMES));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.min_explicit_quanta, MAX_FRAMES);
}

#[test]
fn assess_forward_edge_keeps_sub_block_quanta() {
    // Both edges `Explicit`: with no bound-domain zero edge the
    // intra-region order falls back to `NodeId`, so `a→c` is the
    // forward edge and `c→a` closes. The forward edge's `Explicit(8)`
    // stays sub-block — forward edges honor any `quanta >= 1`.
    let (spec, a, c) = feedback_pair_spec(explicit(8), explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.min_explicit_quanta, 8);
}

#[test]
fn assess_forward_edge_minimum_quanta_is_allowed() {
    // The tightest forward case: `DelayAmount`'s minimum `quanta = 1`
    // on the forward edge still passes the gate — the quantum bound
    // applies to closing edges only.
    let (spec, a, c) = feedback_pair_spec(explicit(1), explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.min_explicit_quanta, 1);
}

#[test]
fn assess_self_loop_below_quantum_is_unsupported() {
    // A self-loop is trivially closing (`pos(from) == pos(to)`), so
    // the same quantum gate applies.
    let mut b = GraphBuilder::new();
    let (a, ap) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let mut d = conn(pref(a, ap[1]), pref(a, ap[0]));
    d.delay = explicit(256);
    b.connect(&d);
    let spec = b.build();
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.9))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(*reason, "feedback delay below the block scheduling quantum");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

/// Audio SCC `{a,c}` plus node `d` in the same node-level region via
/// Control edges; `d→a` carries an Audio `Explicit` edge whose
/// quanta the caller chooses. Region order is `[a,c,d]`, so `d→a`
/// is always the closing edge — and `d` is never an SCC member.
fn region_edge_spec(d_quanta: u64) -> (GraphSpec, NodeId, NodeId) {
    let mut b = GraphBuilder::new();
    let mixed = |extra_audio_in: bool| {
        let mut ports = vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ];
        if extra_audio_in {
            ports.push(port(Direction::Input, PortRole::Main, stereo()));
        }
        ports
    };
    let (a, ap) = b.add_node(&node(NodeKind::Processor, mixed(true)));
    let (c, cp) = b.add_node(&node(NodeKind::Processor, mixed(false)));
    let (d, dp) = b.add_node(&node(NodeKind::Processor, mixed(false)));
    // Audio SCC {a,c}: a→c zero, c→a explicit(1024).
    b.connect(&conn(pref(a, ap[1]), pref(c, cp[0])));
    let mut ca = conn(pref(c, cp[1]), pref(a, ap[0]));
    ca.delay = explicit(1024);
    b.connect(&ca);
    // Control reachability pulls `d` into the same node-level region.
    b.connect(&conn(pref(c, cp[3]), pref(d, dp[2])));
    b.connect(&conn(pref(d, dp[3]), pref(a, ap[2])));
    // The tested edge: d→a Audio explicit — closing, non-member.
    let mut da = conn(pref(d, dp[1]), pref(a, ap[4]));
    da.delay = explicit(d_quanta);
    b.connect(&da);
    (b.build(), a, c)
}

#[test]
fn assess_region_closing_edge_outside_scc_members_gates() {
    // The gate's scope is the SCC's whole schedule region, not just
    // SCC membership: `d→a` closes the region below the quantum, so
    // the assessed `{a,c}` loop reports `Unsupported` even though
    // `d` is not a member. Raising the same edge to the quantum
    // restores `Stable` — the verdict tracks the edge, not the
    // fixture.
    let (spec, a, c) = region_edge_spec(64);
    let graph = validate_feedback(&spec, &audio_caps());
    assert_eq!(graph.feedback_sccs().len(), 1);
    assert_eq!(graph.feedback_sccs()[0].members, {
        let mut members = vec![a, c];
        members.sort_unstable();
        members
    });
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::Unsupported { reason } => {
            assert_eq!(*reason, "feedback delay below the block scheduling quantum");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }

    let (spec, a, c) = region_edge_spec(MAX_FRAMES);
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);
    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    assert!(
        assessments
            .iter()
            .all(|a| matches!(a, LoopAssessment::Stable { .. }))
    );
}

#[test]
fn assess_quantum_gate_is_per_region() {
    // Two disjoint pairs in separate regions: the sub-quantum
    // closing edge gates only its own loop — the other SCC still
    // assesses `Stable`.
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let mut members = Vec::new();
    for quanta in [1024u64, 256] {
        let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
        let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
        b.connect(&conn(pref(a, ap[1]), pref(c, cp[0])));
        let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
        back.delay = explicit(quanta);
        b.connect(&back);
        members.push((a, c));
    }
    let spec = b.build();
    let graph = validate_feedback(&spec, &audio_caps());
    assert_eq!(graph.feedback_sccs().len(), 2);
    let contracts: BTreeMap<NodeId, FeedbackContract> = members
        .iter()
        .flat_map(|&(a, c)| [(a, verified(0.5)), (c, verified(0.5))])
        .collect();

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    assert_eq!(assessments.len(), 2);
    let stable = assessments
        .iter()
        .filter(|a| matches!(a, LoopAssessment::Stable { .. }))
        .count();
    let gated = assessments
        .iter()
        .filter(|a| {
            matches!(
                a,
                LoopAssessment::Unsupported { reason }
                    if *reason == "feedback delay below the block scheduling quantum"
            )
        })
        .count();
    assert_eq!((stable, gated), (1, 1));
}

// ---------- budget enforcement ----------

#[test]
fn assess_plan_budget_max_loops() {
    // Two disjoint audio feedback pairs → two admissible SCCs.
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let mut members = Vec::new();
    for _ in 0..2 {
        let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
        let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
        b.connect(&conn(pref(a, ap[1]), pref(c, cp[0])));
        let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
        back.delay = explicit(1024);
        b.connect(&back);
        members.push((a, c));
    }
    let spec = b.build();
    let graph = validate_feedback(&spec, &audio_caps());
    assert_eq!(graph.feedback_sccs().len(), 2);

    let contracts: BTreeMap<NodeId, FeedbackContract> = members
        .iter()
        .flat_map(|&(a, c)| [(a, verified(0.5)), (c, verified(0.5))])
        .collect();

    // max_loops = 1 → plan-level defined failure, no per-loop claims.
    let tight = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 1, 1 << 20, 1 << 22),
        MAX_FRAMES,
    );
    let outcome = tight.assess(&graph, lookup(&contracts));
    match outcome {
        LoopAssessmentOutcome::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(needed, 2);
            assert_eq!(max, 1);
        }
        other => panic!("expected plan-level ResourceBudgetExceeded, got {other:?}"),
    }

    // max_loops = 2 → both loops assess independently.
    let fits = assessor(audio_caps());
    let assessments = assessed(fits.assess(&graph, lookup(&contracts)));
    assert_eq!(assessments.len(), 2);
    assert!(
        assessments
            .iter()
            .all(|a| matches!(a, LoopAssessment::Stable { .. }))
    );
}

#[test]
fn assess_delay_frame_budgets() {
    // One Explicit(1024) edge, max_frames = 512 → the single feedback
    // delay line demands 1024 + 512 = 1536 frames.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    // Per-edge bound below the line demand → that loop's verdict.
    let tight_edge = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, 500, 1 << 22),
        MAX_FRAMES,
    );
    let assessments = assessed(tight_edge.assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(*needed, 1536);
            assert_eq!(*max, 500);
        }
        other => panic!("expected per-loop ResourceBudgetExceeded, got {other:?}"),
    }

    // Edge bound fits but the summed plan demand does not → the
    // plan-level outcome, checked before per-loop verdicts.
    let tight_total = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, 1 << 20, 500),
        MAX_FRAMES,
    );
    let outcome = tight_total.assess(&graph, lookup(&contracts));
    match outcome {
        LoopAssessmentOutcome::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(needed, 1536);
            assert_eq!(max, 500);
        }
        other => panic!("expected plan-level ResourceBudgetExceeded, got {other:?}"),
    }
}

#[test]
fn assess_delay_demand_scoped_to_schedule_region() {
    // `d→a` is an Audio `Explicit` edge internal to the `{a,c,d}`
    // schedule region but external to the `{a,c}` SCC — under
    // block-quantized scheduling it still needs a
    // `quanta + max_frames` ring (the same scope the
    // scheduling-quantum gate applies), so delay demand is
    // region-scoped, not SCC-membership-scoped. With
    // `d_quanta = 2048`: `c→a` demands 1536, `d→a` demands 2560.
    let (spec, a, c) = region_edge_spec(2048);
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    // Per-loop bound between the SCC-internal max (1536) and the
    // region max (2560): only region scope produces this verdict —
    // SCC-internal accounting would report 1536 and stay `Stable`.
    let tight_edge = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, 2000, 1 << 22),
        MAX_FRAMES,
    );
    let assessments = assessed(tight_edge.assess(&graph, lookup(&contracts)));
    match &assessments[0] {
        LoopAssessment::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(*needed, 2560);
            assert_eq!(*max, 2000);
        }
        other => panic!("expected per-loop ResourceBudgetExceeded, got {other:?}"),
    }

    // The summed plan demand covers both region-internal edges:
    // 1536 + 2560 = 4096.
    let tight_total = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, 1 << 20, 4000),
        MAX_FRAMES,
    );
    let outcome = tight_total.assess(&graph, lookup(&contracts));
    match outcome {
        LoopAssessmentOutcome::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(needed, 4096);
            assert_eq!(max, 4000);
        }
        other => panic!("expected plan-level ResourceBudgetExceeded, got {other:?}"),
    }
}

#[test]
fn assess_edge_delay_demand_overflow_is_budget_failure() {
    // `quanta = u64::MAX`: `quanta + max_frames` overflows the u64
    // frame range — the true demand exceeds every representable
    // budget, so the verdict is a defined plan-level
    // `ResourceBudgetExceeded` (`needed` saturates at `usize::MAX`),
    // never a saturated demand that could pass a `u64::MAX` budget.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(u64::MAX));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    // Even a `u64::MAX` plan budget cannot admit unrepresentable
    // demand — the overflow flag forces the verdict.
    let assessor = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, u64::MAX, u64::MAX),
        MAX_FRAMES,
    );
    let outcome = assessor.assess(&graph, lookup(&contracts));
    match outcome {
        LoopAssessmentOutcome::ResourceBudgetExceeded { needed, max } => {
            assert_eq!(needed, usize::MAX);
            assert_eq!(max, usize::MAX);
        }
        other => panic!("expected plan-level ResourceBudgetExceeded, got {other:?}"),
    }
}

#[test]
fn assess_total_delay_demand_overflow_is_budget_failure() {
    // Two region-internal `Explicit` edges whose individual demands
    // are representable but whose sum exceeds `u64` — checked
    // accumulation flags the same defined plan-level failure.
    // `u64::MAX / 2` quanta + `MAX_FRAMES` stays below `u64::MAX`
    // per edge; two of them overflow the total.
    let half = u64::MAX / 2;
    let (spec, a, c) = feedback_pair_spec(explicit(half), explicit(half));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessor = LoopAssessor::new(
        audio_caps(),
        FeedbackResourceBudget::new(4, 8, 8, u64::MAX, u64::MAX),
        MAX_FRAMES,
    );
    let outcome = assessor.assess(&graph, lookup(&contracts));
    match outcome {
        LoopAssessmentOutcome::ResourceBudgetExceeded { needed, .. } => {
            assert_eq!(needed, usize::MAX);
        }
        other => panic!("expected plan-level ResourceBudgetExceeded, got {other:?}"),
    }
}

// ---------- honesty boundaries ----------

#[test]
fn assess_returns_empty_without_admitted_sccs() {
    // Acyclic spec under FeedbackValidator, and any legacy-Validator
    // graph → no recorded SCCs → empty per-loop list.
    let chain = common::chain();
    let legacy = common::validate(&chain.spec);
    let caps = audio_caps();
    let feedback = validate_feedback(&chain.spec, &caps);

    for graph in [&legacy, &feedback] {
        let outcome = assessor(caps.clone()).assess(graph, |_| FeedbackContract::UNSPECIFIED);
        assert!(matches!(
            outcome,
            LoopAssessmentOutcome::Assessed { ref assessments } if assessments.is_empty()
        ));
    }
}

#[test]
fn assess_is_deterministic() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.25))]);

    let first = assessor(audio_caps()).assess(&graph, lookup(&contracts));
    let second = assessor(audio_caps()).assess(&graph, lookup(&contracts));
    assert_eq!(first, second);
}

#[test]
fn assess_self_loop_single_member() {
    let mut b = GraphBuilder::new();
    let (a, ap) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let mut d = conn(pref(a, ap[1]), pref(a, ap[0]));
    d.delay = explicit(1024);
    b.connect(&d);
    let spec = b.build();
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.9))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.members, vec![a]);
    assert_eq!(report.min_explicit_quanta, 1024);
    assert_eq!(report.gain, GainBound::bounded(0.9).expect("0.9 is valid"));
}

#[test]
fn assess_does_not_open_the_execution_path() {
    // The same admitted spec that assesses `Stable` still fails
    // compilation with the defined delay error — assessment is
    // analysis only and never substitutes for bounded scheduling.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.5)), (c, verified(0.5))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    assert!(
        assessments
            .iter()
            .all(|a| matches!(a, LoopAssessment::Stable { .. }))
    );

    let mut factory = MockFactory::default();
    let registry = BTreeMap::new();
    let allocator = alloc(16);
    let err = Compiler::new(config(256))
        .compile(&graph, &mut factory, &registry, &allocator, 1)
        .err()
        .expect("cyclic spec must not compile");
    assert!(matches!(err, CompileError::UnsupportedEdgeDelay { .. }));
}

#[test]
fn assess_contracts_can_come_from_live_processors() {
    // The intended lookup shape: `NodeId` → the installed
    // processor's `feedback_contract()` — here a real
    // `GraphProcessor` implementation, not a data table.
    struct ContractDsp {
        contract: FeedbackContract,
    }
    impl GraphProcessor for ContractDsp {
        fn feedback_contract(&self) -> FeedbackContract {
            self.contract
        }
        fn process(&mut self, _io: &mut NodeIo<'_>, _ctx: &RtContext) {}
    }

    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    let graph = validate_feedback(&spec, &audio_caps());
    let processors: BTreeMap<NodeId, ContractDsp> = BTreeMap::from([
        (
            a,
            ContractDsp {
                contract: verified(0.5),
            },
        ),
        (
            c,
            ContractDsp {
                contract: verified(0.25),
            },
        ),
    ]);
    let contract_of = |id: NodeId| {
        processors.get(&id).map_or(
            FeedbackContract::UNSPECIFIED,
            GraphProcessor::feedback_contract,
        )
    };

    let assessments = assessed(assessor(audio_caps()).assess(&graph, contract_of));
    let report = stable_report(&assessments[0]);
    assert_eq!(
        report.gain,
        GainBound::bounded(0.125).expect("0.125 is valid")
    );
}

#[test]
fn legacy_validator_graph_carries_no_sccs() {
    // A legacy `Validator` graph can never contain admissible SCCs —
    // even where the spec is cyclic the legacy path rejects it, and
    // an acyclic legacy graph records none.
    let chain = common::chain();
    let legacy = common::validate(&chain.spec);
    assert_eq!(legacy.feedback_sccs(), []);
    let assessments =
        assessed(assessor(audio_caps()).assess(&legacy, |_| FeedbackContract::UNSPECIFIED));
    assert_eq!(assessments, []);

    // And a cyclic spec cannot reach assessment through the legacy
    // path at all — it fails validation before any graph exists.
    let (spec, _, _) = feedback_pair_spec(EdgeDelay::Zero, explicit(1024));
    assert!(Validator::validate(&spec).is_err());
}

mod control_clock {
    use super::*;
    use assert_no_alloc::assert_no_alloc;
    use ruviform_audio::typed::control::{
        ControlError, ControlLimits, ControlPort, ControlSchedule,
    };
    use ruviform_media_core::{ClockDomainId, ClockEpochId, EngineFrame, PlanGeneration};
    #[cfg(debug_assertions)]
    #[global_allocator]
    static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;
    const GEN: PlanGeneration = PlanGeneration::new(3);
    const LIMITS: ControlLimits = ControlLimits {
        max_frames: 64,
        max_nodes: 2,
        max_connections: 2,
        max_history_bytes: 64,
    };

    fn at(frame: u64) -> EngineFrame {
        EngineFrame::new(ClockEpochId::new(1), frame)
    }
    fn caps() -> FeedbackCapabilities {
        FeedbackCapabilities::new().permit(SignalDomain::Control, FeedbackClass::ControlModulation)
    }
    fn declarations(spec: &GraphSpec) -> Vec<ControlPort> {
        spec.nodes()
            .iter()
            .map(|node| ControlPort {
                input: node.ports()[0].id(),
                clock: ClockDomainId::SAMPLE_CLOCK,
                origin: at(17),
                frames_per_tick: 4,
                initial: 0.,
            })
            .collect()
    }
    fn prepare(spec: &GraphSpec) -> ControlSchedule {
        ControlSchedule::prepare(spec, &caps(), &declarations(spec), GEN, LIMITS).unwrap()
    }

    #[test]
    fn control_impulse_holds_across_odd_callbacks() {
        let (spec, first, _) = control_pair_delay(explicit(16));
        for blocks in [&[64, 64, 8][..], &[3, 14, 2, 35, 17, 51, 14]] {
            let mut schedule = prepare(&spec);
            assert_eq!(schedule.history_bytes(), 64);
            let mut cursor = 17;
            let mut ticks = 0;
            let mut output = [0f32; 136];
            for &n in blocks {
                ticks += assert_no_alloc(|| {
                    schedule.process(
                        at(cursor),
                        GEN,
                        n,
                        |node, t, input| {
                            if node == first {
                                if t == 0 { 1. } else { input * 0.5 }
                            } else {
                                input
                            }
                        },
                        |pos, values| {
                            assert_eq!(values[0].to_bits(), values[1].to_bits());
                            output[usize::try_from(pos.frame() - 17).unwrap()] = values[0];
                        },
                    )
                })
                .unwrap();
                cursor += u64::from(n);
            }
            assert_eq!(ticks, 34);
            for (i, y) in output.into_iter().enumerate() {
                let expected = match i {
                    0..=3 => 1f32,
                    64..=67 => 0.5,
                    128..=131 => 0.25,
                    _ => 0.,
                };
                assert_eq!(y.to_bits(), expected.to_bits());
            }
            let shifted = EngineFrame::new(ClockEpochId::new(2), cursor);
            let next = PlanGeneration::new(4);
            assert_eq!(
                schedule.process(shifted, next, 1, |_, _, _| 1., |_, _| {}),
                Err(ControlError::Discontinuity)
            );
            assert_no_alloc(|| schedule.reset(shifted, next));
            assert_no_alloc(|| {
                schedule.process(
                    shifted,
                    next,
                    64,
                    |_, _, v| v,
                    |_, values| assert!(values.iter().all(|v| *v == 0.)),
                )
            })
            .unwrap();
        }
    }

    #[test]
    fn control_clock_and_budget_rejections() {
        let (spec, _, _) = control_pair_delay(explicit(16));
        let mut ports = declarations(&spec);
        assert!(ControlSchedule::prepare(&spec, &audio_caps(), &ports, GEN, LIMITS).is_err());
        for bytes in [63, 64, 65] {
            let result = ControlSchedule::prepare(
                &spec,
                &caps(),
                &ports,
                GEN,
                ControlLimits {
                    max_history_bytes: bytes,
                    ..LIMITS
                },
            );
            assert_eq!(result.is_ok(), bytes >= 64);
        }
        for delay in [
            EdgeDelay::Zero,
            explicit(15),
            explicit(u64::MAX),
            EdgeDelay::Declared,
        ] {
            let (bad, _, _) = control_pair_delay(delay);
            assert!(
                ControlSchedule::prepare(&bad, &caps(), &declarations(&bad), GEN, LIMITS).is_err()
            );
        }
        assert!(ControlSchedule::prepare(&spec, &caps(), &ports[..1], GEN, LIMITS).is_err());
        ports[1].clock = ClockDomainId::UNKNOWN;
        assert!(ControlSchedule::prepare(&spec, &caps(), &ports, GEN, LIMITS).is_err());
        ports = declarations(&spec);
        ports[1].frames_per_tick = 0;
        assert!(ControlSchedule::prepare(&spec, &caps(), &ports, GEN, LIMITS).is_err());
        let audio = feedback_pair_spec(EdgeDelay::Zero, explicit(64)).0;
        assert!(
            ControlSchedule::prepare(&audio, &caps(), &declarations(&audio), GEN, LIMITS).is_err()
        );
    }

    #[test]
    fn rt_control_restart_retains_grid_and_drops_history() {
        let (spec, first, _) = control_pair_delay(explicit(16));
        let mut ports = declarations(&spec);
        for p in &mut ports {
            p.origin = at(8);
            p.initial = 0.25;
        }
        let mut schedule = ControlSchedule::prepare(&spec, &caps(), &ports, GEN, LIMITS).unwrap();
        for start in [0, 4, 5, 6, 7, 8] {
            for width in 1u32..=64 {
                assert_no_alloc(|| {
                    schedule.restart_at(at(start));
                    let mut position = start;
                    while position < 148 {
                        let n = width.min(u32::try_from(148 - position).unwrap());
                        schedule
                            .process(
                                at(position),
                                GEN,
                                n,
                                |id, k, x| {
                                    if id != first {
                                        x
                                    } else if k == 0 {
                                        1.
                                    } else if k < 16 {
                                        0.
                                    } else {
                                        0.5 * x
                                    }
                                },
                                |frame, y| {
                                    let expected = match frame.frame() {
                                        0..=7 | 136..=139 => 0.25f32,
                                        8..=11 => 1.,
                                        72..=75 => 0.5,
                                        _ => 0.,
                                    };
                                    assert_eq!(y, &[expected, expected]);
                                },
                            )
                            .unwrap();
                        position += u64::from(n);
                    }
                });
            }
        }
        let later = EngineFrame::new(ClockEpochId::new(7), 74);
        assert_no_alloc(|| {
            schedule.restart_at(later);
            let count = schedule
                .process(
                    later,
                    GEN,
                    4,
                    |_, tick, _| {
                        assert_eq!(tick, 17);
                        0.
                    },
                    |frame, values| {
                        assert_eq!(
                            values,
                            if frame.frame() < 76 {
                                &[0.25; 2]
                            } else {
                                &[0.; 2]
                            }
                        );
                    },
                )
                .unwrap();
            assert_eq!(count, 1);
        });
    }

    #[test]
    fn control_work_is_per_tick() {
        let (spec, first, _) = control_pair_delay(explicit(16));
        let mut schedule = prepare(&spec);
        let mut ticks = 0;
        let now = std::time::Instant::now();
        for i in 0..750 {
            ticks += schedule
                .process(
                    at(17 + i * 64),
                    GEN,
                    64,
                    |id, _, v| if id == first { v * 0.5 + 0.25 } else { v },
                    |_, values| {
                        std::hint::black_box(values);
                    },
                )
                .unwrap();
        }
        eprintln!(
            "ticks={ticks}, frames=48000, history={} B, elapsed={:?}",
            schedule.history_bytes(),
            now.elapsed()
        );
        assert_eq!(ticks, 12000);
    }
}
