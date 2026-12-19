//! Stateful sequential offline render (Issue #198, milestone M6).
//!
//! A generic, non-RT render path that processes a
//! [`PreparedPlan`] over a caller-described
//! transport program in **monotonically increasing engine frames** and
//! lands the result in a staged media file — preserving Graph / Time /
//! Event / stateful-processor semantics end to end.
//!
//! ## Contract summary
//!
//! - **Prepared instance** — [`PreparedRender`] compiles a
//!   [`ValidatedGraph`] into its own [`GraphRuntime`] + [`RtRuntime`].
//!   The processor set belongs to this instance alone; nothing is shared
//!   with any Live runtime (independence by construction, not by copy).
//! - **Capability gate** — every installed processor must report
//!   [`OfflineRenderSupport::Verified`] through
//!   [`GraphProcessor::offline_support`](crate::typed::GraphProcessor::offline_support);
//!   `Unknown`/`Declared` reject at preflight. There is no automatic
//!   degraded mode.
//! - **Sequential drive** — the transport program is staged into a
//!   [`TransportScheduler`]; each `run_callback` chunk emits ordered
//!   [`TransportSpan`]s which are cut at event engine-frames and
//!   partitioned into `process` calls under the [`BlockContract`]. No
//!   temporal parallelization is ever applied.
//! - **Preroll / PDC / tail** — emitted output frame `j` of a block at
//!   position `p` maps to `p + j - plan.total_latency`; emission is
//!   limited to `[range_start, range_end + tail)`. Warm-up frames are
//!   processed but never emitted. [`TailSpec`] classifies the tail;
//!   an undefined tail is a caller error, not a silent truncation.
//! - **Output lifecycle** — emitted runs feed
//!   `Encoder → Packet → Muxer` inside a `ruviform-io-file`
//!   [`StagedFile`]: drain, checked `finish`, `seal`, optional
//!   readback verify, then `publish`. Failures before publish, and a
//!   publish reporting `NotPublished`, clean the staged temp and leave
//!   an existing destination untouched. A publish reporting
//!   `Published` or `Indeterminate` keeps its `RecoveryHandle` inside
//!   the [`PublishFailure`] — it is never auto-deleted, and the
//!   destination may already hold the new content.
//! - **Progress / cancel** — [`Progress`] counts processed engine
//!   frames; [`CancellationToken`] is honored at every physical call
//!   boundary and before drain/finalize/verify/publish.
//!
//! **RT contract:** every API in this module is **non-RT only** — it
//! allocates, performs filesystem I/O, and drives the RT-side runtime
//! from the calling thread (the same role a device callback plays,
//! without the realtime deadline).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use ruviform_audio_core::{AudioBuffer, BufferSpec, ChannelLayout, SampleRate};
use ruviform_exec::{CancellationToken, Progress};
use ruviform_graph::{NodeId, NodeSpec, PortId, ValidatedGraph};
use ruviform_io_file::{
    CleanupFailure, PublishEffect, PublishFailure, PublishFailureKind, PublishMode, PublishOptions,
    PublishReceipt, SealedFile, StagedFile,
};
use ruviform_media_core::{
    ApplyStatus, BlockContract, EngineFrame, FaultKind, MediaDuration, MediaTime, MediaTimestamp,
    MusicalTimeSource, RejectReason, ScheduledEvent, SpanSink, TransportCommand, TransportPlan,
    TransportScheduler, TransportSpan, TransportStatus, event_engine_frame,
};
use ruviform_media_io::{AudioFrame, Encoder, Error as MediaError, ErrorKind, Frame, Muxer};
use ruviform_rt::RtContext;

use crate::typed::{
    Compiler, CompilerConfig, GraphRuntime, InstalledInfo, NodeEvent, NodeFactory,
    OfflineRenderSupport, PrepareOutcome, PreparedPlan, RtRuntime, Slot,
};

mod taps;
pub use taps::{TapRenderSpec, TapSink, TapSpec, TapView, render_taps};
mod write_frames;
pub use write_frames::{FrameWriteSpec, write_frames};

/// Tail classification for a render range. The tail extends the emitted
/// frame window past `range_end` so processor tails (reverb rings,
/// delay-line flush, filter decay) are captured rather than cut.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy. There is deliberately no `Unknown` variant: a render that
/// cannot bound its tail must say so through the *caller* (estimated
/// length + [`TailEvidence::Estimated`] on the receipt), never by
/// silently truncating inside the driver.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TailSpec {
    /// No tail — emit exactly `[range_start, range_end)`.
    None,
    /// Provably bounded tail of `frames` (e.g. `total_latency` flush).
    Known(u64),
    /// Estimated tail of `frames` — rendered fully, but the receipt
    /// classifies the evidence as estimated, not known.
    Estimated(u64),
}

impl TailSpec {
    /// Extra emitted frames past `range_end`.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn frames(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Known(n) | Self::Estimated(n) => n,
        }
    }
}

/// Tail evidence recorded on the receipt — mirrors the [`TailSpec`]
/// the render was driven with.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum TailEvidence {
    /// `TailSpec::None`.
    None,
    /// `TailSpec::Known`.
    Known,
    /// `TailSpec::Estimated`.
    Estimated,
}

/// Fixed render geometry: what to render, where the output boundary is,
/// and which engine-frame window to drive. All values are frozen at
/// [`render`] entry — the spec *is* the render snapshot alongside the
/// compiled plan (Live edits cannot reach it).
///
/// **RT contract:** non-RT only — plain data.
#[derive(Clone, Debug)]
pub struct RenderSpec {
    /// Output sample rate — must equal the transport scheduler's
    /// `frame_base` rate (one tick == one frame).
    pub sample_rate: SampleRate,
    /// Output channel layout — must match the boundary output slot.
    pub layout: ChannelLayout,
    /// Boundary output port to drain (a `plan.outputs` port).
    pub output_port: PortId,
    /// First emitted position (inclusive), in sample frames.
    pub range_start: u64,
    /// Last emitted position (exclusive), in sample frames.
    pub range_end: u64,
    /// Tail classification — extends the emitted window past
    /// `range_end`.
    pub tail: TailSpec,
    /// First engine frame the driver processes.
    pub job_start: u64,
    /// Engine frame the driver stops at (exclusive). Must cover the
    /// full emitted window plus `total_latency` of warm-up.
    pub job_end: u64,
    /// `run_callback` granularity in engine frames. Smaller chunks bound
    /// per-callback span counts; the emitted stream is identical for
    /// any legal value. `0` selects `min(job span, 4096)`.
    pub callback_chunk: u32,
}

/// A transport command staged for application at `due`.
///
/// **RT contract:** non-RT only — plain data.
#[derive(Clone, Debug)]
pub struct StagedCommand {
    /// Command to apply.
    pub command: TransportCommand,
    /// Engine frame it applies at.
    pub due: EngineFrame,
}

/// The transport program a render is driven over: a caller-built
/// [`TransportScheduler`] (frame base, [`BlockContract`],
/// `DeliveryPolicy`, budgets — all fixed by the caller) plus the
/// commands and event plans to stage into it.
///
/// Commands are [`TransportScheduler::preflight`]ed before staging:
/// an unrepresentable boundary under `DeliveryPolicy::Exact` is a
/// preflight rejection, never a mid-render surprise.
///
/// **RT contract:** non-RT only.
pub struct RenderTransport<P> {
    /// Scheduler instance — its epoch fixes the staged `EngineFrame`s.
    pub scheduler: TransportScheduler<P>,
    /// Commands staged in due order (any order accepted; staged sorted).
    pub commands: Vec<StagedCommand>,
    /// `(plan, due)` installs — each applies as a plan-generation
    /// boundary at `due`.
    pub plans: Vec<(Arc<TransportPlan<P>>, EngineFrame)>,
}

/// Per-call feed context handed to [`InputFeeder::feed`]: where the
/// block sits on both clocks.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug)]
pub struct FeedContext {
    /// Engine frame this physical call starts at.
    pub engine_frame: u64,
    /// Transport position (sample frames) at the call start — the
    /// input-domain position, *before* PDC. Constant on non-Playing
    /// spans (position does not advance).
    pub position_ticks: i64,
    /// Frames this call will process.
    pub frames: usize,
}

/// Caller-owned boundary-input source. The driver calls [`InputFeeder::feed`] once
/// per boundary input port per physical call, *before* `process` —
/// exactly like a device input tap.
///
/// **RT contract:** RT-suitable implementations only — the driver is
/// non-RT but calls `feed` inside the hot sequential loop; allocating
/// implementations are legal yet discouraged.
pub trait InputFeeder {
    /// Fills `slot` for the block described by `ctx`.
    fn feed(&mut self, port: PortId, ctx: &FeedContext, slot: &mut Slot);
}

/// Zero-fill feeder — the correct default for graphs whose boundary
/// inputs are silence or unused.
pub struct SilentFeeder;

impl InputFeeder for SilentFeeder {
    fn feed(&mut self, _port: PortId, ctx: &FeedContext, slot: &mut Slot) {
        for ch in 0..usize::from(slot.channels) {
            if let Some(plane) = slot.data.channel_mut(ch) {
                plane[..ctx.frames].fill(0.0);
            }
        }
    }
}

/// Facts about the rendered output, handed to the verify hook before
/// publish — everything an independent reader needs to check the file
/// against the request.
///
/// **RT contract:** non-RT only — plain data.
#[derive(Clone, Debug)]
pub struct OutputFacts {
    /// Declared sample rate.
    pub sample_rate: SampleRate,
    /// Declared channel layout.
    pub layout: ChannelLayout,
    /// Emitted frames actually sent to the encoder.
    pub frames_emitted: u64,
    /// First emitted position.
    pub range_start: u64,
    /// Emitted-window end (`range_end + tail frames`).
    pub range_end_with_tail: u64,
}

/// The staged output lifecycle bundle handed to [`render`].
///
/// `make_muxer` borrows the staged file as `&mut StagedFile` — a
/// `Write + Seek + Send` sink, so a muxer like
/// `WavMuxer<&mut StagedFile>` writes into the same staged temp the
/// publish step later syncs and renames. The borrow ends when the
/// muxer is dropped, before [`StagedFile::seal`].
///
/// `publish` normally delegates to [`SealedFile::publish`]; it is a
/// closure so the publish stage (sync/close/atomic rename) participates
/// in the same failure-injection contract as the rest of the pipeline.
///
/// **RT contract:** non-RT only.
pub struct RenderOutput<Mk, V, Pb> {
    /// Staged temp/destination pair (created by the caller).
    pub staged: StagedFile,
    /// Muxer constructor over the borrowed staged file.
    pub make_muxer: Mk,
    /// Canonical planar-f32 encoder.
    pub encoder: Box<dyn Encoder>,
    /// Publish policy handed to `publish`.
    pub publish_options: PublishOptions,
    /// Optional verify hook run after the muxer is finished and the
    /// staged file is sealed, before publish. The hook receives the
    /// `&mut SealedFile` and must verify through
    /// [`SealedFile::open_readback`] — it cannot consume the sealed
    /// file, so it cannot bypass the publish decision.
    pub verify: Option<V>,
    /// Publish step — normally `SealedFile::publish`.
    pub publish: Pb,
}

/// Terminal receipt of a successful render: published path, the
/// publish evidence, and the observable render facts. There is no
/// receipt for a failed render — failure is a typed [`RenderError`],
/// never a partial receipt.
///
/// Backend-specific muxer receipts (e.g. `WavReceipt`) are captured by
/// the caller's own [`Muxer`] implementation when needed — the driver
/// sees only the trait.
///
/// **RT contract:** non-RT only — plain data.
#[derive(Debug)]
pub struct RenderReceipt {
    /// Published destination path.
    pub path: PathBuf,
    /// The publish receipt: achieved `DurabilityEvidence`, post-publish
    /// `TempState`, and the `RecoveryHandle` when a temp was retained.
    /// Kept whole so publish evidence is never dropped silently.
    pub publish: PublishReceipt,
    /// Audio frames emitted to the encoder (== `range` + tail).
    pub frames_emitted: u64,
    /// Physical `process` calls executed.
    pub blocks_processed: u64,
    /// Audio plan generation the render ran under.
    pub plan_generation: u64,
    /// First emitted position.
    pub range_start: u64,
    /// Emitted-window end including tail.
    pub range_end_with_tail: u64,
    /// Tail classification actually rendered.
    pub tail_evidence: TailEvidence,
    /// Generation-stale events the scheduler recorded skipping
    /// (defined-skip semantics; all other faults fail the render).
    pub stale_events_skipped: u64,
}

/// Why a render was refused before any `process` call ran.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Debug)]
pub enum PreflightError {
    /// A processor does not report `OfflineRenderSupport::Verified`.
    OfflineUnsupported {
        /// Rejecting node.
        node: NodeId,
        /// Reported support level.
        support: OfflineRenderSupport,
    },
    /// A staged command failed `TransportScheduler::preflight`.
    Command {
        /// Index into `RenderTransport::commands`.
        index: usize,
        /// Scheduler rejection.
        reason: RejectReason,
    },
    /// A command could not be staged (immediate `request` rejection).
    Stage {
        /// Index into `RenderTransport::commands` (or `plans` when
        /// `is_plan`).
        index: usize,
        /// Whether the rejection came from a plan install.
        is_plan: bool,
        /// Scheduler rejection.
        reason: RejectReason,
    },
    /// Render geometry is inconsistent.
    Range {
        /// Human-readable detail.
        detail: &'static str,
    },
}

impl std::fmt::Display for PreflightError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OfflineUnsupported { node, support } => {
                write!(
                    f,
                    "node {node:?} offline support {support:?} is not Verified"
                )
            }
            Self::Command { index, reason } => {
                write!(
                    f,
                    "staged command {index} rejected at preflight: {reason:?}"
                )
            }
            Self::Stage {
                index,
                is_plan,
                reason,
            } => {
                let what = if *is_plan { "plan install" } else { "command" };
                write!(f, "{what} {index} rejected at staging: {reason:?}")
            }
            Self::Range { detail } => write!(f, "invalid render range: {detail}"),
        }
    }
}

impl std::error::Error for PreflightError {}

/// Typed render failure. Every variant maps to one pipeline stage and
/// carries that stage's evidence. On `Err` from any stage before
/// publish — and on a publish that reports
/// [`PublishEffect::NotPublished`] — the staged temp is cleaned
/// (best-effort) and an existing destination is untouched. A publish
/// reporting `Published`/`Indeterminate` keeps its `RecoveryHandle`
/// and may have already replaced the destination; see the
/// [`RenderError::Publish`] variant.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Debug)]
pub enum RenderError {
    /// Refused before processing — capability, range, or transport
    /// preflight.
    Preflight(PreflightError),
    /// The requested shape is not supported by this pipeline stage.
    Unsupported {
        /// What was requested.
        what: &'static str,
    },
    /// Cooperative cancellation observed at a phase boundary.
    Cancelled {
        /// Phase where cancel landed (`process`/`drain`/`finalize`/
        /// `verify`/`publish`).
        phase: &'static str,
    },
    /// `process`/feed/boundary plumbing inside the drive loop failed.
    Process {
        /// Failure detail.
        detail: String,
    },
    /// A span had no legal physical-call partition (`deliverable ==
    /// false`) or a non-benign schedule fault was recorded.
    TransportFault {
        /// Engine frame the fault/span was observed at.
        at: EngineFrame,
        /// Fault kind (`UnrepresentableBoundary` for undeliverable
        /// spans).
        kind: FaultKind,
        /// Kind-specific detail (span length, event count).
        detail: u64,
    },
    /// A staged command/plan receipt reported `Rejected` status or a
    /// degradation.
    CommandRejected {
        /// Lifecycle status observed.
        status: ApplyStatus,
        /// Reject reason or degradation detail.
        detail: String,
    },
    /// Segmenting around events left no legal physical-call partition.
    Segmentation {
        /// Human-readable detail.
        detail: String,
    },
    /// Event channel could not accept a mapped `NodeEvent`.
    EventChannelFull {
        /// Events that could not be delivered.
        pending: usize,
    },
    /// Muxer construction, encoder `send_frame`/`receive_packet`, or
    /// muxer `write_packet` failed — the write/encode stage.
    Output {
        /// Backend error (kind classifies disk-full vs corrupt vs …).
        source: MediaError,
    },
    /// `encoder.drain()` failed.
    Drain {
        /// Backend error.
        source: MediaError,
    },
    /// Muxer `finish` failed — trailer/index/flush stage.
    Finalize {
        /// Backend error.
        source: MediaError,
    },
    /// The caller's reopen/verify hook rejected the staged file.
    Verify {
        /// Hook error.
        source: MediaError,
    },
    /// Destination exists and the publish policy forbids overwrite —
    /// detected before any byte was rendered, or surfaced from a
    /// `PublishMode::CreateNew` publish.
    DestinationExists {
        /// Occupied destination.
        path: PathBuf,
    },
    /// Publish (validate/sync/close/rename/dir-sync) failed. The
    /// source is the whole [`PublishFailure`] — effect, phase,
    /// achieved durability, and the `RecoveryHandle` for a retained or
    /// `Indeterminate` temp are preserved, never flattened into a
    /// media `Io` error.
    ///
    /// On `PublishEffect::NotPublished` the driver attempts temp
    /// cleanup through the failure's `RecoveryHandle` before storing
    /// the error. If that cleanup itself fails, the [`CleanupFailure`]
    /// — which still owns a retry `RecoveryHandle` — is kept in
    /// `cleanup`; the leftover is also diagnosable via
    /// `source.info().temp_path()`. `cleanup` is `None` when cleanup
    /// succeeded or the effect kept the handle inside `source`.
    /// The payloads are boxed: they are cold-path evidence and keep
    /// `RenderError` small.
    Publish {
        /// Publish failure evidence.
        source: Box<PublishFailure>,
        /// Cleanup failure evidence for a `NotPublished` temp whose
        /// removal failed — retains the retry `RecoveryHandle`.
        cleanup: Option<Box<CleanupFailure>>,
    },
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preflight(e) => write!(f, "preflight failed: {e}"),
            Self::Unsupported { what } => write!(f, "unsupported: {what}"),
            Self::Cancelled { phase } => write!(f, "render cancelled during {phase}"),
            Self::Process { detail } => write!(f, "process failed: {detail}"),
            Self::TransportFault { at, kind, detail } => {
                write!(
                    f,
                    "transport fault {kind:?} at frame {}: {detail}",
                    at.frame()
                )
            }
            Self::CommandRejected { status, detail } => {
                write!(f, "transport command {status:?}: {detail}")
            }
            Self::Segmentation { detail } => write!(f, "segmentation failed: {detail}"),
            Self::EventChannelFull { pending } => {
                write!(f, "event channel full with {pending} events pending")
            }
            Self::Output { source } => write!(f, "output stage failed: {source}"),
            Self::Drain { source } => write!(f, "encoder drain failed: {source}"),
            Self::Finalize { source } => write!(f, "muxer finalize failed: {source}"),
            Self::Verify { source } => write!(f, "reopen verify failed: {source}"),
            Self::DestinationExists { path } => {
                write!(f, "destination exists: {}", path.display())
            }
            Self::Publish { source, cleanup } => {
                if cleanup.is_some() {
                    write!(
                        f,
                        "publish failed: {source} (staged temp cleanup also failed)"
                    )
                } else {
                    write!(f, "publish failed: {source}")
                }
            }
        }
    }
}

impl std::error::Error for RenderError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Preflight(e) => Some(e),
            Self::Output { source: e }
            | Self::Drain { source: e }
            | Self::Finalize { source: e }
            | Self::Verify { source: e } => Some(e),
            Self::Publish { source: e, .. } => Some(e),
            _ => None,
        }
    }
}

/// An isolated compiled graph for sequential offline rendering: its own
/// [`GraphRuntime`] + [`RtRuntime`] pair, the published
/// [`PreparedPlan`], and the per-node offline capability map captured
/// at install time.
///
/// Construction is the *snapshot* — compile from a `&ValidatedGraph`
/// and a caller factory whose `New` outcomes produce fresh instances.
/// Nothing inside is shared with any Live runtime.
///
/// **RT contract:** non-RT only.
pub struct PreparedRender {
    graph: GraphRuntime,
    rt: RtRuntime,
    plan: Arc<PreparedPlan>,
    capabilities: BTreeMap<NodeId, OfflineRenderSupport>,
    formats: BTreeMap<PortId, ruviform_audio_core::AudioFormat>,
    feedback_epoch: Option<ruviform_media_core::ClockEpochId>,
}

impl PreparedRender {
    /// Drain retired snapshot guards after each individual access, including on errors.
    fn feed_process(
        &mut self,
        feeder: &mut dyn InputFeeder,
        ctx: &FeedContext,
    ) -> Result<(), RenderError> {
        for &(port, _) in &self.plan.inputs {
            let fed = self
                .rt
                .input_writer(port, ctx.frames)
                .map(|mut slot| feeder.feed(port, ctx, &mut slot));
            self.graph.collect();
            if fed.is_none() {
                return Err(RenderError::Process {
                    detail: format!("boundary input port {port:?} unbound"),
                });
            }
        }
        let processed = if let Some(epoch) = self.feedback_epoch {
            let frame =
                u64::try_from(ctx.position_ticks).map_err(|_| RenderError::Unsupported {
                    what: "negative feedback timeline",
                })?;
            self.rt.process_at(
                EngineFrame::new(epoch, frame),
                ctx.frames,
                &RtContext::mint(),
            )
        } else {
            self.rt.process(ctx.frames, &RtContext::mint())
        };
        self.graph.collect();
        processed.map_err(|e| RenderError::Process {
            detail: format!("{e:?}"),
        })
    }

    /// Compiles `graph` into a fresh isolated runtime pair and
    /// publishes it as generation `1`.
    ///
    /// `command_capacity`/`event_capacity` bound the runtime's
    /// generation-tagged channels (see [`GraphRuntime::new`]).
    ///
    /// # Errors
    ///
    /// [`RenderError::Process`] wrapping the compile/activate failure —
    /// the plan is never partially published.
    pub fn compile(
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        config: CompilerConfig,
        command_capacity: usize,
        event_capacity: usize,
    ) -> Result<Self, RenderError> {
        Self::compile_job(
            graph,
            factory,
            config,
            command_capacity,
            event_capacity,
            None,
        )
    }

    /// Prepare a private offline audio feedback graph. Unlike a generic
    /// real-time plan it must also pass the verified offline support gate.
    pub fn compile_feedback(
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        config: CompilerConfig,
        command_capacity: usize,
        event_capacity: usize,
        options: &crate::typed::AudioFeedbackOptions,
    ) -> Result<Self, RenderError> {
        let prepared = Self::compile_job(
            graph,
            factory,
            config,
            command_capacity,
            event_capacity,
            Some(options),
        )?;
        prepared.validate_offline_capabilities()?;
        Ok(prepared)
    }

    fn compile_job(
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        config: CompilerConfig,
        command_capacity: usize,
        event_capacity: usize,
        feedback: Option<&crate::typed::AudioFeedbackOptions>,
    ) -> Result<Self, RenderError> {
        let (mut graph_rt, rt) = GraphRuntime::new(&config, command_capacity, event_capacity);
        let builder = Compiler::new(config);
        let mut capabilities = BTreeMap::new();
        let mut scoped_factory = |node: &NodeSpec, existing: Option<&InstalledInfo>| {
            let outcome = factory.prepare(node, existing)?;
            if let PrepareOutcome::New(processor) = &outcome {
                let support = if processor.matches_offline_node(node) {
                    processor.offline_support()
                } else {
                    OfflineRenderSupport::Unknown
                };
                capabilities.insert(node.id(), support);
            }
            Ok(outcome)
        };
        let compiled = if let Some(options) = feedback {
            builder.compile_feedback(graph, &mut scoped_factory, &graph_rt, options)
        } else {
            builder.compile(
                graph,
                &mut scoped_factory,
                graph_rt.registry(),
                graph_rt.allocator(),
                graph_rt.generation() + 1,
            )
        }
        .map_err(|e| RenderError::Process {
            detail: format!("compile failed: {e:?}"),
        })?;
        graph_rt
            .publish(compiled)
            .map_err(|e| RenderError::Process {
                detail: format!("publish failed: {e:?}"),
            })?;
        let plan = Arc::clone(graph_rt.published_plan());
        let formats = graph
            .spec()
            .nodes()
            .iter()
            .flat_map(NodeSpec::ports)
            .filter_map(|p| {
                if let ruviform_graph::PortFormat::Audio(format) = p.format() {
                    Some((p.id(), format))
                } else {
                    None
                }
            })
            .collect();
        Ok(Self {
            graph: graph_rt,
            rt,
            plan,
            capabilities,
            formats,
            feedback_epoch: feedback.map(|options| options.epoch),
        })
    }

    /// The published plan (boundary ports, `total_latency`, generation).
    ///
    /// **RT contract:** non-RT only — borrow.
    #[must_use]
    pub fn plan(&self) -> &Arc<PreparedPlan> {
        &self.plan
    }

    /// End-to-end accumulated latency in frames — the PDC offset
    /// subtracted from block positions to obtain emitted positions.
    ///
    /// **RT contract:** non-RT only — `Copy` value.
    #[must_use]
    pub fn total_latency(&self) -> u64 {
        u64::from(self.plan.total_latency)
    }

    /// Per-node offline capability captured at install time.
    ///
    /// **RT contract:** non-RT only — borrow.
    #[must_use]
    pub fn capabilities(&self) -> &BTreeMap<NodeId, OfflineRenderSupport> {
        &self.capabilities
    }

    /// offline capability gate だけを検査する authoritative preflight 部分。
    ///
    /// [`render`] はこの同じ検査を process・output staging の前に実行する。
    /// production bridge 側の回帰検査が render pipeline を再実装せずに済む
    /// よう公開するが、成功しても transport geometry・media output・実際の
    /// render 実行まで保証した意味にはならない。
    ///
    /// # Errors
    ///
    /// いずれかの node が [`OfflineRenderSupport::Verified`] 以外なら
    /// [`RenderError::Preflight`]（[`PreflightError::OfflineUnsupported`]）。
    pub fn validate_offline_capabilities(&self) -> Result<(), RenderError> {
        for (&node, &support) in self.capabilities() {
            if support != OfflineRenderSupport::Verified {
                return Err(RenderError::Preflight(PreflightError::OfflineUnsupported {
                    node,
                    support,
                }));
            }
        }
        Ok(())
    }
}

/// The `SpanSink` the drive loop pushes spans through — owns the
/// per-render mutable state so `run_callback` borrows stay disjoint.
/// Errors are captured in `error` (the sink contract cannot fail); the
/// loop aborts on the next boundary.
struct RenderSink<'a, P, F> {
    prepared: &'a mut PreparedRender,
    spec: &'a RenderSpec,
    feeder: &'a mut F,
    encoder: &'a mut dyn Encoder,
    muxer: &'a mut dyn Muxer,
    map_event: &'a mut dyn FnMut(&ScheduledEvent<P>, u64) -> Option<NodeEvent>,
    progress: &'a Progress,
    cancel: &'a CancellationToken,
    effective_contract: BlockContract,
    frames_emitted: u64,
    blocks_processed: u64,
    stale_events_skipped: u64,
    error: Option<RenderError>,
}

impl<P, F: InputFeeder> RenderSink<'_, P, F> {
    /// Delivers every event whose engine frame is exactly `at` — the
    /// ordering point is *before* the physical call covering `at`.
    fn deliver_events(&mut self, span: &TransportSpan, events: &[ScheduledEvent<P>], at: u64) {
        let mut pending = 0usize;
        for ev in events {
            let Some(frame) = event_engine_frame(span, ev) else {
                continue;
            };
            if frame.frame() != at {
                continue;
            }
            if let Some(node_ev) = (self.map_event)(ev, self.prepared.plan.generation)
                && self.prepared.graph.send_event(node_ev).is_err()
            {
                pending += 1;
            }
        }
        if pending > 0 && self.error.is_none() {
            self.error = Some(RenderError::EventChannelFull { pending });
        }
    }

    /// One physical `process` call at absolute engine frame `at`:
    /// feed inputs → process → drain emitted runs → encode → mux.
    fn physical_call(&mut self, span: &TransportSpan, at: u64, frames: u32) {
        if self.cancel.is_cancelled() {
            self.error = Some(RenderError::Cancelled { phase: "process" });
            return;
        }
        let offset = u32::try_from(at - span.start.frame()).unwrap_or(u32::MAX);
        let position = span.ctx.position_at_offset(offset);
        let feed_ctx = FeedContext {
            engine_frame: at,
            position_ticks: position.value(),
            frames: frames as usize,
        };
        if let Err(e) = self.prepared.feed_process(self.feeder, &feed_ctx) {
            self.error = Some(e);
            return;
        }
        self.blocks_processed += 1;
        self.progress.bump_by(u64::from(frames));

        if span.ctx.status != TransportStatus::Playing {
            // Position does not advance — processed for warm-up/state
            // continuity only, never emitted.
            return;
        }
        let pdc = i64::try_from(self.prepared.total_latency()).unwrap_or(i64::MAX);
        let emit_lo = i64::try_from(self.spec.range_start).unwrap_or(i64::MAX);
        let emit_hi = i64::try_from(self.spec.range_end.saturating_add(self.spec.tail.frames()))
            .unwrap_or(i64::MAX);
        let base = self.spec.sample_rate.time_base();
        let pos0 = position.value() - pdc;
        let n = frames as usize;
        let mut j = 0usize;
        while j < n {
            let j64 = i64::try_from(j).unwrap_or(i64::MAX);
            if pos0 + j64 < emit_lo || pos0 + j64 >= emit_hi {
                j += 1;
                continue;
            }
            let j0 = j;
            while j < n && {
                let p = pos0 + i64::try_from(j).unwrap_or(i64::MAX);
                p >= emit_lo && p < emit_hi
            } {
                j += 1;
            }
            if let Err(e) = self.emit_run(j0, j - j0, pos0, base) {
                self.error = Some(e);
                return;
            }
        }
    }

    /// Copies one emitted run `[j0, j0+run)` out of the boundary slot,
    /// wraps it in an `AudioFrame` and pushes it through the encoder
    /// into the muxer.
    fn emit_run(
        &mut self,
        j0: usize,
        run: usize,
        pos0: i64,
        base: ruviform_media_core::TimeBase,
    ) -> Result<(), RenderError> {
        let mut buffer = AudioBuffer::new(BufferSpec {
            layout: self.spec.layout,
            frames: run,
            sample_rate: self.spec.sample_rate,
        });
        let copied = (|| -> Result<(), RenderError> {
            // End the output borrow before collection on every exit.
            let Some(view) = self.prepared.rt.output_reader(self.spec.output_port) else {
                return Err(RenderError::Process {
                    detail: "boundary output port unbound".into(),
                });
            };
            for ch in 0..buffer.channels() {
                let Some(dst) = buffer.channel_mut(ch) else {
                    continue;
                };
                let Some(src) = view.data.channel(ch) else {
                    return Err(RenderError::Process {
                        detail: "output slot channel missing for spec layout".into(),
                    });
                };
                dst.copy_from_slice(&src[j0..j0 + run]);
            }
            Ok(())
        })();
        self.prepared.graph.collect();
        copied?;
        let mut frame = AudioFrame::new(
            buffer,
            MediaTimestamp::derived(MediaTime::new(
                pos0 + i64::try_from(j0).unwrap_or(i64::MAX),
                base,
            )),
        );
        frame.set_duration(Some(MediaDuration::new(
            i64::try_from(run).unwrap_or(i64::MAX),
            base,
        )));
        self.frames_emitted += run as u64;
        self.encoder
            .send_frame(Frame::Audio(frame))
            .map_err(|e| RenderError::Output { source: e })?;
        self.pump_encoder()
    }

    /// Drains pending encoder packets into the muxer.
    fn pump_encoder(&mut self) -> Result<(), RenderError> {
        while let Some(packet) = self
            .encoder
            .receive_packet()
            .map_err(|e| RenderError::Output { source: e })?
        {
            self.muxer
                .write_packet(packet)
                .map_err(|e| RenderError::Output { source: e })?;
        }
        Ok(())
    }

    /// The callback loop: chunked `run_callback`s over the job window,
    /// fault classification, and receipt draining. Returns the first
    /// captured sink error, if any.
    fn drive(&mut self, scheduler: &mut TransportScheduler<P>) {
        let spec = self.spec;
        let chunk = if spec.callback_chunk == 0 {
            u32::try_from(spec.job_end - spec.job_start)
                .unwrap_or(4096)
                .min(4096)
        } else {
            spec.callback_chunk
        };
        let mut cursor = spec.job_start;
        while cursor < spec.job_end && self.error.is_none() {
            let frames = u32::try_from(spec.job_end - cursor)
                .unwrap_or(u32::MAX)
                .min(chunk);
            scheduler.run_callback(EngineFrame::new(scheduler.epoch(), cursor), frames, self);
            for fault in scheduler.drain_faults() {
                if fault.kind == FaultKind::StaleEventGeneration {
                    // Defined-skip semantics — counted, not fatal.
                    self.stale_events_skipped = self.stale_events_skipped.saturating_add(1);
                } else if self.error.is_none() {
                    self.error = Some(RenderError::TransportFault {
                        at: fault.at,
                        kind: fault.kind,
                        detail: fault.detail,
                    });
                }
            }
            if let Err(e) = check_receipts(scheduler)
                && self.error.is_none()
            {
                self.error = Some(e);
            }
            cursor += u64::from(frames);
        }
    }
}

impl<P, F: InputFeeder> SpanSink<P> for RenderSink<'_, P, F> {
    fn span(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<P>],
        _musical: MusicalTimeSource<'_>,
    ) {
        if self.error.is_some() {
            return;
        }
        if !span.deliverable {
            self.error = Some(RenderError::TransportFault {
                at: span.start,
                kind: FaultKind::UnrepresentableBoundary,
                detail: u64::from(span.frames()),
            });
            return;
        }
        // Event engine frames strictly inside the span become physical
        // cut points — events at the start are delivered before the
        // first call; events at the end belong to the next span.
        let mut cuts: Vec<u64> = events
            .iter()
            .filter_map(|ev| event_engine_frame(span, ev))
            .map(EngineFrame::frame)
            .filter(|&f| f > span.start.frame() && f < span.end.frame())
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        cuts.push(span.end.frame());

        let mut seg_start = span.start.frame();
        for seg_end in cuts {
            self.deliver_events(span, events, seg_start);
            if self.error.is_some() {
                return;
            }
            let Ok(seg_len) = u32::try_from(seg_end - seg_start) else {
                self.error = Some(RenderError::Segmentation {
                    detail: "segment exceeds u32".into(),
                });
                return;
            };
            let Some(partition) = self.effective_contract.partition(seg_len) else {
                self.error = Some(RenderError::Segmentation {
                    detail: format!(
                        "no legal partition for {seg_len} frames under {:?}",
                        self.effective_contract
                    ),
                });
                return;
            };
            for i in 0..partition.chunks() {
                let (off, frames) = partition.chunk(i);
                self.physical_call(span, seg_start + u64::from(off), frames);
                if self.error.is_some() {
                    return;
                }
            }
            seg_start = seg_end;
        }
    }
}

/// Renders `prepared` over `transport` into `output`, honoring `spec`,
/// `progress` and `cancel`.
///
/// `map_event` translates each in-window [`ScheduledEvent`] into a
/// [`NodeEvent`] for the audio plan (argument: the event and the audio
/// plan generation); `None` skips the event. Events are delivered
/// before the `process` call that covers their engine frame, in
/// `(position, source_sequence)` order.
///
/// On `Ok` the destination holds a finished, published file. On `Err`
/// from a stage before publish, or on a publish reporting
/// [`PublishEffect::NotPublished`], the staged temp is cleaned
/// (best-effort) and an existing destination is untouched. A
/// [`RenderError::Publish`] may instead report `Published` (the
/// destination already holds the new file) or `Indeterminate`
/// (outcome unknown, temp retained under its `RecoveryHandle`) — the
/// effect is truthful evidence, never a false "nothing happened".
///
/// **RT contract:** non-RT only — blocks on I/O.
///
/// # Errors
///
/// [`RenderError`] — one typed variant per failure stage; see the enum.
#[expect(clippy::too_many_arguments, reason = "top-level driver parameters")]
pub fn render<P, F, Mk, V, Pb>(
    prepared: &mut PreparedRender,
    transport: &mut RenderTransport<P>,
    spec: &RenderSpec,
    feeder: &mut F,
    output: RenderOutput<Mk, V, Pb>,
    progress: &Progress,
    cancel: &CancellationToken,
    map_event: &mut dyn FnMut(&ScheduledEvent<P>, u64) -> Option<NodeEvent>,
) -> Result<RenderReceipt, RenderError>
where
    F: InputFeeder,
    Mk: for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>,
    V: FnOnce(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>,
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    let dest_path = output.staged.destination().to_path_buf();
    preflight(prepared, transport, spec)?;
    // Early refusal: skip rendering when a `CreateNew` publish can
    // never succeed. This is a preflight saving, not the atomicity
    // source — the publish itself enforces no-overwrite.
    if output.publish_options.mode == PublishMode::CreateNew && dest_path.exists() {
        return Err(RenderError::DestinationExists { path: dest_path });
    }
    stage_transport(transport)?;
    run_pipeline(
        prepared, transport, spec, feeder, output, progress, cancel, map_event, dest_path,
    )
}

/// Everything after preflight/staging: muxer construction over the
/// staged sink, the sequential drive, and the checked output tail.
/// `staged` must live in this frame — the muxer borrows `&mut
/// StagedFile` until `finish` completes and the muxer is dropped.
#[expect(
    clippy::too_many_arguments,
    reason = "pipeline stages share one context"
)]
fn run_pipeline<P, F, Mk, V, Pb>(
    prepared: &mut PreparedRender,
    transport: &mut RenderTransport<P>,
    spec: &RenderSpec,
    feeder: &mut F,
    output: RenderOutput<Mk, V, Pb>,
    progress: &Progress,
    cancel: &CancellationToken,
    map_event: &mut dyn FnMut(&ScheduledEvent<P>, u64) -> Option<NodeEvent>,
    dest_path: PathBuf,
) -> Result<RenderReceipt, RenderError>
where
    F: InputFeeder,
    Mk: for<'a> FnOnce(&'a mut StagedFile) -> Result<Box<dyn Muxer + 'a>, MediaError>,
    V: FnOnce(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>,
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    let RenderOutput {
        mut staged,
        make_muxer,
        mut encoder,
        publish_options,
        verify,
        publish,
    } = output;

    let mut muxer: Box<dyn Muxer + '_> =
        make_muxer(&mut staged).map_err(|e| RenderError::Output { source: e })?;

    let max = u32::try_from(prepared.plan.max_frames).unwrap_or(u32::MAX);
    let contract = transport.scheduler.contract();
    let effective_contract = BlockContract {
        min_frames: contract.min_frames,
        max_frames: contract.max_frames.min(max),
        in_block: contract.in_block,
    };
    if effective_contract.min_frames > effective_contract.max_frames {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "block contract min exceeds the plan's max_frames",
        }));
    }

    let (frames_emitted, blocks_processed, stale_events_skipped) = {
        let mut sink = RenderSink {
            prepared,
            spec,
            feeder,
            encoder: &mut *encoder,
            muxer: &mut *muxer,
            map_event,
            progress,
            cancel,
            effective_contract,
            frames_emitted: 0,
            blocks_processed: 0,
            stale_events_skipped: 0,
            error: None,
        };
        sink.drive(&mut transport.scheduler);
        match sink.error {
            Some(e) => return Err(e),
            None => (
                sink.frames_emitted,
                sink.blocks_processed,
                sink.stale_events_skipped,
            ),
        }
    };

    // ---- drain / finalize / verify / publish -------------------------
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled { phase: "drain" });
    }
    encoder
        .drain()
        .map_err(|e| RenderError::Drain { source: e })?;
    while let Some(packet) = encoder
        .receive_packet()
        .map_err(|e| RenderError::Output { source: e })?
    {
        muxer
            .write_packet(packet)
            .map_err(|e| RenderError::Output { source: e })?;
    }

    finish_muxer(muxer, cancel)?;

    let facts = OutputFacts {
        sample_rate: spec.sample_rate,
        layout: spec.layout,
        frames_emitted,
        range_start: spec.range_start,
        range_end_with_tail: spec.range_end.saturating_add(spec.tail.frames()),
    };

    let publish_receipt =
        seal_and_publish(staged, &facts, cancel, publish_options, verify, publish)?;

    Ok(RenderReceipt {
        path: dest_path,
        publish: publish_receipt,
        frames_emitted,
        blocks_processed,
        plan_generation: prepared.plan.generation,
        range_start: spec.range_start,
        range_end_with_tail: spec.range_end.saturating_add(spec.tail.frames()),
        tail_evidence: match spec.tail {
            TailSpec::None => TailEvidence::None,
            TailSpec::Known(_) => TailEvidence::Known,
            TailSpec::Estimated(_) => TailEvidence::Estimated,
        },
        stale_events_skipped,
    })
}

fn finish_muxer(
    mut muxer: Box<dyn Muxer + '_>,
    cancel: &CancellationToken,
) -> Result<(), RenderError> {
    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled { phase: "finalize" });
    }
    muxer
        .finish()
        .map_err(|e| RenderError::Finalize { source: e })?;
    drop(muxer);

    Ok(())
}

fn seal_and_publish<V, Pb>(
    staged: StagedFile,
    facts: &OutputFacts,
    cancel: &CancellationToken,
    publish_options: PublishOptions,
    verify: Option<V>,
    publish: Pb,
) -> Result<PublishReceipt, RenderError>
where
    V: FnOnce(&mut SealedFile, &OutputFacts) -> Result<(), MediaError>,
    Pb: FnOnce(SealedFile, PublishOptions) -> Result<PublishReceipt, PublishFailure>,
{
    let dest_path = staged.destination().to_path_buf();
    // ---- seal / verify / publish -------------------------------------
    // The muxer's `&mut StagedFile` borrow ended at `drop(muxer)`;
    // `seal` is the type-level end of the write phase.
    let mut sealed = staged.seal();

    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled { phase: "verify" });
    }
    if let Some(verify) = verify {
        // Identity guard: the hook gets `&mut SealedFile` and could
        // substitute a different sealed file (`mem::swap`) — a swapped
        // file would publish to *its* destination while the receipt
        // reports this one. `OperationId` is unique per staged file.
        let sealed_id = sealed.operation_id();
        verify(&mut sealed, facts).map_err(|e| RenderError::Verify { source: e })?;
        if sealed.operation_id() != sealed_id {
            return Err(RenderError::Verify {
                source: MediaError::from_kind(ErrorKind::InvalidData),
            });
        }
    }

    if cancel.is_cancelled() {
        return Err(RenderError::Cancelled { phase: "publish" });
    }
    let publish_receipt = publish(sealed, publish_options).map_err(|mut failure| {
        // Keep the destination-untouched contract: a publish that did
        // not apply removes its temp through the recovery handle.
        // `Published`/`Indeterminate` outcomes keep the handle inside
        // the failure — never auto-deleted. A failed cleanup keeps its
        // `CleanupFailure` (with the retry handle) on the error.
        let mut cleanup = None;
        if failure.effect() == PublishEffect::NotPublished
            && let Some(handle) = failure.take_recovery_handle()
            && let Err(failed) = handle.cleanup()
        {
            cleanup = Some(failed);
        }
        if failure.kind() == PublishFailureKind::DestinationExists && cleanup.is_none() {
            return RenderError::DestinationExists { path: dest_path };
        }
        RenderError::Publish {
            source: Box::new(failure),
            cleanup: cleanup.map(Box::new),
        }
    })?;

    Ok(publish_receipt)
}

/// Stages the transport program: plan installs then commands, in
/// caller order. Immediate `Rejected` receipts become preflight errors;
/// the staging receipts are then drained through [`check_receipts`].
fn stage_transport<P>(transport: &mut RenderTransport<P>) -> Result<(), RenderError> {
    for (i, (plan, due)) in transport.plans.iter().enumerate() {
        transport
            .scheduler
            .install_plan(Arc::clone(plan), *due)
            .map_err(|receipt| {
                RenderError::Preflight(PreflightError::Stage {
                    index: i,
                    is_plan: true,
                    reason: receipt.reason.unwrap_or(RejectReason::InvalidCommand),
                })
            })?;
    }
    for (i, staged_cmd) in transport.commands.iter().enumerate() {
        transport
            .scheduler
            .request(staged_cmd.command, staged_cmd.due)
            .map_err(|receipt| {
                RenderError::Preflight(PreflightError::Stage {
                    index: i,
                    is_plan: false,
                    reason: receipt.reason.unwrap_or(RejectReason::InvalidCommand),
                })
            })?;
    }
    check_receipts(&mut transport.scheduler)
}

/// Static preflight: capabilities, geometry, and transport command
/// simulation — all before the first byte is staged.
fn preflight<P>(
    prepared: &PreparedRender,
    transport: &RenderTransport<P>,
    spec: &RenderSpec,
) -> Result<(), RenderError> {
    prepared.validate_offline_capabilities()?;
    if spec.range_start >= spec.range_end {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "range_start must precede range_end",
        }));
    }
    if spec.job_start >= spec.job_end {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "job_start must precede job_end",
        }));
    }
    let Some(slot_index) = prepared.plan.output_slot(spec.output_port) else {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "output_port is not a boundary output of the plan",
        }));
    };
    let expected_channels = prepared
        .plan
        .slots
        .get(slot_index)
        .map_or(0, |slot| slot.channels);
    if u32::from(expected_channels) != spec.layout.channels() {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "output port channel count differs from spec.layout",
        }));
    }
    if transport.scheduler.frame_base() != spec.sample_rate.time_base() {
        return Err(RenderError::Preflight(PreflightError::Range {
            detail: "scheduler frame_base differs from spec.sample_rate",
        }));
    }
    let window_frames = u32::try_from(spec.job_end - spec.job_start).unwrap_or(u32::MAX);
    let window_start = EngineFrame::new(transport.scheduler.epoch(), spec.job_start);
    for (i, staged) in transport.commands.iter().enumerate() {
        transport
            .scheduler
            .preflight(staged.command, staged.due, window_start, window_frames)
            .map_err(|reason| {
                RenderError::Preflight(PreflightError::Command { index: i, reason })
            })?;
    }
    Ok(())
}

/// Fails when any drained receipt is `Rejected` or carried a
/// degradation — accepted ≠ applied honesty for the transport program.
fn check_receipts<P>(scheduler: &mut TransportScheduler<P>) -> Result<(), RenderError> {
    for receipt in scheduler.drain_receipts() {
        if receipt.status == ApplyStatus::Rejected {
            return Err(RenderError::CommandRejected {
                status: receipt.status,
                detail: format!("{:?}", receipt.reason),
            });
        }
        if receipt.degradation.is_some() {
            return Err(RenderError::CommandRejected {
                status: receipt.status,
                detail: format!("degradation {:?}", receipt.degradation),
            });
        }
    }
    Ok(())
}
