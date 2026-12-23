//! [`PluginNode`] — the RT-side adapter: wraps a `PluginEndpoint`,
//! embeds a `TransportScheduler<EventKind>` and turns each callback
//! into a bounded sequence of legal physical `process` calls.
//!
//! ## Data flow (one callback)
//!
//! 1. drain ≤ [`CTRL_DRAIN_MAX`] control messages — `request` /
//!    `install_plan` (vault-cloned first) / `set_clock` /
//!    `device_restart` / `set_clock_anchor` are applied at callback
//!    head, `due_frames` relative to the node's own cursor.
//! 2. pump the live-input channel into the [`InputStage`] (bounded
//!    `try_pop`s — a full `pending` leaves events in the channel).
//! 3. materialize `NodeIo` input/output port views (stack arrays — no
//!    allocation).
//! 4. `scheduler.run_callback(cursor, frames, sink)` — every
//!    `deliverable` span becomes a `BlockContract` partition of
//!    physical calls; each call merges `release ++ chase ++ plan ++
//!    live` into one process-start-relative `EventList` plus a
//!    `TransportInfo` snapshot whose musical half comes from the active
//!    plan's tempo map/PPQN source (never a fixed fallback); every
//!    undeliverable span becomes
//!    silence plus a [`NodeReport::UndeliverableSpan`]. A changed span
//!    context (epoch / generations / loop occurrence) marks a
//!    discontinuity: the delivered-note ledger releases at the span's
//!    first call and [`chase_span_events`] re-fires notes spanning the
//!    new position.
//! 5. `pop_receipt`/`pop_fault` drain into the bounded report channel
//!    (full → [`NodeStatus::snapshot`]'s `report_overflows`).
//!
//! No allocation, no blocking, no `unsafe` on any of this.

use std::sync::Arc;

use core::array;

use ruviform_audio::typed::{GraphProcessor, InputView, NodeIo, OfflineRenderSupport, OutputView};
use ruviform_audio_core::midi_input::TimedMidiInput;
use ruviform_graph::{Direction, NodeSpec, PortFormat, PortRole};
use ruviform_media_core::{
    BlockContract, ClockEpochId, DeliveryPolicy, EngineFrame, LoopOccurrence, MidiChannel,
    MidiController, MidiEvent, MidiGroup, MidiKind, MidiValue, MusicalTimeSource,
    NOTE_LEDGER_CAPACITY, NoteLedger, PlanGeneration, RejectReason, ScheduleBudget,
    ScheduleCorrelationToken, ScheduledApply, ScheduledEvent, SpanSink, TransportCommand,
    TransportGeneration, TransportPlan, TransportScheduler, TransportSpan, TransportStatus,
};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, BusDescriptor, BusDirection, BusRole, CapabilityGeneration,
    ControlChunkCallScratch, ControlChunkPlan, ControlInterpolation, ControlShape, Event,
    EventKind, EventList, FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1, FrameRingDiagnosticsRecord,
    FrameRingEndpointIdentity, HostInput, HostOutput, MERGE_ORDER_SCRATCH_U16_LEN, ParamEvent,
    ParamId, ParamValue, ResolvedControlSegment, TransportInfo, materialize_control_chunk_call,
};
use ruviform_plugin_core::{
    ChaseStats, PitchChaseSources, build_call_event_list, call_transport_info, calls_for_span,
    chase_span_events, merge_call_events_with_pitch_chase, sort_events_by_frame_offset,
};
use ruviform_plugin_host::{HostError, PluginEndpoint};
use ruviform_rt::RtContext;
use ruviform_rt::{Consumer, Producer};

use crate::attach::OfflineRenderAttestation;
use crate::control::{
    CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS, CHUNK_PLAN_VAULT_CAPACITY, NodeControl,
    NodeReport, ProcessOutcomeReport, SCHEDULED_GROUP_MAX_ITEMS, ScheduledControlGroup,
    ScheduledControlItem, ScheduledControlRejectionKind, TransportDiagnosticsRecord,
};
use crate::input::InputStage;
use crate::status::{Counter, NodeStatus};
use crate::vault::{ChunkPlanVault, PlanVault, PlanVaultInstallRejection};

// Only channels that actually received pedal-down on this node need teardown.
// MIDI's 16 groups × 16 channels bound the bitmap and its worst-case flush.
const PEDAL_CHANNELS: usize = 16 * 16;

#[derive(Default)]
struct DeliveredPedals([u16; 16]);

impl DeliveredPedals {
    fn observe(&mut self, midi: MidiEvent) {
        if let MidiKind::ControlChange { controller, value } = midi.kind
            && controller.get() == 64
        {
            let group = &mut self.0[usize::from(midi.group.get())];
            let channel = 1u16 << midi.channel.get();
            if MidiValue::as_u7(value) >= 64 {
                *group |= channel;
            } else {
                *group &= !channel;
            }
        }
    }

    fn release(&mut self, events: &mut [Event]) -> usize {
        let mut n = 0;
        for g in 0u8..16 {
            let mask = &mut self.0[usize::from(g)];
            while *mask != 0 {
                let channel = u8::try_from(mask.trailing_zeros()).expect("nonzero u16 pedal mask");
                let Some(slot) = events.get_mut(n) else {
                    return n;
                };
                *slot = Event::new(
                    0,
                    EventKind::Midi(MidiEvent {
                        group: MidiGroup::new(g).unwrap(),
                        channel: MidiChannel::new(channel).unwrap(),
                        kind: MidiKind::ControlChange {
                            controller: MidiController::new(64).unwrap(),
                            value: 0,
                        },
                    }),
                );
                *mask &= !(1u16 << channel);
                n += 1;
            }
        }
        n
    }
}

/// Maximum buses of one direction the node can present — matches the
/// wire bound (`WIRE_MAX_CHANNELS`/`WIRE_MAX_FRAMES` family).
pub const MAX_BUSES: usize = 16;
/// Maximum channels per bus in the windowed views.
pub const MAX_CHANNELS: usize = 16;
/// Control messages applied per callback — bounded drain.
pub const CTRL_DRAIN_MAX: usize = 32;
/// Plan installs kept alive in the vault.
pub const PLAN_VAULT_CAPACITY: usize = 64;
/// Default control/report channel capacities.
pub const CONTROL_CHANNEL_CAPACITY: usize = 64;
/// Report channel capacity.
pub const REPORT_CHANNEL_CAPACITY: usize = 256;

/// An erased per-bus input view over a `[buf_off, buf_off+frames)`
/// window of one port — stack-built, implements [`BufferView`].
#[derive(Default)]
pub struct WindowedIn<'a> {
    channels: [Option<&'a [f32]>; MAX_CHANNELS],
    count: usize,
    frames: usize,
}

impl BufferView for WindowedIn<'_> {
    fn channels(&self) -> usize {
        self.count
    }
    fn frames(&self) -> usize {
        self.frames
    }
    fn channel(&self, index: usize) -> Option<&[f32]> {
        self.channels.get(index).copied().flatten()
    }
}

/// An erased per-bus output view — the mutable counterpart of
/// [`WindowedIn`]. Holds the port view lazily: `channel_mut` reborrows
/// and re-windows on each call (the trait's sequential-borrow
/// semantics — a caller may only hold one channel's `&mut` at a
/// time). An unconnected port reports `None` for every channel —
/// the plugin sees the declared channel count but no writable plane,
/// the same answer an absent graph connection gives.
#[derive(Default)]
pub struct WindowedOut<'v, 'io: 'v> {
    view: Option<&'v mut OutputView<'io>>,
    off: usize,
    len: usize,
    count: usize,
}

impl BufferView for WindowedOut<'_, '_> {
    fn channels(&self) -> usize {
        self.count
    }
    fn frames(&self) -> usize {
        self.len
    }
    fn channel(&self, _index: usize) -> Option<&[f32]> {
        // `OutputView` exposes no shared read — output planes are
        // write-only to the plugin, so `None` is the honest answer.
        None
    }
}

impl BufferViewMut for WindowedOut<'_, '_> {
    fn channel_mut(&mut self, index: usize) -> Option<&mut [f32]> {
        let plane = self.view.as_mut()?.channel_mut(index)?;
        if self.off + self.len <= plane.len() {
            Some(&mut plane[self.off..self.off + self.len])
        } else {
            None
        }
    }
}

/// Per-direction bus metadata the sink consults each call.
#[derive(Copy, Clone, Debug)]
pub(crate) struct BusMeta {
    /// The declared descriptor (direction/layout/role/enabled).
    pub(crate) descriptor: BusDescriptor,
}

/// Splits a declared bus table into per-direction metadata (declared
/// order preserved — `NodeIo::input(i)`/`output(i)` is the i-th
/// same-direction port).
#[must_use]
pub(crate) fn split_buses(declared: &[BusDescriptor]) -> (Vec<BusMeta>, Vec<BusMeta>) {
    let mut ins = Vec::new();
    let mut outs = Vec::new();
    for d in declared {
        let meta = BusMeta { descriptor: *d };
        match d.direction {
            BusDirection::Input => ins.push(meta),
            _ => outs.push(meta),
        }
    }
    (ins, outs)
}

/// Reconstructs the declared bus table (flattened: inputs then
/// outputs, declaration order inside each direction) from a compiled
/// [`NodeSpec`]'s ports — the factory's configuration-change probe.
/// Non-audio ports are skipped (the bridge only declares audio ports).
///
/// **RT contract:** non-RT only — allocates.
#[must_use]
pub fn buses_from_specs(spec: &NodeSpec) -> Vec<BusDescriptor> {
    let mut out = Vec::with_capacity(spec.ports().len());
    for want_input in [true, false] {
        for port in spec.ports() {
            let is_input = matches!(port.direction(), Direction::Input);
            if is_input != want_input {
                continue;
            }
            let Some(layout) = (match port.format() {
                PortFormat::Audio(f) => Some(f.layout),
                _ => None,
            }) else {
                continue;
            };
            out.push(BusDescriptor {
                direction: if is_input {
                    BusDirection::Input
                } else {
                    BusDirection::Output
                },
                layout,
                name: "",
                role: match port.role() {
                    PortRole::Main => BusRole::Main,
                    PortRole::Sidechain => BusRole::Sidechain,
                    PortRole::Send => BusRole::Send,
                    PortRole::Return => BusRole::Return,
                    _ => BusRole::Aux,
                },
                enabled: matches!(port.activation(), ruviform_graph::Activation::Enabled),
            });
        }
    }
    out
}

/// The span-context identity whose change marks a transport
/// discontinuity — clock epoch, live transport/plan generations and
/// loop occurrence. Position is deliberately excluded: continuous
/// playback advances it every span without discontinuing note state.
type SpanCtxKey = (
    ClockEpochId,
    TransportGeneration,
    Option<PlanGeneration>,
    LoopOccurrence,
);

/// install前 validationで確認した capability generationの RT-readable stamp。
/// raw整数は観測値の比較専用であり、bridgeが generationを mintするものではない。
#[derive(Copy, Clone, Debug)]
struct PlanParamStamp {
    plan_generation: PlanGeneration,
    capability_generation: u64,
}

/// The sink `run_callback` feeds — holds disjoint borrows of the
/// node's fields so `PluginNode::process` satisfies the borrow checker
/// while staying allocation-free.
struct CallSink<'a, 'io> {
    callback_start: EngineFrame,
    contract: &'a BlockContract,
    endpoint: &'a mut PluginEndpoint,
    report: &'a mut Producer<NodeReport>,
    outcome_report: &'a mut Producer<ProcessOutcomeReport>,
    transport_diagnostics: &'a mut Producer<TransportDiagnosticsRecord>,
    frame_ring_diagnostics: &'a mut Producer<FrameRingDiagnosticsRecord>,
    frame_ring_identity: FrameRingEndpointIdentity,
    status: &'a NodeStatus,
    /// Merge output — the merged list becomes the call's `EventList`.
    scratch: &'a mut [Event],
    /// Per-call plan-window scratch (`build_call_event_list` output).
    plan_scratch: &'a mut [Event],
    /// Per-call live-input scratch (`collect_block` output).
    live_scratch: &'a mut [Event],
    /// Stable-sort scratch for the live list.
    sort_scratch: &'a mut [Event],
    /// `NoteLedger::release_all` emission scratch (`MidiEvent`s).
    release_midi: &'a mut [MidiEvent],
    /// Released note-offs wrapped as offset-0 `Event`s.
    release_events: &'a mut [Event],
    /// Chase emission scratch (`chase_span_events` output).
    chase_scratch: &'a mut [Event],
    /// Merge-output provenance scratch — each emitted event's source
    /// index (the note-off-priority collision pass's input).
    src_scratch: &'a mut [u8],
    /// Explicit fixed-size ordering solver scratch for the merge.
    order_scratch: &'a mut [u16],
    /// `NoteLedger::drain_evicted` emission scratch (`MidiEvent`s) —
    /// synthetic offs owed by capacity-evicted keys.
    evict_midi: &'a mut [MidiEvent],
    /// Evicted-key offs wrapped as offset-0 `Event`s.
    evict_events: &'a mut [Event],
    /// The node's live-input stage, when attached with input.
    input: Option<&'a mut InputStage>,
    /// Delivered-note tracker — fed from the merged list each call,
    /// released on transport discontinuity.
    ledger: &'a mut NoteLedger,
    pedals: &'a mut DeliveredPedals,
    /// Last *deliverable* span's context identity plus the position
    /// its successor was expected to start at — the discontinuity
    /// detector's memory, persisted across callbacks. Identity alone
    /// misses same-generation position jumps (`SetClock` rebases the
    /// frame cursor without touching a generation), so continuity
    /// also requires the derived position to match the expected
    /// advance. Undeliverable spans leave it alone so the change
    /// still registers at the next deliverable span.
    last_ctx: &'a mut Option<(SpanCtxKey, i64)>,
    in_views: &'a mut [Option<InputView<'io>>],
    out_views: &'a mut [Option<OutputView<'io>>],
    silent: &'a [Vec<f32>],
    bus_in: &'a [BusMeta],
    bus_out: &'a [BusMeta],
    /// The callback's frame count — a call window past it exceeds the
    /// `NodeIo` buffers, so it is silenced and reported instead of
    /// reaching the plugin.
    buffer_frames: usize,
    /// stamped install済み planの capability generation table。
    param_stamps: &'a [PlanParamStamp],
    /// stale param eventを落とした後の plan source用 scratch。
    gate_scratch: &'a mut [Event],
    /// The active [`ControlChunkPlan`], when one is installed —
    /// snapshot-cloned at callback head (the chunk vault holds a
    /// reference, so this clone's drop never runs the plan destructor
    /// on the RT path).
    chunk_plan: Option<&'a ControlChunkPlan>,
    /// `materialize_control_chunk_call` resolved-segment scratch —
    /// [`CHUNK_PLAN_MAX_SEGMENTS`] slots, sized at attach.
    chunk_resolved: &'a mut [ResolvedControlSegment],
    /// Held-value priming event scratch —
    /// [`CHUNK_PLAN_MAX_SEGMENTS`] slots.
    chunk_priming: &'a mut [Event],
    /// In-window chunk event scratch —
    /// [`CHUNK_MAX_EVENTS_PER_CALL`] slots.
    chunk_events: &'a mut [Event],
}

impl<'io> CallSink<'_, 'io> {
    fn emit(&mut self, report: NodeReport) {
        if self.report.try_push(report).is_err() {
            self.status.bump(Counter::ReportOverflow);
        }
    }

    fn emit_process_outcome(&mut self, report: ProcessOutcomeReport) {
        if self.outcome_report.try_push(report).is_err() {
            self.status.bump(Counter::OutcomeOverflow);
        }
    }

    /// Emits one opt-in transport conversion observation. Disabled mode is
    /// one relaxed atomic load; enabled mode performs only a fixed-size
    /// `Copy` record construction and one bounded non-blocking push.
    ///
    /// **RT contract:** RT-suitable — no allocation, no blocking.
    #[allow(clippy::too_many_arguments)]
    fn emit_transport_diagnostics(
        &mut self,
        span: &TransportSpan,
        rel: u32,
        len_u32: u32,
        call_start: EngineFrame,
        transport: TransportInfo,
    ) {
        if !self.status.transport_diagnostics_enabled() {
            return;
        }
        let record = TransportDiagnosticsRecord {
            start: call_start.frame(),
            frames: len_u32,
            span_relative_start: rel,
            media_position: transport.position(),
            exact_position: transport.exact_musical_position(),
            musical: transport.musical(),
            transport_generation: span.ctx.transport_generation.get(),
            plan_generation: span.ctx.plan_generation.get(),
            tempo_revision: span.ctx.tempo_revision.get(),
        };
        if self.transport_diagnostics.try_push(record).is_err() {
            self.status.bump(Counter::TransportDiagnosticsOverflow);
        }
    }

    /// Emits one opt-in host frame-ring observation. Disabled mode is
    /// a fixed `Copy` read that yields `None`; enabled mode performs one
    /// fixed-size record construction and one bounded non-blocking push.
    ///
    /// **RT contract:** RT-suitable — no allocation, no blocking.
    fn emit_frame_ring_diagnostics(&mut self, call_start: EngineFrame, len_u32: u32) {
        let Some(observation) = self.endpoint.frame_ring_observation() else {
            return;
        };
        let record = frame_ring_diagnostics_record(
            self.frame_ring_identity,
            call_start.epoch().get(),
            call_start.frame(),
            len_u32,
            self.status.frame_ring_diagnostics_overflows(),
            observation,
        );
        if self.frame_ring_diagnostics.try_push(record).is_err() {
            self.status.bump(Counter::FrameRingDiagnosticsOverflow);
        }
    }

    /// Zeroes `[off, off+len)` on every output port view and the silent
    /// fallback — the defined "plugin did not run" output.
    fn silence_outputs(&mut self, off: usize, len: usize) {
        for view in self.out_views.iter_mut() {
            let Some(view) = view else { continue };
            for c in 0..view.channels() {
                if let Some(plane) = view.channel_mut(c) {
                    let end = (off + len).min(plane.len());
                    if off < end {
                        plane[off..end].fill(0.0);
                    }
                }
            }
        }
    }

    /// Builds the erased per-bus input views for `[buf_off, buf_off+len)`.
    /// Unconnected ports and disabled buses get the silent slab /
    /// zero-channel empty views respectively.
    fn build_inputs<'v>(
        bus_in: &[BusMeta],
        views: &'v mut [Option<InputView<'io>>],
        silent: &'v [Vec<f32>],
        buf_off: usize,
        len: usize,
    ) -> [WindowedIn<'v>; MAX_BUSES] {
        // `iter_mut` yields each `Option` exactly once — disjoint `&mut`
        // borrows the borrow checker can prove (indexing could not).
        let mut it = views.iter_mut();
        array::from_fn(|i| {
            let Some(bus) = bus_in.get(i) else {
                let _ = it.next();
                return WindowedIn::default();
            };
            if !bus.descriptor.enabled {
                let _ = it.next();
                return WindowedIn::default();
            }
            // `Option<&'v InputView>` is `Copy` — each channel call
            // reborrows the same shared view.
            let view = it.next().and_then(Option::as_mut).map(|v| &*v);
            let channels =
                bus.descriptor
                    .channels()
                    .min(u32::try_from(MAX_CHANNELS).unwrap_or(u32::MAX)) as usize;
            let mut win = WindowedIn {
                count: channels,
                frames: len,
                ..WindowedIn::default()
            };
            for (c, channel) in win.channels.iter_mut().enumerate().take(channels) {
                let plane: &[f32] = match view.and_then(|v| v.channel(c)) {
                    Some(plane) if buf_off + len <= plane.len() => &plane[buf_off..buf_off + len],
                    _ => silent.get(c).map_or(&[][..], |s| &s[..len.min(s.len())]),
                };
                *channel = Some(plane);
            }
            win
        })
    }

    /// Builds the erased per-bus output views for `[buf_off, buf_off+len)`.
    fn build_outputs<'v>(
        bus_out: &[BusMeta],
        views: &'v mut [Option<OutputView<'io>>],
        buf_off: usize,
        len: usize,
    ) -> [WindowedOut<'v, 'io>; MAX_BUSES] {
        let mut it = views.iter_mut();
        array::from_fn(|i| {
            let Some(bus) = bus_out.get(i) else {
                let _ = it.next();
                return WindowedOut::default();
            };
            if !bus.descriptor.enabled {
                let _ = it.next();
                return WindowedOut::default();
            }
            let view = match it.next() {
                Some(Some(view)) => Some(view),
                _ => None,
            };
            WindowedOut {
                view,
                off: buf_off,
                len,
                count: bus
                    .descriptor
                    .channels()
                    .min(u32::try_from(MAX_CHANNELS).unwrap_or(u32::MAX))
                    as usize,
            }
        })
    }
}

impl SpanSink<EventKind> for CallSink<'_, '_> {
    fn span(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<EventKind>],
        musical: MusicalTimeSource<'_>,
    ) {
        self.span_with_plan(span, events, musical, None);
    }

    fn span_with_plan(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<EventKind>],
        musical: MusicalTimeSource<'_>,
        active_plan: Option<&TransportPlan<EventKind>>,
    ) {
        let span_start = match span.start.checked_offset(self.callback_start) {
            Some(off) => usize::try_from(off).unwrap_or(usize::MAX),
            // A span outside the callback window is a scheduler bug —
            // do not touch buffers; the scheduler already recorded a
            // fault.
            None => return,
        };
        let span_frames = usize::try_from(span.frames()).unwrap_or(usize::MAX);
        if !span.deliverable {
            self.silence_outputs(span_start, span_frames);
            self.status.bump(Counter::UndeliverableSpan);
            self.emit(NodeReport::UndeliverableSpan {
                start: span.start.frame(),
                end: span.end.frame(),
            });
            return;
        }
        let Some(partition) = calls_for_span(span, self.contract) else {
            // Defensive — `deliverable` was computed against the same
            // contract; treat as undeliverable rather than panic.
            self.silence_outputs(span_start, span_frames);
            self.status.bump(Counter::UndeliverableSpan);
            self.emit(NodeReport::UndeliverableSpan {
                start: span.start.frame(),
                end: span.end.frame(),
            });
            return;
        };
        // Transport discontinuity: a changed context identity means
        // note state delivered so far no longer describes the new
        // position — release every tracked note at the span's first
        // call, then chase the plan prefix for notes spanning the new
        // position so a seek/loop entry mid-note re-fires it.
        let (release_n, chase_n) =
            self.prepare_discontinuity(&span.ctx, span.frames(), active_plan);
        for chunk in 0..partition.chunks() {
            let (rel, len_u32) = partition.chunk(chunk);
            let buf_off = span_start + usize::try_from(rel).unwrap_or(usize::MAX);
            let len = usize::try_from(len_u32).unwrap_or(usize::MAX);
            if buf_off + len > self.buffer_frames {
                // A physical call window past the attached bound must
                // never reach the plugin — silence + auditable fault.
                self.silence_outputs(buf_off, len);
                self.status.bump(Counter::UndeliverableSpan);
                self.emit(NodeReport::UndeliverableSpan {
                    start: span.start.advance(u64::from(rel)).frame(),
                    end: span
                        .start
                        .advance(u64::from(rel) + u64::from(len_u32))
                        .frame(),
                });
                continue;
            }
            let (rel_n, ch_n) = if chunk == 0 {
                (release_n, chase_n)
            } else {
                (0, 0)
            };
            self.run_call(
                span, events, musical, rel, len_u32, buf_off, len, rel_n, ch_n,
            );
        }
    }
}

/// Constructs the fixed Copy diagnostics record emitted by the RT node.
/// Keeping this projection in one place makes the bounded handoff a pure
/// transport of the host observation rather than a second classifier.
fn frame_ring_diagnostics_record(
    identity: FrameRingEndpointIdentity,
    physical_epoch: u64,
    physical_start: u64,
    physical_frames: u32,
    diagnostics_dropped_total: u64,
    observation: ruviform_plugin_core::FrameRingCallObservation,
) -> FrameRingDiagnosticsRecord {
    let mut record = FrameRingDiagnosticsRecord::default();
    record.version = FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1;
    record.identity = identity;
    record.physical_epoch = physical_epoch;
    record.physical_start = physical_start;
    record.physical_frames = physical_frames;
    record.diagnostics_dropped_total = diagnostics_dropped_total;
    record.observation = observation;
    record
}

impl CallSink<'_, '_> {
    /// The transport-discontinuity pre-pass for a deliverable span:
    /// detects a changed [`SpanCtxKey`] or a position jump the key
    /// cannot see (`SetClock` rebase), releases every ledger-tracked
    /// note into `release_events` and chases the plan prefix into
    /// `chase_scratch`. Returns the emitted counts — the caller merges
    /// them as offset-0 sources at the span's first call.
    ///
    /// **RT contract:** RT-suitable — bounded writes, no allocation.
    fn prepare_discontinuity(
        &mut self,
        ctx: &ruviform_media_core::SpanContext,
        span_frames: u32,
        active_plan: Option<&TransportPlan<EventKind>>,
    ) -> (usize, usize) {
        // None -> Some(0) is a real install even though the numeric
        // context generation stays zero on both sides of the boundary.
        let active_plan = active_plan.filter(|plan| plan.generation == ctx.plan_generation);
        let ctx_key: SpanCtxKey = (
            ctx.clock_epoch,
            ctx.transport_generation,
            active_plan.map(|plan| plan.generation),
            ctx.occurrence,
        );
        // The next continuous span must start where this span's
        // position ends — `position_at_offset` freezes for non-Playing
        // spans, so a paused run chains `position_ticks` unchanged.
        let expected = ctx.position_at_offset(span_frames).value();
        let continuous = matches!(
            *self.last_ctx,
            Some((key, pos)) if key == ctx_key && pos == ctx.position_ticks
        );
        *self.last_ctx = Some((ctx_key, expected));
        if continuous {
            return (0, 0);
        }
        let emitted = self.ledger.release_all(&mut *self.release_midi);
        // release_all reports the logical count, including releases that did not fit.
        // The destination has extra pedal slots; they do not enlarge the MIDI scratch.
        let release_n = emitted
            .min(self.release_midi.len())
            .min(self.release_events.len());
        for (dst, midi) in self
            .release_events
            .iter_mut()
            .zip(&self.release_midi[..release_n])
        {
            *dst = Event::new(0, EventKind::Midi(*midi));
        }
        self.status
            .bump_by(Counter::NotesReleased, release_n as u64);
        // Emissions the release scratch could not hold are lost — the
        // ledger was still cleared (the fail-safe must not retain
        // phantom notes); count with chase loss.
        let mut overflow = emitted - release_n;
        // Actual key-ups alone leave a damper-held instrument sounding. Do
        // not reset every controller on every channel; release only the
        // specific CC64 states this endpoint received before the discontinuity.
        let release_n = release_n + self.pedals.release(&mut self.release_events[release_n..]);
        let mut chase_n = 0usize;
        // A vault entry is only a keep-alive, not proof of activation:
        // it may be queued for a future span or rejected by staging.
        if let Some(plan) = active_plan {
            let (chased, stats) = chase_span_events(plan, ctx, &mut *self.chase_scratch);
            chase_n = chased.len();
            overflow += stats.truncated
                + stats.untracked
                + stats.controller_untracked
                + usize::from(stats.incomplete);
            if stats.duplicate_pitch_collapsed > 0 {
                self.emit(NodeReport::ChaseDuplicatePitchCollapsed {
                    collapsed: u64::try_from(stats.duplicate_pitch_collapsed).unwrap_or(u64::MAX),
                });
            }
            self.status
                .bump_by(Counter::NotesChased, stats.chased as u64);
        }
        if overflow > 0 {
            self.status.bump(Counter::ChaseOverflow);
            self.emit(NodeReport::ChaseOverflow {
                dropped: u64::try_from(overflow).unwrap_or(u64::MAX),
            });
        }
        (release_n, chase_n)
    }

    /// Drains the ledger's pending evicted-key synthetic offs into
    /// `evict_events` as offset-0 events — owed releases delivered
    /// ahead of every other source so a same-call re-attack lands
    /// after the release. Returns the emitted count.
    ///
    /// **RT contract:** RT-suitable — bounded writes, no allocation.
    fn drain_evicted(
        ledger: &mut NoteLedger,
        evict_midi: &mut [MidiEvent],
        evict_events: &mut [Event],
    ) -> usize {
        let written = ledger.drain_evicted(evict_midi);
        let n = written.min(evict_events.len());
        for (dst, midi) in evict_events.iter_mut().zip(&evict_midi[..n]) {
            *dst = Event::new(0, EventKind::Midi(*midi));
        }
        n
    }

    /// stale stampの planから `ParamValue` eventだけを取り除く。MIDIなどの
    /// 非parameter eventは capability invalidationの対象外なので残す。
    /// legacy/unstamped planは従来 semanticどおり無検査で通す。
    ///
    /// **RT contract:** RT-suitable — bounded copy、atomic integer比較のみ、no allocation。
    fn gate_plan_events<'a>(
        plan_events: &[Event],
        plan_generation: PlanGeneration,
        param_stamps: &[PlanParamStamp],
        param_invalidated_through: u64,
        gate_scratch: &'a mut [Event],
    ) -> (&'a [Event], usize) {
        let stale = param_stamps.iter().any(|stamp| {
            stamp.plan_generation == plan_generation
                && param_invalidated_through != 0
                && stamp.capability_generation <= param_invalidated_through
        });
        let mut n = 0usize;
        let mut dropped = 0usize;
        for event in plan_events {
            let drop = stale && matches!(event.kind(), EventKind::ParamValue(_));
            if drop {
                dropped += 1;
            } else if n < gate_scratch.len() {
                gate_scratch[n] = *event;
                n += 1;
            }
        }
        // `gate_scratch` は plan window scratchと同じ bounded capacityなので、
        // ここでの超過は既存 scratch overflow側で観測される。filterは削減方向だけに働く。
        (&gate_scratch[..n], dropped)
    }

    /// Merges the ordered call sources into the call scratch.
    /// Over-budget scratch is defined truncation inside the merge —
    /// the retained prefix is delivered and the shortfall is counted
    /// on [`Counter::EventMergeTruncated`]. Solver overflow is not
    /// event loss: oversized constrained same-offset runs remain in
    /// stable order and are counted on
    /// [`Counter::EventMergeOrderingOverflow`]. Merge API rejections
    /// are unreachable with the node's fixed source count/scratch but
    /// still fail closed to empty delivery plus `overflow`.
    ///
    /// **RT contract:** RT-suitable — bounded, no allocation.
    fn merge_window<'a>(
        sources: &[&[Event]],
        scratch: &'a mut [Event],
        src_scratch: &mut [u8],
        order_scratch: &mut [u16],
        status: &NodeStatus,
        overflow: &mut bool,
    ) -> &'a mut [Event] {
        // Source bits 0..=2 are bridge-synthesized eviction, release, and
        // chase streams. Plan/chunk/live sources are authored input whose
        // same-source causal order the merge must not cross.
        const GENERATED_SOURCES: u32 = (1 << 0) | (1 << 1) | (1 << 2);
        const PITCH_CHASE_SOURCES: PitchChaseSources = PitchChaseSources { chase: 2, plan: 3 };
        if let Ok(outcome) = merge_call_events_with_pitch_chase(
            sources,
            GENERATED_SOURCES,
            PITCH_CHASE_SOURCES,
            scratch,
            src_scratch,
            order_scratch,
        ) {
            if outcome.truncated > 0 {
                // Partial delivery still ran — the incident is
                // reported like any event-window loss; the amount
                // rides the dedicated counter.
                *overflow = true;
                status.bump_by(Counter::EventMergeTruncated, outcome.truncated as u64);
            }
            if outcome.ordering_overflow > 0 {
                status.bump_by(
                    Counter::EventMergeOrderingOverflow,
                    outcome.ordering_overflow as u64,
                );
            }
            status.bump_by(
                Counter::EventMergeFailSafeSacrificed,
                outcome.fail_safe_sacrificed as u64,
            );
            outcome.events
        } else {
            *overflow = true;
            <&mut [Event]>::default()
        }
    }

    /// delivery failure/drop outcomesを defined reportとcounterへ写す。
    ///
    /// **RT contract:** RT-suitable — bounded counter updateとbest-effort report pushのみ。
    #[allow(clippy::too_many_arguments)]
    fn emit_delivery_reports(
        &mut self,
        span: &TransportSpan,
        stale_params: usize,
        overflow: bool,
        ledger_overflow: bool,
        chunk_rejected: bool,
    ) {
        if stale_params > 0 {
            self.status
                .bump_by(Counter::StaleParamEvent, stale_params as u64);
            self.emit(NodeReport::StaleParamEvents {
                start: span.start.frame(),
                end: span.end.frame(),
                dropped: u64::try_from(stale_params).unwrap_or(u64::MAX),
            });
        }
        if overflow {
            self.status.bump(Counter::EventScratchOverflow);
            self.emit(NodeReport::EventScratchOverflow);
        }
        if ledger_overflow {
            self.status.bump(Counter::LedgerOverflow);
            self.emit(NodeReport::LedgerOverflow);
        }
        if chunk_rejected {
            self.emit(NodeReport::ChunkCallRejected);
        }
    }

    fn report_endpoint_result(
        &mut self,
        result: Result<ruviform_plugin_host::EndpointProcessOutcome, HostError>,
        call_start: EngineFrame,
        frames: u32,
        buf_off: usize,
        len: usize,
    ) {
        match result {
            Ok(outcome) => self.emit_process_outcome(ProcessOutcomeReport {
                start: call_start.frame(),
                frames,
                result: outcome.result,
                provenance: outcome.provenance,
            }),
            Err(err) => {
                self.silence_outputs(buf_off, len);
                self.status.bump(Counter::EndpointError);
                self.emit(NodeReport::EndpointError {
                    kind: match err {
                        HostError::Lifecycle(_) => 0,
                        HostError::Prepare(_) => 1,
                        HostError::EndpointUnavailable => 2,
                        _ => 3,
                    },
                });
            }
        }
    }

    /// One physical `process` call: merges
    /// `evict ++ release ++ chase ++ plan ++ priming ++ chunks ++ live`
    /// into the call's `EventList` (each source already
    /// offset-sorted; release/chase ride only the span's first call),
    /// feeds the delivered-note ledger with exactly what the plugin
    /// receives, supplies the span's plan-owned musical source to the
    /// transport snapshot, then runs the endpoint. Every defined
    /// failure stays bounded, counted and reported.
    ///
    /// **RT contract:** RT-suitable — bounded work, no allocation.
    #[allow(clippy::too_many_arguments)]
    fn run_call(
        &mut self,
        span: &TransportSpan,
        events: &[ScheduledEvent<EventKind>],
        musical: MusicalTimeSource<'_>,
        rel: u32,
        len_u32: u32,
        buf_off: usize,
        len: usize,
        release_n: usize,
        chase_n: usize,
    ) {
        let wins = Self::build_inputs(self.bus_in, &mut *self.in_views, self.silent, buf_off, len);
        let mut wouts = Self::build_outputs(self.bus_out, &mut *self.out_views, buf_off, len);
        let (hins, mut houts) = pack_host_io(&wins, &mut wouts);
        let call_start = span.start.advance(u64::from(rel));
        let evict_n =
            Self::drain_evicted(self.ledger, &mut *self.evict_midi, &mut *self.evict_events);
        // Owed-teardown sources first (ledger evictions, then the old
        // context's release) — each already sorted by `frame_offset`;
        // release/chase ride only the span's first call. Same-key
        // same-offset collisions are normalized by the merge's
        // cross-source note-off priority.
        let (plan_list, mut overflow) = match build_call_event_list(
            span,
            events,
            call_start,
            len_u32,
            &mut *self.plan_scratch,
            |k| *k,
        ) {
            Some(list) => (list, false),
            // Defined fail-safe: the call runs with an empty list
            // and the drop is reported, never silently lost.
            None => (EventList::empty(len_u32), true),
        };
        let live: &[Event] = match self.input.as_deref_mut() {
            Some(stage) => {
                let (collected, _stats) =
                    stage.collect_block(call_start, len_u32, call_start, &mut *self.live_scratch);
                sort_events_by_frame_offset(collected, &mut *self.sort_scratch);
                collected
            }
            None => &[],
        };
        let (gated_plan, stale_params) = Self::gate_plan_events(
            plan_list.as_slice(),
            span.ctx.plan_generation,
            self.param_stamps,
            self.status.param_capability_invalidated_through(),
            &mut *self.gate_scratch,
        );
        // Event Chunks sources — `[priming, chunks]` in the contract's
        // required order, empty when gated out or rejected.
        let (chunk_pair, chunk_rejected) = chunk_call_sources(
            self.chunk_plan,
            self.status,
            span,
            rel,
            len_u32,
            ControlChunkCallScratch {
                resolved: &mut *self.chunk_resolved,
                priming: &mut *self.chunk_priming,
                chunks: &mut *self.chunk_events,
            },
        );
        // Merge sources, each already sorted by `frame_offset`:
        // `[evict, release, chase, plan, priming, chunks, live]` —
        // owed teardown first (ledger evictions, then the old
        // context's release), then the chase re-fires controller state
        // before note state inside its single source, the scheduled
        // window, the chunk stream's held-value priming and chunks
        // (priming before chunks per the wire contract), and live
        // input last. The defined choice vs unrelated sources: the
        // chunk stream outranks same-offset authored plan values
        // while live input keeps its existing last-source precedence;
        // same-key same-offset collisions are normalized by the merge's
        // note-off priority. A generated attack also waits for a plan
        // bend on its channel at that offset, with no duplicate bend.
        let sources = [
            &self.evict_events[..evict_n],
            &self.release_events[..release_n],
            &self.chase_scratch[..chase_n],
            gated_plan,
            chunk_pair[0],
            chunk_pair[1],
            live,
        ];
        let merged = Self::merge_window(
            &sources,
            &mut *self.scratch,
            &mut *self.src_scratch,
            &mut *self.order_scratch,
            self.status,
            &mut overflow,
        );
        let events = if let Ok(list) = EventList::new(merged, len_u32) {
            list
        } else {
            // The merge's sources were all validated sorted — treat a
            // rejection here as the same defined fail-safe.
            overflow = true;
            EventList::empty(len_u32)
        };
        // Feed the delivered-note ledger exactly what the plugin is
        // about to receive — a fall-back empty list feeds nothing, so
        // the ledger never claims undelivered notes.
        let mut ledger_overflow = false;
        for ev in events.iter() {
            if let EventKind::Midi(midi) = ev.kind() {
                self.ledger.feed(&midi);
                self.pedals.observe(midi);
                if self.ledger.take_overflow() {
                    ledger_overflow = true;
                }
            }
        }
        let transport = call_transport_info(&span.ctx, rel, musical.tempo_map, musical.ppqn);
        self.status.bump(Counter::PhysicalCall);
        let result = self.endpoint.process_with_provenance(
            &hins[..self.bus_in.len()],
            &mut houts[..self.bus_out.len()],
            events,
            Some(transport),
        );
        self.emit_frame_ring_diagnostics(call_start, len_u32);
        self.emit_transport_diagnostics(span, rel, len_u32, call_start, transport);
        // The `self.in_views`/`out_views` window borrows end with
        // `hins`/`houts` above — self is free again for reports.
        self.emit_delivery_reports(
            span,
            stale_params,
            overflow,
            ledger_overflow,
            chunk_rejected,
        );
        self.report_endpoint_result(result, call_start, len_u32, buf_off, len);
    }
}

/// Packs the per-bus windowed views into the fixed-size host IO
/// arrays the endpoint consumes — `iter()`/`iter_mut()` hand out
/// disjoint element borrows; both iterators yield exactly
/// `MAX_BUSES` items.
fn pack_host_io<'a>(
    wins: &'a [WindowedIn<'_>; MAX_BUSES],
    wouts: &'a mut [WindowedOut<'_, '_>; MAX_BUSES],
) -> ([HostInput<'a>; MAX_BUSES], [HostOutput<'a>; MAX_BUSES]) {
    let mut in_it = wins.iter();
    let hins: [HostInput<'a>; MAX_BUSES] = array::from_fn(|_| {
        let Some(w) = in_it.next() else {
            unreachable!("iter len equals array len")
        };
        HostInput(w as &dyn BufferView)
    });
    let mut out_it = wouts.iter_mut();
    let houts: [HostOutput<'a>; MAX_BUSES] = array::from_fn(|_| {
        let Some(w) = out_it.next() else {
            unreachable!("iter len equals array len")
        };
        HostOutput(w as &mut dyn BufferViewMut)
    });
    (hins, houts)
}

/// Materializes the active [`ControlChunkPlan`] for one physical call
/// and maps the outcome onto the `chunk_*` counters — the
/// `Playing`-gated `materialize_control_chunk_call` plus its defined
/// report surface.
///
/// Empty `[priming, chunks]` sources (with `rejected == false`) when
/// no plan is installed or the span is not `Playing` — the same
/// transport gate `event_engine_frame`/`span_event_window` apply to
/// scheduled events: a frozen position must not re-emit held chunks
/// every call. `call_start_tick` is the call's absolute position in
/// the plan's `frame_base` ticks — `position_at_offset` already
/// encodes the Playing advance, and install-time validation pinned
/// `plan.frame_base` to this node's base. `None` from materialization
/// is the defined scratch rejection — counted and reported through
/// the caller's `chunk_rejected` flag, never a partial delivery.
///
/// **RT contract:** RT-suitable — bounded scans, caller-scratch
/// writes only, no allocation.
fn chunk_call_sources<'s>(
    plan: Option<&ControlChunkPlan>,
    status: &NodeStatus,
    span: &TransportSpan,
    rel: u32,
    len_u32: u32,
    scratch: ControlChunkCallScratch<'s>,
) -> ([&'s [Event]; 2], bool) {
    let Some(plan) = plan.filter(|_| span.ctx.status == TransportStatus::Playing) else {
        return ([&[], &[]], false);
    };
    let call_start_tick = span.ctx.position_at_offset(rel).value();
    let Some(delivery) = materialize_control_chunk_call(
        plan,
        call_start_tick,
        len_u32,
        span.ctx.plan_generation,
        scratch,
    ) else {
        status.bump(Counter::ChunkCallRejected);
        return ([&[], &[]], true);
    };
    let resolve = delivery.resolve;
    // Core exposes partial resolution for diagnostic callers. This bridge
    // promises all-or-nothing chunk delivery, including the held values.
    if resolve.capacity_dropped != 0 {
        status.bump_by(
            Counter::ChunkCapacityDroppedSegments,
            resolve.capacity_dropped as u64,
        );
        status.bump(Counter::ChunkCallRejected);
        return ([&[], &[]], true);
    }
    status.bump(Counter::ChunkCalls);
    status.bump_by(Counter::ChunkStaleSegments, resolve.stale_segments as u64);
    status.bump_by(
        Counter::ChunkUnsupportedDomainSegments,
        resolve.unsupported_domain_segments as u64,
    );
    status.bump_by(
        Counter::ChunkUnsupportedLawSegments,
        resolve.unsupported_law_segments as u64,
    );
    status.bump_by(
        Counter::ChunkUnrepresentableSegments,
        resolve.unrepresentable_segments as u64,
    );
    status.bump_by(
        Counter::ChunkDegenerateSegments,
        resolve.degenerate_segments as u64,
    );
    status.bump_by(
        Counter::ChunkUnmaterializableSegments,
        resolve.unmaterializable_segments as u64,
    );
    status.bump_by(
        Counter::ChunkValuesSkipped,
        (delivery.priming.skipped_values + delivery.chunks.skipped_values) as u64,
    );
    (delivery.merge_sources(), false)
}

/// The RT-side adapter node — a `GraphProcessor` the typed runtime
/// installs; its non-RT twin is [`crate::PluginNodeControl`].
///
/// Build via [`crate::attach`] or the crate-internal
/// [`PluginNode::new`]; never construct the fields by hand.
pub struct PluginNode {
    endpoint: PluginEndpoint,
    scheduler: TransportScheduler<EventKind>,
    ctrl_rx: Consumer<NodeControl>,
    report_tx: Producer<NodeReport>,
    outcome_report_tx: Producer<ProcessOutcomeReport>,
    transport_diagnostics_tx: Producer<TransportDiagnosticsRecord>,
    frame_ring_diagnostics_tx: Producer<FrameRingDiagnosticsRecord>,
    frame_ring_identity: FrameRingEndpointIdentity,
    status: Arc<NodeStatus>,
    cursor: EngineFrame,
    contract: BlockContract,
    bus_in: Vec<BusMeta>,
    bus_out: Vec<BusMeta>,
    event_scratch: Vec<Event>,
    event_src_scratch: Vec<u8>,
    event_order_scratch: Vec<u16>,
    plan_scratch: Vec<Event>,
    live_scratch: Vec<Event>,
    sort_scratch: Vec<Event>,
    release_midi: Vec<MidiEvent>,
    release_events: Vec<Event>,
    evict_midi: Vec<MidiEvent>,
    evict_events: Vec<Event>,
    chase_scratch: Vec<Event>,
    /// Live-input stage — `Some` when attached with
    /// `AttachConfig::input`; pumped at callback head and merged into
    /// every physical call.
    input_stage: Option<InputStage>,
    /// The RT side of the input handoff channel, drained into
    /// `input_stage` by [`InputStage::pump`].
    input_rx: Option<Consumer<TimedMidiInput>>,
    /// Delivered-note tracker across every event source (plan, live,
    /// chase) — the release authority on transport discontinuity.
    ledger: NoteLedger,
    pedals: DeliveredPedals,
    /// Last deliverable span's context identity and expected successor
    /// position (discontinuity detection memory, carried across
    /// callbacks).
    last_ctx: Option<(SpanCtxKey, i64)>,
    silent: Vec<Vec<f32>>,
    vault: PlanVault,
    /// stamped install済み planの bounded table。`PlanVault`と同じくnode寿命上限。
    param_stamps: Vec<PlanParamStamp>,
    /// stale parameter event filter用の preallocated scratch。
    gate_scratch: Vec<Event>,
    /// The single active [`ControlChunkPlan`] — replaced on each
    /// `InstallChunkPlan` apply; the vault keeps installed plans alive
    /// (evicting oldest through the retirement channel when full) so
    /// this slot's drop never runs a destructor on RT.
    chunk_plan: Option<Arc<ControlChunkPlan>>,
    /// Bounded keep-alive for installed chunk plans — oldest-first
    /// eviction through the non-RT retirement channel.
    chunk_vault: ChunkPlanVault,
    /// `materialize_control_chunk_call` resolved-segment scratch —
    /// [`CHUNK_PLAN_MAX_SEGMENTS`] slots allocated once at attach
    /// (design D6: capacity preallocated, never grown on the RT path).
    chunk_resolved: Vec<ResolvedControlSegment>,
    /// Held-value priming event scratch —
    /// [`CHUNK_PLAN_MAX_SEGMENTS`] slots.
    chunk_priming: Vec<Event>,
    /// In-window chunk event scratch —
    /// [`CHUNK_MAX_EVENTS_PER_CALL`] slots.
    chunk_events: Vec<Event>,
    /// attach で受け取った scoped attestation（監査用に保持）。
    offline_attestation: Option<OfflineRenderAttestation>,
    /// attach 時に投影した offline render capability。RT path では再評価しない。
    offline_support: OfflineRenderSupport,
}

impl PluginNode {
    /// Crate-internal constructor — [`crate::attach`] is the public
    /// surface. `buses` is the consumer-declared table (flattened
    /// plugin-facing order); `bus_in`/`bus_out` are its split views;
    /// `scratch_frames` is `bounds.max_frames` (the silent slab length).
    ///
    /// **RT contract:** non-RT — allocates scratch/ledgers.
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        endpoint: PluginEndpoint,
        buses: &[BusDescriptor],
        contract: BlockContract,
        policy: DeliveryPolicy,
        budget: ScheduleBudget,
        frame_base: ruviform_media_core::TimeBase,
        epoch: ClockEpochId,
        ctrl_rx: Consumer<NodeControl>,
        report_tx: Producer<NodeReport>,
        outcome_report_tx: Producer<ProcessOutcomeReport>,
        transport_diagnostics_tx: Producer<TransportDiagnosticsRecord>,
        frame_ring_diagnostics_tx: Producer<FrameRingDiagnosticsRecord>,
        frame_ring_identity: FrameRingEndpointIdentity,
        plan_retire_tx: Producer<Arc<TransportPlan<EventKind>>>,
        chunk_retire_tx: Producer<Arc<ControlChunkPlan>>,
        status: Arc<NodeStatus>,
        scratch_frames: usize,
        input_stage: Option<InputStage>,
        input_rx: Option<Consumer<TimedMidiInput>>,
        offline_attestation: Option<OfflineRenderAttestation>,
        offline_support: OfflineRenderSupport,
    ) -> Self {
        let (bus_in, bus_out) = split_buses(buses);
        let silent_channels = bus_in
            .iter()
            .map(|b| b.descriptor.channels())
            .max()
            .unwrap_or(1)
            .min(u32::try_from(MAX_CHANNELS).unwrap_or(u32::MAX))
            as usize;
        let event_seed = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value: ParamValue::new(0.0).unwrap(),
            }),
        );
        let midi_seed = MidiEvent {
            group: MidiGroup::ZERO,
            channel: MidiChannel::new(0).unwrap(),
            kind: MidiKind::NoteOff {
                key: ruviform_media_core::NoteKey::new(60).unwrap(),
                velocity: 0,
            },
        };
        // Fill-value seed for the resolved-segment scratch — only
        // slots `resolve_control_segments` actually writes are ever
        // read (`resolved[..stats.resolved]`), so the seed's content
        // is irrelevant; it exists because `Vec` needs an element.
        let resolved_seed = ResolvedControlSegment {
            target: ParamId(0),
            start_tick: 0,
            end_tick: 0,
            shape: ControlShape {
                start_value: ParamValue::new(0.0).unwrap(),
                end_value: ParamValue::new(0.0).unwrap(),
                interpolation: ControlInterpolation::Step,
                quantization: None,
            },
        };
        let per_span = budget.max_events_per_span as usize;
        // The merge output holds the worst-case union of every
        // bounded source: plan window + live input (each
        // `max_events_per_span`) plus evict + release (each
        // `NOTE_LEDGER_CAPACITY`) plus chase (`ChaseStats::EVENT_CAPACITY`)
        // plus the chunk wire's priming (≤ `CHUNK_PLAN_MAX_SEGMENTS`)
        // and chunk events (≤ `CHUNK_MAX_EVENTS_PER_CALL`). Sizing to
        // the exact union keeps the never-truncate-by-construction
        // invariant: a source can only exceed its bound through a
        // contract bug, which `merge_call_events` still reports as
        // defined truncation.
        let merge_capacity = 2 * per_span
            + 2 * NOTE_LEDGER_CAPACITY
            + PEDAL_CHANNELS
            + ChaseStats::EVENT_CAPACITY
            + CHUNK_PLAN_MAX_SEGMENTS
            + CHUNK_MAX_EVENTS_PER_CALL;
        let vault_status = Arc::clone(&status);
        Self {
            endpoint,
            scheduler: TransportScheduler::new(frame_base, contract, policy, budget),
            ctrl_rx,
            report_tx,
            outcome_report_tx,
            transport_diagnostics_tx,
            frame_ring_diagnostics_tx,
            frame_ring_identity,
            status,
            cursor: EngineFrame::new(epoch, 0),
            contract,
            bus_in,
            bus_out,
            event_scratch: vec![event_seed; merge_capacity],
            event_src_scratch: vec![0; merge_capacity],
            event_order_scratch: vec![0; MERGE_ORDER_SCRATCH_U16_LEN],
            plan_scratch: vec![event_seed; per_span],
            live_scratch: vec![event_seed; per_span],
            sort_scratch: vec![event_seed; per_span],
            release_midi: vec![midi_seed; NOTE_LEDGER_CAPACITY],
            release_events: vec![event_seed; NOTE_LEDGER_CAPACITY + PEDAL_CHANNELS],
            evict_midi: vec![midi_seed; NOTE_LEDGER_CAPACITY],
            evict_events: vec![event_seed; NOTE_LEDGER_CAPACITY],
            chase_scratch: vec![event_seed; ChaseStats::EVENT_CAPACITY],
            input_stage,
            input_rx,
            ledger: NoteLedger::new(),
            pedals: DeliveredPedals::default(),
            last_ctx: None,
            silent: (0..silent_channels.max(1))
                .map(|_| vec![0.0; scratch_frames])
                .collect(),
            vault: PlanVault::new(
                PLAN_VAULT_CAPACITY,
                plan_retire_tx,
                Arc::clone(&vault_status),
            ),
            param_stamps: Vec::with_capacity(PLAN_VAULT_CAPACITY),
            gate_scratch: vec![event_seed; per_span],
            chunk_plan: None,
            chunk_vault: ChunkPlanVault::new(
                CHUNK_PLAN_VAULT_CAPACITY,
                chunk_retire_tx,
                vault_status,
            ),
            chunk_resolved: vec![resolved_seed; CHUNK_PLAN_MAX_SEGMENTS],
            chunk_priming: vec![event_seed; CHUNK_PLAN_MAX_SEGMENTS],
            chunk_events: vec![event_seed; CHUNK_MAX_EVENTS_PER_CALL],
            offline_attestation,
            offline_support,
        }
    }

    /// Binds the stable consumer graph node identifier into future
    /// frame-ring diagnostics records. Called once by the canonical
    /// factory insertion boundary before the node enters the RT runtime.
    ///
    /// **RT contract:** non-RT — fixed `Copy` write.
    pub(crate) fn set_frame_ring_node_id(&mut self, node_id: u64) {
        self.frame_ring_identity.node_id = node_id;
    }

    /// attach に渡された scoped attestation。`None` は attestation 未入力で、
    /// capability Unknown の意味論を越える証拠ではない。
    ///
    /// **RT contract:** non-RT only — 監査・検証用メタデータ参照。
    #[must_use]
    pub fn offline_attestation(&self) -> Option<&OfflineRenderAttestation> {
        self.offline_attestation.as_ref()
    }

    /// attach 時に投影された offline render capability。
    ///
    /// positive attestationでも scope mismatch なら `Verified` にはならない。
    /// この値は [`GraphProcessor::offline_support`] が返す同一の値である。
    ///
    /// **RT contract:** RT-suitable — `Copy` value read。
    #[must_use]
    pub const fn offline_support(&self) -> OfflineRenderSupport {
        self.offline_support
    }

    /// The attach-time frame base — the same `AttachConfig::frame_base`
    /// [`crate::attach`] minted this node with (one tick = one engine
    /// frame), delegated from the embedded `TransportScheduler`. Clock
    /// epochs (`SetClock`/`DeviceRestart`), transport position and plan
    /// generations are independent identities and never change it.
    ///
    /// **RT contract:** RT-suitable — read-only field access.
    #[must_use]
    pub const fn frame_base(&self) -> ruviform_media_core::TimeBase {
        self.scheduler.frame_base()
    }

    fn push_control_report(&mut self, report: NodeReport) {
        if self.report_tx.try_push(report).is_err() {
            self.status.bump(Counter::ReportOverflow);
        }
    }

    /// Rejects a plan whose generation is already retained for a
    /// different `Arc`. The conflicting install never reaches the
    /// scheduler; the rejected reference retires on the non-RT side.
    fn reject_plan_generation_conflict(&mut self, plan: Arc<TransportPlan<EventKind>>) {
        let generation = plan.generation;
        self.status.bump(Counter::PlanGenerationConflict);
        if self
            .report_tx
            .try_push(NodeReport::PlanGenerationConflict { generation })
            .is_err()
        {
            self.status.bump(Counter::ReportOverflow);
        }
        self.vault.retire(plan);
    }

    /// Validates every item in a scheduled group before any vault, stamp,
    /// or scheduler mutation. The scan is bounded by the fixed group
    /// capacity; capability invalidation is sampled once as the
    /// linearization point for this drain.
    fn validate_scheduled_group(
        &self,
        group: &ScheduledControlGroup,
    ) -> Result<(), (usize, ScheduledControlRejectionKind)> {
        let callback_start = self.cursor;
        let scheduler_epoch = self.scheduler.epoch();
        let invalidated_through = self.status.param_capability_invalidated_through();
        let mut install_count = 0usize;
        let mut stamped_count = 0usize;

        for item_index in 0..group.len() {
            let Some(item) = group.get(item_index) else {
                continue;
            };
            let apply_at = item.apply_at();
            if apply_at.epoch() != scheduler_epoch {
                return Err((
                    item_index,
                    ScheduledControlRejectionKind::InvalidEpoch {
                        expected: scheduler_epoch,
                        actual: apply_at.epoch(),
                    },
                ));
            }
            if apply_at.frame() < callback_start.frame() {
                return Err((
                    item_index,
                    ScheduledControlRejectionKind::ApplyInPast { callback_start },
                ));
            }
            if let Some(plan) = item.plan() {
                if plan.frame_base != self.scheduler.frame_base() {
                    return Err((item_index, ScheduledControlRejectionKind::FrameBaseMismatch));
                }
                let generation_conflict = self.vault.generation_conflict(plan)
                    || (0..item_index).any(|prior_index| {
                        group.get(prior_index).is_some_and(|prior| {
                            prior.plan().is_some_and(|prior_plan| {
                                prior_plan.generation == plan.generation
                                    && !Arc::ptr_eq(prior_plan, plan)
                            })
                        })
                    });
                let already_counted = self.vault.contains_arc(plan)
                    || (0..item_index).any(|prior_index| {
                        group.get(prior_index).is_some_and(|prior| {
                            prior
                                .plan()
                                .is_some_and(|prior_plan| Arc::ptr_eq(prior_plan, plan))
                        })
                    });
                // A conflicting generation cannot occupy another slot.
                // Preserve its specific rejection even in a full vault.
                if !already_counted && !generation_conflict {
                    install_count += 1;
                    if self.vault.len() + install_count > PLAN_VAULT_CAPACITY {
                        return Err((item_index, ScheduledControlRejectionKind::VaultExceeded));
                    }
                }
                if let Some(capability_generation) = item.capability_generation() {
                    if invalidated_through != 0
                        && capability_generation.get() <= invalidated_through
                    {
                        return Err((item_index, ScheduledControlRejectionKind::CapabilityStale));
                    }
                    let generation = plan.generation;
                    let existing_conflict = self
                        .param_stamps
                        .iter()
                        .any(|stamp| stamp.plan_generation == generation);
                    let group_conflict = (0..item_index).any(|prior_index| {
                        group.get(prior_index).is_some_and(|prior| {
                            prior.capability_generation().is_some()
                                && prior.plan().is_some_and(|p| p.generation == generation)
                        })
                    });
                    if existing_conflict || group_conflict {
                        return Err((
                            item_index,
                            ScheduledControlRejectionKind::ParamStampConflict,
                        ));
                    }
                    stamped_count += 1;
                    if self.param_stamps.len() + stamped_count > self.param_stamps.capacity() {
                        return Err((
                            item_index,
                            ScheduledControlRejectionKind::ParamStampOverflow,
                        ));
                    }
                }
                if generation_conflict {
                    return Err((
                        item_index,
                        ScheduledControlRejectionKind::PlanGenerationConflict,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Emits one terminal rejection report per item in enqueue order. The
    /// inline group is dropped before reporting; non-RT retention owns a
    /// plan reference until this resolution is observed, so that drop can
    /// never run a plan destructor on the RT path.
    fn reject_scheduled_group(
        &mut self,
        sequence: u64,
        group: ScheduledControlGroup,
        failed_item: usize,
        cause: ScheduledControlRejectionKind,
    ) {
        let mut outcomes = [None; SCHEDULED_GROUP_MAX_ITEMS];
        for (item_index, item) in group.iter().enumerate() {
            outcomes[item_index] = Some((item.correlation(), item.apply_at()));
        }
        let len = group.len();
        drop(group);
        for (item_index, outcome) in outcomes.iter().take(len).enumerate() {
            let Some((correlation, apply_at)) = outcome else {
                continue;
            };
            let kind = if item_index == failed_item {
                cause
            } else {
                ScheduledControlRejectionKind::GroupAborted { failed_item }
            };
            self.push_control_report(NodeReport::ScheduledControlRejected {
                group: sequence,
                item: item_index,
                kind,
                correlation: *correlation,
                apply_at: *apply_at,
            });
        }
    }

    /// Drains one atomic scheduled group. `CTRL_DRAIN_MAX` counts this as
    /// one control message regardless of the bounded item count, so a
    /// group larger than the message cap still commits in one callback.
    fn apply_scheduled_group(&mut self, sequence: u64, group: ScheduledControlGroup) {
        if let Err((failed_item, cause)) = self.validate_scheduled_group(&group) {
            self.reject_scheduled_group(sequence, group, failed_item, cause);
            return;
        }

        let seed = ScheduledApply::Transport {
            command: TransportCommand::Stop,
            apply_at: self.cursor,
            correlation: ScheduleCorrelationToken::new(1),
        };
        let mut batch = [seed; SCHEDULED_GROUP_MAX_ITEMS];
        for (item_index, item) in group.iter().enumerate() {
            batch[item_index] = match item {
                ScheduledControlItem::Transport {
                    command,
                    apply_at,
                    correlation,
                } => ScheduledApply::Transport {
                    command: *command,
                    apply_at: *apply_at,
                    correlation: *correlation,
                },
                ScheduledControlItem::InstallPlan {
                    plan,
                    apply_at,
                    correlation,
                }
                | ScheduledControlItem::InstallPlanStamped {
                    plan,
                    apply_at,
                    correlation,
                    ..
                } => ScheduledApply::InstallPlan {
                    plan,
                    apply_at: *apply_at,
                    correlation: *correlation,
                },
            };
        }

        if let Err(rejection) = self.scheduler.stage_scheduled_group(&batch[..group.len()]) {
            let reason = rejection.receipt.reason;
            let cause = match reason {
                Some(RejectReason::BudgetExceeded) => ScheduledControlRejectionKind::Full,
                Some(RejectReason::InvalidEpoch) => ScheduledControlRejectionKind::InvalidEpoch {
                    expected: self.scheduler.epoch(),
                    actual: rejection.receipt.requested_frame.epoch(),
                },
                Some(RejectReason::ApplyInPast) => ScheduledControlRejectionKind::ApplyInPast {
                    callback_start: self.cursor,
                },
                Some(reason) => ScheduledControlRejectionKind::SchedulerRejected { reason },
                None => ScheduledControlRejectionKind::SchedulerRejected {
                    reason: RejectReason::InvalidCommand,
                },
            };
            self.reject_scheduled_group(sequence, group, rejection.item, cause);
            return;
        }

        for item in group.iter() {
            if let Some(plan) = item.plan() {
                let installed = self.vault.install_checked(plan).is_ok();
                debug_assert!(installed, "validated vault capacity must not regress");
                if let Some(capability_generation) = item.capability_generation() {
                    self.param_stamps.push(PlanParamStamp {
                        plan_generation: plan.generation,
                        capability_generation: capability_generation.get(),
                    });
                }
            }
        }
        drop(group);
        self.push_control_report(NodeReport::ScheduledControlAccepted { group: sequence });
    }

    /// Applies one unstamped plan install after the vault-global
    /// generation identity check.
    fn apply_install_plan(&mut self, plan: Arc<TransportPlan<EventKind>>, due_frames: u64) {
        match self.vault.install_checked(&plan) {
            Ok(()) => {
                let due = self.cursor.advance(due_frames);
                let _ = self.scheduler.install_plan(plan, due);
            }
            Err(PlanVaultInstallRejection::GenerationConflict) => {
                self.reject_plan_generation_conflict(plan);
            }
            Err(PlanVaultInstallRejection::Full) => {
                self.status.bump(Counter::VaultOverflow);
                if self.report_tx.try_push(NodeReport::VaultExceeded).is_err() {
                    self.status.bump(Counter::ReportOverflow);
                }
                self.vault.retire(plan);
            }
        }
    }

    /// Applies one stamped plan install. The stamped-generation contract
    /// keeps its existing typed precedence; vault-global generation identity
    /// is then validated before either bounded store is occupied.
    fn apply_install_plan_stamped(
        &mut self,
        plan: Arc<TransportPlan<EventKind>>,
        due_frames: u64,
        capability_generation: CapabilityGeneration,
    ) {
        let generation = plan.generation;
        let conflict = self
            .param_stamps
            .iter()
            .any(|stamp| stamp.plan_generation == generation);
        let full = self.param_stamps.len() >= self.param_stamps.capacity();
        if conflict || full {
            if conflict {
                self.status.bump(Counter::ParamStampConflict);
                if self
                    .report_tx
                    .try_push(NodeReport::ParamStampConflict)
                    .is_err()
                {
                    self.status.bump(Counter::ReportOverflow);
                }
            } else {
                self.status.bump(Counter::ParamStampOverflow);
                if self
                    .report_tx
                    .try_push(NodeReport::ParamStampOverflow)
                    .is_err()
                {
                    self.status.bump(Counter::ReportOverflow);
                }
            }
            self.vault.retire(plan);
            return;
        }
        match self.vault.install_checked(&plan) {
            Ok(()) => {
                self.param_stamps.push(PlanParamStamp {
                    plan_generation: generation,
                    capability_generation: capability_generation.get(),
                });
                let due = self.cursor.advance(due_frames);
                if self.scheduler.install_plan(plan, due).is_err() {
                    self.param_stamps
                        .retain(|stamp| stamp.plan_generation != generation);
                }
            }
            Err(PlanVaultInstallRejection::GenerationConflict) => {
                self.reject_plan_generation_conflict(plan);
            }
            Err(PlanVaultInstallRejection::Full) => {
                self.status.bump(Counter::VaultOverflow);
                if self.report_tx.try_push(NodeReport::VaultExceeded).is_err() {
                    self.status.bump(Counter::ReportOverflow);
                }
                self.vault.retire(plan);
            }
        }
    }

    /// Bounded control drain at callback head — `due_frames` are
    /// relative to the cursor *as it was before this callback*;
    /// `install_plan` vault-clones the `Arc` before staging.
    fn apply_controls(&mut self) {
        for _ in 0..CTRL_DRAIN_MAX {
            let Ok(ctrl) = self.ctrl_rx.try_pop() else {
                break;
            };
            match ctrl {
                NodeControl::Request { cmd, due_frames } => {
                    let due = self.cursor.advance(due_frames);
                    let _ = self.scheduler.request(cmd, due);
                }
                NodeControl::InstallPlan { plan, due_frames } => {
                    self.apply_install_plan(plan, due_frames);
                }
                NodeControl::InstallPlanStamped {
                    plan,
                    due_frames,
                    capability_generation,
                } => {
                    self.apply_install_plan_stamped(plan, due_frames, capability_generation);
                }
                NodeControl::InstallChunkPlan { plan } => {
                    self.apply_install_chunk_plan(plan);
                }
                NodeControl::InstallAudioRatePlan {
                    plan,
                    correlation,
                    generation,
                } => {
                    let installed = self.apply_install_chunk_plan(plan);
                    let receipt = NodeReport::AudioRateActivation {
                        correlation,
                        generation,
                        at: self.cursor,
                        installed,
                    };
                    self.push_control_report(receipt);
                }
                NodeControl::ScheduledGroup { sequence, group } => {
                    self.apply_scheduled_group(sequence, group);
                }
                NodeControl::SetClock { epoch, frame } => {
                    self.apply_set_clock(epoch, frame);
                }
                NodeControl::DeviceRestart { base_frame } => {
                    let epoch = self.scheduler.device_restart(base_frame);
                    self.cursor = EngineFrame::new(epoch, base_frame);
                }
                NodeControl::SetClockAnchor { anchor } => {
                    // Defined no-op when the node has no input leg.
                    if let Some(stage) = &mut self.input_stage {
                        stage.publish_anchor(anchor);
                    }
                }
            }
        }
    }

    /// Applies one `SetClock` control. The scheduler rejects every
    /// callback whose start epoch differs from its own — a
    /// foreign-epoch cursor move would stall output indefinitely.
    /// Same-epoch moves stay legal (the position discontinuity is
    /// caught by span-ctx tracking); epoch rebases go through
    /// `DeviceRestart`.
    fn apply_set_clock(&mut self, epoch: ClockEpochId, frame: u64) {
        if epoch == self.scheduler.epoch() {
            self.cursor = EngineFrame::new(epoch, frame);
        } else {
            self.status.bump(Counter::StaleEpochControl);
            if self
                .report_tx
                .try_push(NodeReport::StaleEpochControl)
                .is_err()
            {
                self.status.bump(Counter::ReportOverflow);
            }
        }
    }

    /// Applies one `InstallChunkPlan` control — single active slot,
    /// install replaces. The vault clone lands first so the outgoing
    /// active `Arc`'s drop can never run the plan destructor on the
    /// RT path; a full vault evicts the oldest entry through the
    /// retirement channel, and a saturated channel is a defined
    /// rejection that retires the refused `Arc` instead of dropping
    /// it — the previous plan keeps delivering either way.
    fn apply_install_chunk_plan(&mut self, plan: Arc<ControlChunkPlan>) -> bool {
        if self.chunk_vault.install(plan.clone()) {
            self.chunk_plan = Some(plan);
            true
        } else {
            self.status.bump(Counter::ChunkVaultOverflow);
            if self
                .report_tx
                .try_push(NodeReport::ChunkPlanVaultExceeded)
                .is_err()
            {
                self.status.bump(Counter::ReportOverflow);
            }
            self.chunk_vault.retire(plan);
            false
        }
    }

    /// Moves scheduler receipts/faults into the bounded report channel.
    fn flush_reports(&mut self) {
        for _ in 0..REPORT_CHANNEL_CAPACITY {
            let mut drained = false;
            if let Some(r) = self.scheduler.pop_receipt() {
                drained = true;
                if self.report_tx.try_push(NodeReport::Receipt(r)).is_err() {
                    self.status.bump(Counter::ReportOverflow);
                }
            }
            if let Some(f) = self.scheduler.pop_fault() {
                drained = true;
                if self.report_tx.try_push(NodeReport::Fault(f)).is_err() {
                    self.status.bump(Counter::ReportOverflow);
                }
            }
            if !drained {
                break;
            }
        }
    }
}

impl GraphProcessor for PluginNode {
    fn latency(&self) -> u32 {
        self.endpoint.latency_frames()
    }

    fn offline_support(&self) -> OfflineRenderSupport {
        self.offline_support
    }

    fn process(&mut self, io: &mut NodeIo<'_>, _ctx: &RtContext) {
        let Ok(frames) = u32::try_from(io.frames()) else {
            return;
        };
        self.apply_controls();
        // Move queued live events into the stage before spans run —
        // anything that arrives during the callback waits for the
        // next one (channel backpressure, bounded).
        if let (Some(stage), Some(rx)) = (&mut self.input_stage, &mut self.input_rx) {
            stage.pump(rx);
        }
        let mut in_views: [Option<InputView<'_>>; MAX_BUSES] = array::from_fn(|i| io.input(i));
        let mut out_views: [Option<OutputView<'_>>; MAX_BUSES] = array::from_fn(|i| io.output(i));
        let start = self.cursor;
        // Snapshot the active chunk plan — an `Arc` refcount bump only.
        // The vault already holds a reference, so this clone's drop at
        // callback end can never run the plan destructor on the RT path.
        // The scheduler instead lends the actual transport plan per
        // span because an install can apply within this callback.
        let chunk_plan = self.chunk_plan.clone();
        {
            let mut sink = CallSink {
                callback_start: start,
                contract: &self.contract,
                endpoint: &mut self.endpoint,
                report: &mut self.report_tx,
                outcome_report: &mut self.outcome_report_tx,
                transport_diagnostics: &mut self.transport_diagnostics_tx,
                frame_ring_diagnostics: &mut self.frame_ring_diagnostics_tx,
                frame_ring_identity: self.frame_ring_identity,
                status: &self.status,
                scratch: &mut self.event_scratch,
                plan_scratch: &mut self.plan_scratch,
                live_scratch: &mut self.live_scratch,
                sort_scratch: &mut self.sort_scratch,
                release_midi: &mut self.release_midi,
                release_events: &mut self.release_events,
                src_scratch: &mut self.event_src_scratch,
                order_scratch: &mut self.event_order_scratch,
                evict_midi: &mut self.evict_midi,
                evict_events: &mut self.evict_events,
                chase_scratch: &mut self.chase_scratch,
                input: self.input_stage.as_mut(),
                ledger: &mut self.ledger,
                pedals: &mut self.pedals,
                last_ctx: &mut self.last_ctx,
                in_views: &mut in_views,
                out_views: &mut out_views,
                silent: &self.silent,
                bus_in: &self.bus_in,
                bus_out: &self.bus_out,
                buffer_frames: usize::try_from(frames).unwrap_or(usize::MAX),
                param_stamps: &self.param_stamps,
                gate_scratch: &mut self.gate_scratch,
                chunk_plan: chunk_plan.as_deref(),
                chunk_resolved: &mut self.chunk_resolved,
                chunk_priming: &mut self.chunk_priming,
                chunk_events: &mut self.chunk_events,
            };
            self.scheduler.run_callback(start, frames, &mut sink);
        }
        // Mirror live-input counters for the control surface.
        if let Some(stage) = &self.input_stage {
            self.status.set_input(stage.counters());
        }
        self.cursor = start.advance(u64::from(frames));
        self.flush_reports();
    }
}

#[cfg(test)]
mod tests {
    use ruviform_media_core::TimeBase;
    use ruviform_plugin_core::{
        FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY, FrameRingCallObservation, FrameRingCoverage,
        FrameRingDiagnosticsControl, FrameRingOutputObservation,
    };
    use ruviform_rt::channel;

    use super::*;
    use crate::control::{PluginNodeControl, PluginNodeDiagnostics};
    use crate::vault::{CHUNK_PLAN_RETIRE_CAPACITY, PLAN_RETIRE_CAPACITY};

    fn observation(
        coverage: FrameRingCoverage,
        output: FrameRingOutputObservation,
    ) -> FrameRingCallObservation {
        let mut observation = FrameRingCallObservation::default();
        observation.output_source_frames = 8;
        observation.coverage = coverage;
        observation.output = output;
        observation
    }

    fn drain_control() -> (PluginNodeControl, Producer<FrameRingDiagnosticsRecord>) {
        let (control_tx, control_rx) = channel::<NodeControl>(CONTROL_CHANNEL_CAPACITY);
        let (report_tx, report_rx) = channel::<NodeReport>(REPORT_CHANNEL_CAPACITY);
        let (outcome_tx, outcome_rx) = channel::<ProcessOutcomeReport>(REPORT_CHANNEL_CAPACITY);
        let (transport_tx, transport_rx) = channel::<TransportDiagnosticsRecord>(4);
        let (frame_ring_tx, frame_ring_rx) =
            channel::<FrameRingDiagnosticsRecord>(FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY);
        let (plan_retire_tx, plan_retire_rx) =
            channel::<Arc<TransportPlan<EventKind>>>(PLAN_RETIRE_CAPACITY);
        let (chunk_retire_tx, chunk_retire_rx) =
            channel::<Arc<ControlChunkPlan>>(CHUNK_PLAN_RETIRE_CAPACITY);
        drop((
            control_rx,
            report_tx,
            outcome_tx,
            transport_tx,
            plan_retire_tx,
            chunk_retire_tx,
        ));
        let diagnostics = PluginNodeDiagnostics::new(
            transport_rx,
            frame_ring_rx,
            FrameRingDiagnosticsControl::new(),
        );
        let control = PluginNodeControl::new(
            control_tx,
            report_rx,
            outcome_rx,
            diagnostics,
            plan_retire_rx,
            chunk_retire_rx,
            Arc::new(NodeStatus::default()),
            TimeBase::sample_rate(48_000).unwrap(),
            512,
            None,
        );
        (control, frame_ring_tx)
    }

    /// The production record projection and public drain surface preserve
    /// adversarial coverage counts and whole-span classifications verbatim.
    /// Host-side production-scan tests construct these states through
    /// `scan_frame_ring_coverage`; this test proves the bridge handoff does
    /// not collapse them before a consumer drain.
    #[test]
    fn frame_ring_drain_records_preserve_mismatched_and_mixed_coverage() {
        let (mut control, mut frame_ring_tx) = drain_control();
        let mut mismatched_coverage = FrameRingCoverage::default();
        mismatched_coverage.mismatched_frames = 8;
        let mut mixed_coverage = FrameRingCoverage::default();
        mixed_coverage.validated_frames = 4;
        mixed_coverage.missing_frames = 4;
        let cases = [
            (
                mismatched_coverage,
                FrameRingOutputObservation::StaleOrMismatched,
            ),
            (mixed_coverage, FrameRingOutputObservation::Mixed),
        ];
        for (index, (coverage, output)) in cases.into_iter().enumerate() {
            let record = frame_ring_diagnostics_record(
                FrameRingEndpointIdentity::default(),
                7,
                index as u64,
                8,
                0,
                observation(coverage, output),
            );
            frame_ring_tx.try_push(record).unwrap();
        }

        let batch = control.drain_frame_ring_diagnostics_with_loss();
        assert_eq!(batch.len, 2);
        assert!(!batch.had_loss());
        assert_eq!(
            batch.as_slice()[0].observation.coverage.mismatched_frames,
            8
        );
        assert_eq!(
            batch.as_slice()[0].observation.output,
            FrameRingOutputObservation::StaleOrMismatched
        );
        assert_eq!(batch.as_slice()[1].observation.coverage.validated_frames, 4);
        assert_eq!(batch.as_slice()[1].observation.coverage.missing_frames, 4);
        assert_eq!(
            batch.as_slice()[1].observation.output,
            FrameRingOutputObservation::Mixed
        );
    }

    /// Every `FrameRingOutputObservation` classification must survive the
    /// RT→non-RT handoff verbatim. Host-side production-scan tests own
    /// constructing each state; this proves the drain surface never
    /// collapses or rewrites any of them for a consumer oracle.
    #[test]
    fn frame_ring_drain_records_preserve_every_output_observation() {
        let (mut control, mut frame_ring_tx) = drain_control();
        let outputs = [
            FrameRingOutputObservation::NotApplicable,
            FrameRingOutputObservation::Validated,
            FrameRingOutputObservation::Warmup,
            FrameRingOutputObservation::SubmitDropped,
            FrameRingOutputObservation::ProductionRejected,
            FrameRingOutputObservation::Provisional,
            FrameRingOutputObservation::Invalidated,
            FrameRingOutputObservation::Missing,
            FrameRingOutputObservation::StaleOrMismatched,
            FrameRingOutputObservation::Mixed,
        ];
        let mut expected = Vec::with_capacity(outputs.len());
        for (index, output) in outputs.iter().copied().enumerate() {
            let mut obs = observation(FrameRingCoverage::default(), output);
            obs.activation_generation = index as u64;
            obs.physical_block_index = index as u64;
            obs.promotions_total = index as u64;
            obs.fallbacks_total = index as u64;
            expected.push(obs);
            let record = frame_ring_diagnostics_record(
                FrameRingEndpointIdentity::default(),
                7,
                index as u64,
                8,
                0,
                obs,
            );
            frame_ring_tx.try_push(record).unwrap();
        }

        let batch = control.drain_frame_ring_diagnostics_with_loss();
        assert_eq!(batch.len, outputs.len());
        assert!(!batch.had_loss());
        for (drained, want) in batch.as_slice().iter().zip(expected.iter()) {
            assert_eq!(drained.observation, *want);
        }
    }
}

#[cfg(test)]
mod chunk_scratch_test {
    use super::*;
    use ruviform_media_core::{MediaTime, SpanContext, TempoMapRevision, TimeBase};
    use ruviform_plugin_core::{ControlChunkGrid, ControlRateDomain, ControlStreamSegment};

    #[test]
    fn no_partial_pair_when_any_scratch_runs_out() {
        let base = TimeBase::sample_rate(48000).unwrap();
        let epoch = ClockEpochId::new(1);
        let generation = PlanGeneration::new(7);
        let span = TransportSpan {
            start: EngineFrame::new(epoch, 0),
            end: EngineFrame::new(epoch, 12),
            ctx: SpanContext {
                status: TransportStatus::Playing,
                position_ticks: 13,
                position_base: base,
                loop_ticks: None,
                occurrence: LoopOccurrence::new(0),
                clock_epoch: epoch,
                transport_generation: TransportGeneration::new(3),
                plan_generation: generation,
                tempo_revision: TempoMapRevision::new(8),
            },
            deliverable: true,
        };
        let value = ParamValue::new(0.5).unwrap();
        let shape = ControlShape {
            start_value: value,
            end_value: value,
            interpolation: ControlInterpolation::Step,
            quantization: None,
        };
        let segment = |target| ControlStreamSegment {
            target: ParamId(target),
            start: MediaTime::new(0, base),
            end: MediaTime::new(64, base),
            domain: ControlRateDomain::TransportFrame,
            shape,
            plan_generation: generation,
        };
        let plan = ControlChunkPlan::new(
            base,
            ControlChunkGrid::new(8).unwrap(),
            vec![segment(1), segment(2)],
        )
        .unwrap();
        let seed = Event::new(
            0,
            EventKind::ParamValue(ParamEvent {
                param_id: ParamId(0),
                value,
            }),
        );
        for (r, p, c) in [(1, 2, 4), (2, 1, 4), (2, 2, 3)] {
            let status = NodeStatus::default();
            let mut resolved = [ResolvedControlSegment {
                target: ParamId(0),
                start_tick: 0,
                end_tick: 0,
                shape,
            }; 2];
            let mut priming = [seed; 2];
            let mut chunks = [seed; 4];
            let (pair, rejected) = chunk_call_sources(
                Some(&plan),
                &status,
                &span,
                0,
                12,
                ControlChunkCallScratch {
                    resolved: &mut resolved[..r],
                    priming: &mut priming[..p],
                    chunks: &mut chunks[..c],
                },
            );
            assert!(
                rejected && pair.iter().all(|s| s.is_empty()),
                "scratch lengths: {r}/{p}/{c}"
            );
            let counters = status.snapshot();
            assert_eq!(counters.chunk_calls_rejected, 1);
            assert_eq!(counters.chunk_calls, 0);
            assert_eq!(counters.chunk_capacity_dropped_segments, u64::from(r == 1));
        }
    }
}
