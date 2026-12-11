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
    back.delay = explicit(8);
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    assert_eq!(report.min_explicit_quanta, 64);
    // Provisional product composition: 0.5 * 0.25.
    assert_eq!(
        report.gain,
        GainBound::bounded(0.125).expect("0.125 is valid")
    );
    assert_eq!(report.latency, LoopLatency::Undetermined);
}

#[test]
fn assess_unspecified_member_requires_user_decision() {
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
        back.delay = explicit(64);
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
    // One Explicit(64) edge, max_frames = 512 → the single feedback
    // delay line demands 64 + 512 = 576 frames.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
            assert_eq!(*needed, 576);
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
            assert_eq!(needed, 576);
            assert_eq!(max, 500);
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
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    d.delay = explicit(16);
    b.connect(&d);
    let spec = b.build();
    let graph = validate_feedback(&spec, &audio_caps());
    let contracts = BTreeMap::from([(a, verified(0.9))]);

    let assessments = assessed(assessor(audio_caps()).assess(&graph, lookup(&contracts)));
    let report = stable_report(&assessments[0]);
    assert_eq!(report.members, vec![a]);
    assert_eq!(report.min_explicit_quanta, 16);
    assert_eq!(report.gain, GainBound::bounded(0.9).expect("0.9 is valid"));
}

#[test]
fn assess_does_not_open_the_execution_path() {
    // The same admitted spec that assesses `Stable` still fails
    // compilation with the defined delay error — assessment is
    // analysis only and never substitutes for bounded scheduling.
    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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

    let (spec, a, c) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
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
    let (spec, _, _) = feedback_pair_spec(EdgeDelay::Zero, explicit(64));
    assert!(Validator::validate(&spec).is_err());
}
