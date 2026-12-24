//! Stable-slot RT runtime and its non-RT owner.
//!
//! [`GraphRuntime`] (non-RT) compiles, installs/removes processors
//! through a generation-tagged SPSC command channel, and publishes
//! immutable [`PreparedPlan`]s through [`ruviform_rt::slot`].
//! [`RtRuntime`] (single RT owner) reads the last-good plan through a
//! [`SnapshotGuard`] — whose drop already retires the `Arc` through
//! the reader's own [`Retirer`] — applies install/remove commands on
//! generation change, delivers generation-matching events, runs the
//! schedule, and never runs a destructor: displaced processors go to
//! the processor [`Retirer`] drained by [`GraphRuntime::collect`].

use core::cell::{Ref, RefCell, RefMut};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ruviform_graph::{NodeId, NodeSpec, PortId, ValidatedGraph};
use ruviform_rt::{
    Consumer, DropCollector, Producer, Retirer, RtContext, SnapshotReader, SnapshotWriter,
    retire_channel,
};

use super::buffer::{DelayLine, Slot};
use super::compile::{
    AudioFeedbackOptions, CompileError, CompiledPlan, Compiler, CompilerConfig, Install,
    InstalledInfo, NodeFactory, PreparedPlan, ScheduledNode, SlotAllocator,
};
use super::continuity::{
    ContinuityCompiledPlan, ContinuityProvenance, DelayContinuityError, DelayContinuityIntent,
    DelayPlacement,
};
use super::feedback::{FeedbackContract, FeedbackPlan};
use super::geometry::ProcessorIoGeometry;
use super::io::NodeIo;
use super::probe::{ProbeDeck, TapKind};
use ruviform_media_core::EngineFrame;

/// RT-suitable per-node processor — the object-safe counterpart of
/// `ruviform_rt::RtProcessor` for borrowed multi-port I/O (its `type
/// Io` associated type cannot express `&mut NodeIo<'_>` on `dyn`).
/// The `&RtContext` capability gating contract is preserved: only a
/// driver inside an RT contract section can call `process`/`event`.
pub trait GraphProcessor: Send {
    /// Processing latency in frames, consulted by the compiler's PDC
    /// pass. Non-RT only (called at compile, cached in the registry).
    fn latency(&self) -> u32 {
        0
    }

    /// Exact I/O geometry required by this processor. Non-RT only
    /// (consulted at compile/publish and cached in the registry).
    /// The default is intentionally unspecified: dynamic processors keep
    /// the existing typed-graph contract, while exact processors let the
    /// compiler reject incompatible node formats before activation.
    fn io_geometry(&self) -> ProcessorIoGeometry {
        ProcessorIoGeometry::Unspecified
    }

    /// Opt-in feedback-loop contract declaration (Issue #316,
    /// design doc D5). Non-RT only — consulted at compile when the
    /// node belongs to an admissible feedback SCC; the result is
    /// cached in the registry mirror like [`Self::io_geometry`].
    /// The default [`FeedbackContract::Unspecified`] declares
    /// nothing: an SCC member without a declared contract can only
    /// produce `LoopAssessment::RequiresUserDecision`, never silent
    /// admission into a feedback loop.
    fn feedback_contract(&self) -> FeedbackContract {
        FeedbackContract::UNSPECIFIED
    }

    /// Called once after install, before the first `process`.
    /// RT-suitable — must be bounded, non-allocating.
    fn activate(&mut self, _ctx: &RtContext) {}

    /// Generation-checked event delivery. RT-suitable.
    fn event(&mut self, _ev: &NodeEvent, _ctx: &RtContext) {}

    /// One processing block. RT contract: no allocation, no heavy
    /// clone, no blocking lock, no blocking, no OS I/O.
    fn process(&mut self, io: &mut NodeIo<'_>, ctx: &RtContext);

    /// Called once before removal. RT-suitable — bounded.
    fn deactivate(&mut self, _ctx: &RtContext) {}

    /// Non-RT restriction on the instance's offline attestation. Override if
    /// equal channel counts alone do not establish the certified node format.
    /// This can only narrow support; returning true never upgrades Unknown.
    fn matches_offline_node(&self, _node: &NodeSpec) -> bool {
        true
    }

    /// Offline (non-realtime) sequential render support for this
    /// instance — the capability gate of the Issue #198 sequential
    /// driver. `Unknown` (the default) is *never* treated as
    /// supported: an Exact Render preflight rejects every processor
    /// that does not report [`OfflineRenderSupport::Verified`].
    /// Non-RT only (consulted at prepare time).
    ///
    /// `Verified` は plugin 実装や ABI 一般の性質ではなく、この instance に
    /// 結び付けられた scoped attestation の有効範囲でのみ意味を持つ。
    /// 呼び出し側は scope 外の render program・初期 state・host mode・
    /// process config へこの値を一般化してはならない。
    fn offline_support(&self) -> OfflineRenderSupport {
        OfflineRenderSupport::Unknown
    }
}

/// Whether a processor instance can reproduce its real-time behavior
/// under a sequential offline render. The tri-state mirrors
/// [`ruviform_media_core::InBlockTransportSupport`]:
/// only end-to-end *verified* support authorizes an Exact Render —
/// declared-but-unverified and unknown both reject at preflight.
///
/// `Verified` の有効範囲は常に scoped である。少なくとも plugin identity/
/// artifact、ABI、host mode、adapter revision、sample rate・process config・
/// block contract、transport/event program、初期 state、latency/tail、live
/// input の有無を含む verification scope に結び付き、VST3/CLAP という
/// plugin 標準一般や、同じ plugin の別条件へ自動適用されない。証拠は
/// 独立 reference 実行との bit-exact 一致、または block 分割と浮動小数点
/// 順序を明示した byte/PCM oracle による一致でなければならない。
/// `Declared` は未検証の宣言、`Unknown` は未確立であり、どちらも
/// supported ではない。
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum OfflineRenderSupport {
    /// Support not established — never treated as supported.
    Unknown,
    /// Declared by the implementation but not verified — never treated
    /// as supported.
    Declared,
    /// Verified stateful-offline equivalence for this instance within
    /// the attested scope only — never a VST3/CLAP-wide claim.
    Verified,
}

impl<F> GraphProcessor for F
where
    F: FnMut(&mut NodeIo<'_>, &RtContext) + Send,
{
    fn process(&mut self, io: &mut NodeIo<'_>, ctx: &RtContext) {
        self(io, ctx);
    }
}

/// Generation-tagged processor registry command — the only path by
/// which instances move to or leave the RT side.
#[non_exhaustive]
pub enum RuntimeCommand {
    /// Install `processor` at `slot` for `generation` (replacing any
    /// occupant, which is deactivated and retired).
    Install {
        /// Target generation.
        generation: u64,
        /// Registry slot.
        slot: usize,
        /// Instance (deactivated+retired on replace).
        processor: Box<dyn GraphProcessor>,
    },
    /// Remove the occupant of `slot` for `generation`.
    Remove {
        /// Target generation.
        generation: u64,
        /// Registry slot.
        slot: usize,
    },
    /// A compiler-verified unchanged delay line; generated only by
    /// the transactional continuity publisher.
    RetainDelay {
        /// Target generation.
        generation: u64,
        /// Required prior active generation.
        previous_generation: u64,
        /// Verified same arena index on both plans.
        line: usize,
    },
    /// Compiler-verified old-to-new history relocation.
    RelocateDelay {
        /// Target generation.
        generation: u64,
        /// Required prior active generation.
        previous_generation: u64,
        /// Old ring index.
        source: usize,
        /// New ring index.
        destination: usize,
    },
    /// One precomputed swap in the admitted relocation permutation.
    SwapDelay {
        /// Target generation.
        generation: u64,
        /// Required prior active generation.
        previous_generation: u64,
        /// First arena index.
        a: usize,
        /// Second arena index.
        b: usize,
    },
}

/// Control event routed to a node's processor — only delivered when
/// its `generation` matches the runtime's active plan generation.
pub struct NodeEvent {
    /// Plan generation this event targets.
    pub generation: u64,
    /// Destination node.
    pub node: NodeId,
    /// Caller-defined opcode (parameter kind etc.).
    pub opcode: u32,
    /// Caller-defined payload.
    pub value: f32,
}

/// Fault kinds surfaced to non-RT as shared-status bit flags.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u64)]
pub enum RuntimeFault {
    /// A consumer read a producer slot not written this callback.
    UninitializedRead = 1 << 0,
    /// A scheduled node's registry slot held no processor.
    MissingProcessor = 1 << 1,
    /// A stale-generation command/event was discarded.
    StaleDiscarded = 1 << 2,
    /// The processor retire channel overflowed (leak-on-full).
    RetireOverflow = 1 << 3,
    /// A retired plan `Arc` overflowed the snapshot channel
    /// (leak-on-full, observed via `writer.retire_overflows()`).
    PlanRetireOverflow = 1 << 4,
    /// The RT predecessor or geometry disagreed with an admitted
    /// continuation. All candidate histories were reset, never mis-retained.
    DelayContinuityLost = 1 << 5,
}

/// Counters shared with the non-RT side — atomics only, safe to load
/// from either side (non-blocking by construction).
#[derive(Debug, Default)]
pub struct SharedStatus {
    /// Events dropped for generation mismatch.
    pub stale_events: AtomicU64,
    /// Commands dropped for generation mismatch.
    pub stale_commands: AtomicU64,
    /// Uninitialized-read rejections.
    pub uninit_reads: AtomicU64,
    /// Processor retire overflows (leak-on-full).
    pub retire_overflows: AtomicU64,
    /// Plan `Arc` retire overflows — mirrored from
    /// `SnapshotWriter::retire_overflows` by [`GraphRuntime::collect`].
    pub plan_retire_overflows: AtomicU64,
    /// `RuntimeFault` bit set.
    pub fault_flags: AtomicU64,
    /// Active plan generation as observed by the RT side.
    pub active_generation: AtomicU64,
}

/// Point-in-time readout of [`SharedStatus`].
#[derive(Copy, Clone, Debug, Default)]
pub struct SharedStatusSnapshot {
    /// See [`SharedStatus::stale_events`].
    pub stale_events: u64,
    /// See [`SharedStatus::stale_commands`].
    pub stale_commands: u64,
    /// See [`SharedStatus::uninit_reads`].
    pub uninit_reads: u64,
    /// See [`SharedStatus::retire_overflows`].
    pub retire_overflows: u64,
    /// See [`SharedStatus::plan_retire_overflows`].
    pub plan_retire_overflows: u64,
    /// See [`SharedStatus::fault_flags`].
    pub fault_flags: u64,
    /// See [`SharedStatus::active_generation`].
    pub active_generation: u64,
}

impl SharedStatus {
    /// Records an uninitialized-read rejection (`UninitializedRead`
    /// flag + counter).
    pub(crate) fn record_uninit_read(&self) {
        self.uninit_reads.fetch_add(1, Ordering::Relaxed);
        self.fault_flags
            .fetch_or(RuntimeFault::UninitializedRead as u64, Ordering::Relaxed);
    }

    fn flag(&self, fault: RuntimeFault) {
        self.fault_flags.fetch_or(fault as u64, Ordering::Relaxed);
    }

    pub(crate) fn record_stale_commands(&self) {
        self.stale_commands.fetch_add(1, Ordering::Relaxed);
        self.flag(RuntimeFault::StaleDiscarded);
    }

    fn record_stale_events(&self) {
        self.stale_events.fetch_add(1, Ordering::Relaxed);
        self.flag(RuntimeFault::StaleDiscarded);
    }

    fn record_missing_processor(&self) {
        self.flag(RuntimeFault::MissingProcessor);
    }

    fn record_proc_retire_overflow(&self) {
        self.retire_overflows.fetch_add(1, Ordering::Relaxed);
        self.flag(RuntimeFault::RetireOverflow);
    }

    /// Consistent-enough point-in-time copy (relaxed loads; counters
    /// are monotonic so the snapshot is never inconsistent).
    #[must_use]
    pub fn snapshot(&self) -> SharedStatusSnapshot {
        SharedStatusSnapshot {
            stale_events: self.stale_events.load(Ordering::Relaxed),
            stale_commands: self.stale_commands.load(Ordering::Relaxed),
            uninit_reads: self.uninit_reads.load(Ordering::Relaxed),
            retire_overflows: self.retire_overflows.load(Ordering::Relaxed),
            plan_retire_overflows: self.plan_retire_overflows.load(Ordering::Relaxed),
            fault_flags: self.fault_flags.load(Ordering::Relaxed),
            active_generation: self.active_generation.load(Ordering::Relaxed),
        }
    }
}

/// Publish/activate failure — nothing was published and no registry
/// state changed (last-good rollback).
#[non_exhaustive]
#[derive(Debug)]
pub enum ActivationError {
    /// The command channel could not accept every install/remove.
    CommandChannelFull,
    /// The event channel is full.
    EventChannelFull,
    /// A transactional publisher requires the prior published generation
    /// to have completed RT activation before reserving a new delta.
    PreviousGenerationPending {
        /// Last published generation.
        published: u64,
        /// Generation observed active by the RT owner.
        active: u64,
    },
    /// A plan tag was already attempted, or is older than an attempted tag.
    GenerationNotFresh {
        /// Candidate generation.
        attempted: u64,
        /// Greatest tag ever attempted.
        last_attempt: u64,
    },
    /// A requested delay history could not be verified.
    DelayContinuity(DelayContinuityError),
}

impl core::fmt::Display for ActivationError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::CommandChannelFull => f.write_str("command channel full — nothing published"),
            Self::EventChannelFull => f.write_str("event channel full"),
            Self::PreviousGenerationPending { published, active } => {
                write!(
                    f,
                    "published generation {published} is not yet RT-active ({active})"
                )
            }
            Self::GenerationNotFresh {
                attempted,
                last_attempt,
            } => write!(
                f,
                "generation {attempted} must be newer than last attempt {last_attempt}"
            ),
            Self::DelayContinuity(error) => core::fmt::Display::fmt(error, f),
        }
    }
}

impl core::error::Error for ActivationError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::DelayContinuity(error) => Some(error),
            _ => None,
        }
    }
}

/// A transactional graph publication was rejected before the plan changed.
///
/// **RT contract:** non-RT only — the caller's error may own resources.
#[non_exhaustive]
#[derive(Debug)]
pub enum PrecommitPublishError<E> {
    /// Candidate admission failed before the callback was invoked.
    Activation(ActivationError),
    /// The callback refused its external commit. Nothing was published.
    Precommit(E),
}

impl<E: core::fmt::Display> core::fmt::Display for PrecommitPublishError<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Activation(error) => core::fmt::Display::fmt(error, f),
            Self::Precommit(error) => write!(f, "precommit rejected — nothing published: {error}"),
        }
    }
}

impl<E: core::error::Error + 'static> core::error::Error for PrecommitPublishError<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Activation(error) => Some(error),
            Self::Precommit(error) => Some(error),
        }
    }
}

/// Runtime-side process failure.
#[non_exhaustive]
#[derive(Debug)]
pub enum ProcessError {
    /// `frames` exceeded `CompilerConfig::max_frames`.
    FramesExceedMax {
        /// Presented.
        got: usize,
        /// Bound.
        max: usize,
    },
}

impl core::fmt::Display for ProcessError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::FramesExceedMax { got, max } => {
                write!(f, "callback frames {got} exceed prepared max {max}")
            }
        }
    }
}

impl core::error::Error for ProcessError {}

/// RT scratch for an entire generation's delay placement. Validate
/// every source and simulate the permutation before touching storage.
/// Only preallocated metadata is changed while consuming commands.
struct DelayActivation {
    active_len: usize,
    from: Vec<Option<usize>>,
    order: Vec<usize>,
    swaps: Vec<(usize, usize)>,
    invalid: bool,
}

impl DelayActivation {
    fn new(capacity: usize) -> Self {
        Self {
            active_len: 0,
            from: vec![None; capacity],
            order: (0..capacity).collect(),
            swaps: Vec::with_capacity(capacity.saturating_sub(1)),
            invalid: false,
        }
    }

    fn begin(&mut self) {
        self.from.fill(None);
        for (i, entry) in self.order.iter_mut().enumerate() {
            *entry = i;
        }
        self.swaps.clear();
        self.invalid = false;
    }

    fn retain(
        &mut self,
        predecessor_matches: bool,
        source: usize,
        destination: usize,
        next_len: usize,
    ) {
        if predecessor_matches
            && source < self.active_len
            && destination < next_len
            && let Some(entry) = self.from.get_mut(destination)
            && entry.is_none()
        {
            *entry = Some(source);
        } else {
            self.invalid = true;
        }
    }

    fn swap(&mut self, predecessor_matches: bool, a: usize, b: usize) {
        if predecessor_matches
            && a != b
            && a < self.order.len()
            && b < self.order.len()
            && self.swaps.len() < self.order.len().saturating_sub(1)
        {
            self.order.swap(a, b);
            self.swaps.push((a, b));
        } else {
            self.invalid = true;
        }
    }

    fn finish(
        &mut self,
        plan: &PreparedPlan,
        delays: &[RefCell<DelayLine>],
        status: &SharedStatus,
    ) {
        // The simulated permutation is bijective. Matching each retained
        // destination's origin also rules out duplicate retained sources.
        let valid = !self.invalid
            && self.from.iter().enumerate().all(|(destination, source)| {
                source.is_none_or(|source| {
                    self.order[destination] == source
                        && delays
                            .get(source)
                            .zip(plan.delays.get(destination))
                            .is_some_and(|(cell, spec)| {
                                cell.borrow().matches_shape(
                                    spec.channels,
                                    usize::try_from(spec.delay).unwrap_or(usize::MAX),
                                )
                            })
                })
            });
        if valid {
            for &(a, b) in &self.swaps {
                // Whole ring ownership (including sample allocation and
                // per-channel cursor) moves; no sample copy or destructor.
                delays[a].swap(&delays[b]);
            }
        } else {
            status.flag(RuntimeFault::DelayContinuityLost);
            self.from.fill(None);
        }
        for (i, spec) in plan.delays.iter().enumerate() {
            if self.from[i].is_none()
                && let Some(cell) = delays.get(i)
            {
                cell.borrow_mut().configure(
                    spec.channels,
                    usize::try_from(spec.delay).unwrap_or(usize::MAX),
                );
            }
        }
        self.active_len = plan.delays.len();
    }
}

/// Interior mutable runtime state — `RefCell`-wrapped so the
/// [`SnapshotGuard`]'s borrow of `reader` stays disjoint from
/// everything the callback mutates. Single-threaded by construction
/// (the whole [`RtRuntime`] is `!Sync`).
struct RtState {
    /// Install/remove command inbound side.
    commands: Consumer<RuntimeCommand>,
    /// Event inbound side.
    events: Consumer<NodeEvent>,
    /// Stable processor registry — `processors[pslot]`.
    processors: Vec<Option<Box<dyn GraphProcessor>>>,
    /// Deferred processor destruction.
    procs_retirer: Retirer<Box<dyn GraphProcessor>>,
    /// Generation currently reflected by `processors`.
    active_generation: u64,
    /// Preallocated scratch and predecessor ring count for relocation.
    delay_activation: DelayActivation,
    /// Callback counter — the slot write-stamp clock.
    seq: u64,
    /// Absolute frame position of the *next* block's first frame —
    /// the probe `sample_position` clock (Issue #185).
    frame_cursor: u64,
}

impl RtState {
    /// Retires an uninstalled or already deactivated processor — the `Box`
    /// destructor runs on the non-RT side via the retirer, never here.
    fn retire_processor(&mut self, status: &SharedStatus, processor: Box<dyn GraphProcessor>) {
        let before = self.procs_retirer.overflows();
        self.procs_retirer.retire(processor);
        if self.procs_retirer.overflows() > before {
            status.record_proc_retire_overflow();
        }
    }

    /// Applies install/remove commands for `plan.generation` and
    /// reconfigures slot/delay *metadata* (channel counts and delay
    /// amounts only — re-shaping never allocates).
    fn activate_generation(
        &mut self,
        plan: &PreparedPlan,
        arena: &[RefCell<Slot>],
        delays: &[RefCell<DelayLine>],
        status: &SharedStatus,
        ctx: &RtContext,
    ) {
        self.delay_activation.begin();
        while let Ok(cmd) = self.commands.try_pop() {
            let applies = match &cmd {
                RuntimeCommand::Install { generation, .. }
                | RuntimeCommand::Remove { generation, .. }
                | RuntimeCommand::RetainDelay { generation, .. }
                | RuntimeCommand::RelocateDelay { generation, .. }
                | RuntimeCommand::SwapDelay { generation, .. } => *generation == plan.generation,
            };
            if !applies {
                status.record_stale_commands();
                if let RuntimeCommand::Install { processor, .. } = cmd {
                    self.retire_processor(status, processor);
                }
                continue;
            }
            match cmd {
                RuntimeCommand::Install {
                    slot, processor, ..
                } => {
                    if slot < self.processors.len() {
                        if let Some(mut old) = self.processors[slot].replace(processor) {
                            old.deactivate(ctx);
                            self.retire_processor(status, old);
                        }
                        if let Some(p) = self.processors[slot].as_mut() {
                            p.activate(ctx);
                        }
                    } else {
                        status.record_missing_processor();
                        self.retire_processor(status, processor);
                    }
                }
                RuntimeCommand::Remove { slot, .. } => {
                    if let Some(mut old) = self.processors.get_mut(slot).and_then(Option::take) {
                        old.deactivate(ctx);
                        self.retire_processor(status, old);
                    }
                }
                RuntimeCommand::RetainDelay {
                    previous_generation,
                    line,
                    ..
                } => {
                    self.delay_activation.retain(
                        previous_generation == self.active_generation,
                        line,
                        line,
                        plan.delays.len(),
                    );
                }
                RuntimeCommand::RelocateDelay {
                    previous_generation,
                    source,
                    destination,
                    ..
                } => {
                    self.delay_activation.retain(
                        previous_generation == self.active_generation,
                        source,
                        destination,
                        plan.delays.len(),
                    );
                }
                RuntimeCommand::SwapDelay {
                    previous_generation,
                    a,
                    b,
                    ..
                } => {
                    self.delay_activation
                        .swap(previous_generation == self.active_generation, a, b);
                }
            }
        }
        for (i, spec) in plan.slots.iter().enumerate() {
            if let Some(cell) = arena.get(i) {
                cell.borrow_mut().configure(spec.channels);
            }
        }
        self.delay_activation.finish(plan, delays, status);
        self.active_generation = plan.generation;
        status
            .active_generation
            .store(plan.generation, Ordering::Release);
    }

    /// Deactivates and retires every installed processor — shutdown
    /// path (`RtRuntime::drop`); destructor work stays deferred.
    fn shutdown(&mut self, status: &SharedStatus) {
        let ctx = RtContext::mint();
        for i in 0..self.processors.len() {
            if let Some(mut processor) = self.processors[i].take() {
                processor.deactivate(&ctx);
                self.retire_processor(status, processor);
            }
        }
    }
}

/// Non-RT owner: compiles, pushes install/remove commands, publishes
/// plans, and drains every retire channel.
///
/// **RT contract:** every method is non-RT only.
pub struct GraphRuntime {
    pub(super) config: CompilerConfig,
    // Failed publication can leave commands queued. Never reuse that tag.
    pub(super) last_attempt: u64,
    pub(super) contracts: BTreeMap<NodeId, FeedbackContract>,
    writer: SnapshotWriter<PreparedPlan>,
    commands: Producer<RuntimeCommand>,
    events: Producer<NodeEvent>,
    procs_retired: DropCollector<Box<dyn GraphProcessor>>,
    registry: BTreeMap<NodeId, InstalledInfo>,
    alloc: SlotAllocator,
    status: Arc<SharedStatus>,
    generation: u64,
    /// The last successfully published plan — retained so probe
    /// resolution (Issue #185) and other non-RT observers can read
    /// the active wiring without touching the snapshot slot.
    last_plan: Arc<PreparedPlan>,
    /// Provenance from the last successful opt-in publication only.
    continuity: Option<ContinuityProvenance>,
}

// A mixed bank is replaced wholesale. Retiring three snapshots per callback
// for its immutable plan would eventually overflow the (now detached) writer.
enum PlanSource {
    Live(SnapshotReader<PreparedPlan>),
    Fixed(Arc<PreparedPlan>),
}

enum PlanRead<'a> {
    Live(ruviform_rt::SnapshotGuard<'a, PreparedPlan>),
    Fixed(&'a PreparedPlan),
}

impl core::ops::Deref for PlanRead<'_> {
    type Target = PreparedPlan;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Live(guard) => guard,
            Self::Fixed(plan) => plan,
        }
    }
}

impl PlanSource {
    fn read(&self) -> PlanRead<'_> {
        match self {
            Self::Live(snapshot) => PlanRead::Live(snapshot.read()),
            Self::Fixed(plan) => PlanRead::Fixed(plan),
        }
    }
}

/// The single RT owner — moves to the callback thread once. `Send`
/// (hand-off) and `!Sync` (interior `RefCell`), so exactly one
/// thread can ever own or invoke a processor instance.
///
/// **RT contract:** [`process`](Self::process),
/// [`input_writer`](Self::input_writer),
/// [`output_reader`](Self::output_reader) are RT-suitable; drop is
/// bounded retire work — destructors still run off the RT side.
pub struct RtRuntime {
    next_frame: Option<EngineFrame>,
    reader: PlanSource,
    state: RefCell<RtState>,
    /// Buffer slot arena — direct field so `input_writer` can return
    /// a `RefMut` tied to `&self`, and so `process` can borrow it
    /// disjointly from `state`.
    arena: Vec<RefCell<Slot>>,
    /// PDC delay-line arena.
    delays: Vec<RefCell<DelayLine>>,
    /// Observation probe deck (Issue #185) — a direct field so tap
    /// sites borrow it disjointly from `state`/`arena` inside the
    /// schedule loop. `None` = no probe wiring at all.
    probes: Option<ProbeDeck>,
    status: Arc<SharedStatus>,
    max_frames: usize,
}

impl GraphRuntime {
    /// Creates the non-RT/RT pair. The entire arena (`max_slots`
    /// slots × `max_channels × max_frames`, `max_delay_lines` rings)
    /// and the `max_processors` registry are allocated here, so the
    /// RT side performs zero allocation for the life of the pair.
    ///
    /// **RT contract:** non-RT only — allocates.
    #[must_use]
    pub fn new(
        config: &CompilerConfig,
        command_capacity: usize,
        event_capacity: usize,
    ) -> (Self, RtRuntime) {
        let empty = Arc::new(PreparedPlan {
            generation: 0,
            max_frames: config.max_frames,
            slots: Vec::new(),
            delays: Vec::new(),
            schedule: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            total_latency: 0,
            feedback: FeedbackPlan::default(),
        });
        let (writer, reader) = ruviform_rt::slot(Arc::clone(&empty), 4);
        let (commands, cmd_consumer) = ruviform_rt::channel(command_capacity.max(1));
        let (events, ev_consumer) = ruviform_rt::channel(event_capacity.max(1));
        let (retirer, collector) =
            retire_channel::<Box<dyn GraphProcessor>>(command_capacity.max(1).max(4));
        let status = Arc::new(SharedStatus::default());
        (
            Self {
                config: config.clone(),
                last_attempt: 0,
                contracts: BTreeMap::new(),
                writer,
                commands,
                events,
                procs_retired: collector,
                registry: BTreeMap::new(),
                alloc: SlotAllocator {
                    free: BTreeSet::new(),
                    next: 0,
                    max: config.max_processors,
                },
                status: Arc::clone(&status),
                generation: 0,
                last_plan: empty,
                continuity: None,
            },
            RtRuntime {
                next_frame: None,
                reader: PlanSource::Live(reader),
                state: RefCell::new(RtState {
                    commands: cmd_consumer,
                    events: ev_consumer,
                    processors: (0..config.max_processors).map(|_| None).collect(),
                    procs_retirer: retirer,
                    active_generation: 0,
                    delay_activation: DelayActivation::new(config.max_delay_lines),
                    seq: 0,
                    frame_cursor: 0,
                }),
                arena: (0..config.max_slots)
                    .map(|_| {
                        RefCell::new(Slot::new(
                            config.max_channels,
                            config.max_frames,
                            config.alignment,
                        ))
                    })
                    .collect(),
                delays: (0..config.max_delay_lines)
                    .map(|_| {
                        RefCell::new(DelayLine::new(
                            config.max_channels,
                            usize::try_from(config.max_delay_frames).unwrap_or(usize::MAX)
                                + config.max_frames,
                            config.alignment,
                        ))
                    })
                    .collect(),
                probes: None,
                status,
                max_frames: config.max_frames,
            },
        )
    }

    /// Allocator state the compiler needs for pslot assignment.
    #[must_use]
    pub fn allocator(&self) -> &SlotAllocator {
        &self.alloc
    }

    /// Registry mirror for `Compiler::compile`.
    #[must_use]
    pub fn registry(&self) -> &BTreeMap<NodeId, InstalledInfo> {
        &self.registry
    }

    /// Generation of the last successfully published plan.
    /// Use [`Self::next_generation`] to stamp a fresh attempt, including
    /// after a rejected publication.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Next unused plan generation, or `None` at tag exhaustion.
    ///
    /// All fresh attempted tags, including rejected ones, are consumed.
    #[must_use]
    pub const fn next_generation(&self) -> Option<u64> {
        self.last_attempt.checked_add(1)
    }

    fn begin_attempt(&mut self, generation: u64) -> Result<(), ActivationError> {
        if generation <= self.last_attempt {
            return Err(ActivationError::GenerationNotFresh {
                attempted: generation,
                last_attempt: self.last_attempt,
            });
        }
        self.last_attempt = generation;
        Ok(())
    }

    /// Shared fault/counter status.
    #[must_use]
    pub fn status(&self) -> &SharedStatus {
        &self.status
    }

    /// Queues install/remove commands then publishes the plan.
    ///
    /// Every command carries `generation`; if any `try_push` fails,
    /// nothing is published, the registry and allocator stay
    /// untouched, and the already-queued commands are discarded as
    /// stale by the RT side on the next activation (counted on
    /// `stale_commands`) — last-good rollback by construction. The
    /// unconsumed remainder of `compiled` (including processor
    /// boxes) is dropped right here on the non-RT side.
    ///
    /// # Errors
    /// [`ActivationError::CommandChannelFull`] when the command
    /// channel cannot hold the whole delta.
    /// [`ActivationError::GenerationNotFresh`] for a used or older tag.
    pub fn publish(&mut self, compiled: CompiledPlan) -> Result<(), ActivationError> {
        let generation = compiled.plan.generation;
        self.begin_attempt(generation)?;
        let mut registry_new = Vec::with_capacity(compiled.installs.len().min(1024));
        for install in compiled.installs {
            let Install {
                pslot,
                node,
                processor,
                latency,
                io_geometry,
            } = install;
            registry_new.push((
                node,
                pslot,
                latency,
                io_geometry,
                processor.feedback_contract(),
            ));
            self.commands
                .try_push(RuntimeCommand::Install {
                    generation,
                    slot: pslot,
                    processor,
                })
                .map_err(|_| ActivationError::CommandChannelFull)?;
        }
        for &(_, pslot) in &compiled.removes {
            self.commands
                .try_push(RuntimeCommand::Remove {
                    generation,
                    slot: pslot,
                })
                .map_err(|_| ActivationError::CommandChannelFull)?;
        }
        // All commands queued — commit bookkeeping, then publish.
        for (node, _) in &compiled.removes {
            self.registry.remove(node);
            self.contracts.remove(node);
        }
        for (node, pslot, latency, io_geometry, contract) in registry_new {
            self.contracts.insert(node, contract);
            self.registry.insert(
                node,
                InstalledInfo {
                    pslot,
                    latency,
                    io_geometry,
                },
            );
        }
        self.alloc = compiled.alloc_after;
        let plan = Arc::new(compiled.plan);
        self.writer.publish(Arc::clone(&plan));
        self.last_plan = plan;
        self.generation = generation;
        self.continuity = None;
        Ok(())
    }

    /// Reserves a complete graph delta, then lets a non-RT caller commit
    /// its external state before the candidate becomes visible to RT.
    ///
    /// The previous published generation must already be RT-active (the
    /// initial empty generation is active from construction). Otherwise an
    /// old snapshot could still activate and discard future-tagged commands.
    /// The RT owner publishes activation completion with Release; the
    /// Acquire here observes that completed drain. This exclusive non-RT
    /// publisher cannot install another plan during the callback. The old
    /// graph may keep processing throughout the callback.
    ///
    /// All candidate bookkeeping, ownership and command capacity are prepared
    /// before invoking `precommit`. The callback is invoked exactly once
    /// only after admission succeeds. It must not reenter publication and
    /// must leave its own state unchanged if it returns `Err`. If it
    /// rejects, dropping the uncommitted reservation and staged values is
    /// non-RT work; the original graph, mirror and allocator stay unchanged.
    /// Every fresh attempted tag is consumed even on rejection.
    ///
    /// Once the callback succeeds, the already-reserved command batch is
    /// committed without a fallible queue operation, the prepared mirror is
    /// installed, and the plan is published for the next RT boundary.
    ///
    /// **RT contract:** non-RT only — allocates, owns and drops staged state.
    ///
    /// # Errors
    /// [`PrecommitPublishError::Activation`] for a non-fresh generation,
    /// pending prior activation, or insufficient complete-batch capacity;
    /// [`PrecommitPublishError::Precommit`] for a caller rejection.
    pub fn publish_with_precommit<E>(
        &mut self,
        compiled: CompiledPlan,
        precommit: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), PrecommitPublishError<E>> {
        self.begin_transaction(compiled.plan.generation)
            .map_err(PrecommitPublishError::Activation)?;
        self.commit_transaction(compiled, None, DelayPlacement::default(), precommit)
    }

    /// Compiles an opaque candidate with caller-owned semantic identity.
    /// The first opt-in publication seeds provenance with an empty
    /// retention set; it still initializes all delay lines to silence.
    /// The generation must be the runtime's next unused tag.
    ///
    /// **RT contract:** non-RT only.
    ///
    /// # Errors
    /// Invalid identity maps, stale generation, mismatched compiler
    /// capacity or the ordinary graph/processor compile errors.
    pub fn compile_with_delay_continuity(
        &self,
        compiler: &Compiler,
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        generation: u64,
        intent: DelayContinuityIntent,
        feedback: Option<&AudioFeedbackOptions>,
    ) -> Result<ContinuityCompiledPlan, CompileError> {
        if compiler.config != self.config || self.next_generation() != Some(generation) {
            return Err(CompileError::Inconsistent {
                reason: "delay continuity compiler/runtime capacity or generation mismatch",
            });
        }
        let candidate = match feedback {
            Some(options) => compiler.compile_feedback(graph, factory, self, options)?,
            None => compiler.compile(graph, factory, &self.registry, &self.alloc, generation)?,
        };
        let provenance =
            ContinuityProvenance::new(graph.spec(), &candidate.plan, intent, feedback)?;
        Ok(ContinuityCompiledPlan {
            compiled: candidate,
            provenance,
            runtime: Arc::downgrade(&self.status),
            previous_generation: self.generation,
        })
    }

    /// Publishes an explicitly opted-in delay-continuity candidate.
    ///
    /// The current runtime and actual active predecessor must match
    /// the opaque compile pin. Every requested ring must have the
    /// exact same signal identity, geometry and upstream proof,
    /// with retained processors and complete upstream delay dependencies.
    /// A verified move changes only arena ownership, using precomputed swaps.
    /// A request that cannot be proved is rejected before calling
    /// `precommit`, not rounded down into a successful continuation.
    /// All unnamed rings clear. A real clock discontinuity still
    /// clears every ring through `process_at`.
    ///
    /// Uses the same atomic non-RT reservation and external commit
    /// contract as [`Self::publish_with_precommit`]. The callback must
    /// not reenter publication. A rejected callback cannot change the
    /// active ring history or published proof.
    ///
    /// # Errors
    /// [`PrecommitPublishError::Activation`] for an invalid continuity
    /// proof, a stale/pending predecessor or insufficient queue capacity;
    /// [`PrecommitPublishError::Precommit`] for a caller rejection.
    pub fn publish_with_precommit_retaining_delays<E>(
        &mut self,
        candidate: ContinuityCompiledPlan,
        precommit: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), PrecommitPublishError<E>> {
        let reject =
            |error| PrecommitPublishError::Activation(ActivationError::DelayContinuity(error));
        if !candidate.runtime.ptr_eq(&Arc::downgrade(&self.status)) {
            return Err(reject(DelayContinuityError::ForeignRuntime));
        }
        self.begin_transaction(candidate.generation())
            .map_err(PrecommitPublishError::Activation)?;
        if candidate.previous_generation != self.generation {
            return Err(reject(DelayContinuityError::PreviousGenerationChanged {
                expected: candidate.previous_generation,
                actual: self.generation,
            }));
        }
        let retained = candidate
            .provenance
            .retained_lines(
                self.continuity.as_ref(),
                &self.last_plan,
                &candidate.compiled,
                &self.registry,
            )
            .map_err(reject)?;
        self.commit_transaction(
            candidate.compiled,
            Some(candidate.provenance),
            retained,
            precommit,
        )
    }

    fn begin_transaction(&mut self, generation: u64) -> Result<(), ActivationError> {
        self.begin_attempt(generation)?;
        let active = self.status.active_generation.load(Ordering::Acquire);
        if active != self.generation {
            return Err(ActivationError::PreviousGenerationPending {
                published: self.generation,
                active,
            });
        }
        Ok(())
    }

    fn commit_transaction<E>(
        &mut self,
        compiled: CompiledPlan,
        provenance: Option<ContinuityProvenance>,
        retained: DelayPlacement,
        precommit: impl FnOnce() -> Result<(), E>,
    ) -> Result<(), PrecommitPublishError<E>> {
        let generation = compiled.plan.generation;
        let CompiledPlan {
            plan,
            installs,
            removes,
            alloc_after,
        } = compiled;
        let mut commands = Vec::with_capacity(
            installs.len() + removes.len() + retained.moves.len() + retained.swaps.len(),
        );
        let mut registry = self.registry.clone();
        let mut contracts = self.contracts.clone();
        // Match legacy mirror ordering (removes before inserts), while the
        // actual command batch keeps legacy install-before-remove ordering.
        for (node, _) in &removes {
            registry.remove(node);
            contracts.remove(node);
        }
        for install in installs {
            let Install {
                pslot,
                node,
                processor,
                latency,
                io_geometry,
            } = install;
            contracts.insert(node, processor.feedback_contract());
            registry.insert(
                node,
                InstalledInfo {
                    pslot,
                    latency,
                    io_geometry,
                },
            );
            commands.push(RuntimeCommand::Install {
                generation,
                slot: pslot,
                processor,
            });
        }
        for (_, pslot) in removes {
            commands.push(RuntimeCommand::Remove {
                generation,
                slot: pslot,
            });
        }
        for (source, destination) in retained.moves {
            commands.push(if source == destination {
                RuntimeCommand::RetainDelay {
                    generation,
                    previous_generation: self.generation,
                    line: source,
                }
            } else {
                RuntimeCommand::RelocateDelay {
                    generation,
                    previous_generation: self.generation,
                    source,
                    destination,
                }
            });
        }
        for (a, b) in retained.swaps {
            commands.push(RuntimeCommand::SwapDelay {
                generation,
                previous_generation: self.generation,
                a,
                b,
            });
        }
        let plan = Arc::new(plan);
        let reservation = self
            .commands
            .try_reserve_batch(commands)
            .map_err(|_| PrecommitPublishError::Activation(ActivationError::CommandChannelFull))?;
        precommit().map_err(PrecommitPublishError::Precommit)?;

        reservation.commit();
        self.registry = registry;
        self.contracts = contracts;
        self.alloc = alloc_after;
        self.writer.publish(Arc::clone(&plan));
        self.last_plan = plan;
        self.generation = generation;
        self.continuity = provenance;
        Ok(())
    }

    /// The last successfully published plan — the wiring probe
    /// resolution and other non-RT observers read.
    #[must_use]
    pub fn published_plan(&self) -> &Arc<PreparedPlan> {
        &self.last_plan
    }

    /// Sends a control event. `ev.generation` must equal the target
    /// plan generation — stale events are discarded and counted by
    /// the RT side.
    ///
    /// # Errors
    /// [`ActivationError::EventChannelFull`] on a full channel.
    pub fn send_event(&mut self, ev: NodeEvent) -> Result<(), ActivationError> {
        self.events
            .try_push(ev)
            .map_err(|_| ActivationError::EventChannelFull)
    }

    /// Drains every retirement path — displaced and guard-released
    /// plan `Arc`s (snapshot collector) plus retired processors.
    /// Destructors run on this thread. Returns total drops. Also
    /// mirrors the snapshot writer's cumulative retire-overflow
    /// count into [`SharedStatus`] for the fault flags.
    ///
    /// **RT contract:** non-RT only — runs destructors.
    pub fn collect(&mut self) -> usize {
        let overflows = self.writer.retire_overflows() as u64;
        self.status
            .plan_retire_overflows
            .store(overflows, Ordering::Relaxed);
        if overflows > 0 {
            self.status.flag(RuntimeFault::PlanRetireOverflow);
        }
        self.writer.collect() + self.procs_retired.drain()
    }

    /// Retire overflows reported by the snapshot writer side.
    #[must_use]
    pub fn writer_retire_overflows(&self) -> usize {
        self.writer.retire_overflows()
    }
}

impl RtRuntime {
    /// Non-RT: this dedicated instance cannot receive subsequent command deltas.
    pub(super) fn freeze(&mut self, owner: GraphRuntime) {
        self.reader = PlanSource::Fixed(owner.last_plan);
    }

    pub(super) fn invalidate_position(&mut self) {
        self.next_frame = None;
    }

    /// Installs the observation probe deck (Issue #185). Call before
    /// handing the runtime to the RT side — `&mut self`, non-RT only.
    /// Replaces any previously installed deck.
    pub fn set_probe_deck(&mut self, deck: ProbeDeck) {
        self.probes = Some(deck);
    }

    /// Boundary input writer — stamps the slot for the *next*
    /// `process` call (`seq + 1`) and declares `frames` valid so the
    /// caller-fed slot always satisfies the uninitialized-read audit
    /// of the callback it is written for. The caller then fills
    /// `slot.data.channel_mut(c)[..frames]` per channel.
    ///
    /// The slot's logical `channels` is configured from the pending
    /// plan here (not only inside `activate_generation`), so a feed
    /// written before the first `process` call is not silently
    /// dropped on a `channels == 0` slot.
    ///
    /// `port` must be one of `PreparedPlan::inputs`.
    ///
    /// **RT contract:** RT-suitable — one guard read + bounded
    /// `RefCell` borrows, no allocation.
    pub fn input_writer(&self, port: PortId, frames: usize) -> Option<RefMut<'_, Slot>> {
        let plan = self.reader.read();
        let idx = plan.input_slot(port)?;
        let channels = plan.slots.get(idx)?.channels;
        let seq = self.state.borrow().seq;
        let mut cell = self.arena.get(idx)?.borrow_mut();
        cell.configure(channels);
        cell.mark_written(
            seq.wrapping_add(1),
            u32::try_from(frames).unwrap_or(u32::MAX),
        );
        Some(cell)
    }

    /// Boundary output reader — the caller drains the slot after
    /// `process`. `port` must be one of `PreparedPlan::outputs`.
    ///
    /// **RT contract:** RT-suitable — one guard read + bounded
    /// `RefCell` borrows, no allocation.
    pub fn output_reader(&self, port: PortId) -> Option<Ref<'_, Slot>> {
        let idx = self.boundary_slot(port, false)?;
        Some(self.arena.get(idx)?.borrow())
    }

    /// Resolves the active plan's boundary table for `port`. The
    /// guard's drop retires the `Arc` through the reader's own
    /// `Retirer` — nothing is dropped on RT.
    fn boundary_slot(&self, port: PortId, input: bool) -> Option<usize> {
        let plan = self.reader.read();
        if input {
            plan.input_slot(port)
        } else {
            plan.output_slot(port)
        }
    }

    /// Drives the schedule for `frames`.
    ///
    /// **RT contract:** RT-suitable — no allocation, no blocking
    /// lock, no blocking, no OS I/O, no destructors (displaced
    /// objects take `Retirer` `try_push` paths; the plan `Arc` leaves
    /// through the guard's `Drop`).
    ///
    /// `frames == 0` is a defined no-op: no processor runs, nothing
    /// is stamped. `frames > max_frames` is rejected.
    ///
    /// # Errors
    /// [`ProcessError::FramesExceedMax`] on an over-budget callback.
    pub fn process(&mut self, frames: usize, ctx: &RtContext) -> Result<(), ProcessError> {
        if frames > self.max_frames {
            return Err(ProcessError::FramesExceedMax {
                got: frames,
                max: self.max_frames,
            });
        }
        if frames == 0 {
            return Ok(());
        }

        let plan = self.reader.read();
        let mut st = self.state.borrow_mut();
        st.seq = st.seq.wrapping_add(1);

        if plan.generation != st.active_generation {
            st.activate_generation(&plan, &self.arena, &self.delays, &self.status, ctx);
        }

        // Probe wiring (Issue #185): block's absolute position, then
        // generation-checked command drain and graph-input taps.
        let mut ctx_tap = super::probe::TapCtx {
            seq: st.seq,
            frames,
            generation: plan.generation,
            base: st.frame_cursor,
            mark: super::probe::ProbeClockMark::UNKNOWN,
        };
        if let Some(deck) = self.probes.as_mut() {
            deck.drain_commands(plan.generation, ctx_tap.base, &self.status);
            // Refresh the cursor-series mark after the command drain
            // so a `SetClockMark` applied this callback stamps this
            // callback's records (Issue #309).
            ctx_tap.mark = deck.current_mark();
            deck.run_site(TapKind::GraphInput, None, &self.arena, &ctx_tap);
        }

        // Deliver generation-checked events.
        while let Ok(ev) = st.events.try_pop() {
            if ev.generation == st.active_generation {
                let pslot = plan
                    .schedule
                    .iter()
                    .find(|s| s.node == ev.node)
                    .and_then(|s| s.pslot);
                if let Some(processor) = pslot.and_then(|p| st.processors.get_mut(p)?.as_mut()) {
                    processor.event(&ev, ctx);
                }
            } else {
                self.status.record_stale_events();
            }
        }

        for node in &plan.schedule {
            Self::materialize(
                &self.arena,
                &self.delays,
                plan.feedback.rings.len(),
                st.seq,
                &self.status,
                node,
                frames,
            );
            // Node-input taps observe the materialized (post-merge/
            // post-delay) input — the same slot the processor reads.
            if let Some(deck) = self.probes.as_mut() {
                deck.run_site(TapKind::NodeInput, Some(node.node), &self.arena, &ctx_tap);
            }
            if let Some(pslot) = node.pslot {
                let seq = st.seq;
                if let Some(processor) = st.processors.get_mut(pslot).and_then(Option::as_mut) {
                    let mut io = NodeIo {
                        arena: &self.arena,
                        node,
                        frames,
                        seq,
                        status: &self.status,
                    };
                    processor.process(&mut io, ctx);
                    for &(_, slot_idx) in &node.outputs {
                        if let Some(cell) = self.arena.get(slot_idx) {
                            cell.borrow_mut()
                                .mark_written(seq, u32::try_from(frames).unwrap_or(u32::MAX));
                        }
                    }
                    // Node-output taps observe the freshly stamped
                    // producer slot (post-process).
                    if let Some(deck) = self.probes.as_mut() {
                        deck.run_site(TapKind::NodeOutput, Some(node.node), &self.arena, &ctx_tap);
                    }
                } else {
                    self.status.record_missing_processor();
                }
            }
        }
        if !plan.feedback.rings.is_empty() {
            self.feed_closing(&plan, frames, st.seq);
        }
        // Graph-output taps observe boundary sink slots after the
        // whole schedule ran.
        if let Some(deck) = self.probes.as_mut() {
            deck.run_site(TapKind::GraphOutput, None, &self.arena, &ctx_tap);
        }
        st.frame_cursor = ctx_tap.base.wrapping_add(frames as u64);
        Ok(())
        // `plan` (SnapshotGuard) drops here → retires the `Arc`.
    }

    /// Use this entry for clocked processing. A seek, loop wrap or
    /// epoch change discards delay history; processor-local state is
    /// separately owned by the processor. Do not interleave unclocked calls.
    pub fn process_at(
        &mut self,
        start: EngineFrame,
        frames: usize,
        ctx: &RtContext,
    ) -> Result<(), ProcessError> {
        if frames == 0 || frames > self.max_frames {
            return self.process(frames, ctx);
        }
        if self.next_frame != Some(start) {
            for line in &self.delays {
                line.borrow_mut().clear_history();
            }
        }
        self.process(frames, ctx)?;
        self.next_frame = start
            .frame()
            .checked_add(frames as u64)
            .map(|frame| EngineFrame::new(start.epoch(), frame));
        Ok(())
    }

    /// Only after every producer has run and been marked written may a
    /// closing edge consume its current block. There is no second DSP pass.
    fn feed_closing(&self, plan: &PreparedPlan, frames: usize, seq: u64) {
        for node in &plan.schedule {
            for binding in &node.inputs {
                for edge in &binding.edges {
                    if let Some(index) = edge.delay_line.filter(|&i| i < plan.feedback.rings.len())
                    {
                        let source = self.arena[edge.slot].borrow();
                        if source.stamp() == seq {
                            self.delays[index].borrow_mut().feed_block(
                                &source,
                                edge.map.as_deref(),
                                frames,
                            );
                        } else {
                            self.status.record_uninit_read();
                        }
                    }
                }
            }
        }
    }

    /// Materializes every input binding of `node`: channel map and/or
    /// PDC delay per edge, sample-sum fan-in into the scratch slot.
    /// Unconnected or direct inputs are left alone (the processor
    /// reads the producer slot in place or sees `None`). Associated
    /// fn so its field borrows stay disjoint from the plan guard.
    fn materialize(
        arena: &[RefCell<Slot>],
        delays: &[RefCell<DelayLine>],
        closing_count: usize,
        seq: u64,
        status: &SharedStatus,
        node: &ScheduledNode,
        frames: usize,
    ) {
        for binding in &node.inputs {
            let Some(scratch_idx) = binding.scratch else {
                continue;
            };
            let Some(scratch_cell) = arena.get(scratch_idx) else {
                continue;
            };
            let mut scratch = scratch_cell.borrow_mut();
            scratch.fill_zero(seq, frames);
            for edge in &binding.edges {
                if let Some(index) = edge.delay_line.filter(|&i| i < closing_count) {
                    delays[index].borrow().read_block(&mut scratch, frames);
                    continue;
                }
                let Some(src_cell) = arena.get(edge.slot) else {
                    continue;
                };
                let src = src_cell.borrow();
                if src.stamp() != seq {
                    // Producer has not written this callback —
                    // uninitialized read is rejected (fault + skip),
                    // never served stale data.
                    status.record_uninit_read();
                    continue;
                }
                for ch in 0..usize::from(scratch.channels) {
                    let Some(dst_plane) = scratch.data.channel_mut(ch) else {
                        continue;
                    };
                    if let Some(map) = &edge.map {
                        for &(src_ch, dst_ch) in map {
                            if usize::from(dst_ch) != ch {
                                continue;
                            }
                            let Some(src_plane) = src.data.channel(usize::from(src_ch)) else {
                                continue;
                            };
                            Self::merge_edge(
                                delays,
                                edge.delay_line,
                                usize::from(dst_ch),
                                src_plane,
                                dst_plane,
                                frames,
                            );
                        }
                    } else {
                        let Some(src_plane) = src.data.channel(ch) else {
                            continue;
                        };
                        Self::merge_edge(delays, edge.delay_line, ch, src_plane, dst_plane, frames);
                    }
                }
            }
            scratch.mark_written(seq, u32::try_from(frames).unwrap_or(u32::MAX));
        }
    }

    /// One edge's contribution into `dst_plane`: through the PDC
    /// delay line when bound, else a plain sample-sum.
    fn merge_edge(
        delays: &[RefCell<DelayLine>],
        delay_line: Option<usize>,
        ch: usize,
        src_plane: &[f32],
        dst_plane: &mut [f32],
        frames: usize,
    ) {
        match delay_line {
            Some(dl) => {
                if let Some(cell) = delays.get(dl) {
                    cell.borrow_mut().process_add(
                        ch,
                        &src_plane[..frames],
                        &mut dst_plane[..frames],
                        frames,
                    );
                }
            }
            None => {
                for (d, s) in dst_plane[..frames].iter_mut().zip(&src_plane[..frames]) {
                    *d += s;
                }
            }
        }
    }
}

impl Drop for RtRuntime {
    /// Deactivates and retires every installed processor so `Box`
    /// destructors never run here — the collector drains them on the
    /// non-RT side.
    fn drop(&mut self) {
        self.state.borrow_mut().shutdown(&self.status);
        // `arena`/`delays` are plain memory — bounded dealloc is a
        // teardown concern, not a callback destructor.
    }
}

#[test]
fn stale_install_saturation_never_destroys_on_rt() {
    struct Probe(Arc<AtomicU64>);
    impl GraphProcessor for Probe {
        fn activate(&mut self, _: &RtContext) {
            panic!("not installed")
        }
        fn process(&mut self, _: &mut NodeIo<'_>, _: &RtContext) {
            panic!("not installed")
        }
        fn deactivate(&mut self, _: &RtContext) {
            panic!("not installed")
        }
    }
    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    // This fixture only retires stale commands against the empty plan:
    // no delay lines are used. Do not allocate the default 1 GiB pool.
    let config = CompilerConfig {
        max_delay_lines: 0,
        ..CompilerConfig::default()
    };
    let (mut graph, rt) = GraphRuntime::new(&config, 2, 8);
    let counters: [Arc<AtomicU64>; 6] = std::array::from_fn(|_| Arc::default());
    for pair in counters.as_chunks::<2>().0 {
        for counter in pair {
            assert!(
                graph
                    .commands
                    .try_push(RuntimeCommand::Install {
                        generation: 1,
                        slot: 0,
                        processor: Box::new(Probe(Arc::clone(counter)))
                    })
                    .is_ok()
            );
        }
        rt.state.borrow_mut().activate_generation(
            graph.published_plan(),
            &rt.arena,
            &rt.delays,
            &rt.status,
            &RtContext::mint(),
        );
    }
    let snap = graph.status().snapshot();
    assert_eq!((snap.stale_commands, snap.retire_overflows), (6, 2));
    assert_ne!(snap.fault_flags & RuntimeFault::RetireOverflow as u64, 0);
    assert_eq!(
        counters.each_ref().map(|n| n.load(Ordering::Relaxed)),
        [0; 6]
    );
    graph.collect();
    // The last two are deliberately forgotten by the existing saturation policy.
    assert_eq!(
        counters.each_ref().map(|n| n.load(Ordering::Relaxed)),
        [1, 1, 1, 1, 0, 0]
    );
}

#[cfg(test)]
mod delay_activation_tests {
    use super::super::compile::DelaySpec;
    use super::*;

    fn plan(generation: u64, n: usize) -> PreparedPlan {
        PreparedPlan {
            generation,
            max_frames: 8,
            slots: Vec::new(),
            delays: (0..n)
                .map(|_| DelaySpec {
                    channels: 2,
                    delay: 3,
                })
                .collect(),
            schedule: Vec::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            total_latency: 0,
            feedback: FeedbackPlan::default(),
        }
    }

    fn ring_history(delays: &[RefCell<DelayLine>], n: usize) {
        for (i, cell) in delays[..n].iter().enumerate() {
            let mut ring = cell.borrow_mut();
            // Distinct ring and channel values, different cursor phase
            // and multiple wraps before generation activation.
            for ch in 0..2 {
                let count = 17 + i;
                let source: [f32; 32] = std::array::from_fn(|frame| history_sample(i, ch, frame));
                let mut dst = [0.0; 32];
                ring.process_add(ch, &source, &mut dst, count);
            }
        }
    }

    fn history_sample(i: usize, ch: usize, frame: usize) -> f32 {
        f32::from(u16::try_from(100 * (i + 1) + 32 * ch + frame).unwrap())
    }

    fn check_histories(delays: &[RefCell<DelayLine>], expected: &[Option<usize>]) {
        for (cell, origin) in delays.iter().zip(expected) {
            let mut ring = cell.borrow_mut();
            for ch in 0..2 {
                let mut dst = [0.0; 4];
                ring.process_add(ch, &[0.0; 4], &mut dst, 4);
                let want = origin.map_or([0.0; 4], |i| {
                    let end = 17 + i;
                    [
                        history_sample(i, ch, end - 3),
                        history_sample(i, ch, end - 2),
                        history_sample(i, ch, end - 1),
                        0.0,
                    ]
                });
                assert_eq!(dst.map(f32::to_bits), want.map(f32::to_bits));
            }
        }
    }

    #[test]
    fn delay_activation_two_cycles_and_reused_storage_preserve_distinct_pcm() {
        let delays: Vec<_> = (0..7)
            .map(|_| RefCell::new(DelayLine::new(2, 11, 64)))
            .collect();
        let status = SharedStatus::default();
        let mut activation = DelayActivation::new(delays.len());
        activation.begin();
        activation.finish(&plan(1, 6), &delays, &status);
        ring_history(&delays, 6);

        let next = plan(2, 7);
        assert_no_alloc::assert_no_alloc(|| {
            activation.begin();
            for (source, destination) in [(0, 1), (1, 2), (2, 0), (3, 4), (4, 3), (5, 6)] {
                activation.retain(true, source, destination, 7);
            }
            for (a, b) in [(2, 0), (2, 1), (4, 3), (5, 6)] {
                activation.swap(true, a, b);
            }
            activation.finish(&next, &delays, &status);
        });
        check_histories(
            &delays,
            &[Some(2), Some(0), Some(1), Some(4), Some(3), None, Some(5)],
        );
        assert_eq!(status.snapshot().fault_flags, 0);
    }

    #[test]
    fn delay_activation_malformed_or_inconsistent_mapping_clears_every_candidate_ring() {
        for case in 0..7 {
            let delays: Vec<_> = (0..3)
                .map(|_| RefCell::new(DelayLine::new(2, 11, 64)))
                .collect();
            let status = SharedStatus::default();
            let mut activation = DelayActivation::new(delays.len());
            activation.begin();
            activation.finish(&plan(1, 2), &delays, &status);
            ring_history(&delays, 2);
            activation.begin();
            activation.retain(true, 0, 0, 3);
            match case {
                0 => activation.retain(true, 1, 0, 3), // duplicate destination
                1 => activation.retain(true, 0, 1, 3), // duplicate source
                2 => activation.retain(true, 2, 2, 3), // inactive old source
                3 => activation.swap(true, 0, 3),      // invalid index
                4 => activation.swap(true, 0, 1),      // wrong permutation
                5 => activation.retain(false, 1, 1, 3), // wrong predecessor
                6 => delays[0].borrow_mut().configure(2, 4), // wrong old geometry
                _ => unreachable!(),
            }
            activation.finish(&plan(2, 3), &delays, &status);
            check_histories(&delays, &[None, None, None]);
            assert_ne!(
                status.snapshot().fault_flags & RuntimeFault::DelayContinuityLost as u64,
                0,
                "case {case}"
            );
        }
    }
}
