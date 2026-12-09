//! Versioned, fixed-size observation contract for host-owned
//! frame-indexed PCM rings.
//!
//! The contract exposes stream coordinates, span geometry, coverage
//! classification and counters only. It deliberately carries neither PCM
//! sample contents nor positive-output/capability/attestation promotion
//! rationale. Version `1` is additive: later versions may append fields or
//! variants, never reinterpret existing ones. Public data structs in this
//! module are `#[non_exhaustive]`, so downstream consumers cannot depend on
//! exhaustive struct literals or patterns when fields are appended.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Frame-ring diagnostics record contract version 1.
pub const FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1: u16 = 1;

/// Non-RT control for the opt-in frame-ring diagnostics observer.
///
/// Cloning the control shares the same atomic flag. Configure it at an
/// attach/prepare/session boundary; the RT side performs one relaxed load
/// per processing call and constructs no observation while disabled. The
/// host mints a fresh disabled control at every endpoint attach checkout,
/// so clones retained from a prior attach cannot enable a reused RT leg
/// under a later endpoint identity.
#[derive(Clone, Debug)]
pub struct FrameRingDiagnosticsControl {
    enabled: Arc<AtomicU8>,
}

impl Default for FrameRingDiagnosticsControl {
    fn default() -> Self {
        Self {
            enabled: Arc::new(AtomicU8::new(0)),
        }
    }
}

impl FrameRingDiagnosticsControl {
    /// Creates a disabled control.
    ///
    /// **RT contract:** non-RT — allocates the shared atomic.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Enables or disables the observer. Intended for a non-RT control
    /// boundary; the operation itself is only one relaxed atomic store.
    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(u8::from(enabled), Ordering::Relaxed);
    }

    /// Whether the observer is enabled.
    ///
    /// **RT contract:** RT-suitable — one relaxed atomic load.
    #[must_use]
    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed) != 0
    }
}

/// Per-frame coverage totals for one output source span.
///
/// The categories are mutually exclusive for a classified span, so their
/// sum is at most `output_source_frames`. `warmup_frames` is used when the
/// fixed-latency source span does not yet exist in stream coordinates.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameRingCoverage {
    /// Frames carrying the exact validated ring tag.
    pub validated_frames: u32,
    /// Frames carrying the exact provisional ring tag.
    pub provisional_frames: u32,
    /// Frames with no ring occupant and no matching invalidation record.
    pub missing_frames: u32,
    /// Frames whose occupant names an older absolute frame.
    pub stale_frames: u32,
    /// Frames whose occupant names a different newer/wrapped absolute frame.
    pub mismatched_frames: u32,
    /// Frames invalidated after late or failed completion classification.
    pub invalidated_frames: u32,
    /// Frames before the fixed-latency source span exists.
    pub warmup_frames: u32,
}

impl FrameRingCoverage {
    /// Total classified frames in the span.
    ///
    /// **RT contract:** RT-suitable — fixed arithmetic.
    #[must_use]
    pub const fn classified_frames(self) -> u32 {
        self.validated_frames
            + self.provisional_frames
            + self.missing_frames
            + self.stale_frames
            + self.mismatched_frames
            + self.invalidated_frames
            + self.warmup_frames
    }
}

/// Completion classification observed for the physical horizon relevant
/// to one output call.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameRingCompletionObservation {
    /// No physical completion was applicable (for example latency warmup).
    #[default]
    NotApplicable,
    /// No retained metadata entry was observed.
    Missing,
    /// Metadata exists but no completion has been classified yet.
    Pending,
    /// Completion was observed before its output turn and is retained.
    Held,
    /// Completion was observed at its output turn.
    Completed,
    /// The child result was marked failed.
    ResultFailed,
    /// Completion arrived after its output turn.
    Late,
    /// Completion belongs to a stale activation generation.
    StaleGeneration,
    /// The corresponding submit never entered the child queue.
    SubmitDropped,
}

/// Reader-side transpose publication classification for the physical
/// horizon relevant to one output call.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameRingTransposeObservation {
    /// No transpose publication was applicable or observed yet.
    #[default]
    NotApplicable,
    /// The reader published the transposed block into the ring.
    Published,
    /// The reader did not publish a contiguous output block.
    NotPublished,
    /// The transposed block shape did not fit the ring contract.
    RejectedShape,
    /// Publication would overwrite a live or newer ring occupant.
    RejectedOverwrite,
    /// The completion result did not authorize publication.
    RejectedResult,
    /// The block's absolute frame span was not publishable.
    RejectedSpan,
}

/// Whole-span output classification for one diagnostics record.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum FrameRingOutputObservation {
    /// No output source span was applicable.
    #[default]
    NotApplicable,
    /// Every frame in the source span was exactly validated.
    Validated,
    /// The output fell inside fixed-latency warmup.
    Warmup,
    /// The submit for the physical horizon was dropped.
    SubmitDropped,
    /// Production input was rejected before authoritative placement.
    ProductionRejected,
    /// At least one exact provisional frame was present.
    Provisional,
    /// At least one frame was invalidated.
    Invalidated,
    /// No validated/provisional/invalidated evidence was present.
    Missing,
    /// Stale or newer/wrapped occupants conflicted with the source span.
    StaleOrMismatched,
    /// The span mixed multiple coverage states.
    Mixed,
}

/// Host-observed state for one frame-indexed physical call.
///
/// All fields use the host-owned audio-stream frame coordinate of the
/// activation generation; none is a musical transport position.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameRingCallObservation {
    /// Activation/reactivation generation of the armed ring.
    pub activation_generation: u64,
    /// Monotone host physical block index for this call.
    pub physical_block_index: u64,
    /// Host stream cursor before this production call.
    pub stream_cursor_before: u64,
    /// Host stream cursor after the production submit decision.
    pub stream_cursor_after: u64,
    /// Start of the production input span.
    pub production_input_start: u64,
    /// Length of the production input span.
    pub production_input_frames: u32,
    /// Start of the fixed-latency plugin-output source span.
    pub output_source_start: u64,
    /// Length of the output source span.
    pub output_source_frames: u32,
    /// Fixed frame latency `L`.
    pub fixed_latency_frames: u64,
    /// Ring capacity `C` in frames.
    pub ring_capacity_frames: u64,
    /// Wire sequence expected at the physical output horizon, or zero when
    /// latency warmup means no horizon exists yet.
    pub expected_sequence: u64,
    /// Coverage totals over the output source span.
    pub coverage: FrameRingCoverage,
    /// Completion classification for the physical horizon.
    pub completion: FrameRingCompletionObservation,
    /// Wire sequence of the latest completion element drained during this
    /// physical call, or zero when no completion element was drained.
    /// This is diagnostic ordering evidence only; it is not necessarily the
    /// physical horizon sequence.
    pub drained_completion_sequence: u64,
    /// Classification assigned to `drained_completion_sequence`, or
    /// `NotApplicable` when no completion element was drained. Unlike
    /// `completion`, this field can expose a future completion while it is
    /// still `Held` for strict ordering.
    pub drained_completion: FrameRingCompletionObservation,
    /// Reader transpose classification for the physical horizon.
    pub transpose: FrameRingTransposeObservation,
    /// Whole-span output classification.
    pub output: FrameRingOutputObservation,
    /// Cumulative ring tag promotion spans observed by the host RT leg.
    pub promotions_total: u64,
    /// Cumulative invalidation spans observed by the host RT leg.
    pub invalidations_total: u64,
    /// Cumulative submit drops observed by the host RT leg.
    pub submit_drops_total: u64,
    /// Cumulative frame-indexed output fallbacks observed by the host RT leg.
    pub fallbacks_total: u64,
}

/// Endpoint/instance identity copied from the host detach token.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameRingEndpointIdentity {
    /// Whether the identity fields name a retained endpoint attach.
    pub present: bool,
    /// Host-run discriminator.
    pub host_run: u64,
    /// Host endpoint slot.
    pub endpoint_slot: u32,
    /// Plugin instance generation.
    pub instance_generation: u16,
    /// Endpoint attach sequence.
    pub attach_sequence: u64,
    /// Stable consumer graph node identifier, or zero while the attached
    /// endpoint has not been bound to a graph node. Bridge nodes receive
    /// this value at the canonical `PluginNodeFactory::insert` boundary.
    pub node_id: u64,
}

/// One versioned frame-ring diagnostics record.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct FrameRingDiagnosticsRecord {
    /// Contract version — currently
    /// [`FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1`].
    pub version: u16,
    /// Endpoint/instance identity.
    pub identity: FrameRingEndpointIdentity,
    /// Physical call clock epoch in the consumer engine's frame coordinate.
    pub physical_epoch: u64,
    /// Physical call start in the consumer engine's frame coordinate.
    pub physical_start: u64,
    /// Physical call length in frames.
    pub physical_frames: u32,
    /// Cumulative diagnostics records dropped by the bounded handoff before
    /// this record was enqueued.
    pub diagnostics_dropped_total: u64,
    /// Host-owned ring observation for this call.
    pub observation: FrameRingCallObservation,
}

/// Fixed bounded capacity of the RT-to-non-RT diagnostics handoff queue.
///
/// The queue is intentionally small enough for RT-side loss to be possible
/// under a stopped consumer; consumers must use the explicit loss counters
/// rather than inferring completeness from record contiguity.
pub const FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY: usize = 256;

/// Fixed maximum number of records returned by one non-RT drain batch.
pub const FRAME_RING_DIAGNOSTICS_BATCH_CAPACITY: usize = 32;

/// Bounded non-RT drain result for frame-ring diagnostics.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Default)]
pub struct FrameRingDiagnosticsBatch {
    /// Records drained in FIFO order.
    pub records: [FrameRingDiagnosticsRecord; FRAME_RING_DIAGNOSTICS_BATCH_CAPACITY],
    /// Number of valid entries in `records`.
    pub len: usize,
    /// Queue drops observed before this drain.
    pub dropped_before: u64,
    /// Queue drops observed after this drain.
    pub dropped_after: u64,
}

impl FrameRingDiagnosticsBatch {
    /// Valid records as a slice.
    #[must_use]
    pub fn as_slice(&self) -> &[FrameRingDiagnosticsRecord] {
        &self.records[..self.len]
    }

    /// Whether records were dropped before or during the period represented
    /// by this drain.
    #[must_use]
    pub const fn had_loss(self) -> bool {
        self.dropped_after != self.dropped_before || self.dropped_before != 0
    }
}
