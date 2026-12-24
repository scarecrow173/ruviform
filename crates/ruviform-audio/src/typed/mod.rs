//! Typed Graph IR → prepared audio plan → single-owner RT runtime
//! (Issue #195 / Migration M2).
//!
//! The non-RT side compiles a [`ruviform_graph::ValidatedGraph`] into
//! an immutable [`PreparedPlan`] ([`Compiler`]): deterministic
//! schedule, bounded buffer slots (max count / frames / alignment at
//! prepare), fan-in merge bindings and merge-point PDC delay lines.
//! The RT side ([`RtRuntime`]) is the single owner of the stable
//! processor slot registry and drives the schedule inside the RT
//! contract — no allocation, no blocking lock, no OS I/O, no
//! destructors; retired objects travel [`ruviform_rt::Retirer`]
//! channels to non-RT drains owned by [`GraphRuntime`].
//!
//! See `f0fccbd03243:docs/designs/issue-195-m2-typed-graph-compiler-buffer-pdc-rt-runtime-ownership-activation.md`.

mod buffer;
mod compile;
mod continuity;
pub mod control;
mod feedback;
#[doc(hidden)]
pub mod feedback_cost_poc;
mod geometry;
mod io;
pub mod matrix;
pub mod mixed;
pub use matrix::{ChannelMatrixProcessor, MatrixBudget, MatrixError, MatrixRow, Tap};
pub mod probe;
mod runtime;

pub use buffer::{AlignedSamples, DEFAULT_ALIGNMENT, DelayLine, Slot, SlotSpec};
pub use compile::{
    AudioFeedbackOptions, AudioLoopDeclaration, CompileError, CompiledPlan, Compiler,
    CompilerConfig, DelaySpec, EdgeBinding, FactoryError, InputBinding, Install, InstalledInfo,
    NodeFactory, PrepareOutcome, PreparedPlan, ScheduledNode, SlotAllocator,
};
pub use continuity::{ContinuityCompiledPlan, DelayContinuityError, DelayContinuityIntent};
pub use feedback::{
    ClipKind, ClippingPolicy, FeedbackContract, FeedbackPlan, FeedbackResourceBudget,
    FeedbackRingSpec, FeedbackRingSpecError, GainBound, LoopAssessment, LoopAssessmentOutcome,
    LoopAssessor, LoopDecisionReason, LoopLatency, LoopReport, StabilityClaim, StabilityScope,
};
pub use geometry::ProcessorIoGeometry;
pub use io::{InputView, NodeIo, OutputView};
pub use runtime::{
    ActivationError, GraphProcessor, GraphRuntime, NodeEvent, OfflineRenderSupport,
    PrecommitPublishError, ProcessError, RtRuntime, RuntimeCommand, RuntimeFault, SharedStatus,
    SharedStatusSnapshot,
};
