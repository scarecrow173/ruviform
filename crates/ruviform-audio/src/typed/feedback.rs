//! Feedback-loop contract and loop-assessment vocabulary for
//! Issue #316 — the opt-in declarations a
//! [`GraphProcessor`](crate::typed::GraphProcessor) makes about its
//! behaviour inside an admissible feedback SCC, and the typed
//! outcomes a compile-time assessment produces.
//!
//! Everything here is non-RT compile/publish contract data —
//! collected once per admissible SCC when a plan is compiled, never
//! read on the audio callback path (the same placement rule as
//! [`ProcessorIoGeometry`](crate::typed::ProcessorIoGeometry)).
//! The *evaluation* — contract collection, class agreement, gain
//! composition, [`FeedbackResourceBudget`] enforcement, and bounded
//! scheduling itself — lands in a later slice. Until then these
//! types are inert metadata and the compiler keeps rejecting every
//! non-zero-delay edge with
//! [`CompileError::UnsupportedEdgeDelay`](crate::typed::CompileError),
//! so no `FeedbackValidator`-admitted cyclic spec can execute under
//! undefined semantics.
//!
//! Design contract:
//! `docs/designs/issue-316-explicit-delay-feedback-graph-design.md`
//! D5–D8.

use ruviform_graph::{FeedbackClass, NodeId, SignalDomain};

/// Opt-in feedback-loop contract a [`GraphProcessor`](crate::typed::GraphProcessor)
/// declares for itself (Issue #316, design doc D5).
///
/// The default is [`Self::Unspecified`] — the same opt-in shape as
/// `ProcessorIoGeometry::Unspecified`: a processor that never
/// declares a contract cannot prove it is safe inside a feedback
/// loop, so SCC membership without a declaration can only produce
/// [`LoopAssessment::RequiresUserDecision`], never silent admission.
///
/// **RT contract:** non-RT only — consulted at compile/publish and
/// cached in the registry mirror; never read on the callback path.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FeedbackContract {
    /// No feedback contract declared (the default).
    Unspecified,
    /// Declared contract for feedback-loop participation.
    Declared {
        /// Loop nature classification. Must agree across every SCC
        /// member and match a `(domain, class)` pair permitted by
        /// the validator's `FeedbackCapabilities`.
        class: FeedbackClass,
        /// Feedback-path gain bound declaration.
        gain: GainBound,
        /// Divergence/clipping declaration — how the node treats
        /// saturated or non-finite output inside the loop.
        clipping: ClippingPolicy,
        /// Stability attestation claim — only
        /// [`StabilityClaim::Verified`] counts as stable evidence;
        /// `Declared`/`Unknown` are never treated as supported.
        stability: StabilityClaim,
    },
}

impl FeedbackContract {
    /// The unspecified contract — identical to the
    /// `GraphProcessor::feedback_contract` trait default.
    pub const UNSPECIFIED: Self = Self::Unspecified;
}

/// Declared upper bound on the gain a node contributes to a
/// feedback loop (design doc D5).
///
/// `Bounded` carries a validated value: the variant is
/// `#[non_exhaustive]`, so outside this crate the only way to
/// construct it is [`Self::bounded`], which rejects non-finite and
/// negative bounds — the "constructor validates" rule cannot be
/// bypassed by a literal.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GainBound {
    /// Statically provable bound `|g| <= bound` — `bound` is finite
    /// and `>= 0.0` by construction.
    #[non_exhaustive]
    Bounded {
        /// The proven upper bound on absolute gain.
        bound: f32,
    },
    /// Gain varies with parameter modulation — the loop's
    /// worst-case bound cannot be decided statically, so the
    /// assessment routes the loop to
    /// [`LoopAssessment::RequiresUserDecision`].
    ParameterDependent,
    /// No finite bound exists — the loop is rejected or routed to
    /// [`LoopAssessment::RequiresUserDecision`].
    Unbounded,
}

impl GainBound {
    /// `Some(Bounded { bound })` when `bound` is finite and
    /// `>= 0.0`; `None` for NaN, infinities, and negative values —
    /// none of those are gain bounds.
    #[must_use]
    pub fn bounded(bound: f32) -> Option<Self> {
        (bound.is_finite() && bound >= 0.0).then_some(Self::Bounded { bound })
    }
}

/// How a node declares its divergence/clipping behaviour inside a
/// feedback loop — the typed connection point to the Issue #1171
/// non-finite PCM policy seam (design doc D5).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClippingPolicy {
    /// No clipping stage — non-finite handling defers to the
    /// graph-level non-finite policy (the #1171 seam).
    None,
    /// A defined saturation policy is implemented by the node.
    Defined {
        /// Which defined saturation the node implements.
        kind: ClipKind,
    },
    /// Undeclared — inside an admissible SCC this routes the loop
    /// to [`LoopAssessment::RequiresUserDecision`]: divergence
    /// handling must be decided before the loop may run.
    Undeclared,
}

/// The defined saturation kind a [`ClippingPolicy::Defined`] node
/// implements. The DSP behaviour itself lives inside the processor;
/// this vocabulary only names the declared policy class for
/// assessment and observability. Threshold/curve parameters are
/// processor-internal and not part of the contract.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ClipKind {
    /// Hard clip at the declared ceiling.
    Hard,
    /// Soft (tanh-style) saturation.
    Soft,
}

/// A node's claim about feedback-loop stability (design doc D5) —
/// the same honesty rule as
/// [`OfflineRenderSupport`](crate::typed::OfflineRenderSupport):
/// only end-to-end *verified* support counts; declared-but-unverified
/// and unknown are never treated as stable.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum StabilityClaim {
    /// Stability verified under a specific attestation scope — the
    /// only claim that contributes `Stable` evidence. The scope is
    /// opaque to the compiler: recorded and compared, never
    /// interpreted.
    Verified {
        /// Attestation scope this verification is bound to.
        scope: StabilityScope,
    },
    /// Declared but not verified — never treated as supported.
    Declared,
    /// Not established.
    Unknown,
}

/// Opaque identifier binding a [`StabilityClaim::Verified`] to the
/// specific conditions it was verified under (gain range, sample
/// rate, block geometry, ... — chosen by the attesting party).
///
/// Like [`OfflineRenderSupport::Verified`]'s scoped attestation, the
/// compiler records and compares scope identity but never
/// interprets its contents; scope semantics belong to the
/// attestation evidence, not this crate.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StabilityScope {
    /// Attestation-assigned scope identifier.
    pub id: u64,
}

/// A feedback SCC's group latency contribution (design doc D7).
///
/// Loop phase response depends on gain and frequency and cannot be
/// derived by the DAG `max-accum` rule — so the only latency a loop
/// may contribute to PDC/`total_latency` is one a consumer
/// *declared*. [`Self::Undetermined`] is never substituted with `0`
/// or an estimate (the `LatencyStatus::Unsupported` precedent:
/// never silently assume zero).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LoopLatency {
    /// Group latency cannot be statically determined.
    Undetermined,
    /// Consumer-declared group latency in frames — the only form
    /// usable in PDC/`total_latency` accounting.
    Declared {
        /// Declared latency in frames.
        frames: u32,
    },
}

/// Compile-time record of one assessed feedback SCC — carried into
/// the plan for observability, PDC accounting, and budget checks
/// (design doc D5/D7).
#[derive(Clone, Debug, PartialEq)]
pub struct LoopReport {
    /// SCC member nodes in deterministic ascending `NodeId` order.
    pub members: Vec<NodeId>,
    /// Domain projection the SCC was judged in.
    pub domain: SignalDomain,
    /// `FeedbackClass` every member contract declared.
    pub class: FeedbackClass,
    /// Smallest `DelayAmount` quantum among `Explicit` edges internal
    /// to the SCC — a conservative lower bound on every directed
    /// cycle's total delay, in domain quanta. Conversion to frames
    /// is rate-bound and belongs to the scheduling slice.
    pub min_explicit_quanta: u64,
    /// Worst-case gain bound composed across member contracts — the
    /// `GainBound` tri-state is preserved so parameter-dependent or
    /// unbounded composition stays visible instead of collapsing to
    /// a number.
    pub gain: GainBound,
    /// Group latency contribution for PDC/`total_latency`.
    pub latency: LoopLatency,
}

/// Why an admissible SCC routes to
/// [`LoopAssessment::RequiresUserDecision`] — each variant names the
/// member node whose declaration could not be statically resolved
/// (design doc D5).
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LoopDecisionReason {
    /// The member declared [`FeedbackContract::Unspecified`].
    ContractUnspecified {
        /// Member node lacking a contract.
        node: NodeId,
    },
    /// The member's gain is [`GainBound::ParameterDependent`] — the
    /// loop's worst case is not statically decidable.
    GainParameterDependent {
        /// Member node with the declaration.
        node: NodeId,
    },
    /// The member's gain is [`GainBound::Unbounded`].
    GainUnbounded {
        /// Member node with the declaration.
        node: NodeId,
    },
    /// The member's stability is [`StabilityClaim::Declared`] or
    /// [`StabilityClaim::Unknown`] — unverified stability is never
    /// treated as supported.
    StabilityUnverified {
        /// Member node with the claim.
        node: NodeId,
    },
    /// The member's clipping is [`ClippingPolicy::Undeclared`] —
    /// divergence handling inside the loop is undecided.
    ClippingUndeclared {
        /// Member node with the declaration.
        node: NodeId,
    },
}

/// The compile-time verdict for one admissible feedback SCC
/// (design doc D5). Produced by the compiler's loop assessment —
/// never by the structural validator, which only judges delay
/// legality and capability.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum LoopAssessment {
    /// Every condition met — the SCC may execute under bounded
    /// scheduling.
    Stable {
        /// What the loop was assessed as.
        report: LoopReport,
    },
    /// Structurally legal but safety is not statically decidable —
    /// the consumer must explicitly decide whether to adopt the
    /// loop (or the node must declare a contract). `reasons` is
    /// non-empty by construction.
    RequiresUserDecision {
        /// Loop identity and declared properties.
        report: LoopReport,
        /// Every reason the assessment could not decide.
        reasons: Vec<LoopDecisionReason>,
    },
    /// Capability/policy/class inconsistency — a defined failure;
    /// the plan must not publish.
    Unsupported {
        /// Human-readable defined-failure reason.
        reason: &'static str,
    },
    /// The loop's resource demand exceeds
    /// [`FeedbackResourceBudget`].
    ResourceBudgetExceeded {
        /// Required amount.
        needed: usize,
        /// Configured bound.
        max: usize,
    },
}

/// Compile-time bounds on feedback-loop resources (design doc D6
/// and the Slice-1 予算枠組み). Every field is a plan constant
/// checked at compile time — exceeding any bound yields
/// [`LoopAssessment::ResourceBudgetExceeded`], never a runtime
/// surprise.
///
/// Concrete values are provisional pending the Issue #316
/// PoC/benchmark slice, so there is deliberately no `Default`:
/// callers must state every bound explicitly rather than inherit
/// an unmeasured budget.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FeedbackResourceBudget {
    /// Max bounded passes per callback per admissible SCC — the
    /// D6-2 plan constant; convergence iteration is forbidden.
    pub max_loop_passes: u32,
    /// Max sub-block segments per callback per SCC — bounds the
    /// scheduler's subdivision work when honoring sub-block delay
    /// quanta.
    pub max_segments: u32,
    /// Max admissible feedback SCCs a single plan may carry.
    pub max_loops: usize,
    /// Max frames of delay state one feedback delay line may hold —
    /// the declared quanta converted at the domain rate plus
    /// `max_frames` headroom. Distinct from
    /// `CompilerConfig::max_delay_frames`, which bounds PDC
    /// `total_latency`, not loop rings (design doc D7: feedback
    /// delay ≠ PDC delay).
    pub max_edge_delay_frames: u64,
    /// Max summed feedback delay-line frames across the whole plan —
    /// the memory bound for all loop rings together.
    pub max_total_delay_frames: u64,
}

impl FeedbackResourceBudget {
    /// States every bound explicitly.
    #[must_use]
    pub const fn new(
        max_loop_passes: u32,
        max_segments: u32,
        max_loops: usize,
        max_edge_delay_frames: u64,
        max_total_delay_frames: u64,
    ) -> Self {
        Self {
            max_loop_passes,
            max_segments,
            max_loops,
            max_edge_delay_frames,
            max_total_delay_frames,
        }
    }
}

#[cfg(test)]
mod tests {
    use ruviform_graph::{GraphBuilder, NodeDef, NodeKind};
    use ruviform_rt::RtContext;

    use super::*;
    use crate::typed::{GraphProcessor, NodeIo};

    #[test]
    fn gain_bound_bounded_requires_finite_non_negative() {
        assert_eq!(
            GainBound::bounded(1.5),
            Some(GainBound::Bounded { bound: 1.5 })
        );
        assert_eq!(
            GainBound::bounded(0.0),
            Some(GainBound::Bounded { bound: 0.0 })
        );
        assert_eq!(GainBound::bounded(-1.0), None);
        assert_eq!(GainBound::bounded(f32::NAN), None);
        assert_eq!(GainBound::bounded(f32::INFINITY), None);
        assert_eq!(GainBound::bounded(f32::NEG_INFINITY), None);
    }

    #[test]
    fn feedback_contract_unspecified_is_the_trait_default() {
        assert_eq!(FeedbackContract::UNSPECIFIED, FeedbackContract::Unspecified);
        // A processor that declares nothing gets the opt-in default —
        // the same shape as `io_geometry`'s `Unspecified`.
        let processor = |_: &mut NodeIo<'_>, _: &RtContext| {};
        assert_eq!(
            GraphProcessor::feedback_contract(&processor),
            FeedbackContract::Unspecified
        );
    }

    #[test]
    fn declared_contract_and_assessment_payloads_compose() {
        let contract = FeedbackContract::Declared {
            class: FeedbackClass::DspFeedback,
            gain: GainBound::bounded(0.9).expect("0.9 is a valid bound"),
            clipping: ClippingPolicy::Defined {
                kind: ClipKind::Soft,
            },
            stability: StabilityClaim::Verified {
                scope: StabilityScope { id: 1 },
            },
        };
        assert!(matches!(contract, FeedbackContract::Declared { .. }));

        // `NodeId`s are builder-issued — take a real one through the
        // IR path rather than constructing the private field.
        let mut builder = GraphBuilder::new();
        let (member, _) = builder.add_node(&NodeDef {
            kind: NodeKind::Processor,
            ports: Vec::new(),
        });

        let report = LoopReport {
            members: vec![member],
            domain: SignalDomain::Audio,
            class: FeedbackClass::DspFeedback,
            min_explicit_quanta: 64,
            gain: GainBound::bounded(0.9).expect("0.9 is a valid bound"),
            latency: LoopLatency::Declared { frames: 128 },
        };
        let assessment = LoopAssessment::RequiresUserDecision {
            report,
            reasons: vec![LoopDecisionReason::ContractUnspecified { node: member }],
        };
        assert!(matches!(
            assessment,
            LoopAssessment::RequiresUserDecision { .. }
        ));
    }

    #[test]
    fn resource_budget_states_every_bound() {
        let budget = FeedbackResourceBudget::new(4, 8, 2, 8192, 16384);
        assert_eq!(budget.max_loop_passes, 4);
        assert_eq!(budget.max_segments, 8);
        assert_eq!(budget.max_loops, 2);
        assert_eq!(budget.max_edge_delay_frames, 8192);
        assert_eq!(budget.max_total_delay_frames, 16384);
    }
}
