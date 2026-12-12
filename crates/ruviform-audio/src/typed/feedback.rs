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
//! [`LoopAssessor`] evaluates the SCCs a
//! [`FeedbackValidator`](ruviform_graph::FeedbackValidator) recorded
//! on a [`ValidatedGraph`](ruviform_graph::ValidatedGraph) as a pure
//! analysis API — it is never called by the compiler or runtime, and
//! the compiler keeps rejecting every non-zero-delay edge with
//! [`CompileError::UnsupportedEdgeDelay`](crate::typed::CompileError),
//! so no `FeedbackValidator`-admitted cyclic spec can execute under
//! undefined semantics. Bounded scheduling itself remains
//! unimplemented.
//!
//! Design contract:
//! `docs/designs/issue-316-explicit-delay-feedback-graph-design.md`
//! D5–D8.

use std::collections::{BTreeMap, BTreeSet};

use ruviform_graph::{
    ConnectionId, EdgeDelay, EdgeScheduleClass, FeedbackCapabilities, FeedbackClass, FeedbackScc,
    NodeId, PortFormat, PortId, SignalDomain, ValidatedGraph, canonical_feedback_class,
};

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
/// [`LoopAssessment::RequiresUserDecision`] — the per-member variants
/// name the member node whose declaration could not be statically
/// resolved; [`Self::GainCompositionOverflow`] is a property of the
/// composition itself and names no single node (design doc D5).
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
    /// Every member declared a finite [`GainBound::Bounded`] gain,
    /// but their product overflows the representable `f32` bound —
    /// the composed loop gain is [`GainBound::Unbounded`] and the
    /// loop can never read as stable on that evidence.
    GainCompositionOverflow,
}

/// The compile-time verdict for one admissible feedback SCC
/// (design doc D5). Produced by [`LoopAssessor`] — never by the
/// structural validator, which only judges delay legality and
/// capability.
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
    /// `max_frames` headroom. Scoped per schedule region: the largest
    /// region-internal `Explicit` edge of the SCC's region budgets
    /// as one line (the same scope the scheduling-quantum gate
    /// applies — a closing edge to or from a non-member node needs
    /// the same ring for honest single-pass execution). Distinct
    /// from `CompilerConfig::max_delay_frames`, which bounds PDC
    /// `total_latency`, not loop rings (design doc D7: feedback
    /// delay ≠ PDC delay).
    pub max_edge_delay_frames: u64,
    /// Max summed feedback delay-line frames across the whole plan —
    /// every region-internal `Explicit` Audio edge contributes
    /// `quanta + max_frames`; the memory bound for all loop delay
    /// state together.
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

/// Plan-level + per-loop outcome of [`LoopAssessor::assess`].
///
/// Plan-spanning [`FeedbackResourceBudget`] bounds are checked
/// first: when one is exceeded the outcome is the single defined
/// failure and no per-loop verdicts are claimed — the plan cannot
/// run under this budget regardless of per-loop safety.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum LoopAssessmentOutcome {
    /// A plan-spanning budget bound (`max_loops` or
    /// `max_total_delay_frames`) is exceeded.
    ResourceBudgetExceeded {
        /// Required amount.
        needed: usize,
        /// Configured bound.
        max: usize,
    },
    /// Every admissible SCC was assessed. `assessments[i]`
    /// corresponds to `ValidatedGraph::feedback_sccs()[i]` — the
    /// same deterministic order, so a verdict always names its loop
    /// by position.
    Assessed {
        /// Per-SCC verdicts in `feedback_sccs()` order.
        assessments: Vec<LoopAssessment>,
    },
}

/// One post-producer-feed feedback delay line — the bounded ring
/// state an [`EdgeScheduleClass::Closing`] `Explicit` edge needs
/// under block-quantized scheduling (Issue #316 ADR
/// `issue-316-feedback-bounded-scheduling` D1/D2; design doc
/// D6/D7).
///
/// This is a **separate bounded-state class** from the PDC
/// [`DelayLine`](crate::typed::DelayLine): PDC rings compensate
/// merge-point latency inside the DAG schedule and are accounted in
/// `total_latency`; feedback rings hold loop history and are never
/// merged into `DelaySpec`/`total_latency` (design doc D7: feedback
/// delay ≠ PDC delay). `Forward` `Explicit` edges — DAG edges,
/// inter-region edges, and intra-region forward edges — do not get
/// a [`Self`]: they execute through the existing inline-feed
/// delay-line mechanism with any `quanta >= 1`.
///
/// Execution contract (fixed by the scheduling ADR; the runtime
/// mechanism lands with the execution-path slice):
///
/// - **feed** — immediately after the producer's `process` and its
///   output `mark_written`, the producer's current block is pushed
///   through the edge's channel map into the ring (post-producer
///   feed). Because the consumer materializes before the producer
///   runs on a closing edge, only already-fed history is readable
///   and the effective delay equals the declared `quanta` exactly —
///   independent of callback length.
/// - **read** — the consumer's materialize adds ring history into
///   its scratch/input path without advancing the write cursor; it
///   never observes the producer's current-block output, which does
///   not exist yet at consumer time.
/// - **capacity** — `delay_frames + max_frames` per channel, the
///   `DelayLine` `delay + max_frames` shape, so a full callback
///   segment never clobbers the read window.
/// - **channels** — the bound *input* port's layout, the same
///   convention as [`DelaySpec::channels`](crate::typed::DelaySpec);
///   the edge's `ChannelMap` is applied at feed time
///   (producer channels → ring channels), and an unmapped edge
///   carries the producer layout through unchanged (the validator
///   already requires equal layouts or an explicit map).
/// - **warm-up/reset** — plan activation, clock-epoch
///   discontinuity, and plan-generation change re-`configure` the
///   ring to deterministic silence (the `DelayLine::configure`
///   zero-fill precedent); state carry-over is a consumer opt-in
///   deferred to a later slice.
///
/// **RT contract:** non-RT only — plan metadata produced at
/// compile; never read or mutated on the callback path.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackRingSpec {
    /// The closing [`ruviform_graph::Connection`] this ring serves.
    pub connection: ConnectionId,
    /// Bound input port — its audio layout fixes [`Self::channels`].
    pub input: PortId,
    /// Ring channel count (bound input's layout).
    pub channels: u16,
    /// Declared delay in frames — for `Audio` the `DelayAmount`
    /// quanta *are* frames (edge endpoints share `sample_rate` and
    /// `sample_format`, so no rate conversion exists).
    pub delay_frames: u64,
    /// Per-channel ring capacity: `delay_frames + max_frames` —
    /// [`FeedbackRingSpec::closing`] emits no spec when the sum
    /// exceeds `u64` ([`FeedbackRingSpecError::CapacityOverflow`]).
    pub capacity_frames: u64,
}

impl FeedbackRingSpec {
    /// Derives the ring specs a `graph` needs under
    /// block-quantized scheduling: one [`Self`] per `Explicit`
    /// edge whose [`EdgeScheduleClass`] is
    /// [`EdgeScheduleClass::Closing`], in connection declaration
    /// order. `max_frames` is the callback frame bound — the
    /// scheduling quantum of the ADR and the ring headroom.
    ///
    /// The derivation is purely structural: it does not judge
    /// quanta against the scheduling quantum (that is
    /// [`LoopAssessor`]'s defined-failure gate) nor check
    /// [`FeedbackResourceBudget`] (also the assessor's). A caller
    /// assembling an executable plan derives rings only for a
    /// graph whose assessment is fully [`LoopAssessment::Stable`].
    ///
    /// # Errors
    /// [`FeedbackRingSpecError::Inconsistent`] when the spec cannot
    /// be honored honestly — unreachable through a consistent
    /// [`ValidatedGraph`] but surfaced rather than silently
    /// tolerated (the `CompileError::Inconsistent` rule).
    /// [`FeedbackRingSpecError::CapacityOverflow`] when a closing
    /// edge's `quanta + max_frames` exceeds the `u64` range.
    pub fn closing(
        graph: &ValidatedGraph,
        max_frames: u64,
    ) -> Result<Vec<Self>, FeedbackRingSpecError> {
        let spec = graph.spec();
        let mapping = graph.mapping();
        let mut rings = Vec::new();
        for conn in spec.connections() {
            let EdgeDelay::Explicit(amount) = conn.delay() else {
                continue;
            };
            // `None` is unreachable through `ValidatedGraph` (both
            // endpoints are scheduled); only `Closing` edges need a
            // feedback ring — `Forward` uses the existing delay line.
            if mapping.edge_schedule_class(conn) != Some(EdgeScheduleClass::Closing) {
                continue;
            }
            let port = spec
                .port(conn.to().port)
                .ok_or(FeedbackRingSpecError::Inconsistent {
                    reason: "closing edge consumer port missing",
                })?;
            // Only `Audio` quanta are bound to frames; Control and
            // TimedEvent closing edges carry no audio ring (their
            // quantum basis is deferred — the assessor marks their
            // SCCs `Unsupported`).
            let PortFormat::Audio(format) = port.format() else {
                continue;
            };
            let channels = u16::try_from(format.layout.channels()).map_err(|_| {
                FeedbackRingSpecError::Inconsistent {
                    reason: "channel count exceeds u16",
                }
            })?;
            // `delay_frames + max_frames` is checked, never
            // saturated: a saturated `u64::MAX` capacity could pass a
            // `u64::MAX` budget while the true demand is larger —
            // overflow is a defined failure instead.
            let capacity_frames = amount
                .quanta()
                .checked_add(max_frames)
                .ok_or(FeedbackRingSpecError::CapacityOverflow)?;
            rings.push(Self {
                connection: conn.id(),
                input: conn.to().port,
                channels,
                delay_frames: amount.quanta(),
                capacity_frames,
            });
        }
        Ok(rings)
    }
}

/// Defined failure of [`FeedbackRingSpec::closing`] — derivation
/// stops rather than emit a spec that cannot be honored.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackRingSpecError {
    /// The graph is inconsistent — a scheduled connection's bound
    /// port does not resolve, or its channel count exceeds the
    /// `u16` plan-metadata range. Unreachable through a validated
    /// spec in practice; surfaced rather than silently tolerated.
    Inconsistent {
        /// What was found.
        reason: &'static str,
    },
    /// `delay_frames + max_frames` exceeds the `u64`
    /// plan-metadata range — the ring's capacity contract cannot be
    /// represented, so no spec is emitted. A defined failure rather
    /// than a saturated capacity that could satisfy a `u64::MAX`
    /// budget while the true demand is larger.
    CapacityOverflow,
}

impl core::fmt::Display for FeedbackRingSpecError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Inconsistent { reason } => write!(f, "inconsistent graph: {reason}"),
            Self::CapacityOverflow => write!(f, "feedback ring capacity overflows u64"),
        }
    }
}

impl core::error::Error for FeedbackRingSpecError {}

/// The feedback-loop payload a [`PreparedPlan`](crate::typed::PreparedPlan)
/// carries (Issue #316, design doc D8): per-SCC assessment reports
/// plus the closing-edge ring specs execution will allocate.
///
/// Always empty while the execution path is closed — the compiler
/// still rejects every non-zero-delay edge with
/// [`CompileError::UnsupportedEdgeDelay`](crate::typed::CompileError),
/// so no admissible SCC can reach a published plan. The fields fix
/// the storage shape ahead of the execution-path slice: `reports`
/// holds the [`LoopReport`] of every `Stable`-assessed SCC in
/// `feedback_sccs()` order (a plan publishes only when every
/// assessment is `Stable` — design doc D8), and `rings` holds
/// [`FeedbackRingSpec::closing`]'s output in connection declaration
/// order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeedbackPlan {
    /// `Stable` loop reports in `feedback_sccs()` order — the
    /// observability and consumer latency-accounting record.
    pub reports: Vec<LoopReport>,
    /// Closing-edge ring specs in connection declaration order.
    pub rings: Vec<FeedbackRingSpec>,
}

/// Non-RT analyzer for the admissible feedback SCCs a
/// [`FeedbackValidator`](ruviform_graph::FeedbackValidator) recorded
/// on a [`ValidatedGraph`] (Issue #316, design doc D5/D7).
///
/// For each recorded SCC the assessor collects member
/// [`FeedbackContract`]s through a caller-supplied lookup, re-checks
/// the agreed declared `(domain, class)` pair against its
/// [`FeedbackCapabilities`], composes the declared [`GainBound`]s,
/// and enforces [`FeedbackResourceBudget`]. The result is pure
/// analysis — **the compiler and runtime never call it**: the
/// compile path still rejects every non-zero-delay edge with
/// [`CompileError::UnsupportedEdgeDelay`](crate::typed::CompileError),
/// so an assessment can never open an execution path by itself.
///
/// **RT contract:** non-RT only — allocates; never callable from the
/// RT side.
pub struct LoopAssessor {
    /// `(domain, class)` pairs node declarations are re-checked
    /// against.
    capabilities: FeedbackCapabilities,
    /// Plan/per-loop resource bounds.
    budget: FeedbackResourceBudget,
    /// Callback frame bound — the `max_frames` headroom every
    /// feedback delay line must hold beyond its declared quanta
    /// (the `delay + max_frames` ring shape of
    /// [`DelayLine`](crate::typed::DelayLine)), and under
    /// block-quantized scheduling (Issue #316 ADR
    /// `issue-316-feedback-bounded-scheduling` D2/D3) the scheduling
    /// quantum a closing edge's `quanta` must reach.
    max_frames: u64,
}

impl LoopAssessor {
    /// Builds an assessor over `capabilities`, `budget`, and the
    /// callback `max_frames` bound used for delay-line headroom and
    /// as the block scheduling quantum for closing edges.
    #[must_use]
    pub const fn new(
        capabilities: FeedbackCapabilities,
        budget: FeedbackResourceBudget,
        max_frames: u64,
    ) -> Self {
        Self {
            capabilities,
            budget,
            max_frames,
        }
    }

    /// The capability set declared classes are re-checked against.
    #[must_use]
    pub const fn capabilities(&self) -> &FeedbackCapabilities {
        &self.capabilities
    }

    /// The resource bounds enforced by assessment.
    #[must_use]
    pub const fn budget(&self) -> FeedbackResourceBudget {
        self.budget
    }

    /// The callback frame bound used as delay-line headroom and
    /// scheduling quantum.
    #[must_use]
    pub const fn max_frames(&self) -> u64 {
        self.max_frames
    }

    /// Assesses every admissible SCC `graph` recorded.
    ///
    /// `contract_of` resolves a member [`NodeId`] to its declared
    /// [`FeedbackContract`] — return [`FeedbackContract::UNSPECIFIED`]
    /// for boundary nodes and processors that declare nothing (the
    /// same default
    /// [`GraphProcessor::feedback_contract`](crate::typed::GraphProcessor::feedback_contract)
    /// reports).
    ///
    /// Plan-spanning budget bounds are enforced before per-loop
    /// assessment: exceeding `max_loops` or `max_total_delay_frames`
    /// yields [`LoopAssessmentOutcome::ResourceBudgetExceeded`] and
    /// no per-loop verdicts. Otherwise each SCC gets a
    /// [`LoopAssessment`] in `feedback_sccs()` order.
    ///
    /// Per-loop precedence is fixed: a non-`Audio` domain (no bound
    /// delay quantum today — design doc D2), a closing edge whose
    /// `quanta` falls below the block scheduling quantum
    /// (`max_frames`, ADR D2/D3 — sub-quantum delay is a defined
    /// `Unsupported`, never a silent quantization), inconsistent
    /// member classes, or a declared class the capabilities do not
    /// permit is [`LoopAssessment::Unsupported`]; an over-budget
    /// delay line is [`LoopAssessment::ResourceBudgetExceeded`];
    /// undecidable safety is [`LoopAssessment::RequiresUserDecision`];
    /// only a fully declared, verified, in-budget loop is
    /// [`LoopAssessment::Stable`]. Unverified declarations
    /// (`Unspecified` contracts, `Declared`/`Unknown` stability,
    /// parameter-dependent or unbounded gain, undeclared clipping)
    /// and a gain composition that overflows the representable
    /// bound are never reported as stable.
    pub fn assess(
        &self,
        graph: &ValidatedGraph,
        contract_of: impl Fn(NodeId) -> FeedbackContract,
    ) -> LoopAssessmentOutcome {
        let sccs = graph.feedback_sccs();

        if sccs.len() > self.budget.max_loops {
            return LoopAssessmentOutcome::ResourceBudgetExceeded {
                needed: sccs.len(),
                max: self.budget.max_loops,
            };
        }

        // Node → condensation region — the scheduling-quantum gate
        // scope and the delay-demand grouping (every assessed SCC's
        // members share exactly one region).
        let region_of: BTreeMap<NodeId, usize> = graph
            .mapping()
            .regions()
            .iter()
            .enumerate()
            .flat_map(|(index, region)| region.members.iter().map(move |member| (*member, index)))
            .collect();

        // Region-scoped delay-state demand (Issue #316 ADR D2):
        // every `Explicit` Audio edge whose endpoints share a
        // schedule region needs delay-line state — a closing edge a
        // post-producer-feed ring, a forward edge the inline-feed
        // delay line — `quanta + max_frames` frames each. Regions
        // partition the node order, so each internal edge is counted
        // once; edges spanning regions are forward DAG-class edges
        // and carry no loop state. Scope is the whole region, not
        // SCC membership — the same scope the scheduling-quantum
        // gate applies, since a closing edge to or from a non-member
        // node needs the same ring for the region's honest
        // single-pass execution. Only `Audio` quanta are bound to
        // frames — other domains have no honest conversion and are
        // `Unsupported` per-loop anyway.
        // `quanta + max_frames` is checked, never saturated: an
        // overflowing edge's true demand exceeds the `u64` frame
        // range and therefore every representable budget — a
        // defined plan-level failure (`needed` reports the
        // saturated `u64::MAX` lower bound), never a saturated
        // demand that could pass a `u64::MAX` budget.
        let mut total_delay_frames = 0u64;
        let mut delay_demand_overflow = false;
        let mut region_delay_max: BTreeMap<usize, u64> = BTreeMap::new();
        for conn in graph.spec().connections() {
            let EdgeDelay::Explicit(amount) = conn.delay() else {
                continue;
            };
            let (Some(&from_region), Some(&to_region)) = (
                region_of.get(&conn.from().node),
                region_of.get(&conn.to().node),
            ) else {
                continue;
            };
            if from_region != to_region {
                continue;
            }
            let is_audio = graph
                .spec()
                .port(conn.to().port)
                .is_some_and(|port| port.format().domain() == SignalDomain::Audio);
            if !is_audio {
                continue;
            }
            let demand = amount
                .quanta()
                .checked_add(self.max_frames)
                .unwrap_or_else(|| {
                    delay_demand_overflow = true;
                    u64::MAX
                });
            total_delay_frames = total_delay_frames
                .checked_add(demand)
                .unwrap_or_else(|| {
                    delay_demand_overflow = true;
                    u64::MAX
                });
            region_delay_max
                .entry(from_region)
                .and_modify(|max| *max = (*max).max(demand))
                .or_insert(demand);
        }
        if delay_demand_overflow || total_delay_frames > self.budget.max_total_delay_frames {
            return LoopAssessmentOutcome::ResourceBudgetExceeded {
                needed: usize::try_from(total_delay_frames).unwrap_or(usize::MAX),
                max: usize::try_from(self.budget.max_total_delay_frames).unwrap_or(usize::MAX),
            };
        }

        let assessments = sccs
            .iter()
            .map(|scc| self.assess_scc(graph, scc, &region_of, &region_delay_max, &contract_of))
            .collect();
        LoopAssessmentOutcome::Assessed { assessments }
    }

    /// Judges one admissible SCC — scheduling-quantum gate, contract
    /// collection, class agreement, capability re-check, gain
    /// composition, per-loop delay budget, then the typed verdict.
    fn assess_scc(
        &self,
        graph: &ValidatedGraph,
        scc: &FeedbackScc,
        region_of: &BTreeMap<NodeId, usize>,
        region_delay_max: &BTreeMap<usize, u64>,
        contract_of: &dyn Fn(NodeId) -> FeedbackContract,
    ) -> LoopAssessment {
        // Only `Audio` quanta are bound to frames today; the Control
        // and TimedEvent quantum rate binding is deferred (design doc
        // D2) — `Unsupported` is the honest current answer, never a
        // silently assumed conversion.
        if scc.domain != SignalDomain::Audio {
            return LoopAssessment::Unsupported {
                reason: "feedback domain has no bound delay quantum",
            };
        }

        // Block-quantized scheduling gate (Issue #316 ADR D2/D3) —
        // structural executability precedes contract evaluation.
        if let Some(verdict) = self.scheduling_quantum_gate(graph, scc, region_of) {
            return verdict;
        }

        let mut reasons = Vec::new();
        let mut declared_classes = BTreeSet::new();
        let mut bounds = Vec::new();
        let mut saw_unspecified = false;
        let mut saw_unbounded = false;
        let mut saw_parameter_dependent = false;
        for &member in &scc.members {
            let FeedbackContract::Declared {
                class,
                gain,
                clipping,
                stability,
            } = contract_of(member)
            else {
                reasons.push(LoopDecisionReason::ContractUnspecified { node: member });
                saw_unspecified = true;
                continue;
            };
            declared_classes.insert(class);
            match gain {
                GainBound::Bounded { bound } => bounds.push(bound),
                GainBound::ParameterDependent => {
                    saw_parameter_dependent = true;
                    reasons.push(LoopDecisionReason::GainParameterDependent { node: member });
                }
                GainBound::Unbounded => {
                    saw_unbounded = true;
                    reasons.push(LoopDecisionReason::GainUnbounded { node: member });
                }
            }
            match stability {
                StabilityClaim::Verified { .. } => {}
                StabilityClaim::Declared | StabilityClaim::Unknown => {
                    reasons.push(LoopDecisionReason::StabilityUnverified { node: member });
                }
            }
            if matches!(clipping, ClippingPolicy::Undeclared) {
                reasons.push(LoopDecisionReason::ClippingUndeclared { node: member });
            }
        }

        // Member classes must agree — a mixed-class loop cannot be
        // assessed as one safety domain (design doc D5). With no
        // declarations at all the domain's canonical class stands in
        // for the report; the reasons already route the loop to
        // `RequiresUserDecision`.
        if declared_classes.len() > 1 {
            return LoopAssessment::Unsupported {
                reason: "feedback loop members declare inconsistent classes",
            };
        }
        let class = declared_classes
            .iter()
            .next()
            .copied()
            .unwrap_or_else(|| canonical_feedback_class(scc.domain));

        // The declared class is re-checked against capabilities —
        // validation admitted the SCC under the *canonical* class, so
        // a node-declared class needs its own permitted pair even when
        // it differs from the canonical one (design doc D5).
        if !self.capabilities.is_permitted(scc.domain, class) {
            return LoopAssessment::Unsupported {
                reason: "declared feedback class is not permitted for the domain",
            };
        }

        // Worst-case loop gain composition — provisional product rule
        // pending the Issue #316 measurement slice (the design defers
        // the exact composition). The tri-state is preserved: any
        // unproven or unbounded member collapses the composed bound
        // to `Unbounded`, a parameter-dependent member to
        // `ParameterDependent`. A product that overflows the
        // representable `f32` bound is `Unbounded` too — and since
        // every member bound was finite, no per-member reason exists,
        // so the composition itself is recorded as the reason. An
        // unbounded composed gain can never be stable evidence.
        let gain = if !saw_unspecified && !saw_unbounded && !saw_parameter_dependent {
            let composed = compose_gain_product(&bounds);
            if matches!(composed, GainBound::Unbounded) {
                reasons.push(LoopDecisionReason::GainCompositionOverflow);
            }
            composed
        } else if saw_unbounded || saw_unspecified {
            GainBound::Unbounded
        } else {
            GainBound::ParameterDependent
        };

        let report = LoopReport {
            members: scc.members.clone(),
            domain: scc.domain,
            class,
            min_explicit_quanta: scc.min_explicit_quanta,
            gain,
            // No declaration channel exists yet — group latency is
            // never estimated (design doc D7).
            latency: LoopLatency::Undetermined,
        };

        // Per-loop delay-line demand: the SCC's schedule region's
        // largest region-internal `Explicit` Audio edge budgets as
        // one `quanta + max_frames` line — the same region scope the
        // scheduling-quantum gate applies (a closing edge to or from
        // a non-member node needs the same ring for the region's
        // honest single-pass execution).
        let needed_edge_frames = scc
            .members
            .first()
            .and_then(|member| region_of.get(member))
            .and_then(|region| region_delay_max.get(region))
            .copied()
            .unwrap_or(0);
        if needed_edge_frames > self.budget.max_edge_delay_frames {
            return LoopAssessment::ResourceBudgetExceeded {
                needed: usize::try_from(needed_edge_frames).unwrap_or(usize::MAX),
                max: usize::try_from(self.budget.max_edge_delay_frames).unwrap_or(usize::MAX),
            };
        }

        if reasons.is_empty() {
            LoopAssessment::Stable { report }
        } else {
            LoopAssessment::RequiresUserDecision { report, reasons }
        }
    }

    /// Block-quantized scheduling gate (Issue #316 ADR D2/D3): an
    /// `Explicit` edge inside the SCC's schedule region whose
    /// producer does not precede its consumer is *closing* — the
    /// consumer materializes before the producer's current output
    /// exists, so honest execution needs `quanta >= max_frames`
    /// plus the post-producer feed ring. A sub-quantum closing edge
    /// is a defined `Unsupported`: redesign the delay, wait for
    /// sub-block mode, or drop the loop — never a silent
    /// quantization and never a user decision. Forward edges keep
    /// any `quanta >= 1`, sub-block included. The scope is the whole
    /// region, not just SCC membership: a closing edge to or from a
    /// non-member node makes the region's single-pass execution
    /// dishonest the same way.
    ///
    /// Returns the `Unsupported` verdict on the first violation, or
    /// `None` when every region `Explicit` edge in the SCC's domain
    /// meets the quantum.
    fn scheduling_quantum_gate(
        &self,
        graph: &ValidatedGraph,
        scc: &FeedbackScc,
        region_of: &BTreeMap<NodeId, usize>,
    ) -> Option<LoopAssessment> {
        let region_index = *region_of.get(scc.members.first()?)?;
        let region = &graph.mapping().regions()[region_index];
        let spec = graph.spec();
        spec.connections().iter().find_map(|conn| {
            let EdgeDelay::Explicit(amount) = conn.delay() else {
                return None;
            };
            if amount.quanta() >= self.max_frames {
                return None;
            }
            let in_region = region.members.contains(&conn.from().node)
                && region.members.contains(&conn.to().node);
            let in_domain = spec
                .port(conn.to().port)
                .is_some_and(|port| port.format().domain() == scc.domain);
            let closing = matches!(
                graph.mapping().edge_schedule_class(conn),
                Some(EdgeScheduleClass::Closing)
            );
            (in_region && in_domain && closing).then_some(LoopAssessment::Unsupported {
                reason: "feedback delay below the block scheduling quantum",
            })
        })
    }
}

/// Product composition of per-node gain bounds — the provisional
/// loop-gain rule pending the Issue #316 measurement slice. The
/// `f64` intermediate keeps rounding below `f32` precision; a
/// product that cannot be represented as a finite `f32` bound
/// collapses to [`GainBound::Unbounded`] rather than silently
/// saturating, and the assessor surfaces that collapse as
/// [`LoopDecisionReason::GainCompositionOverflow`].
#[expect(clippy::cast_possible_truncation)]
fn compose_gain_product(bounds: &[f32]) -> GainBound {
    let product = bounds.iter().fold(1.0f64, |acc, b| acc * f64::from(*b));
    if product.is_finite() && product <= f64::from(f32::MAX) {
        GainBound::bounded(product as f32).unwrap_or(GainBound::Unbounded)
    } else {
        GainBound::Unbounded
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
    fn compose_gain_product_collapses_unrepresentable_products() {
        assert_eq!(
            compose_gain_product(&[f32::MAX, f32::MAX]),
            GainBound::Unbounded
        );
        assert_eq!(
            compose_gain_product(&[f32::MAX, 1.0]),
            GainBound::bounded(f32::MAX).expect("f32::MAX is valid")
        );
        assert_eq!(
            compose_gain_product(&[0.5, 0.25]),
            GainBound::bounded(0.125).expect("0.125 is valid")
        );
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
