//! `NodeStatus` — the node's lock-free fault/observation counters,
//! shared with the non-RT control handle (same pattern as
//! `ruviform_audio::typed::SharedStatus`).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::input::InputStageCounters;

/// Atomic counters the RT node bumps on defined failure paths; the
/// non-RT side snapshots them. `Relaxed` everywhere — counters are
/// observational, never ordering carriers.
#[derive(Debug, Default)]
pub struct NodeStatus {
    undeliverable_spans: AtomicU64,
    endpoint_errors: AtomicU64,
    event_scratch_overflows: AtomicU64,
    control_overflows: AtomicU64,
    report_overflows: AtomicU64,
    outcome_overflows: AtomicU64,
    transport_diagnostics_overflows: AtomicU64,
    frame_ring_diagnostics_overflows: AtomicU64,
    transport_diagnostics_enabled: AtomicU64,
    vault_overflows: AtomicU64,
    /// Plan installs rejected because a different retained plan `Arc`
    /// already used their generation.
    plan_generation_conflicts: AtomicU64,
    /// Plan `Arc`s forgotten because a plan-retirement channel was
    /// saturated — the counted leak-on-full signal of
    /// [`crate::PlanVault::retire`].
    plan_retire_overflows: AtomicU64,
    /// Same signal for [`crate::ChunkPlanVault::retire`].
    chunk_plan_retire_overflows: AtomicU64,
    physical_calls: AtomicU64,
    /// `NoteOff`s emitted by the delivered-note ledger on transport
    /// discontinuity.
    notes_released: AtomicU64,
    /// Note-on re-fires the chase emitted at span starts.
    notes_chased: AtomicU64,
    /// Keys the chase could not re-fire (scratch/tracker bound).
    chase_overflows: AtomicU64,
    /// Delivered-note ledger force-releases on overflow.
    ledger_overflows: AtomicU64,
    /// Merged events dropped by `merge_call_events` defined
    /// truncation — the amount, not just the incident (which
    /// `event_scratch_overflows` still counts once per call).
    event_merge_truncated: AtomicU64,
    /// Merged events delivered in stable order because their same-offset
    /// run exceeded the ordering solver's documented hard bound.
    event_merge_ordering_overflow: AtomicU64,
    /// Cross-source note fail-safe ordering edges sacrificed by the
    /// solver's defined cycle fallback.
    event_merge_fail_safe_sacrificed: AtomicU64,
    /// Mirrored [`InputStage`] counters — stored whole, never
    /// incremented (the stage is the authority).
    input_mapped: AtomicU64,
    input_delivered: AtomicU64,
    input_late: AtomicU64,
    input_rejected: AtomicU64,
    input_anchor_rejected: AtomicU64,
    input_dropped_backend: AtomicU64,
    input_unsupported_backend: AtomicU64,
    input_dropped_capacity: AtomicU64,
    stale_epoch_controls: AtomicU64,
    /// structural invalidationが及ぶ最大 capability generation（0 = なし）。
    param_capability_invalidated_through: AtomicU64,
    /// invalidation済み stampのためRT適用を抑止した parameter event数。
    stale_param_events: AtomicU64,
    /// stamped planの generation競合で installを拒否した回数。
    param_stamp_conflicts: AtomicU64,
    /// stamp table capacity不足で installを拒否した回数。
    param_stamp_overflows: AtomicU64,
    /// Physical calls whose Event Chunks delivery materialized
    /// successfully (`materialize_control_chunk_call` returned `Some`).
    chunk_calls: AtomicU64,
    /// Physical calls whose Event Chunks delivery hit the defined
    /// rejection (`None`) — activation scratch undersized; unreachable
    /// by construction, counted for honesty.
    chunk_calls_rejected: AtomicU64,
    /// `ControlChunkPlan` installs rejected by a full
    /// [`crate::ChunkPlanVault`].
    chunk_vault_overflows: AtomicU64,
    /// Chunk segments skipped because their `plan_generation` did not
    /// match the live plan generation.
    chunk_stale_segments: AtomicU64,
    /// Chunk segments skipped for a non-`TransportFrame` rate domain.
    chunk_unsupported_domain_segments: AtomicU64,
    /// Chunk segments skipped for an unmaterializable interpolation
    /// law.
    chunk_unsupported_law_segments: AtomicU64,
    /// Chunk segments skipped for endpoints not exactly representable
    /// in `frame_base` ticks.
    chunk_unrepresentable_segments: AtomicU64,
    /// Chunk segments skipped for `start >= end` after resolution.
    chunk_degenerate_segments: AtomicU64,
    /// Chunk segments skipped for unmaterializable quantization
    /// (`Enumerated`).
    chunk_unmaterializable_segments: AtomicU64,
    /// Resolved chunk segments dropped by the activation-time
    /// capacity bound.
    chunk_capacity_dropped_segments: AtomicU64,
    /// Chunk/priming grid-point evaluations that could not be
    /// materialized into an event.
    chunk_values_skipped: AtomicU64,
}

/// A point-in-time copy of [`NodeStatus`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeStatusSnapshot {
    /// Spans the scheduler emitted as undeliverable (silenced).
    pub undeliverable_spans: u64,
    /// `EndpointError` observations (silence fallback applied).
    pub endpoint_errors: u64,
    /// Event windows that exceeded the per-call scratch.
    pub event_scratch_overflows: u64,
    /// Control messages dropped because the queue was full.
    pub control_overflows: u64,
    /// Reports dropped because the report queue was full.
    pub report_overflows: u64,
    /// Process-outcome observations dropped because their bounded queue
    /// was full. A nonzero value means an absence of outcomes is never
    /// evidence of success.
    pub outcome_overflows: u64,
    /// Transport-diagnostics records dropped because their bounded queue
    /// was full. A nonzero value means an absence of diagnostics is not
    /// completeness evidence.
    pub transport_diagnostics_overflows: u64,
    /// Whether the opt-in transport-diagnostics observer is enabled.
    pub transport_diagnostics_enabled: bool,
    /// Frame-ring diagnostics records dropped because their bounded queue
    /// was full. A nonzero value means an absence of records is not
    /// completeness evidence.
    pub frame_ring_diagnostics_overflows: u64,
    /// Plan installs rejected by a full [`crate::PlanVault`].
    pub vault_overflows: u64,
    /// Plan installs rejected because generation reuse by a different
    /// retained plan `Arc` would make vault lookup ambiguous.
    pub plan_generation_conflicts: u64,
    /// Transport-plan `Arc`s leaked because the retirement channel was
    /// saturated — nonzero means `drain_reports` cadence is undersized
    /// for the reject rate.
    pub plan_retire_overflows: u64,
    /// Chunk-plan `Arc`s leaked because the retirement channel was
    /// saturated — same saturation signal for
    /// [`crate::ChunkPlanVault::retire`].
    pub chunk_plan_retire_overflows: u64,
    /// Physical `process` calls issued.
    pub physical_calls: u64,
    /// `NoteOff`s emitted on transport discontinuity by the
    /// delivered-note ledger.
    pub notes_released: u64,
    /// Note-on re-fires emitted by span chase.
    pub notes_chased: u64,
    /// Keys the chase could not re-fire.
    pub chase_overflows: u64,
    /// Delivered-note ledger force-releases.
    pub ledger_overflows: u64,
    /// `SetClock` controls ignored for naming a foreign clock epoch.
    pub stale_epoch_controls: u64,
    /// Events `merge_call_events` truncated to fit the per-call
    /// scratch — cumulative, observable loss.
    pub event_merge_truncated: u64,
    /// Merged events delivered in stable order because their same-offset
    /// run exceeded the ordering solver's documented hard bound.
    pub event_merge_ordering_overflow: u64,
    /// Cross-source note fail-safe ordering edges sacrificed by the
    /// solver's defined cycle fallback.
    pub event_merge_fail_safe_sacrificed: u64,
    /// structural invalidationが及ぶ最大 capability generation（0 = なし）。
    pub param_capability_invalidated_through: u64,
    /// invalidation済み stampのためRT適用を抑止した parameter event数。
    pub stale_param_events: u64,
    /// stamped planの generation競合で installを拒否した回数。
    pub param_stamp_conflicts: u64,
    /// stamp table capacity不足で installを拒否した回数。
    pub param_stamp_overflows: u64,
    /// Physical calls whose Event Chunks delivery materialized
    /// successfully.
    pub chunk_calls: u64,
    /// Physical calls whose Event Chunks delivery hit the defined
    /// rejection — activation scratch undersized.
    pub chunk_calls_rejected: u64,
    /// `ControlChunkPlan` installs rejected by a full chunk vault.
    pub chunk_vault_overflows: u64,
    /// Chunk segments skipped for a stale `plan_generation`.
    pub chunk_stale_segments: u64,
    /// Chunk segments skipped for a non-`TransportFrame` rate domain.
    pub chunk_unsupported_domain_segments: u64,
    /// Chunk segments skipped for an unmaterializable interpolation
    /// law.
    pub chunk_unsupported_law_segments: u64,
    /// Chunk segments skipped for unrepresentable endpoints.
    pub chunk_unrepresentable_segments: u64,
    /// Chunk segments skipped for `start >= end` after resolution.
    pub chunk_degenerate_segments: u64,
    /// Chunk segments skipped for unmaterializable quantization.
    pub chunk_unmaterializable_segments: u64,
    /// Resolved chunk segments dropped by the capacity bound.
    pub chunk_capacity_dropped_segments: u64,
    /// Chunk/priming evaluations that could not materialize an event.
    pub chunk_values_skipped: u64,
    /// Live-input stage counters mirrored at the last callback —
    /// zeros when the node has no input leg.
    pub input: InputStageCounters,
}

impl NodeStatus {
    /// **RT-suitable** — `Relaxed` `fetch_add(1)`.
    pub(crate) fn bump(&self, c: Counter) {
        self.field(c).fetch_add(1, Ordering::Relaxed);
    }

    /// **RT-suitable** — `Relaxed` `fetch_add(n)`.
    pub(crate) fn bump_by(&self, c: Counter, n: u64) {
        if n > 0 {
            self.field(c).fetch_add(n, Ordering::Relaxed);
        }
    }

    /// capability invalidation epochを monotonicに進める。観測値のraw比較であり、
    /// bridgeが新しい generationを mintするものではない。
    ///
    /// **RT-suitable** — `Relaxed` `fetch_max`。
    pub(crate) fn invalidate_param_capability_through(&self, generation: u64) {
        self.param_capability_invalidated_through
            .fetch_max(generation, Ordering::Relaxed);
    }

    /// 現在の invalidation epochのraw値（0 = なし）。
    ///
    /// **RT-suitable** — `Relaxed` load。
    pub(crate) fn param_capability_invalidated_through(&self) -> u64 {
        self.param_capability_invalidated_through
            .load(Ordering::Relaxed)
    }

    /// Sets the opt-in transport-diagnostics observer.
    ///
    /// **RT-suitable** — `Relaxed` store.
    pub(crate) fn set_transport_diagnostics_enabled(&self, enabled: bool) {
        self.transport_diagnostics_enabled
            .store(u64::from(enabled), Ordering::Relaxed);
    }

    /// Whether per-call transport diagnostics should be emitted.
    ///
    /// **RT-suitable** — `Relaxed` load.
    pub(crate) fn transport_diagnostics_enabled(&self) -> bool {
        self.transport_diagnostics_enabled.load(Ordering::Relaxed) != 0
    }

    /// Cumulative frame-ring diagnostics handoff drops.
    ///
    /// **RT-suitable** — `Relaxed` load.
    pub(crate) fn frame_ring_diagnostics_overflows(&self) -> u64 {
        self.frame_ring_diagnostics_overflows
            .load(Ordering::Relaxed)
    }

    /// Mirrors the stage's counters into the node status surface —
    /// absolute stores, not deltas (the stage is the authority).
    ///
    /// **RT-suitable** — `Relaxed` stores.
    pub(crate) fn set_input(&self, c: InputStageCounters) {
        self.input_mapped.store(c.mapped, Ordering::Relaxed);
        self.input_delivered.store(c.delivered, Ordering::Relaxed);
        self.input_late.store(c.late, Ordering::Relaxed);
        self.input_rejected.store(c.rejected, Ordering::Relaxed);
        self.input_anchor_rejected
            .store(c.anchor_rejected, Ordering::Relaxed);
        self.input_dropped_backend
            .store(c.dropped_backend, Ordering::Relaxed);
        self.input_unsupported_backend
            .store(c.unsupported_backend, Ordering::Relaxed);
        self.input_dropped_capacity
            .store(c.dropped_capacity, Ordering::Relaxed);
    }

    fn field(&self, c: Counter) -> &AtomicU64 {
        match c {
            Counter::UndeliverableSpan => &self.undeliverable_spans,
            Counter::EndpointError => &self.endpoint_errors,
            Counter::EventScratchOverflow => &self.event_scratch_overflows,
            Counter::ControlOverflow => &self.control_overflows,
            Counter::ReportOverflow => &self.report_overflows,
            Counter::OutcomeOverflow => &self.outcome_overflows,
            Counter::TransportDiagnosticsOverflow => &self.transport_diagnostics_overflows,
            Counter::FrameRingDiagnosticsOverflow => &self.frame_ring_diagnostics_overflows,
            Counter::VaultOverflow => &self.vault_overflows,
            Counter::PlanGenerationConflict => &self.plan_generation_conflicts,
            Counter::PlanRetireOverflow => &self.plan_retire_overflows,
            Counter::ChunkPlanRetireOverflow => &self.chunk_plan_retire_overflows,
            Counter::PhysicalCall => &self.physical_calls,
            Counter::NotesReleased => &self.notes_released,
            Counter::NotesChased => &self.notes_chased,
            Counter::ChaseOverflow => &self.chase_overflows,
            Counter::LedgerOverflow => &self.ledger_overflows,
            Counter::EventMergeTruncated => &self.event_merge_truncated,
            Counter::EventMergeOrderingOverflow => &self.event_merge_ordering_overflow,
            Counter::EventMergeFailSafeSacrificed => &self.event_merge_fail_safe_sacrificed,
            Counter::StaleEpochControl => &self.stale_epoch_controls,
            Counter::StaleParamEvent => &self.stale_param_events,
            Counter::ParamStampConflict => &self.param_stamp_conflicts,
            Counter::ParamStampOverflow => &self.param_stamp_overflows,
            Counter::ChunkCalls => &self.chunk_calls,
            Counter::ChunkCallRejected => &self.chunk_calls_rejected,
            Counter::ChunkVaultOverflow => &self.chunk_vault_overflows,
            Counter::ChunkStaleSegments => &self.chunk_stale_segments,
            Counter::ChunkUnsupportedDomainSegments => &self.chunk_unsupported_domain_segments,
            Counter::ChunkUnsupportedLawSegments => &self.chunk_unsupported_law_segments,
            Counter::ChunkUnrepresentableSegments => &self.chunk_unrepresentable_segments,
            Counter::ChunkDegenerateSegments => &self.chunk_degenerate_segments,
            Counter::ChunkUnmaterializableSegments => &self.chunk_unmaterializable_segments,
            Counter::ChunkCapacityDroppedSegments => &self.chunk_capacity_dropped_segments,
            Counter::ChunkValuesSkipped => &self.chunk_values_skipped,
        }
    }

    /// Reads every counter — non-RT only.
    #[must_use]
    pub fn snapshot(&self) -> NodeStatusSnapshot {
        let load = |a: &AtomicU64| a.load(Ordering::Relaxed);
        NodeStatusSnapshot {
            undeliverable_spans: load(&self.undeliverable_spans),
            endpoint_errors: load(&self.endpoint_errors),
            event_scratch_overflows: load(&self.event_scratch_overflows),
            control_overflows: load(&self.control_overflows),
            report_overflows: load(&self.report_overflows),
            outcome_overflows: load(&self.outcome_overflows),
            transport_diagnostics_overflows: load(&self.transport_diagnostics_overflows),
            transport_diagnostics_enabled: load(&self.transport_diagnostics_enabled) != 0,
            frame_ring_diagnostics_overflows: load(&self.frame_ring_diagnostics_overflows),
            vault_overflows: load(&self.vault_overflows),
            plan_generation_conflicts: load(&self.plan_generation_conflicts),
            plan_retire_overflows: load(&self.plan_retire_overflows),
            chunk_plan_retire_overflows: load(&self.chunk_plan_retire_overflows),
            physical_calls: load(&self.physical_calls),
            notes_released: load(&self.notes_released),
            notes_chased: load(&self.notes_chased),
            chase_overflows: load(&self.chase_overflows),
            ledger_overflows: load(&self.ledger_overflows),
            stale_epoch_controls: load(&self.stale_epoch_controls),
            event_merge_truncated: load(&self.event_merge_truncated),
            event_merge_ordering_overflow: load(&self.event_merge_ordering_overflow),
            event_merge_fail_safe_sacrificed: load(&self.event_merge_fail_safe_sacrificed),
            param_capability_invalidated_through: load(&self.param_capability_invalidated_through),
            stale_param_events: load(&self.stale_param_events),
            param_stamp_conflicts: load(&self.param_stamp_conflicts),
            param_stamp_overflows: load(&self.param_stamp_overflows),
            chunk_calls: load(&self.chunk_calls),
            chunk_calls_rejected: load(&self.chunk_calls_rejected),
            chunk_vault_overflows: load(&self.chunk_vault_overflows),
            chunk_stale_segments: load(&self.chunk_stale_segments),
            chunk_unsupported_domain_segments: load(&self.chunk_unsupported_domain_segments),
            chunk_unsupported_law_segments: load(&self.chunk_unsupported_law_segments),
            chunk_unrepresentable_segments: load(&self.chunk_unrepresentable_segments),
            chunk_degenerate_segments: load(&self.chunk_degenerate_segments),
            chunk_unmaterializable_segments: load(&self.chunk_unmaterializable_segments),
            chunk_capacity_dropped_segments: load(&self.chunk_capacity_dropped_segments),
            chunk_values_skipped: load(&self.chunk_values_skipped),
            input: InputStageCounters {
                mapped: load(&self.input_mapped),
                delivered: load(&self.input_delivered),
                late: load(&self.input_late),
                rejected: load(&self.input_rejected),
                anchor_rejected: load(&self.input_anchor_rejected),
                dropped_backend: load(&self.input_dropped_backend),
                unsupported_backend: load(&self.input_unsupported_backend),
                dropped_capacity: load(&self.input_dropped_capacity),
            },
        }
    }
}

#[derive(Copy, Clone)]
pub(crate) enum Counter {
    UndeliverableSpan,
    EndpointError,
    EventScratchOverflow,
    ControlOverflow,
    ReportOverflow,
    OutcomeOverflow,
    TransportDiagnosticsOverflow,
    FrameRingDiagnosticsOverflow,
    VaultOverflow,
    /// A plan install reused a retained generation with a different `Arc`.
    PlanGenerationConflict,
    /// A rejected plan `Arc` could not be handed to the retirement
    /// channel and was leaked — counted saturation, never an RT drop.
    PlanRetireOverflow,
    /// Same signal for the chunk-plan retirement channel.
    ChunkPlanRetireOverflow,
    PhysicalCall,
    NotesReleased,
    NotesChased,
    ChaseOverflow,
    LedgerOverflow,
    EventMergeTruncated,
    EventMergeOrderingOverflow,
    EventMergeFailSafeSacrificed,
    StaleEpochControl,
    StaleParamEvent,
    ParamStampConflict,
    ParamStampOverflow,
    ChunkCalls,
    ChunkCallRejected,
    ChunkVaultOverflow,
    ChunkStaleSegments,
    ChunkUnsupportedDomainSegments,
    ChunkUnsupportedLawSegments,
    ChunkUnrepresentableSegments,
    ChunkDegenerateSegments,
    ChunkUnmaterializableSegments,
    ChunkCapacityDroppedSegments,
    ChunkValuesSkipped,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_input_mirrors_whole_counters_including_unsupported() {
        let status = NodeStatus::default();
        let counters = InputStageCounters {
            mapped: 1,
            delivered: 2,
            late: 3,
            rejected: 4,
            anchor_rejected: 2,
            dropped_backend: 5,
            unsupported_backend: 6,
            dropped_capacity: 7,
        };
        status.set_input(counters);
        // Absolute stores, not deltas — the stage is the authority.
        status.set_input(counters);
        assert_eq!(status.snapshot().input, counters);
    }
}
