//! Non-RT compiler: `ValidatedGraph` → immutable [`PreparedPlan`].
//!
//! The compiler never mutates shared state and never publishes: it
//! produces a self-contained [`CompiledPlan`] — deterministic
//! schedule, bounded slot layout, fan-in merge bindings, merge-point
//! PDC delay lines, and the processor install/remove delta keyed by
//! [`NodeId`]. Publishing (and rolling back) is the caller's
//! responsibility via [`GraphRuntime`](crate::typed::GraphRuntime).

use std::collections::{BTreeMap, BTreeSet};

use ruviform_audio_core::SampleFormat;
use ruviform_graph::{
    ConnectionId, Direction, EdgeDelay, GraphSpec, NodeId, NodeKind, NodeSpec, PortFormat, PortId,
    PortSpec, ValidatedGraph,
};

use super::buffer::SlotSpec;
use super::feedback::FeedbackPlan;
use super::runtime::GraphRuntime;

mod admission;
pub use admission::{AudioFeedbackOptions, AudioLoopDeclaration};

use super::geometry::ProcessorIoGeometry;
use super::runtime::GraphProcessor;

/// Compile-time bounds and buffer budget. The runtime arena is built
/// from the same values, so a compiled plan can never exceed what the
/// RT side can execute without allocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilerConfig {
    /// Maximum frames any callback may present (`frames > max` is a
    /// `ProcessError::FramesExceedMax` at runtime).
    pub max_frames: usize,
    /// Byte alignment of every slot/delay allocation (power of two,
    /// `>= 4`; default 64).
    pub alignment: usize,
    /// Maximum buffer slots the arena holds (producer + scratch).
    pub max_slots: usize,
    /// Maximum channel capacity per slot/ring allocation.
    pub max_channels: usize,
    /// Maximum PDC delay lines (one per compensated edge).
    pub max_delay_lines: usize,
    /// Maximum total graph latency in frames — overflow is
    /// `CompileError::DelayOverflow`.
    pub max_delay_frames: u32,
    /// Maximum processor registry slots.
    pub max_processors: usize,
}

impl Default for CompilerConfig {
    fn default() -> Self {
        Self {
            max_frames: 512,
            alignment: super::buffer::DEFAULT_ALIGNMENT,
            max_slots: 64,
            max_channels: 8,
            max_delay_lines: 32,
            max_delay_frames: 1 << 20,
            max_processors: 64,
        }
    }
}

/// Bookkeeping for one installed processor — the non-RT mirror of
/// the RT registry entry (`latency` is captured so recompiles can
/// compute PDC without touching the instance).
#[derive(Copy, Clone, Debug)]
pub struct InstalledInfo {
    /// Processor registry slot.
    pub pslot: usize,
    /// Last reported processing latency in frames.
    pub latency: u32,
    /// Compile-time I/O geometry declared by the installed processor.
    pub io_geometry: ProcessorIoGeometry,
}

/// Deterministic processor-slot allocator mirrored on the non-RT
/// side — free slots first (`BTreeSet` order), then `next` upward,
/// bounded by `max`.
#[derive(Clone, Debug, Default)]
pub struct SlotAllocator {
    /// Reclaimed slots (`BTreeSet` for deterministic reuse order).
    pub free: BTreeSet<usize>,
    /// First never-issued slot index.
    pub next: usize,
    /// Hard bound (`CompilerConfig::max_processors`).
    pub max: usize,
}

impl SlotAllocator {
    /// Peeks the slot a new install would take without mutating.
    fn peek(&self) -> Option<usize> {
        self.free
            .first()
            .copied()
            .or_else(|| (self.next < self.max).then_some(self.next))
    }

    /// Commits one allocation; `None` when at bound.
    fn take(&mut self) -> Option<usize> {
        let p = self.peek()?;
        if self.free.remove(&p) && p >= self.next {
            self.next = p + 1;
        } else if p == self.next {
            self.next += 1;
        }
        Some(p)
    }

    /// Returns a slot to the free set.
    pub fn release(&mut self, pslot: usize) {
        if pslot < self.next {
            self.free.insert(pslot);
        }
    }
}

/// What the factory decided for one node during a compile pass.
#[non_exhaustive]
pub enum PrepareOutcome {
    /// Keep the already-installed instance (DSP state continues).
    Reuse,
    /// No processor — a graph boundary node (caller-fed `Source`
    /// outputs / tap-only `Sink` inputs).
    Boundary,
    /// A new processor instance to install.
    New(Box<dyn GraphProcessor>),
}

/// Opaque factory failure; the compiler wraps it in
/// [`CompileError::Factory`] with the node context.
#[derive(Debug)]
pub struct FactoryError(pub String);

impl core::fmt::Display for FactoryError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl core::error::Error for FactoryError {}

impl From<&str> for FactoryError {
    fn from(reason: &str) -> Self {
        Self(reason.to_owned())
    }
}

/// Non-RT processor provider. Called once per node per compile;
/// receives the existing registry entry when the same [`NodeId`] was
/// previously installed.
pub trait NodeFactory {
    /// Returns the outcome for `node`. `existing` carries the
    /// installed slot/latency when this node is already live.
    fn prepare(
        &mut self,
        node: &NodeSpec,
        existing: Option<&InstalledInfo>,
    ) -> Result<PrepareOutcome, FactoryError>;
}

impl<F> NodeFactory for F
where
    F: FnMut(&NodeSpec, Option<&InstalledInfo>) -> Result<PrepareOutcome, FactoryError>,
{
    fn prepare(
        &mut self,
        node: &NodeSpec,
        existing: Option<&InstalledInfo>,
    ) -> Result<PrepareOutcome, FactoryError> {
        self(node, existing)
    }
}

/// One incoming edge of an input port binding.
#[derive(Clone, Debug)]
pub struct EdgeBinding {
    /// Producer slot index.
    pub slot: usize,
    /// Explicit channel map `(src_ch, dst_ch)` when declared.
    pub map: Option<Vec<(u16, u16)>>,
    /// PDC delay line index + amount (`None`/`0` = no compensation).
    pub delay_line: Option<usize>,
    /// Frames of PDC delay applied on this edge.
    pub delay_frames: u32,
}

/// All connections arriving at one input port.
#[derive(Clone, Debug)]
pub struct InputBinding {
    /// Bound input port.
    pub port: PortId,
    /// Incoming edges in connection declaration order.
    pub edges: Vec<EdgeBinding>,
    /// Merge/materialization scratch slot — set when the input needs
    /// summing (fan-in > 1), a channel map, or PDC delay.
    pub scratch: Option<usize>,
}

impl InputBinding {
    /// The slot a consumer (or probe tap) actually observes for this
    /// input: the materialized scratch slot when bound, else the
    /// single producer's slot. `None` for an unconnected input.
    ///
    /// This is the single authoritative observation rule — `NodeIo`,
    /// boundary collection, and probe resolution all derive from it.
    #[must_use]
    pub fn effective_slot(&self) -> Option<usize> {
        self.scratch
            .or_else(|| self.edges.first().map(|edge| edge.slot))
    }
}

/// One node in schedule order.
#[derive(Clone, Debug)]
pub struct ScheduledNode {
    /// Stable node ID.
    pub node: NodeId,
    /// Processor registry slot (`None` = boundary node).
    pub pslot: Option<usize>,
    /// Audio input port bindings (declaration order).
    pub inputs: Vec<InputBinding>,
    /// Arena slot per audio output port, paired with the port —
    /// declaration order, resolved at compile so observation never
    /// guesses port↔slot correspondence.
    pub outputs: Vec<(PortId, usize)>,
    /// Node's own reported latency in frames (pre-accumulation).
    pub own_latency: u32,
    /// Accumulated latency up to and including this node — the
    /// per-node entry of the compile's `accum` map, retained so
    /// observation metadata can report per-tap path latency without
    /// recomputing PDC.
    pub latency_accum: u32,
}

/// Delay arena entry for a signal delay or merge-point compensation.
#[derive(Clone, Debug)]
pub struct DelaySpec {
    /// Ring channel count (bound input's layout).
    pub channels: u16,
    /// Applied delay in frames.
    pub delay: u32,
}

/// The immutable, fully-prepared runtime plan — the payload carried
/// by the `Arc` snapshot. Wiring metadata only; it owns no processor
/// state, which is what makes `Arc` sharing sound.
#[derive(Clone, Debug)]
pub struct PreparedPlan {
    /// Plan generation stamped at compile; stale events/commands are
    /// rejected against the runtime's active generation.
    pub generation: u64,
    /// Callback frame bound this plan was prepared for.
    pub max_frames: usize,
    /// Arena shape — logical channels per slot.
    pub slots: Vec<SlotSpec>,
    /// Active delay specs: closing feedback rings first, followed
    /// by inline signal delays and merge-point compensation.
    pub delays: Vec<DelaySpec>,
    /// Schedule in `StableHandleMap` runtime index order.
    pub schedule: Vec<ScheduledNode>,
    /// Graph input boundary `(PortId, slot)` — caller-fed slots.
    pub inputs: Vec<(PortId, usize)>,
    /// Graph output boundary `(PortId, slot)` — drain after process.
    pub outputs: Vec<(PortId, usize)>,
    /// End-to-end accumulated latency in frames.
    pub total_latency: u32,
    /// Feedback-loop payload (Issue #316): per-SCC `LoopReport`s
    /// plus closing-edge ring specs. Empty on the default DAG path.
    pub feedback: FeedbackPlan,
}

impl PreparedPlan {
    /// Boundary slot of graph-input `port` (for `input_writer`).
    #[must_use]
    pub fn input_slot(&self, port: PortId) -> Option<usize> {
        self.inputs
            .iter()
            .find(|(p, _)| *p == port)
            .map(|(_, s)| *s)
    }

    /// Boundary slot of graph-output `port` (for `output_reader`).
    #[must_use]
    pub fn output_slot(&self, port: PortId) -> Option<usize> {
        self.outputs
            .iter()
            .find(|(p, _)| *p == port)
            .map(|(_, s)| *s)
    }
}

/// One processor install — the RT side receives it as a
/// `RuntimeCommand::Install`.
pub struct Install {
    /// Registry slot to occupy.
    pub pslot: usize,
    /// Owning node.
    pub node: NodeId,
    /// Instance to install (`Send`; moves to the RT thread once).
    pub processor: Box<dyn GraphProcessor>,
    /// Captured latency for the non-RT registry mirror.
    pub latency: u32,
    /// Compile-time I/O geometry declared by the processor.
    pub io_geometry: ProcessorIoGeometry,
}

/// Everything the non-RT side needs to activate a compile result:
/// the plan plus the registry delta (installs/removes) and the
/// post-activation allocator state.
pub struct CompiledPlan {
    /// Immutable plan to publish.
    pub plan: PreparedPlan,
    /// Processor installs (fresh or replacing).
    pub installs: Vec<Install>,
    /// `(NodeId, pslot)` whose processors leave the registry.
    pub removes: Vec<(NodeId, usize)>,
    /// Allocator state to commit after a successful publish.
    pub alloc_after: SlotAllocator,
}

/// Defined compile failures — every rejection is a distinct variant,
/// never a silent partial plan.
#[non_exhaustive]
#[derive(Debug)]
pub enum CompileError {
    /// [`Compiler::compile`] rejects any nonzero edge delay.
    /// [`Compiler::compile_feedback`] is a separate opt-in for
    /// explicitly quantified, admitted audio feedback loops.
    UnsupportedEdgeDelay {
        /// Rejected connection.
        connection: ConnectionId,
    },
    /// `NodeKind::Processor` where the factory returned `Boundary`.
    MissingProcessor {
        /// Rejected node.
        node: NodeId,
    },
    /// The processor's declared input channel geometry does not match the
    /// typed audio input port format.
    InputChannelMismatch {
        /// Processor node with the mismatch.
        node: NodeId,
        /// Typed input port inspected by the compiler.
        port: PortId,
        /// Channel count required by the processor.
        required: usize,
        /// Channel count present in the typed port format.
        actual: usize,
    },
    /// The processor's declared output channel geometry does not match the
    /// typed audio output port format.
    OutputChannelMismatch {
        /// Processor node with the mismatch.
        node: NodeId,
        /// Typed output port inspected by the compiler.
        port: PortId,
        /// Channel count required by the processor.
        required: usize,
        /// Channel count present in the typed port format.
        actual: usize,
    },
    /// The compiler's callback frame bound exceeds the processor's prepared
    /// frame capacity.
    FramesBoundMismatch {
        /// Processor node with the mismatch.
        node: NodeId,
        /// Maximum frames the processor was prepared to accept.
        processor_max: usize,
        /// Maximum frames the compiler may schedule.
        compiler_max: usize,
    },
    /// The processor declares exact geometry but the typed node does not
    /// expose the required port shape or stream format.
    ProcessorGeometryMismatch {
        /// Processor node with the mismatch.
        node: NodeId,
        /// Human-readable structural reason.
        reason: &'static str,
    },
    /// A node's input and output slot sets intersect.
    BufferAlias {
        /// Offending node.
        node: NodeId,
    },
    /// Slot demand exceeds `CompilerConfig::max_slots`.
    SlotOverflow {
        /// Required.
        needed: usize,
        /// Bound.
        max: usize,
    },
    /// PDC line demand exceeds `CompilerConfig::max_delay_lines`.
    DelayLineOverflow {
        /// Required.
        needed: usize,
        /// Bound.
        max: usize,
    },
    /// Total latency exceeds `CompilerConfig::max_delay_frames`.
    DelayOverflow {
        /// Required.
        needed: u32,
        /// Bound.
        max: u32,
    },
    /// Registry demand exceeds `CompilerConfig::max_processors`.
    ProcessorOverflow {
        /// Bound.
        max: usize,
    },
    /// Factory failure, wrapped with node context.
    Factory {
        /// Node whose prepare failed.
        node: NodeId,
        /// Original failure.
        source: FactoryError,
    },
    /// Structural inconsistency the validator should have ruled out
    /// — surfaced rather than silently tolerated.
    Inconsistent {
        /// What was found.
        reason: &'static str,
    },
}

impl core::fmt::Display for CompileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnsupportedEdgeDelay { connection } => {
                write!(
                    f,
                    "non-zero-delay edge {connection} has no execution semantics"
                )
            }
            Self::MissingProcessor { node } => {
                write!(f, "processor node {node} produced no processor")
            }
            Self::InputChannelMismatch {
                node,
                port,
                required,
                actual,
            } => write!(
                f,
                "processor node {node} input port {port} has {actual} channels, expected {required}"
            ),
            Self::OutputChannelMismatch {
                node,
                port,
                required,
                actual,
            } => write!(
                f,
                "processor node {node} output port {port} has {actual} channels, expected {required}"
            ),
            Self::FramesBoundMismatch {
                node,
                processor_max,
                compiler_max,
            } => write!(
                f,
                "processor node {node} accepts at most {processor_max} frames, compiler schedules up to {compiler_max}"
            ),
            Self::ProcessorGeometryMismatch { node, reason } => {
                write!(f, "processor node {node} geometry mismatch: {reason}")
            }
            Self::BufferAlias { node } => {
                write!(f, "node {node} input/output buffer sets alias")
            }
            Self::SlotOverflow { needed, max } => {
                write!(f, "slot demand {needed} exceeds max {max}")
            }
            Self::DelayLineOverflow { needed, max } => {
                write!(f, "delay line demand {needed} exceeds max {max}")
            }
            Self::DelayOverflow { needed, max } => {
                write!(f, "graph latency {needed} exceeds max {max}")
            }
            Self::ProcessorOverflow { max } => {
                write!(f, "processor registry bound {max} exceeded")
            }
            Self::Factory { node, source } => {
                write!(f, "factory failed for node {node}: {source}")
            }
            Self::Inconsistent { reason } => write!(f, "inconsistent graph: {reason}"),
        }
    }
}

impl core::error::Error for CompileError {}

/// The non-RT compiler. All work is allocation-permitted preparation
/// — nothing here is callable from the RT side.
pub struct Compiler {
    /// Budget and bounds.
    pub config: CompilerConfig,
}

impl Compiler {
    /// Creates a compiler over `config`.
    #[must_use]
    pub const fn new(config: CompilerConfig) -> Self {
        Self { config }
    }

    /// Compiles `graph` into a [`CompiledPlan`].
    ///
    /// `registry`/`alloc` mirror the non-RT ownership bookkeeping —
    /// they are *read only*: `CompiledPlan::alloc_after` carries the
    /// state to commit on publish, so a failed compile consumes
    /// nothing.
    ///
    /// # Errors
    /// Every rejection is a distinct [`CompileError`] variant; no
    /// partial plan escapes.
    ///
    /// # Panics
    /// Never in isolation — internal consistency between the
    /// `ValidatedGraph`'s runtime order and its `GraphSpec` is an IR
    /// invariant; a violated invariant surfaces as
    /// [`CompileError::Inconsistent`] except the slot→port reverse
    /// lookup, which is derivable only when the map is complete.
    pub fn compile(
        &self,
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        registry: &BTreeMap<NodeId, InstalledInfo>,
        alloc: &SlotAllocator,
        generation: u64,
    ) -> Result<CompiledPlan, CompileError> {
        self.compile_inner(graph, factory, registry, alloc, generation, None)
    }

    /// Compile a single-pass, explicitly delayed Audio feedback graph off RT.
    /// The normal compile entry retains its rejection of nonzero delays.
    /// Reused node contracts come from the successfully published runtime mirror.
    pub fn compile_feedback(
        &self,
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        runtime: &GraphRuntime,
        options: &AudioFeedbackOptions,
    ) -> Result<CompiledPlan, CompileError> {
        if self.config != runtime.config {
            return Err(admission::invalid(
                "feedback compiler/runtime capacity mismatch",
            ));
        }
        let generation = runtime
            .last_attempt
            .checked_add(1)
            .ok_or_else(|| admission::invalid("generation overflow"))?;
        self.compile_inner(
            graph,
            factory,
            runtime.registry(),
            runtime.allocator(),
            generation,
            Some((runtime, options)),
        )
    }

    fn compile_inner(
        &self,
        graph: &ValidatedGraph,
        factory: &mut dyn NodeFactory,
        registry: &BTreeMap<NodeId, InstalledInfo>,
        alloc: &SlotAllocator,
        generation: u64,
        context: Option<(&GraphRuntime, &AudioFeedbackOptions)>,
    ) -> Result<CompiledPlan, CompileError> {
        let spec = graph.spec();
        let order = graph.mapping().node_order();
        let mut scratch_alloc = alloc.clone();

        // Preserve the original entry point: validation alone is not opt-in.
        for conn in spec.connections() {
            if context.is_none() && conn.delay() != EdgeDelay::Zero {
                return Err(CompileError::UnsupportedEdgeDelay {
                    connection: conn.id(),
                });
            }
        }

        // Pass A — per-node factory + pslot assignment + own latency.
        let assigned = Self::assign_processors(
            spec,
            order,
            factory,
            registry,
            &mut scratch_alloc,
            self.config.max_frames,
        )?;

        let feedback = if let Some((runtime, options)) = context {
            if graph
                .feedback_sccs()
                .iter()
                .flat_map(|scc| &scc.members)
                .any(|id| assigned.pslots[id].is_none())
            {
                return Err(admission::invalid(
                    "feedback member is not an installed processor",
                ));
            }
            admission::admit(
                graph,
                &self.config,
                options,
                &assigned.installs,
                &runtime.contracts,
            )?
        } else {
            FeedbackPlan::default()
        };

        // Removes — installed nodes absent from (or boundary in) the
        // new spec.
        let removes: Vec<(NodeId, usize)> = registry
            .iter()
            .filter(|(node, _)| !assigned.used_nodes.contains(node))
            .map(|(node, info)| (*node, info.pslot))
            .collect();
        for (_, pslot) in &removes {
            scratch_alloc.release(*pslot);
        }

        // Pass B — port → slot bindings + schedule shape.
        let mut bound = Self::bind_ports(spec, order, &assigned.pslots, &feedback)?;

        // Pass C — accumulated latency + merge-point PDC.
        let (delay_specs, total_latency) = self.apply_pdc(
            spec,
            &bound.port_slot,
            &assigned.own_latency,
            &mut bound.slot_specs,
            &mut bound.schedule,
            &feedback,
        )?;

        if bound.slot_specs.len() > self.config.max_slots {
            return Err(CompileError::SlotOverflow {
                needed: bound.slot_specs.len(),
                max: self.config.max_slots,
            });
        }
        if delay_specs.len() > self.config.max_delay_lines {
            return Err(CompileError::DelayLineOverflow {
                needed: delay_specs.len(),
                max: self.config.max_delay_lines,
            });
        }

        // Aliasing audit — every node's read set must be disjoint
        // from its write set (true by construction; verified anyway).
        audit_aliasing(&bound.schedule, feedback.rings.len())?;

        // Boundary ports — processor-less Source outputs are graph
        // inputs; processor-less Sink inputs are graph outputs.
        let boundary = collect_boundaries(spec, &bound.schedule)?;

        Ok(CompiledPlan {
            plan: PreparedPlan {
                generation,
                max_frames: self.config.max_frames,
                slots: bound.slot_specs,
                delays: delay_specs,
                schedule: bound.schedule,
                inputs: boundary.inputs,
                outputs: boundary.outputs,
                total_latency,
                feedback,
            },
            installs: assigned.installs,
            removes,
            alloc_after: scratch_alloc,
        })
    }

    /// Validates an exact processor geometry declaration against the typed
    /// node and compiler callback bound. This is compile/publish contract
    /// work only; nothing here runs on the RT path.
    fn validate_processor_io_geometry(
        node: &NodeSpec,
        geometry: ProcessorIoGeometry,
        compiler_max_frames: usize,
    ) -> Result<(), CompileError> {
        let ProcessorIoGeometry::PlanarF32SingleInputSingleOutput {
            input_channels,
            output_channels,
            max_frames,
        } = geometry
        else {
            return Ok(());
        };
        if compiler_max_frames > max_frames {
            return Err(CompileError::FramesBoundMismatch {
                node: node.id(),
                processor_max: max_frames,
                compiler_max: compiler_max_frames,
            });
        }

        let audio_ports = |direction| {
            node.ports()
                .iter()
                .filter(|port| {
                    port.direction() == direction && matches!(port.format(), PortFormat::Audio(_))
                })
                .collect::<Vec<&PortSpec>>()
        };
        let input_ports = audio_ports(Direction::Input);
        let output_ports = audio_ports(Direction::Output);
        let ([input_port], [output_port]) = (input_ports.as_slice(), output_ports.as_slice())
        else {
            return Err(CompileError::ProcessorGeometryMismatch {
                node: node.id(),
                reason: "exact planar-f32 single-input/single-output processor requires one audio input and one audio output port",
            });
        };
        let (PortFormat::Audio(input_format), PortFormat::Audio(output_format)) =
            (input_port.format(), output_port.format())
        else {
            return Err(CompileError::Inconsistent {
                reason: "audio port filter accepted a non-audio port",
            });
        };
        if input_format.sample_format != SampleFormat::F32
            || output_format.sample_format != SampleFormat::F32
        {
            return Err(CompileError::ProcessorGeometryMismatch {
                node: node.id(),
                reason: "exact planar-f32 processor requires f32 input and output formats",
            });
        }
        if input_format.sample_rate != output_format.sample_rate {
            return Err(CompileError::ProcessorGeometryMismatch {
                node: node.id(),
                reason: "exact planar-f32 processor requires matching input and output sample rates",
            });
        }

        for (port, format, required, is_input) in [
            (input_port, input_format, input_channels, true),
            (output_port, output_format, output_channels, false),
        ] {
            let actual = format.layout.channels() as usize;
            if actual != required {
                return if is_input {
                    Err(CompileError::InputChannelMismatch {
                        node: node.id(),
                        port: port.id(),
                        required,
                        actual,
                    })
                } else {
                    Err(CompileError::OutputChannelMismatch {
                        node: node.id(),
                        port: port.id(),
                        required,
                        actual,
                    })
                };
            }
        }
        Ok(())
    }

    /// Pass A — walks the runtime order, asks the factory for every
    /// node, assigns registry slots, and records each node's own
    /// latency. Mutates only `scratch_alloc` (the scratch allocator —
    /// never committed until publish).
    fn assign_processors(
        spec: &GraphSpec,
        order: &[NodeId],
        factory: &mut dyn NodeFactory,
        registry: &BTreeMap<NodeId, InstalledInfo>,
        scratch_alloc: &mut SlotAllocator,
        compiler_max_frames: usize,
    ) -> Result<ProcessAssignments, CompileError> {
        let mut pslots: BTreeMap<NodeId, Option<usize>> = BTreeMap::new();
        let mut own_latency: BTreeMap<NodeId, u32> = BTreeMap::new();
        let mut installs: Vec<Install> = Vec::new();
        let mut used_nodes: BTreeSet<NodeId> = BTreeSet::new();
        for node_id in order {
            let node = spec.node(*node_id).ok_or(CompileError::Inconsistent {
                reason: "runtime order references a missing node",
            })?;
            let existing = registry.get(node_id);
            let outcome =
                factory
                    .prepare(node, existing)
                    .map_err(|source| CompileError::Factory {
                        node: *node_id,
                        source,
                    })?;
            let (pslot, latency, install) = match (outcome, existing) {
                (PrepareOutcome::Reuse, Some(info)) => {
                    Self::validate_processor_io_geometry(
                        node,
                        info.io_geometry,
                        compiler_max_frames,
                    )?;
                    (Some(info.pslot), info.latency, None)
                }
                (PrepareOutcome::New(processor), _) => {
                    let io_geometry = processor.io_geometry();
                    Self::validate_processor_io_geometry(node, io_geometry, compiler_max_frames)?;
                    let pslot = existing.map_or_else(
                        || {
                            scratch_alloc.take().ok_or(CompileError::ProcessorOverflow {
                                max: scratch_alloc.max,
                            })
                        },
                        |info| Ok(info.pslot),
                    )?;
                    let latency = processor.latency();
                    (
                        Some(pslot),
                        latency,
                        Some(Install {
                            pslot,
                            node: *node_id,
                            processor,
                            latency,
                            io_geometry,
                        }),
                    )
                }
                (PrepareOutcome::Boundary, existing) => {
                    if node.kind() == NodeKind::Processor {
                        return Err(CompileError::MissingProcessor { node: *node_id });
                    }
                    if let Some(info) = existing {
                        // A previously installed node going boundary
                        // vacates its slot.
                        scratch_alloc.release(info.pslot);
                    }
                    (None, 0, None)
                }
                (PrepareOutcome::Reuse, None) => {
                    return Err(CompileError::Inconsistent {
                        reason: "factory reused a node that was never installed",
                    });
                }
            };
            pslots.insert(*node_id, pslot);
            own_latency.insert(*node_id, latency);
            if pslot.is_some() {
                used_nodes.insert(*node_id);
            }
            if let Some(install) = install {
                installs.push(install);
            }
        }
        Ok(ProcessAssignments {
            pslots,
            own_latency,
            installs,
            used_nodes,
        })
    }

    /// Pass B — binds every audio output port to a fresh slot, binds
    /// every audio input to the producer slots feeding it
    /// (producer-before-consumer order is audited), and emits the
    /// `ScheduledNode` list in runtime order.
    fn bind_ports(
        spec: &GraphSpec,
        order: &[NodeId],
        pslots: &BTreeMap<NodeId, Option<usize>>,
        feedback: &FeedbackPlan,
    ) -> Result<PortBindings, CompileError> {
        let mut port_slot: BTreeMap<PortId, usize> = BTreeMap::new();
        let mut slot_specs: Vec<SlotSpec> = Vec::new();
        let mut schedule: Vec<ScheduledNode> = Vec::new();
        // node_id → position in `order` (producer-before-consumer audit).
        let position: BTreeMap<NodeId, usize> =
            order.iter().enumerate().map(|(i, n)| (*n, i)).collect();

        Self::reserve_outputs(spec, order, &mut port_slot, &mut slot_specs)?;
        for node_id in order {
            let node = spec.node(*node_id).ok_or(CompileError::Inconsistent {
                reason: "runtime order references a missing node",
            })?;
            let mut outputs = Vec::new();
            let mut inputs = Vec::new();
            for port in node.ports() {
                if !matches!(port.format(), PortFormat::Audio(_)) {
                    continue;
                }
                match port.direction() {
                    Direction::Output => outputs.push((port.id(), port_slot[&port.id()])),
                    Direction::Input => {
                        let edges: Vec<EdgeBinding> = spec
                            .connections()
                            .iter()
                            .filter(|c| c.to().port == port.id())
                            .map(|conn| {
                                let delay_frames = match conn.delay() {
                                    EdgeDelay::Zero => 0,
                                    EdgeDelay::Explicit(amount) => u32::try_from(amount.quanta())
                                        .map_err(|_| {
                                        admission::invalid("signal delay overflow")
                                    })?,
                                    _ => {
                                        return Err(CompileError::UnsupportedEdgeDelay {
                                            connection: conn.id(),
                                        });
                                    }
                                };
                                let closing = feedback
                                    .rings
                                    .iter()
                                    .position(|r| r.connection == conn.id());
                                let slot = *port_slot.get(&conn.from().port).ok_or(
                                    CompileError::Inconsistent {
                                        reason: "edge producer slot missing",
                                    },
                                )?;
                                // Producer must precede the consumer in
                                // schedule order (topo guarantee, audited).
                                if (position[&conn.from().node] >= position[node_id])
                                    != closing.is_some()
                                {
                                    return Err(CompileError::Inconsistent {
                                        reason: "producer scheduled after consumer",
                                    });
                                }
                                Ok(EdgeBinding {
                                    slot,
                                    map: conn.channel_map().map(|m| m.entries.clone()),
                                    delay_line: closing,
                                    delay_frames,
                                })
                            })
                            .collect::<Result<_, _>>()?;
                        inputs.push(InputBinding {
                            port: port.id(),
                            edges,
                            scratch: None,
                        });
                    }
                    _ => {
                        return Err(CompileError::Inconsistent {
                            reason: "unknown port direction",
                        });
                    }
                }
            }
            schedule.push(ScheduledNode {
                node: *node_id,
                pslot: pslots[node_id],
                inputs,
                outputs,
                own_latency: 0,
                latency_accum: 0,
            });
        }
        Ok(PortBindings {
            port_slot,
            slot_specs,
            schedule,
        })
    }

    fn reserve_outputs(
        spec: &GraphSpec,
        order: &[NodeId],
        port_slot: &mut BTreeMap<PortId, usize>,
        slot_specs: &mut Vec<SlotSpec>,
    ) -> Result<(), CompileError> {
        // Reserve all producer slots first. A closing edge cannot borrow
        // the producer's current block while materializing its input.
        for &id in order {
            let node = spec
                .node(id)
                .ok_or_else(|| admission::invalid("missing producer node"))?;
            for port in node.ports() {
                if let PortFormat::Audio(format) = port.format()
                    && port.direction() == Direction::Output
                {
                    port_slot.insert(port.id(), slot_specs.len());
                    slot_specs.push(SlotSpec {
                        channels: u16_channels(format.layout.channels())?,
                    });
                }
            }
        }
        Ok(())
    }

    fn dag_latency(
        spec: &GraphSpec,
        port_slot: &BTreeMap<PortId, usize>,
        own_latency: &BTreeMap<NodeId, u32>,
        schedule: &[ScheduledNode],
    ) -> BTreeMap<NodeId, u32> {
        let mut accum: BTreeMap<NodeId, u32> = BTreeMap::new();
        for snode in schedule {
            let mut parent_max = 0u32;
            for input in &snode.inputs {
                for edge in &input.edges {
                    let producer = spec
                        .port(slot_port(port_slot, edge.slot))
                        .map(PortSpec::owner);
                    if let Some(prod) = producer {
                        parent_max = parent_max.max(*accum.get(&prod).unwrap_or(&0));
                    }
                }
            }
            accum.insert(
                snode.node,
                own_latency[&snode.node].saturating_add(parent_max),
            );
        }
        accum
    }
    /// Pass C — accumulated per-node latency, per-edge compensation
    /// delay (`D_i = max(L_j) - L_i` per merge point), delay-line
    /// specs, and scratch-slot assignment for fan-in / channel-mapped
    /// / delayed inputs.
    fn apply_pdc(
        &self,
        spec: &GraphSpec,
        port_slot: &BTreeMap<PortId, usize>,
        own_latency: &BTreeMap<NodeId, u32>,
        slot_specs: &mut Vec<SlotSpec>,
        schedule: &mut [ScheduledNode],
        feedback: &FeedbackPlan,
    ) -> Result<(Vec<DelaySpec>, u32), CompileError> {
        let accum = if feedback.reports.is_empty() {
            Self::dag_latency(spec, port_slot, own_latency, schedule)
        } else {
            admission::accumulate(spec, feedback, schedule, own_latency)?
        };
        for snode in schedule.iter_mut() {
            snode.latency_accum = accum[&snode.node];
            snode.own_latency = own_latency[&snode.node];
        }
        let total_latency = *accum.values().max().unwrap_or(&0);
        if total_latency > self.config.max_delay_frames {
            return Err(CompileError::DelayOverflow {
                needed: total_latency,
                max: self.config.max_delay_frames,
            });
        }

        // Per-edge compensation delay + scratch assignment.
        // Closing ring order must match the declaration-order prefix.
        let mut delay_specs = feedback
            .rings
            .iter()
            .map(|r| DelaySpec {
                channels: r.channels,
                delay: u32::try_from(r.delay_frames).expect("validated feedback delay"),
            })
            .collect::<Vec<_>>();
        for snode in schedule {
            let group = feedback
                .reports
                .iter()
                .find(|r| r.members.contains(&snode.node));
            let external_latency = |slot| {
                let prod = spec
                    .port(slot_port(port_slot, slot))
                    .expect("edge slot owned by a port")
                    .owner();
                if group.is_some_and(|g| g.members.contains(&prod)) {
                    None
                } else {
                    Some(accum[&prod])
                }
            };
            for input in &mut snode.inputs {
                if input.edges.is_empty() {
                    continue;
                }
                let target = input
                    .edges
                    .iter()
                    .filter_map(|edge| external_latency(edge.slot))
                    .max()
                    .unwrap_or(0);
                let needs_scratch =
                    input.edges.len() > 1 || input.edges.iter().any(|e| e.map.is_some());
                for edge in &mut input.edges {
                    // Internal audio delays carry signal, not PDC.
                    if let Some(latency) = external_latency(edge.slot) {
                        edge.delay_frames = target - latency;
                    }
                    if edge.delay_frames > 0 && edge.delay_line.is_none() {
                        edge.delay_line = Some(delay_specs.len());
                        delay_specs.push(DelaySpec {
                            channels: 0, // patched below with input layout
                            delay: edge.delay_frames,
                        });
                    }
                }
                if needs_scratch || input.edges.iter().any(|e| e.delay_frames > 0) {
                    let input_port = spec.port(input.port).ok_or(CompileError::Inconsistent {
                        reason: "bound input port missing",
                    })?;
                    let PortFormat::Audio(fmt) = input_port.format() else {
                        return Err(CompileError::Inconsistent {
                            reason: "audio binding on non-audio port",
                        });
                    };
                    let channels = u16_channels(fmt.layout.channels())?;
                    let scratch = slot_specs.len();
                    slot_specs.push(SlotSpec { channels });
                    input.scratch = Some(scratch);
                    for edge in &input.edges {
                        if let Some(dl) = edge.delay_line {
                            delay_specs[dl].channels = channels;
                        }
                    }
                }
            }
        }
        Ok((delay_specs, total_latency))
    }
}

/// Pass A output — factory decisions, slot assignments, and own
/// latencies for every node in runtime order.
struct ProcessAssignments {
    /// node → registry slot (`None` = boundary node).
    pslots: BTreeMap<NodeId, Option<usize>>,
    /// node → own latency in frames.
    own_latency: BTreeMap<NodeId, u32>,
    /// New instances the RT side must install on activation.
    installs: Vec<Install>,
    /// Nodes that keep an occupied registry slot.
    used_nodes: BTreeSet<NodeId>,
}

/// Pass B output — every bound port, the slot arena shape, and the
/// schedule in runtime order.
struct PortBindings {
    /// Audio port → owning slot.
    port_slot: BTreeMap<PortId, usize>,
    /// Slot arena shape (producer + scratch slots).
    slot_specs: Vec<SlotSpec>,
    /// Schedule in runtime order (PDC fields patched by Pass C).
    schedule: Vec<ScheduledNode>,
}

/// Graph boundary ports — caller-fed graph inputs and tap-side
/// graph outputs as `(port, slot)` pairs.
struct BoundaryPorts {
    /// Processor-less `Source` output ports.
    inputs: Vec<(PortId, usize)>,
    /// Processor-less `Sink` input ports.
    outputs: Vec<(PortId, usize)>,
}

/// `u32` channel count → `u16` slot metadata, rejecting overflow.
fn u16_channels(channels: u32) -> Result<u16, CompileError> {
    u16::try_from(channels).map_err(|_| CompileError::Inconsistent {
        reason: "channel count exceeds u16",
    })
}

/// Aliasing audit — every node's read set must be disjoint from its
/// write set (true by construction; verified anyway).
fn audit_aliasing(schedule: &[ScheduledNode], closing_count: usize) -> Result<(), CompileError> {
    for snode in schedule {
        let mut read_slots = BTreeSet::new();
        for input in &snode.inputs {
            if let Some(scratch) = input.scratch {
                read_slots.insert(scratch);
            }
            for edge in &input.edges {
                if edge.delay_line.is_none_or(|i| i >= closing_count) {
                    read_slots.insert(edge.slot);
                }
            }
        }
        if snode.outputs.iter().any(|o| read_slots.contains(&o.1)) {
            return Err(CompileError::BufferAlias { node: snode.node });
        }
    }
    Ok(())
}

/// Boundary ports — processor-less Source outputs are graph inputs;
/// processor-less Sink inputs are graph outputs.
fn collect_boundaries(
    spec: &GraphSpec,
    schedule: &[ScheduledNode],
) -> Result<BoundaryPorts, CompileError> {
    let mut inputs_b: Vec<(PortId, usize)> = Vec::new();
    let mut outputs_b: Vec<(PortId, usize)> = Vec::new();
    for snode in schedule {
        let node = spec.node(snode.node).ok_or(CompileError::Inconsistent {
            reason: "missing scheduled node",
        })?;
        match (node.kind(), snode.pslot.is_some()) {
            (NodeKind::Source, false) => {
                let mut audio_outs = snode.outputs.iter();
                for port in node.ports() {
                    if port.direction() == Direction::Output
                        && matches!(port.format(), PortFormat::Audio(_))
                        && let Some(&(_, slot)) = audio_outs.next()
                    {
                        inputs_b.push((port.id(), slot));
                    }
                }
            }
            (NodeKind::Sink, false) => {
                for input in &snode.inputs {
                    if let Some(slot) = input.effective_slot() {
                        outputs_b.push((input.port, slot));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(BoundaryPorts {
        inputs: inputs_b,
        outputs: outputs_b,
    })
}

/// Reverse lookup: slot index → its producer `PortId`.
fn slot_port(port_slot: &BTreeMap<PortId, usize>, slot: usize) -> PortId {
    port_slot
        .iter()
        .find(|(_, s)| **s == slot)
        .map(|(p, _)| *p)
        .expect("slot owned by a port")
}
