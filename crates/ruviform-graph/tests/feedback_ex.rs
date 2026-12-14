//! Scenario tests for Issue #316 — `DelayAmount`,
//! `EdgeDelay::Explicit`, and the per-domain [`FeedbackValidator`]
//! contract (design doc
//! `f0fccbd03243:docs/designs/issue-316-explicit-delay-feedback-graph-design.md`).
//!
//! These mirror the Issue's routing/DSP scenarios at IR level: an
//! explicit non-zero delay edge closing a feedback loop must be
//! *representable*, *delay-judged per domain*, and *capability
//! gated* — while the frozen M1 [`Validator`] keeps rejecting every
//! cycle.

use std::collections::BTreeMap;

use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_graph::{
    Activation, Availability, ConnDef, DelayAmount, Direction, EdgeDelay, EdgeScheduleClass,
    FeedbackCapabilities, FeedbackClass, FeedbackValidator, GraphBuilder, GraphSpec, Multiplicity,
    NodeDef, NodeId, NodeKind, PortDef, PortFormat, PortId, PortRef, PortRole, SignalDomain,
    ValidatedGraph, ValidationError, ValidationErrors, Validator, canonical_feedback_class,
};

// ---------- helpers (same conventions as poc_ex.rs) ----------

fn fmt(rate: u32, layout: ChannelLayout) -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(rate).unwrap(),
        layout,
        sample_format: SampleFormat::F32,
    }
}

fn stereo() -> PortFormat {
    PortFormat::Audio(fmt(48_000, ChannelLayout::Stereo))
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

fn explicit(quanta: u64) -> EdgeDelay {
    EdgeDelay::Explicit(DelayAmount::new(quanta).expect("test quanta >= 1"))
}

fn has_error(errors: &ValidationErrors, pred: impl Fn(&ValidationError) -> bool) -> bool {
    errors.errors().iter().any(pred)
}

/// Two processors `a`, `b` wired `a.out → b.in` (forward, `fwd_delay`)
/// and `b.out → a.in` (feedback, `fb_delay`) — the minimal feedback
/// pair used by most scenarios.
fn feedback_pair(format: PortFormat, fwd_delay: EdgeDelay, fb_delay: EdgeDelay) -> GraphSpec {
    let mut b = GraphBuilder::new();
    let (a, ap) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, format),
            port(Direction::Output, PortRole::Main, format),
        ],
    ));
    let (c, cp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, format),
            port(Direction::Output, PortRole::Main, format),
        ],
    ));
    let mut fwd = conn(pref(a, ap[1]), pref(c, cp[0]));
    fwd.delay = fwd_delay;
    b.connect(&fwd);
    let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
    back.delay = fb_delay;
    b.connect(&back);
    b.build()
}

fn audio_feedback_pair(fb_delay: EdgeDelay) -> GraphSpec {
    feedback_pair(stereo(), EdgeDelay::Zero, fb_delay)
}

fn permitted_audio_dsp() -> FeedbackCapabilities {
    FeedbackCapabilities::new().permit(SignalDomain::Audio, FeedbackClass::DspFeedback)
}

// ---------- DelayAmount / canonical class ----------

#[test]
fn fb_001_delay_amount_enforces_quanta_at_least_one() {
    assert_eq!(DelayAmount::new(0), None, "zero is unrepresentable");
    let one = DelayAmount::new(1).expect("1 is valid");
    assert_eq!(one.quanta(), 1);
    let big = DelayAmount::new(u64::MAX).expect("u64::MAX is valid");
    assert_eq!(big.quanta(), u64::MAX);
    // Canonical domain → class mapping is total and distinct.
    assert_eq!(
        canonical_feedback_class(SignalDomain::Audio),
        FeedbackClass::DspFeedback
    );
    assert_eq!(
        canonical_feedback_class(SignalDomain::Control),
        FeedbackClass::ControlModulation
    );
    assert_eq!(
        canonical_feedback_class(SignalDomain::TimedEvent),
        FeedbackClass::TimedEventLoop
    );
}

// ---------- frozen M1 contract ----------

#[test]
fn fb_002_legacy_validator_rejects_explicit_cycle() {
    // The M1 Validator keeps its frozen contract: EVERY cycle is
    // rejected, `Explicit` included — quantified delay does not
    // relax the legacy path.
    let spec = audio_feedback_pair(explicit(64));
    let errors = Validator::validate(&spec).unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::DelayedCycleUnsupported { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::ZeroDelayCycle { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted { .. }
    )));
}

#[test]
fn fb_003_explicit_delay_on_acyclic_edge_is_fine() {
    // `Explicit` is only *judged* inside cycles — an acyclic edge
    // carrying a declared quantum validates under BOTH validators
    // (execution semantics remain the compiler's separate gate).
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    let (proc, pp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    let mut d = conn(pref(src, sp[0]), pref(proc, pp[0]));
    d.delay = explicit(32);
    b.connect(&d);
    b.connect(&conn(pref(proc, pp[1]), pref(sink, kp[0])));
    let spec = b.build();
    assert!(Validator::validate(&spec).unwrap().is_node_dag());
    assert!(
        FeedbackValidator::new(permitted_audio_dsp())
            .validate(&spec)
            .unwrap()
            .is_node_dag()
    );
}

// ---------- per-domain judgment + capability gating ----------

#[test]
fn fb_004_default_capabilities_deny_admissible_cycle() {
    // Empty capabilities = default-deny: the cycle is delay-legal
    // (every cycle carries an Explicit quantum) but not permitted.
    let spec = audio_feedback_pair(explicit(64));
    let validator = FeedbackValidator::new(FeedbackCapabilities::new());
    let errors = validator.validate(&spec).unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted {
            domain: SignalDomain::Audio,
            class: FeedbackClass::DspFeedback,
            ..
        }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::ZeroDelayCycle { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::DelayedCycleUnsupported { .. }
    )));
}

#[test]
fn fb_005_permitted_audio_dsp_feedback_validates() {
    let spec = audio_feedback_pair(explicit(64));
    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted quantified-delay feedback must validate");
    // The ValidatedGraph may be cyclic — its mapping stays total and
    // deterministic (condensation-DAG schedule order).
    assert_eq!(validated.mapping().node_order().len(), 2);
}

#[test]
fn fb_006_self_loop_explicit_delay_gated_by_capability() {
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

    let errors = FeedbackValidator::new(FeedbackCapabilities::new())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted { .. }
    )));
    assert!(
        FeedbackValidator::new(permitted_audio_dsp())
            .validate(&spec)
            .is_ok()
    );
}

#[test]
fn fb_007_domain_isolation_dsp_feedback_does_not_enable_control() {
    // One spec carrying an Audio feedback pair AND a Control
    // feedback pair. Permitting (Audio, DspFeedback) must not admit
    // the Control cycle — DSP feedback and control modulation are
    // keyed separately and never share a flag.
    let mut b = GraphBuilder::new();
    let (a1, a1p) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (a2, a2p) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    b.connect(&conn(pref(a1, a1p[1]), pref(a2, a2p[0])));
    let mut ab = conn(pref(a2, a2p[1]), pref(a1, a1p[0]));
    ab.delay = explicit(64);
    b.connect(&ab);
    let (c1, c1p) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ],
    ));
    let (c2, c2p) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ],
    ));
    b.connect(&conn(pref(c1, c1p[1]), pref(c2, c2p[0])));
    let mut cb = conn(pref(c2, c2p[1]), pref(c1, c1p[0]));
    cb.delay = explicit(8);
    b.connect(&cb);
    let spec = b.build();

    let (audio, control) = spec
        .split_disjoint(SignalDomain::Audio, SignalDomain::Control)
        .unwrap();
    assert_eq!([audio.nodes()[0].id(), audio.nodes()[1].id()], [a1, a2]);
    assert_eq!([control.nodes()[0].id(), control.nodes()[1].id()], [c1, c2]);
    assert_eq!(control.connections()[1].id(), spec.connections()[3].id());
    assert_eq!(control.connections()[1].to(), pref(c1, c1p[0]));
    assert!(
        spec.split_disjoint(SignalDomain::Audio, SignalDomain::TimedEvent)
            .is_none()
    );
    assert!(
        spec.split_disjoint(SignalDomain::Control, SignalDomain::Control)
            .is_none()
    );

    // Audio permitted only → the Control cycle is rejected under
    // (Control, ControlModulation); the Audio cycle contributes no
    // error.
    let errors = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted {
            domain: SignalDomain::Control,
            class: FeedbackClass::ControlModulation,
            ..
        }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted {
            domain: SignalDomain::Audio,
            ..
        }
    )));

    // Control-only is not authorization to activate the Audio half either.
    let controls =
        FeedbackCapabilities::new().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    let denied = FeedbackValidator::new(controls)
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&denied, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted {
            domain: SignalDomain::Audio,
            class: FeedbackClass::DspFeedback,
            ..
        }
    )));

    // Permitting the Control pair too admits the whole spec.
    let both =
        permitted_audio_dsp().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    assert!(FeedbackValidator::new(both).validate(&spec).is_ok());
}

// ---------- delay legality inside the SCC ----------

#[test]
fn fb_008_zero_delay_cycle_rejected_under_feedback_validator() {
    // Every cycle must carry >= 1 Explicit quantum — an all-zero
    // cycle stays `ZeroDelayCycle` even when capabilities permit
    // the domain/class.
    let spec = audio_feedback_pair(EdgeDelay::Zero);
    let errors = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::ZeroDelayCycle { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted { .. }
    )));
}

#[test]
fn fb_009_mixed_explicit_and_zero_subcycle_rejected() {
    // SCC {a,b,c}: a⇄b is an all-zero sub-cycle; b→c→a closes the
    // outer loop with Explicit edges. The zero-only sub-cycle has
    // no quantified delay → `ZeroDelayCycle` over {a,b}.
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
    let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
    let (d, dp) = b.add_node(&node(NodeKind::Processor, io()));
    b.connect(&conn(pref(a, ap[1]), pref(c, cp[0]))); // a→b zero
    b.connect(&conn(pref(c, cp[1]), pref(a, ap[0]))); // b→a zero
    let mut bc = conn(pref(c, cp[1]), pref(d, dp[0]));
    bc.delay = explicit(8); // b→c explicit
    b.connect(&bc);
    let mut ca = conn(pref(d, dp[1]), pref(a, ap[0]));
    ca.delay = explicit(8); // c→a explicit
    b.connect(&ca);
    let spec = b.build();

    let errors = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::ZeroDelayCycle { nodes } if nodes.contains(&a) && nodes.contains(&c)
    )));
}

#[test]
fn fb_010_declared_edge_in_cycle_rejected() {
    // `Declared` carries no quantity — a cycle containing one can
    // prove neither legality nor a bound → DelayedCycleUnsupported
    // under the FeedbackValidator too.
    let spec = audio_feedback_pair(EdgeDelay::Declared);
    let errors = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::DelayedCycleUnsupported { .. }
    )));
}

#[test]
fn fb_011_mixed_explicit_and_declared_cycle_rejected() {
    // Forward edge Explicit, feedback edge Declared: the only
    // directed cycle mixes quantified and unquantified delay — its
    // total delay is unprovable → DelayedCycleUnsupported.
    let spec = feedback_pair(stereo(), explicit(8), EdgeDelay::Declared);
    let errors = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .unwrap_err();
    assert!(has_error(&errors, |e| matches!(
        e,
        ValidationError::DelayedCycleUnsupported { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::ZeroDelayCycle { .. }
    )));
    assert!(!has_error(&errors, |e| matches!(
        e,
        ValidationError::FeedbackNotPermitted { .. }
    )));
}

// ---------- recorded admissible SCCs (LoopAssessment input) ----------

#[test]
fn fb_012_admitted_scc_is_recorded_on_validated_graph() {
    // Both edges quantified — the recorded SCC carries the member
    // nodes, the judged domain, and the smallest internal Explicit
    // quantum (the conservative per-cycle delay lower bound).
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
    fwd.delay = explicit(8);
    b.connect(&fwd);
    let mut back = conn(pref(c, cp[1]), pref(a, ap[0]));
    back.delay = explicit(64);
    b.connect(&back);
    let spec = b.build();

    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted quantified-delay feedback validates");
    assert!(!validated.is_node_dag());
    let sccs = validated.feedback_sccs();
    assert_eq!(sccs.len(), 1);
    let scc = &sccs[0];
    let mut members = vec![a, c];
    members.sort_unstable();
    assert_eq!(scc.members, members);
    assert_eq!(scc.domain, SignalDomain::Audio);
    assert_eq!(scc.min_explicit_quanta, 8);
}

#[test]
fn fb_013_no_admitted_cycles_records_no_sccs() {
    // Acyclic specs carry no feedback SCCs under either validator.
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    let (proc, pp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    b.connect(&conn(pref(src, sp[0]), pref(proc, pp[0])));
    b.connect(&conn(pref(proc, pp[1]), pref(sink, kp[0])));
    let spec = b.build();

    assert_eq!(
        Validator::validate(&spec)
            .expect("acyclic spec validates")
            .feedback_sccs(),
        []
    );
    assert_eq!(
        FeedbackValidator::new(permitted_audio_dsp())
            .validate(&spec)
            .expect("acyclic spec validates")
            .feedback_sccs(),
        []
    );
}

#[test]
fn fb_014_self_loop_explicit_records_single_member_scc() {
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

    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted self-loop validates");
    let sccs = validated.feedback_sccs();
    assert_eq!(sccs.len(), 1);
    assert_eq!(sccs[0].members, vec![a]);
    assert_eq!(sccs[0].domain, SignalDomain::Audio);
    assert_eq!(sccs[0].min_explicit_quanta, 16);
}

#[test]
fn fb_015_sccs_recorded_in_domain_order() {
    // Audio pair + Control pair, both permitted → two recorded SCCs
    // in the validator's fixed domain order (Audio before Control).
    let mut b = GraphBuilder::new();
    let io_audio = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let io_control = || {
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ]
    };
    let (a1, a1p) = b.add_node(&node(NodeKind::Processor, io_audio()));
    let (a2, a2p) = b.add_node(&node(NodeKind::Processor, io_audio()));
    b.connect(&conn(pref(a1, a1p[1]), pref(a2, a2p[0])));
    let mut ab = conn(pref(a2, a2p[1]), pref(a1, a1p[0]));
    ab.delay = explicit(64);
    b.connect(&ab);
    let (c1, c1p) = b.add_node(&node(NodeKind::Processor, io_control()));
    let (c2, c2p) = b.add_node(&node(NodeKind::Processor, io_control()));
    b.connect(&conn(pref(c1, c1p[1]), pref(c2, c2p[0])));
    let mut cb = conn(pref(c2, c2p[1]), pref(c1, c1p[0]));
    cb.delay = explicit(8);
    b.connect(&cb);
    let spec = b.build();

    let both =
        permitted_audio_dsp().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    let validated = FeedbackValidator::new(both)
        .validate(&spec)
        .expect("both domain pairs permitted");
    let sccs = validated.feedback_sccs();
    assert_eq!(sccs.len(), 2);
    assert_eq!(sccs[0].domain, SignalDomain::Audio);
    assert_eq!(sccs[0].min_explicit_quanta, 64);
    assert_eq!(sccs[1].domain, SignalDomain::Control);
    assert_eq!(sccs[1].min_explicit_quanta, 8);
}

// ---------- condensation-DAG schedule order ----------

/// Position of `node` in `validated.mapping().node_order()`.
fn position(validated: &ValidatedGraph, node: NodeId) -> usize {
    validated
        .mapping()
        .node_order()
        .iter()
        .position(|n| *n == node)
        .expect("node is scheduled")
}

/// `PortId` → `SignalDomain` for every port in `spec`.
fn port_domains(spec: &GraphSpec) -> BTreeMap<PortId, SignalDomain> {
    spec.nodes()
        .iter()
        .flat_map(|n| n.ports().iter())
        .map(|p| (p.id(), p.format().domain()))
        .collect()
}

/// Every `EdgeDelay::Zero` connection internal to a multi-member
/// region must run producer-before-consumer *in a
/// schedule-quantum-bound domain* (`Audio` today) — the
/// delay-honesty property the intra-region order exists to provide.
/// Zero edges in unbound domains (Control/TimedEvent) carry no
/// same-quantum constraint yet and may point either way.
fn assert_bound_domain_zero_edges_forward(validated: &ValidatedGraph) {
    let mapping = validated.mapping();
    let domains = port_domains(validated.spec());
    for region in mapping.regions() {
        if region.members.len() < 2 {
            continue;
        }
        for conn in validated.spec().connections() {
            if conn.delay() != EdgeDelay::Zero {
                continue;
            }
            if domains[&conn.from().port] != SignalDomain::Audio {
                continue;
            }
            let internal = region.members.contains(&conn.from().node)
                && region.members.contains(&conn.to().node);
            if internal {
                assert!(
                    position(validated, conn.from().node) < position(validated, conn.to().node),
                    "audio zero edge {:?} -> {:?} must run forward inside its region",
                    conn.from().node,
                    conn.to().node
                );
            }
        }
    }
}

/// `regions()` partitions `node_order()`: concatenating every
/// region's members reproduces the flat order exactly.
fn assert_regions_partition(validated: &ValidatedGraph) {
    let flat: Vec<NodeId> = validated
        .mapping()
        .regions()
        .iter()
        .flat_map(|region| region.members.iter().copied())
        .collect();
    assert_eq!(flat, validated.mapping().node_order());
}

#[test]
fn fb_016_admitted_pair_forms_one_contiguous_region() {
    // a→c zero, c→a explicit(64): the two nodes are mutually
    // reachable → one 2-member region; the zero edge fixes the
    // intra-region order (a before c), so the explicit back edge is
    // the only backward edge — delay-line territory.
    let spec = audio_feedback_pair(explicit(64));
    let (a, c) = (spec.nodes()[0].id(), spec.nodes()[1].id());
    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted quantified-delay feedback validates");

    assert_regions_partition(&validated);
    assert_bound_domain_zero_edges_forward(&validated);
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 1, "the pair is a single region");
    // a→c is the zero edge → a precedes c inside the region.
    assert_eq!(regions[0].members, vec![a, c]);
    assert_eq!(validated.mapping().node_order(), &[a, c]);
}

#[test]
fn fb_017_intra_region_order_follows_zero_edges_not_ids() {
    // Three-node ring c→a zero, a→b zero, b→c explicit(8), plus
    // feedforward src→c and b→sink. Node ids issue in add order, so
    // the zero-edge order [c,a,b] deliberately differs from id order
    // — the provisional "append leftovers in ID order" fallback
    // would have produced [a,b,c].
    let mut b = GraphBuilder::new();
    let io = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let (a, ap) = b.add_node(&node(NodeKind::Processor, io()));
    let (c, cp) = b.add_node(&node(NodeKind::Processor, io()));
    let (d, dp) = b.add_node(&node(NodeKind::Processor, io()));
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    // Loop: c→a zero, a→d(d is 'b' role) zero... wire as c→a→d→c.
    b.connect(&conn(pref(c, cp[1]), pref(a, ap[0]))); // c→a zero
    b.connect(&conn(pref(a, ap[1]), pref(d, dp[0]))); // a→d zero
    let mut dc = conn(pref(d, dp[1]), pref(c, cp[0]));
    dc.delay = explicit(8); // d→c explicit — closes the only cycle
    b.connect(&dc);
    // Feedforward: src→c into the loop, d→sink out of it.
    b.connect(&conn(pref(src, sp[0]), pref(c, cp[0])));
    b.connect(&conn(pref(d, dp[1]), pref(sink, kp[0])));
    let spec = b.build();

    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted quantified-delay feedback validates");
    assert_regions_partition(&validated);
    assert_bound_domain_zero_edges_forward(&validated);

    // Expected schedule: src, then the SCC in zero-edge order
    // [c,a,d], then sink.
    assert_eq!(
        validated.mapping().node_order(),
        &[src, c, a, d, sink],
        "condensation order: feedforward source, SCC in zero-edge order, sink"
    );
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 3);
    assert_eq!(regions[0].members, vec![src]);
    assert_eq!(regions[1].members, vec![c, a, d]);
    assert_eq!(regions[2].members, vec![sink]);
}

#[test]
fn fb_018_independent_domain_regions_stay_separate() {
    // Audio pair + Control pair with no edges between them (the
    // fb_015 shape): two independent node-level regions, each
    // internally zero-ordered, emitted in ascending representative
    // order (audio members were added first).
    let mut b = GraphBuilder::new();
    let io_audio = || {
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ]
    };
    let io_control = || {
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ]
    };
    let (a1, a1p) = b.add_node(&node(NodeKind::Processor, io_audio()));
    let (a2, a2p) = b.add_node(&node(NodeKind::Processor, io_audio()));
    b.connect(&conn(pref(a1, a1p[1]), pref(a2, a2p[0])));
    let mut ab = conn(pref(a2, a2p[1]), pref(a1, a1p[0]));
    ab.delay = explicit(64);
    b.connect(&ab);
    let (c1, c1p) = b.add_node(&node(NodeKind::Processor, io_control()));
    let (c2, c2p) = b.add_node(&node(NodeKind::Processor, io_control()));
    b.connect(&conn(pref(c1, c1p[1]), pref(c2, c2p[0])));
    let mut cb = conn(pref(c2, c2p[1]), pref(c1, c1p[0]));
    cb.delay = explicit(8);
    b.connect(&cb);
    let spec = b.build();

    let both =
        permitted_audio_dsp().permit(SignalDomain::Control, FeedbackClass::ControlModulation);
    let validated = FeedbackValidator::new(both)
        .validate(&spec)
        .expect("both domain pairs permitted");
    assert_regions_partition(&validated);
    assert_bound_domain_zero_edges_forward(&validated);
    assert_eq!(
        validated.mapping().node_order(),
        &[a1, a2, c1, c2],
        "independent regions emit in representative order"
    );
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 2);
    assert_eq!(regions[0].members, vec![a1, a2]);
    assert_eq!(regions[1].members, vec![c1, c2]);
}

#[test]
fn fb_019_self_loop_explicit_is_a_singleton_region() {
    // Explicit self-loop: the node is its own region; the order is
    // trivial but the region structure still reports it.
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

    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted self-loop validates");
    assert_regions_partition(&validated);
    assert!(!validated.is_node_dag());
    assert_eq!(validated.mapping().node_order(), &[a]);
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].members, vec![a]);
}

#[test]
fn fb_020_dag_order_is_identical_under_both_validators() {
    // Acyclic spec: every region is a singleton and the schedule
    // order is bit-identical to the legacy Kahn order — the
    // condensation formalization changes nothing for DAGs.
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    let (proc, pp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    b.connect(&conn(pref(src, sp[0]), pref(proc, pp[0])));
    b.connect(&conn(pref(proc, pp[1]), pref(sink, kp[0])));
    let spec = b.build();

    let legacy = Validator::validate(&spec).expect("acyclic spec validates");
    let feedback = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("acyclic spec validates");
    assert!(legacy.is_node_dag());
    assert!(feedback.is_node_dag());
    assert_eq!(
        legacy.mapping().node_order(),
        feedback.mapping().node_order()
    );
    assert_eq!(legacy.mapping().node_order(), &[src, proc, sink]);
    assert_regions_partition(&feedback);
    assert!(
        feedback
            .mapping()
            .regions()
            .iter()
            .all(|region| region.members.len() == 1),
        "a DAG has only singleton regions"
    );
}

#[test]
fn fb_021_cross_domain_zero_cycle_orders_by_bound_domain() {
    // Node-level cycle with NO domain cycle: a→c is an Audio zero
    // edge, c→a is a Control zero edge. Each domain projection is
    // acyclic, so validation admits the spec and records no
    // `FeedbackScc` — yet the node-level graph is cyclic, so the
    // schedule reports one 2-member region. Only the bound-domain
    // (Audio) zero edge constrains intra-region order, so members
    // emit [a,c] — the Audio edge runs forward; the Control edge
    // points backward, which is honest because the Control quantum
    // is unbound (its domain contract owns that honesty, and
    // non-Audio SCCs are `Unsupported` at assessment anyway).
    let mut b = GraphBuilder::new();
    let (a, ap) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, PortFormat::Control),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (c, cp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, PortFormat::Control),
        ],
    ));
    b.connect(&conn(pref(a, ap[1]), pref(c, cp[0]))); // a→c audio zero
    b.connect(&conn(pref(c, cp[1]), pref(a, ap[0]))); // c→a control zero
    let spec = b.build();

    let errors = Validator::validate(&spec).unwrap_err();
    assert!(has_error(&errors, |err| matches!(
        err,
        ValidationError::ZeroDelayCycle { .. }
    )));
    let validated = FeedbackValidator::new(FeedbackCapabilities::new())
        .validate(&spec)
        .expect("acyclic projections require no feedback capability");
    assert_eq!(validated.feedback_sccs(), []);
    assert!(!validated.is_node_dag());
    assert_regions_partition(&validated);
    assert_bound_domain_zero_edges_forward(&validated);
    assert_eq!(validated.mapping().node_order(), &[a, c]);
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 1, "node-level view sees one region");
    assert_eq!(regions[0].members, vec![a, c]);
    // The unbound-domain edge is free to point backward.
    assert!(position(&validated, c) > position(&validated, a));
}

#[test]
fn fb_022_cross_domain_zero_cycle_insertion_order_inverted() {
    // The judge's counterexample: `first` is added before `second`
    // (first < second by NodeId), `second → first` is the Audio zero
    // edge and `first → second` is the Control zero edge. The
    // all-domain zero subgraph is cyclic, so an ID-order fallback
    // would emit [first,second] and leave the Audio edge backward
    // AND undeclared — the exact dishonesty this slice must not
    // produce. Bound-domain ordering emits [second,first] instead:
    // the Audio edge runs forward regardless of insertion order.
    let mut b = GraphBuilder::new();
    let (first, fp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Output, PortRole::Main, PortFormat::Control),
            port(Direction::Input, PortRole::Main, stereo()),
        ],
    ));
    let (second, sp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Output, PortRole::Main, stereo()),
            port(Direction::Input, PortRole::Main, PortFormat::Control),
        ],
    ));
    b.connect(&conn(pref(second, sp[0]), pref(first, fp[1]))); // second→first audio zero
    b.connect(&conn(pref(first, fp[0]), pref(second, sp[1]))); // first→second control zero
    let spec = b.build();

    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("per-domain acyclic spec validates");
    assert_eq!(validated.feedback_sccs(), []);
    assert!(!validated.is_node_dag());
    assert_regions_partition(&validated);
    assert_bound_domain_zero_edges_forward(&validated);
    assert_eq!(
        validated.mapping().node_order(),
        &[second, first],
        "bound-domain zero edge wins over NodeId order"
    );
    let regions = validated.mapping().regions();
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].members, vec![second, first]);
}

#[test]
fn fb_023_edge_schedule_class_marks_forward_and_closing() {
    // The block-quantized forward/closing distinction (ADR D2) is a
    // pure schedule fact: in the admitted pair `a→c` zero runs
    // forward while the `c→a` explicit edge closes the region; a
    // self-loop is trivially closing; DAG and inter-region edges are
    // always forward.
    let spec = audio_feedback_pair(explicit(64));
    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted quantified-delay feedback validates");
    let mapping = validated.mapping();
    for conn in spec.connections() {
        let class = mapping
            .edge_schedule_class(conn)
            .expect("both endpoints are scheduled");
        match conn.delay() {
            EdgeDelay::Zero => assert_eq!(class, EdgeScheduleClass::Forward),
            EdgeDelay::Explicit(_) => assert_eq!(class, EdgeScheduleClass::Closing),
            _ => unreachable!("no declared edge in fixture"),
        }
    }

    // Self-loop: producer and consumer are the same node — Closing.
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
    let validated = FeedbackValidator::new(permitted_audio_dsp())
        .validate(&spec)
        .expect("permitted self-loop validates");
    let self_loop = &spec.connections()[0];
    assert_eq!(
        validated.mapping().edge_schedule_class(self_loop),
        Some(EdgeScheduleClass::Closing)
    );

    // DAG explicit edge between distinct regions — Forward.
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&node(
        NodeKind::Source,
        vec![port(Direction::Output, PortRole::Main, stereo())],
    ));
    let (proc, pp) = b.add_node(&node(
        NodeKind::Processor,
        vec![
            port(Direction::Input, PortRole::Main, stereo()),
            port(Direction::Output, PortRole::Main, stereo()),
        ],
    ));
    let (sink, kp) = b.add_node(&node(
        NodeKind::Sink,
        vec![port(Direction::Input, PortRole::Main, stereo())],
    ));
    let mut d = conn(pref(src, sp[0]), pref(proc, pp[0]));
    d.delay = explicit(32);
    b.connect(&d);
    b.connect(&conn(pref(proc, pp[1]), pref(sink, kp[0])));
    let spec = b.build();
    let validated = Validator::validate(&spec).expect("acyclic spec validates");
    let dag_edge = &spec.connections()[0];
    assert_eq!(
        validated.mapping().edge_schedule_class(dag_edge),
        Some(EdgeScheduleClass::Forward)
    );
}

#[test]
fn fb_024_empty_graph_is_a_node_dag() {
    let spec = GraphBuilder::new().build();
    assert!(Validator::validate(&spec).unwrap().is_node_dag());
    assert!(
        FeedbackValidator::new(FeedbackCapabilities::new())
            .validate(&spec)
            .unwrap()
            .is_node_dag()
    );
}
