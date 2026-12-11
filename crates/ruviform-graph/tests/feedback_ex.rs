//! Scenario tests for Issue #316 — `DelayAmount`,
//! `EdgeDelay::Explicit`, and the per-domain [`FeedbackValidator`]
//! contract (design doc
//! `docs/designs/issue-316-explicit-delay-feedback-graph-design.md`).
//!
//! These mirror the Issue's routing/DSP scenarios at IR level: an
//! explicit non-zero delay edge closing a feedback loop must be
//! *representable*, *delay-judged per domain*, and *capability
//! gated* — while the frozen M1 [`Validator`] keeps rejecting every
//! cycle.

use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_graph::{
    Activation, Availability, ConnDef, DelayAmount, Direction, EdgeDelay, FeedbackCapabilities,
    FeedbackClass, FeedbackValidator, GraphBuilder, GraphSpec, Multiplicity, NodeDef, NodeId,
    NodeKind, PortDef, PortFormat, PortId, PortRef, PortRole, SignalDomain, ValidationError,
    ValidationErrors, Validator, canonical_feedback_class,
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
    assert!(Validator::validate(&spec).is_ok());
    assert!(
        FeedbackValidator::new(permitted_audio_dsp())
            .validate(&spec)
            .is_ok()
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
    // deterministic (cyclic leftovers appended in ID order).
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
