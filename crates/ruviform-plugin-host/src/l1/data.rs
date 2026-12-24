//! The L1 shared-memory **data plane**: seq-partitioned doorbells,
//! lock-free in/out staging and the RT try-legs of the `process`
//! equivalent (`f0fccbd03243:docs/designs/plugin-l1-out-of-process.md` —
//! `RT caller ↔ SPSC ↔ driver/reader ↔ shm ↔ child`).
//!
//! ## Seq-space partition
//!
//! Command replies and block doorbells share the `u64` seq field of
//! `wire::Message::Reply`. To keep a `Reply` for a rejected `BlockIn`
//! from ever aliasing a command waiter, the host partitions the seq
//! space: command seqs come from the child-wide
//! `Shared::next_cmd_seq` (`0..`), and every `BlockIn` seq carries
//! [`BLOCK_SEQ_FLAG`] (`1 << 63`). The child
//! echoes the doorbell seq verbatim in `BlockDone` (success) or
//! `Reply{seq, Err}` (rejection — slot parse failure, lifecycle
//! rejection, plugin panic), so the reader demultiplexes on the flag
//! bit alone. `BlockDone` itself is a doorbell kind, but the flag is
//! still required on arrival — an unflagged `BlockDone` answers a
//! doorbell this host never rang and is a protocol violation.
//!
//! ## Staging (no shared control state in shm)
//!
//! The shm segment itself carries no control state — slot selection
//! is the doorbell `seq % D` under strict alternation. What the two
//! I/O threads and the RT caller exchange instead is [`Staging`]:
//! per-slot buffers made of plain atomics (samples as `f32` bit
//! patterns in `AtomicU32`, wire-byte regions as `AtomicU8`), shared
//! via `Arc` between the caller thread (writes `ins`), the driver
//! (reads `ins` into shm in-slots) and the reader (writes `outs`
//! from shm out-slots, read by the caller). Element accesses are
//! `Relaxed`: the cross-thread ordering edge is the SPSC channel —
//! `rtrb` publishes whatever was written before `try_push` to the
//! side that `try_pop`s the seq — plus the pipe doorbell fences
//! (atomic `fence` Release/Acquire) across the process boundary.
//! Nothing here locks, allocates or touches shm on the RT path.
//!
//! ## Host-owned frame metadata propagation
//!
//! rf#1206 frame-indexed metadata is host-internal only. The RT leg
//! owns the stream cursor and writes fixed-depth per-submit entries
//! into a shared atomic table before the doorbell seq can enter the
//! submit channel; the non-RT reader/registry side retrieves the same
//! host-owned entry by seq. The table is direct-indexed by
//! `seq % depth`, preallocated when the leg is minted, and never
//! appears in a wire payload or shm slot. Publication is fail-closed:
//! a slot overwrite first withdraws the old seq tag, writes the
//! bounded fields, then publishes the new seq with `Release`; readers
//! require an exact `Acquire` seq match. Completion/state mutations
//! remain single-writer RT-leg updates. This mechanism prepares the
//! impl-s3 reader/transpose retrieval path without switching the
//! legacy output copy path.
//!
//! ## Strict alternation
//!
//! Slot `i` may be reused for block `s` only after the child is done
//! with the previous occupant `s - D`. The RT leg enforces this
//! *producer-side*: `s` is staged and pushed only when the done for
//! the slot's last pushed seq was already observed on the result
//! channel (`cleared[i] >= last_pushed[i]`). Because every seq
//! yields exactly one completion element in seq order — a real
//! `BlockDone`/rejection, or the driver's synthesized
//! [`mark_failed`] for a dropped submit — and
//! `expected = seq - lookahead` with `D = lookahead + 1`, that gate
//! also guarantees the shm in-slot is free before the driver writes
//! it, and that `staging.outs[i]` still holds block `s`'s data — the
//! consume call for `s` happens before `s + D` is even submitted, so
//! no overwrite can interleave. The out-stage `seq` tag is the
//! belt-and-suspenders check for a misbehaving child.
//!
//! ## Pass-through
//!
//! Every failure of the block path resolves to the defined RT
//! rejection — `Ok(ProcessResult::CONTINUE)` with substituted
//! output, never a hang:
//!
//! | condition | output |
//! | --- | --- |
//! | mirror `Failed` | silence |
//! | mirror not `Processing` and not `Failed` | `Err(Lifecycle)` — a caller contract violation, not pass-through |
//! | dims/events over the wire bound | `Err(Ipc)` — the block is unrepresentable on the wire |
//! | slot still busy / submit channel full | `last_output` (silence if never received) |
//! | `seq - lookahead` underflow | silence (no `expected` exists yet) |
//! | expected result absent, or marked failed | `last_output` (silence if never received) |
//! | matched result | child output + `last_output` update, child's `ProcessResult` |

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

use ruviform_observability::Counter;
use ruviform_plugin_core::wire::{self, shm};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, EventList, FrameRingCallObservation, FrameRingCompletionObservation,
    FrameRingCoverage, FrameRingDiagnosticsControl, FrameRingOutputObservation,
    FrameRingTransposeObservation, HostError, HostInput, HostOutput, L1PcmDeliveryContract,
    LifecycleError, LifecycleEvent, LifecycleState, ProcessResult, ProcessStatus, TransportInfo,
};
use ruviform_rt::{Consumer, Producer, Retirer};

use super::capture::CaptureTracker;
use super::shm::{get_u32, get_u64, put_u32, put_u64};

/// A fallback result the endpoint can prove never had a plugin
/// process outcome.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessOutcomeSubstitution {
    /// A `Failed` observation, poisoned shared cell, or plugin panic
    /// converged the block to the endpoint's defined fallback.
    FailedConvergence,
    /// An activation arm violated the endpoint's attach bound. The
    /// control-side activation gate makes this unreachable in-protocol;
    /// the endpoint keeps it as the internal backstop rather than
    /// surfacing a wire error on the RT path.
    InvalidActivation,
    /// The L1 lookahead horizon has no completed block yet — the warm-up
    /// blocks before the first output can exist.
    LatencyWarmup,
    /// The block was never submitted to the child, so no child outcome
    /// can exist for it.
    SubmitDropped,
    /// The host or child excluded the expected instance block during a
    /// state operation. Its events were not delivered. A late child reply
    /// outside the observation horizon is still `Missing`.
    StateOperationInProgress,
}

/// A reason no trustworthy plugin process outcome was observed even
/// though the RT path still had to produce output.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessOutcomeUnobservability {
    /// No completion for the expected block was observed inside the
    /// RT lookahead horizon. The child may still complete it later;
    /// the fallback must not be read as the child's `Continue`.
    Missing,
    /// The completion for the expected block was a rejection/failure
    /// marker rather than a `ProcessResult`.
    Rejected,
    /// A completion arrived, but its staged outcome no longer matched
    /// the expected sequence, so the status/tail cannot be trusted.
    Mismatch,
}

/// How the `ProcessResult` returned for one endpoint call was obtained.
///
/// `Observed` is the only provenance that means the plugin or child
/// actually returned the result for that block. `Substituted` means the
/// host can prove no plugin outcome exists and generated the defined
/// fallback. `Unobservable` means no trustworthy plugin outcome was
/// observed; the accompanying result is still the fallback. In both
/// non-`Observed` cases the `ProcessResult` value is transport output
/// compensation, never evidence of a successful plugin render.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ProcessOutcomeProvenance {
    /// The plugin or child returned this exact `ProcessResult` for the
    /// block.
    Observed,
    /// The endpoint substituted the defined fallback for a block that
    /// provably has no plugin outcome.
    Substituted(ProcessOutcomeSubstitution),
    /// No trustworthy plugin outcome was observed for the block.
    Unobservable(ProcessOutcomeUnobservability),
}

/// One endpoint process outcome plus its provenance.
///
/// `result` keeps the legacy RT fallback vocabulary: callers of
/// [`crate::PluginEndpoint::process`] receive the same value without the
/// provenance. Only [`ProcessOutcomeProvenance::Observed`] licenses a
/// consumer to interpret `result.status` and `result.tail_frames` as the
/// plugin's own answer.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EndpointProcessOutcome {
    /// The legacy result value returned by [`crate::PluginEndpoint::process`].
    pub result: ProcessResult,
    /// Whether `result` was observed from the plugin/child or produced
    /// by the endpoint's bounded fallback semantics.
    pub provenance: ProcessOutcomeProvenance,
}

impl EndpointProcessOutcome {
    /// Creates an outcome from its parts.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(result: ProcessResult, provenance: ProcessOutcomeProvenance) -> Self {
        Self { result, provenance }
    }

    /// Creates an outcome the plugin/child actually returned.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn observed(result: ProcessResult) -> Self {
        Self::new(result, ProcessOutcomeProvenance::Observed)
    }

    /// Discards provenance and returns the legacy result value.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn into_result(self) -> ProcessResult {
        self.result
    }
}

/// An opaque token identifying one L1 endpoint attach.
///
/// The token is minted by `PluginHost::prepare_endpoint` before the RT leg
/// moves into the endpoint. It is fixed-length and `Copy`; consumers may
/// store and compare it, but must not interpret its fields as a versioning
/// contract. The host-run discriminator, slot, instance generation and
/// attach sequence together prevent a same-slot re-attach, a later instance
/// generation, or a foreign host from aliasing the receipt target.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EndpointDetachToken {
    host_run: u64,
    slot: u32,
    instance_generation: u16,
    attach_sequence: u64,
}

impl EndpointDetachToken {
    /// Creates a token inside the host boundary.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub(crate) const fn new(
        host_run: u64,
        slot: u32,
        instance_generation: u16,
        attach_sequence: u64,
    ) -> Self {
        Self {
            host_run,
            slot,
            instance_generation,
            attach_sequence,
        }
    }

    /// Creates a token from raw parts for negative oracle tests.
    ///
    /// This constructor is not a minting capability: every token is plain
    /// data, and the host decides whether the value names a retained attach.
    /// It is hidden because production consumers should only use tokens
    /// returned by endpoints or bridge controls.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[doc(hidden)]
    #[must_use]
    pub const fn from_parts(
        host_run: u64,
        slot: u32,
        instance_generation: u16,
        attach_sequence: u64,
    ) -> Self {
        Self::new(host_run, slot, instance_generation, attach_sequence)
    }

    /// Host-run discriminator inside the opaque token.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn host_run(self) -> u64 {
        self.host_run
    }

    /// Slot inside the opaque token.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// Instance generation inside the opaque token.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn instance_generation(self) -> u16 {
        self.instance_generation
    }

    /// Attach sequence inside the opaque token.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn attach_sequence(self) -> u64 {
        self.attach_sequence
    }
}

/// A proved detach failure for an L1 endpoint leg.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum EndpointDetachFailure {
    /// The instance generation was destroyed while the endpoint leg for this
    /// attach had not been accepted back by the host. A leg returned after
    /// that point is teardown residue, never success.
    DestroyedBeforeReturn,
}

/// A reason detach completion was not observed, without proving failure.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum EndpointDetachUnobservability {
    /// The endpoint is still detached or its leg return has not reached a
    /// bounded host-side drain. Later observation may still succeed.
    ReturnPending,
    /// The caller finalized the receipt before the host accepted the leg.
    /// This closes the observation window; it is not evidence that the leg
    /// never returned.
    FinalizedBeforeReturn,
}

/// A reason a token names no retained receipt.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum EndpointDetachUnknown {
    /// The token belongs to a different host run.
    ForeignToken,
    /// The token is not a retained attach receipt of this host.
    UnknownToken,
    /// The token was minted by this host but bounded retention evicted its
    /// receipt.
    Expired,
}

/// The typed result of one endpoint detach observation.
///
/// `Success` means the leg carrying the exact same attach token was accepted
/// by the host before the target instance generation was destroyed. It does
/// not mean merely that some endpoint object was dropped. `Failure` is a
/// proved negative outcome, `Unobserved` is an open or explicitly closed
/// observation window, and `Unknown` covers foreign, forged, never-minted and
/// evicted tokens. No non-`Success` variant may be read as success.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API policy.
#[non_exhaustive]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum EndpointDetachStatus {
    /// The exact attach leg was accepted before instance destruction.
    Success,
    /// The detach is known to have failed.
    Failure(EndpointDetachFailure),
    /// The host cannot yet or can no longer observe completion.
    Unobserved(EndpointDetachUnobservability),
    /// The token names no retained receipt of this host.
    Unknown(EndpointDetachUnknown),
}

/// One bounded detach receipt query result.
///
/// The receipt repeats the queried token so a consumer cannot accidentally
/// attribute the status to a different instance generation or attach.
///
/// **RT contract:** RT-suitable — `Copy` value type.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct EndpointDetachReceipt {
    /// The token this status answers for.
    pub token: EndpointDetachToken,
    /// The typed observation result.
    pub status: EndpointDetachStatus,
}

impl EndpointDetachReceipt {
    /// Creates a receipt from its parts.
    ///
    /// **RT contract:** RT-suitable — `const`, pure.
    #[must_use]
    pub const fn new(token: EndpointDetachToken, status: EndpointDetachStatus) -> Self {
        Self { token, status }
    }
}

/// High bit partitioning doorbell seqs from command seqs — see the
/// module docs. The child echoes it; the reader demultiplexes on it.
pub(crate) const BLOCK_SEQ_FLAG: u64 = 1 << 63;

/// Marks a result-channel element as "the block was rejected" (the
/// child answered a flagged `Reply{seq, Err}` instead of
/// `BlockDone`). It lives below [`BLOCK_SEQ_FLAG`]; the two never
/// collide because block counters use only the low 61 bits.
const RESULT_FAILED: u64 = 1 << 62;
/// The rejection was a deliberate state-operation exclusion, so the
/// child certainly did not call the plugin or apply its input events.
const RESULT_STATE_OPERATION: u64 = 1 << 61;

/// Strips both rejection flags from a result-channel element, keeping
/// the doorbell seq (with [`BLOCK_SEQ_FLAG`]) it was pushed for.
const SEQ_MASK: u64 = !(RESULT_FAILED | RESULT_STATE_OPERATION);

/// `true` when `seq` belongs to the doorbell space — the reader's
/// `Reply` demux and `BlockDone` legality check.
pub(crate) const fn is_block_seq(seq: u64) -> bool {
    seq & BLOCK_SEQ_FLAG != 0
}

/// A `submit`-channel element: the doorbell `seq` plus the
/// [`Staging::generation`] it was staged under. The driver drops a
/// submit whose generation is no longer the armed ring's — it can
/// only have been queued before a re-activation swapped the
/// instance's `InstShared::staging`, and serializing it would
/// doorbell the new ring's zeroed stage under a real seq. A dropped seq is still
/// completed: the driver synthesizes a [`mark_failed`] result onto
/// the result channel so the strict-alternation gate frees the
/// slot and the leg resolves the block as the defined pass-through
/// (an unanswered seq would wedge the slot — then the ring —
/// permanently).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Submit {
    /// The doorbell seq (carries [`BLOCK_SEQ_FLAG`]).
    pub(crate) seq: u64,
    /// [`Staging::generation`] of the ring the seq was staged under.
    pub(crate) generation: u64,
}

/// The driver-side stale-submit gate: a queued [`Submit`] may be
/// doorbell'd only while the armed ring is still the one it was
/// staged under. `None` means "drop it" — the seq never enters
/// `block_in_flight`, no `BlockIn` is written (so no shm in-slot
/// race exists), and the driver synthesizes a [`mark_failed`]
/// completion on the result channel: the RT leg resolves it as the
/// defined pass-through and the slot's alternation gate is freed.
pub(crate) fn armed_for(staging: Option<&Arc<Staging>>, submit: Submit) -> Option<Arc<Staging>> {
    match staging {
        Some(staging) if staging.generation == submit.generation => Some(Arc::clone(staging)),
        _ => None,
    }
}

/// The result-channel element for a rejected doorbell — the reader
/// pushes `mark_failed(seq)` when the child answered `BlockIn{seq}`
/// with a flagged `Reply{seq, Err}` instead of `BlockDone`.
pub(crate) const fn mark_failed(seq: u64) -> u64 {
    seq | RESULT_FAILED
}

/// A state-operation block rejection still completes the alternation
/// gate as failed, while preserving its stronger non-delivery proof.
pub(crate) const fn mark_state_operation(seq: u64) -> u64 {
    mark_failed(seq) | RESULT_STATE_OPERATION
}

const fn rejected_provenance(el: u64) -> ProcessOutcomeProvenance {
    if el & RESULT_STATE_OPERATION != 0 {
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::StateOperationInProgress)
    } else {
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Rejected)
    }
}

/// The wire `ProcessResult` status tags (same values the wire codec
/// uses) packed with `tail_frames` into one `u64` for the
/// cross-thread out-stage.
fn pack_result(result: ProcessResult) -> u64 {
    let tag = match result.status {
        ProcessStatus::Continue => 0_u64,
        ProcessStatus::Sleep => 1,
        // `#[non_exhaustive]` — anything beyond `Sleep` is the wire
        // `Error` tag (decode rejects unassigned tags under the
        // current wire revision).
        _ => 2,
    };
    (tag << 32) | u64::from(result.tail_frames)
}

fn unpack_result(packed: u64) -> ProcessResult {
    let status = match packed >> 32 {
        0 => ProcessStatus::Continue,
        1 => ProcessStatus::Sleep,
        _ => ProcessStatus::Error,
    };
    ProcessResult::new(
        status,
        u32::try_from(packed & u64::from(u32::MAX)).unwrap_or(u32::MAX),
    )
}

/// `LifecycleState` as a plain `u8` for the atomic RT-side mirror —
/// the const-cheap snapshot the design's `process` flow inspects
/// instead of locking the shared mutex.
pub(crate) fn mirror_encode(state: LifecycleState) -> u8 {
    match state {
        LifecycleState::Created => 0,
        LifecycleState::Initialized => 1,
        LifecycleState::Activated => 2,
        LifecycleState::Processing => 3,
        LifecycleState::Destroyed => 5,
        // `#[non_exhaustive]` — `Failed` and any newer state are
        // conservatively terminal on the RT leg (fail closed).
        _ => 4,
    }
}

/// The inverse of [`mirror_encode`]; out-of-range decodes `Failed`
/// (fail closed).
pub(crate) fn mirror_decode(value: u8) -> LifecycleState {
    match value {
        0 => LifecycleState::Created,
        1 => LifecycleState::Initialized,
        2 => LifecycleState::Activated,
        3 => LifecycleState::Processing,
        5 => LifecycleState::Destroyed,
        _ => LifecycleState::Failed,
    }
}

/// One in-slot's cross-thread staging: the caller thread writes, the
/// driver reads. All fields are atomics so the handoff needs no lock
/// and no `unsafe`; ordering comes from the submit channel's
/// release/acquire edge, not the per-element order here.
pub(crate) struct InStage {
    pub(crate) frames: AtomicU32,
    pub(crate) channels: AtomicU32,
    pub(crate) event_count: AtomicU32,
    pub(crate) flags: AtomicU32,
    /// The wire-encoded transport record ([`shm::TRANSPORT_LEN`]
    /// bytes, zero-padded) — staged when `flags & FLAG_TRANSPORT`.
    pub(crate) transport: Vec<AtomicU8>,
    /// Wire-encoded `Event` records, `event_count` of them at stride
    /// [`shm::EVENT_WIRE_SIZE`].
    pub(crate) events: Vec<AtomicU8>,
    /// Planar `f32` bit patterns, channel stride
    /// [`Staging::frame_capacity`].
    pub(crate) samples: Vec<AtomicU32>,
}

/// One out-slot's cross-thread staging: the reader writes on
/// `BlockDone`, the RT caller reads on a matching `expected` seq.
/// `seq` is written last with `Release` and checked before the
/// copy — a mismatch means the slot no longer holds the consumed
/// block's data (misbehaving child / overwritten staging).
pub(crate) struct OutStage {
    pub(crate) seq: AtomicU64,
    pub(crate) frames: AtomicU32,
    pub(crate) channels: AtomicU32,
    /// `pack_result` of the `BlockDone`'s `ProcessResult`.
    pub(crate) result: AtomicU64,
    /// Planar `f32` bit patterns, channel stride
    /// [`Staging::frame_capacity`].
    pub(crate) samples: Vec<AtomicU32>,
}

/// Reader-side transpose outcome retained in host metadata for
/// diagnostics. This classification is observational only; the ring's
/// positive-output authority remains its exact validated tags.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum FrameTransposeOutcome {
    #[default]
    None = 0,
    Published = 1,
    NotPublished = 2,
    RejectedShape = 3,
    RejectedOverwrite = 4,
    RejectedResult = 5,
    RejectedSpan = 6,
}

impl FrameTransposeOutcome {
    #[cfg(test)]
    pub(crate) const fn published(self) -> bool {
        matches!(self, Self::Published)
    }
}

fn transpose_outcome_decode(value: u32) -> FrameTransposeOutcome {
    match value {
        1 => FrameTransposeOutcome::Published,
        2 => FrameTransposeOutcome::NotPublished,
        3 => FrameTransposeOutcome::RejectedShape,
        4 => FrameTransposeOutcome::RejectedOverwrite,
        5 => FrameTransposeOutcome::RejectedResult,
        6 => FrameTransposeOutcome::RejectedSpan,
        _ => FrameTransposeOutcome::None,
    }
}

/// Host-owned frame-addressable plugin-output storage for the
/// crate-internal frame-indexed data plane. The logical ring capacity
/// is the freeze algebra `C = D × M`; frames are indexed by absolute
/// source stream frame modulo that capacity, never by physical block
/// ordinal. Samples are planar with a conservative fixed
/// `WIRE_MAX_CHANNELS` stride because `ProcessConfig` carries no
/// activation channel count. The allocation happens with the rest of
/// [`Staging`] outside the RT path.
///
/// Publication is single-writer (the reader thread) and read lock-free
/// by the RT leg. The writer first rejects a stale/duplicate overwrite
/// by scanning the bounded frame tags, writes every channel plane for
/// the block span, and only then publishes each absolute frame tag
/// with `Release` as provisional occupants. A frame's samples are
/// immutable while its exact tag is published: wraparound replacement is
/// the only overwrite and the `C = L + M` algebra places it after the
/// replaced frame left every possible output source window. The RT
/// ordering horizon promotes only contributor spans whose completion it
/// classifies `Completed`; readers require the exact validated `Acquire`
/// tag, so partially transposed blocks, stale occupants, and
/// pending/held/late contributor data fail closed instead of becoming
/// positive output.
pub(crate) struct FrameOutputRing {
    /// Logical frame capacity `C = D × M`.
    pub(crate) capacity_frames: usize,
    /// Activated maximum block length `M`.
    pub(crate) max_block_frames: usize,
    channel_stride: usize,
    samples: Vec<AtomicU32>,
    tags: Vec<AtomicU64>,
    /// Diagnostics-only exact-frame invalidation tombstones (`frame + 1`).
    /// Ring validity remains the tag word above; this shadow only lets the
    /// observer distinguish an invalidated exact span from never-published
    /// absence without changing product behavior.
    diagnostic_invalidated: Vec<AtomicU64>,
}

impl FrameOutputRing {
    fn new(depth: u32, max_frames: u32) -> Self {
        let capacity_frames = depth.max(1) as usize * max_frames as usize;
        let channel_stride = wire::WIRE_MAX_CHANNELS as usize;
        Self {
            capacity_frames,
            max_block_frames: max_frames as usize,
            channel_stride,
            samples: (0..capacity_frames * channel_stride)
                .map(|_| AtomicU32::new(0))
                .collect(),
            tags: (0..capacity_frames).map(|_| AtomicU64::new(0)).collect(),
            diagnostic_invalidated: (0..capacity_frames).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    fn offset(&self, absolute_frame: u64) -> usize {
        usize::try_from(absolute_frame % self.capacity_frames as u64)
            .expect("ring offset always fits usize")
    }

    /// Even nonzero provisional tag for one absolute frame. Bit 0 is
    /// the completion-validation bit; zero remains the empty tag. If the
    /// stream ever reaches the representational limit the transpose
    /// fails closed instead of aliasing a wrapped occupant.
    fn provisional_tag(absolute_frame: u64) -> Option<u64> {
        absolute_frame.checked_add(1)?.checked_shl(1)
    }

    fn validated_tag(absolute_frame: u64) -> Option<u64> {
        Self::provisional_tag(absolute_frame).map(|tag| tag | 1)
    }

    fn tag_frame(tag: u64) -> Option<u64> {
        if tag == 0 {
            return None;
        }
        ((tag & !1) >> 1).checked_sub(1)
    }

    /// Bounded single-tag classification used only by the opt-in
    /// diagnostics observer. Positive output still uses `frame_valid`;
    /// this method never changes ring semantics.
    fn diagnostics_tag_state(&self, absolute_frame: u64) -> FrameRingTagState {
        let offset = self.offset(absolute_frame);
        let tag = self.tags[offset].load(Ordering::Acquire);
        if tag == 0 {
            return FrameRingTagState::Missing;
        }
        if Self::validated_tag(absolute_frame) == Some(tag) {
            return FrameRingTagState::Validated;
        }
        if Self::provisional_tag(absolute_frame) == Some(tag) {
            return FrameRingTagState::Provisional;
        }
        match Self::tag_frame(tag) {
            Some(occupant) if occupant < absolute_frame => FrameRingTagState::Stale,
            Some(_) => FrameRingTagState::Mismatched,
            None => FrameRingTagState::Missing,
        }
    }

    /// Positive validity requires both the exact absolute frame occupant
    /// and promotion by the RT ordering horizon. A reader-transposed but
    /// still pending/held/late completion is only provisional and never
    /// satisfies this predicate.
    fn frame_valid(&self, absolute_frame: u64) -> bool {
        let offset = self.offset(absolute_frame);
        Self::validated_tag(absolute_frame)
            .is_some_and(|expected| self.tags[offset].load(Ordering::Acquire) == expected)
    }

    #[cfg(test)]
    fn frame_provisional(&self, absolute_frame: u64) -> bool {
        let offset = self.offset(absolute_frame);
        Self::provisional_tag(absolute_frame)
            .is_some_and(|expected| self.tags[offset].load(Ordering::Acquire) == expected)
    }

    fn diagnostics_invalidated(&self, absolute_frame: u64) -> bool {
        let offset = self.offset(absolute_frame);
        absolute_frame.checked_add(1).is_some_and(|marker| {
            self.diagnostic_invalidated[offset].load(Ordering::Acquire) == marker
        })
    }

    fn note_invalidated_frame(&self, absolute_frame: u64) {
        let offset = self.offset(absolute_frame);
        if let Some(marker) = absolute_frame.checked_add(1) {
            self.diagnostic_invalidated[offset].store(marker, Ordering::Release);
        }
    }

    fn clear_invalidated_frame(&self, absolute_frame: u64) {
        let offset = self.offset(absolute_frame);
        self.diagnostic_invalidated[offset].store(0, Ordering::Relaxed);
    }

    fn sample(&self, channel: usize, absolute_frame: u64) -> f32 {
        let offset = self.offset(absolute_frame);
        f32::from_bits(
            self.samples[channel * self.capacity_frames + offset].load(Ordering::Relaxed),
        )
    }

    /// Whether publishing `[start, start + len)` would overwrite a
    /// duplicate or newer occupant. Natural wraparound replacement of
    /// an older occupant is the only accepted overwrite.
    fn overwrite_conflict(&self, start: u64, len: usize) -> bool {
        for frame in start..start + len as u64 {
            let offset = self.offset(frame);
            let tag = self.tags[offset].load(Ordering::Acquire);
            if Self::tag_frame(tag).is_some_and(|occupant| occupant >= frame) {
                return true;
            }
        }
        false
    }

    fn write_sample(&self, channel: usize, absolute_frame: u64, bits: u32) {
        let offset = self.offset(absolute_frame);
        self.samples[channel * self.capacity_frames + offset].store(bits, Ordering::Relaxed);
    }

    fn publish_frame(&self, absolute_frame: u64) {
        let offset = self.offset(absolute_frame);
        self.clear_invalidated_frame(absolute_frame);
        if let Some(tag) = Self::provisional_tag(absolute_frame) {
            self.tags[offset].store(tag, Ordering::Release);
        }
    }

    /// Promotes one provisionally published frame after its completion
    /// is classified `Completed` by the strict RT ordering horizon.
    fn promote_frame(&self, absolute_frame: u64) {
        let offset = self.offset(absolute_frame);
        if let (Some(provisional), Some(validated)) = (
            Self::provisional_tag(absolute_frame),
            Self::validated_tag(absolute_frame),
        ) {
            let _ = self.tags[offset].compare_exchange(
                provisional,
                validated,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Bounded promotion of one metadata-described block span.
    fn promote_span(&self, start: u64, len: u32) {
        for frame in 0..len {
            self.promote_frame(start + u64::from(frame));
        }
    }

    /// Invalidates one exact frame occupant without erasing a newer
    /// wrapped occupant. The RT leg uses this when ordering classification
    /// proves that an already-transposed completion is non-positive.
    fn invalidate_frame(&self, absolute_frame: u64) {
        let offset = self.offset(absolute_frame);
        self.note_invalidated_frame(absolute_frame);
        let current = self.tags[offset].load(Ordering::Acquire);
        if Self::tag_frame(current) == Some(absolute_frame) {
            let _ =
                self.tags[offset].compare_exchange(current, 0, Ordering::AcqRel, Ordering::Acquire);
        }
    }

    /// Bounded invalidation of one metadata-described block span.
    fn invalidate_span(&self, start: u64, len: u32) {
        for frame in 0..len {
            self.invalidate_frame(start + u64::from(frame));
        }
    }
}

/// Crate-internal metadata-plane selection. `Disabled` is the
/// production legacy path; the frame-indexed mode is an explicit
/// host-internal gate, never inferred from block shape or test
/// configuration.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameMetadataMode {
    Disabled,
    FrameIndexedPcmV1,
}

impl From<L1PcmDeliveryContract> for FrameMetadataMode {
    fn from(contract: L1PcmDeliveryContract) -> Self {
        if matches!(contract, L1PcmDeliveryContract::FrameIndexedPcmV1) {
            Self::FrameIndexedPcmV1
        } else {
            // Legacy and unknown future contracts fail closed: they never
            // enable this crate-internal metadata mode implicitly.
            Self::Disabled
        }
    }
}

/// Why a production call cannot form positive frame-indexed
/// evidence. The physical legacy submission path is deliberately
/// unchanged in this slice; this classification is metadata only.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameProductionViolation {
    ZeroLength,
    BelowMinFrames,
    AboveMaxFrames,
    ChannelShape,
    GenerationMismatch,
    CursorOverflow,
    UnrepresentableBlock,
}

/// The submit-side disposition recorded for one bounded metadata
/// entry. `Submitted` means the doorbell entered the submit channel;
/// the drop causes are the existing strict-alternation budget
/// exhaustion paths.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameSubmitDisposition {
    Empty,
    Submitted,
    DroppedSlotBusy,
    DroppedSubmitChannelFull,
    StateCaptureExcluded,
}

/// Completion observation state for one submit metadata entry.
/// `Held` is an early completion preserved for ordering; `Completed`
/// is only assigned when the seq is extracted at its own horizon.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrameCompletionState {
    Empty,
    Pending,
    Held,
    Completed,
    ResultFailed,
    Late,
    StaleGeneration,
    SubmitDropped,
}

/// Host-owned metadata for one production/submission. The layout is
/// bounded by the impl-s0 completion-metadata budget; no wire or shm
/// payload field is derived from it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrameSubmitMetadata {
    pub(crate) seq: u64,
    pub(crate) stream_start_frame: u64,
    pub(crate) generation: u64,
    pub(crate) frame_length: u32,
    pub(crate) submit_disposition: FrameSubmitDisposition,
    pub(crate) completion_state: FrameCompletionState,
    pub(crate) production_violation: Option<FrameProductionViolation>,
    pub(crate) cutoff: bool,
    /// Completion classification retained for the immediately
    /// overwritten occupant of this slot (`seq - D`). The seq itself
    /// is derived from the current entry, so retention stays inside
    /// the 40-byte metadata budget while ring reuse can still
    /// distinguish a late completion from silence/absence.
    prior_completion_state: FrameCompletionState,
}

impl FrameSubmitMetadata {
    const fn empty() -> Self {
        Self {
            seq: 0,
            stream_start_frame: 0,
            generation: 0,
            frame_length: 0,
            submit_disposition: FrameSubmitDisposition::Empty,
            completion_state: FrameCompletionState::Empty,
            production_violation: None,
            cutoff: false,
            prior_completion_state: FrameCompletionState::Empty,
        }
    }
}

const _: () = assert!(
    size_of::<FrameSubmitMetadata>() as u128
        <= wire::FRAME_INDEXED_PCM_COMPLETION_METADATA_ENTRY_BYTES as u128
);

const DISP_SHIFT: u32 = 0;
const COMPLETION_SHIFT: u32 = 3;
const PRIOR_SHIFT: u32 = 6;
const VIOLATION_SHIFT: u32 = 9;
const CUTOFF_BIT: u32 = 1 << 13;

fn disposition_encode(value: FrameSubmitDisposition) -> u32 {
    match value {
        FrameSubmitDisposition::Empty => 0,
        FrameSubmitDisposition::Submitted => 1,
        FrameSubmitDisposition::DroppedSlotBusy => 2,
        FrameSubmitDisposition::DroppedSubmitChannelFull => 3,
        FrameSubmitDisposition::StateCaptureExcluded => 4,
    }
}

fn disposition_decode(value: u32) -> FrameSubmitDisposition {
    match value {
        1 => FrameSubmitDisposition::Submitted,
        2 => FrameSubmitDisposition::DroppedSlotBusy,
        3 => FrameSubmitDisposition::DroppedSubmitChannelFull,
        4 => FrameSubmitDisposition::StateCaptureExcluded,
        _ => FrameSubmitDisposition::Empty,
    }
}

fn completion_encode(value: FrameCompletionState) -> u32 {
    match value {
        FrameCompletionState::Empty => 0,
        FrameCompletionState::Pending => 1,
        FrameCompletionState::Held => 2,
        FrameCompletionState::Completed => 3,
        FrameCompletionState::ResultFailed => 4,
        FrameCompletionState::Late => 5,
        FrameCompletionState::StaleGeneration => 6,
        FrameCompletionState::SubmitDropped => 7,
    }
}

fn completion_decode(value: u32) -> FrameCompletionState {
    match value {
        1 => FrameCompletionState::Pending,
        2 => FrameCompletionState::Held,
        3 => FrameCompletionState::Completed,
        4 => FrameCompletionState::ResultFailed,
        5 => FrameCompletionState::Late,
        6 => FrameCompletionState::StaleGeneration,
        7 => FrameCompletionState::SubmitDropped,
        _ => FrameCompletionState::Empty,
    }
}

fn violation_encode(value: Option<FrameProductionViolation>) -> u32 {
    match value {
        None => 0,
        Some(FrameProductionViolation::ZeroLength) => 1,
        Some(FrameProductionViolation::BelowMinFrames) => 2,
        Some(FrameProductionViolation::AboveMaxFrames) => 3,
        Some(FrameProductionViolation::ChannelShape) => 4,
        Some(FrameProductionViolation::GenerationMismatch) => 5,
        Some(FrameProductionViolation::CursorOverflow) => 6,
        Some(FrameProductionViolation::UnrepresentableBlock) => 7,
    }
}

fn violation_decode(value: u32) -> Option<FrameProductionViolation> {
    match value {
        1 => Some(FrameProductionViolation::ZeroLength),
        2 => Some(FrameProductionViolation::BelowMinFrames),
        3 => Some(FrameProductionViolation::AboveMaxFrames),
        4 => Some(FrameProductionViolation::ChannelShape),
        5 => Some(FrameProductionViolation::GenerationMismatch),
        6 => Some(FrameProductionViolation::CursorOverflow),
        7 => Some(FrameProductionViolation::UnrepresentableBlock),
        _ => None,
    }
}

fn pack_state(metadata: FrameSubmitMetadata) -> u32 {
    (disposition_encode(metadata.submit_disposition) << DISP_SHIFT)
        | (completion_encode(metadata.completion_state) << COMPLETION_SHIFT)
        | (completion_encode(metadata.prior_completion_state) << PRIOR_SHIFT)
        | (violation_encode(metadata.production_violation) << VIOLATION_SHIFT)
        | if metadata.cutoff { CUTOFF_BIT } else { 0 }
}

fn update_state_bits(bits: u32, shift: u32, width: u32, value: u32) -> u32 {
    let mask = ((1 << width) - 1) << shift;
    (bits & !mask) | (value << shift)
}

/// Atomic storage for one host-owned frame metadata entry. `seq` is
/// the publication tag: all other fields are stored first and `seq`
/// last with `Release`; readers check `seq` with `Acquire` before a
/// snapshot. Completion-state updates are atomic word mutations by
/// the RT leg, the only writer of those fields.
struct FrameMetadataSlot {
    seq: AtomicU64,
    stream_start_frame: AtomicU64,
    generation: AtomicU64,
    frame_length: AtomicU32,
    state: AtomicU32,
    transpose_outcome: AtomicU32,
}

impl FrameMetadataSlot {
    const fn empty() -> Self {
        Self {
            seq: AtomicU64::new(0),
            stream_start_frame: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            frame_length: AtomicU32::new(0),
            state: AtomicU32::new(0),
            transpose_outcome: AtomicU32::new(0),
        }
    }

    fn snapshot(&self) -> FrameSubmitMetadata {
        let state = self.state.load(Ordering::Relaxed);
        FrameSubmitMetadata {
            seq: self.seq.load(Ordering::Acquire),
            stream_start_frame: self.stream_start_frame.load(Ordering::Relaxed),
            generation: self.generation.load(Ordering::Relaxed),
            frame_length: self.frame_length.load(Ordering::Relaxed),
            submit_disposition: disposition_decode((state >> DISP_SHIFT) & 0x7),
            completion_state: completion_decode((state >> COMPLETION_SHIFT) & 0x7),
            production_violation: violation_decode((state >> VIOLATION_SHIFT) & 0x7),
            cutoff: state & CUTOFF_BIT != 0,
            prior_completion_state: completion_decode((state >> PRIOR_SHIFT) & 0x7),
        }
    }

    fn store_submit(&self, metadata: FrameSubmitMetadata) {
        // Withdraw the previous occupant before overwriting any field:
        // a concurrent reader must fail closed as absent rather than
        // observe the old seq tag on new placement fields.
        self.seq.store(0, Ordering::Relaxed);
        self.stream_start_frame
            .store(metadata.stream_start_frame, Ordering::Relaxed);
        self.generation
            .store(metadata.generation, Ordering::Relaxed);
        self.frame_length
            .store(metadata.frame_length, Ordering::Relaxed);
        self.state.store(pack_state(metadata), Ordering::Relaxed);
        self.transpose_outcome.store(0, Ordering::Relaxed);
        self.seq.store(metadata.seq, Ordering::Release);
    }

    fn mutate_state(&self, mutate: impl Fn(u32) -> u32) {
        let bits = self.state.load(Ordering::Relaxed);
        self.state.store(mutate(bits), Ordering::Relaxed);
    }

    fn clear(&self) {
        self.seq.store(0, Ordering::Release);
        self.store_submit(FrameSubmitMetadata::empty());
    }
}

const _: () = assert!(
    size_of::<FrameMetadataSlot>() as u128
        <= wire::FRAME_INDEXED_PCM_COMPLETION_METADATA_ENTRY_BYTES as u128
);

/// Fixed-depth host-owned frame metadata table shared by the RT leg
/// and the non-RT reader side of the same instance. The table is
/// allocated once when the leg is minted (non-RT), never grows, and
/// is indexed directly by `seq % depth`; no wire or shm payload field
/// carries these coordinates.
pub(crate) struct FrameMetadataTable {
    entries: Vec<FrameMetadataSlot>,
    active: AtomicU8,
}

impl FrameMetadataTable {
    fn new(depth: u32) -> Self {
        Self {
            entries: (0..depth.max(1))
                .map(|_| FrameMetadataSlot::empty())
                .collect(),
            active: AtomicU8::new(0),
        }
    }

    fn set_active(&self, active: bool) {
        self.active.store(u8::from(active), Ordering::Release);
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire) != 0
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }

    fn slot_index(&self, seq: u64) -> usize {
        usize::try_from(seq % self.entries.len() as u64).expect("slot index always fits usize")
    }

    /// Reader/RT shared snapshot for exactly `seq`. A slot-reuse or
    /// stale-generation mismatch fails closed as `None`; callers must
    /// not treat absence as positive evidence.
    pub(crate) fn entry(&self, seq: u64) -> Option<FrameSubmitMetadata> {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        if entry.seq.load(Ordering::Acquire) != seq {
            return None;
        }
        let snapshot = entry.snapshot();
        // A concurrent slot reuse withdraws the seq tag before copying
        // any field. Re-checking after the snapshot keeps that race
        // fail-closed instead of returning mixed occupant fields.
        (snapshot.seq == seq && entry.seq.load(Ordering::Acquire) == seq).then_some(snapshot)
    }

    fn record_submit(&self, seq: u64, mut metadata: FrameSubmitMetadata) {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        let previous = entry.snapshot();
        let depth = self.entries.len() as u64;
        metadata.prior_completion_state = if previous.submit_disposition
            != FrameSubmitDisposition::Empty
            && previous.seq.checked_add(depth) == Some(seq)
        {
            previous.completion_state
        } else {
            FrameCompletionState::Empty
        };
        entry.store_submit(metadata);
    }

    fn update_submit_disposition(&self, seq: u64, disposition: FrameSubmitDisposition) {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        if entry.seq.load(Ordering::Acquire) != seq {
            return;
        }
        entry.mutate_state(|bits| {
            let bits = update_state_bits(bits, DISP_SHIFT, 3, disposition_encode(disposition));
            if disposition == FrameSubmitDisposition::Submitted {
                bits
            } else {
                update_state_bits(
                    bits,
                    COMPLETION_SHIFT,
                    3,
                    completion_encode(FrameCompletionState::SubmitDropped),
                )
            }
        });
    }

    fn note_completion(&self, seq: u64, failed: bool, expected: Option<u64>, generation: u64) {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        let depth = self.entries.len() as u64;
        let snapshot = entry.snapshot();
        if snapshot.seq != seq || snapshot.submit_disposition == FrameSubmitDisposition::Empty {
            if snapshot.submit_disposition != FrameSubmitDisposition::Empty
                && snapshot.seq.checked_sub(depth) == Some(seq)
                && snapshot.prior_completion_state == FrameCompletionState::Pending
            {
                let state = if failed {
                    FrameCompletionState::ResultFailed
                } else {
                    FrameCompletionState::Late
                };
                entry.mutate_state(|bits| {
                    update_state_bits(bits, PRIOR_SHIFT, 3, completion_encode(state))
                });
            }
            return;
        }
        let state = if snapshot.generation != generation {
            FrameCompletionState::StaleGeneration
        } else if snapshot.submit_disposition != FrameSubmitDisposition::Submitted {
            FrameCompletionState::SubmitDropped
        } else if failed {
            FrameCompletionState::ResultFailed
        } else if expected.is_some_and(|expected| seq < expected) {
            FrameCompletionState::Late
        } else if expected == Some(seq) {
            FrameCompletionState::Completed
        } else {
            FrameCompletionState::Held
        };
        entry.mutate_state(|bits| {
            update_state_bits(bits, COMPLETION_SHIFT, 3, completion_encode(state))
        });
    }

    pub(crate) fn note_transpose(&self, seq: u64, outcome: FrameTransposeOutcome) {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        if entry.seq.load(Ordering::Acquire) == seq {
            entry
                .transpose_outcome
                .store(outcome as u32, Ordering::Release);
        }
    }

    pub(crate) fn transpose_outcome(&self, seq: u64) -> FrameTransposeOutcome {
        let slot = self.slot_index(seq);
        let entry = &self.entries[slot];
        if entry.seq.load(Ordering::Acquire) == seq {
            transpose_outcome_decode(entry.transpose_outcome.load(Ordering::Acquire))
        } else {
            FrameTransposeOutcome::None
        }
    }

    fn reactivate(&self) {
        for entry in &self.entries {
            let snapshot = entry.snapshot();
            if snapshot.submit_disposition == FrameSubmitDisposition::Empty {
                continue;
            }
            entry.mutate_state(|bits| {
                let mut bits = bits | CUTOFF_BIT;
                for shift in [COMPLETION_SHIFT, PRIOR_SHIFT] {
                    let state = completion_decode((bits >> shift) & 0x7);
                    if matches!(
                        state,
                        FrameCompletionState::Pending | FrameCompletionState::Held
                    ) {
                        bits = update_state_bits(
                            bits,
                            shift,
                            3,
                            completion_encode(FrameCompletionState::StaleGeneration),
                        );
                    }
                }
                bits
            });
        }
    }

    fn clear(&self) {
        for entry in &self.entries {
            entry.clear();
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum FrameRingTagState {
    Validated,
    Provisional,
    Missing,
    Stale,
    Mismatched,
}

/// Positive output-call coordinates evaluated after result drain.
#[derive(Copy, Clone)]
struct FrameOutputCall {
    block_index: u64,
    output_start: u64,
    frames: u32,
    production_violation: Option<FrameProductionViolation>,
}

/// Bounded per-generation frame-coordinate state. The per-block
/// entries live in [`FrameMetadataTable`] so the RT leg and non-RT
/// reader share one authoritative host-owned copy; this plane keeps
/// only cursor/generation/violation scalars on the RT leg.
struct FrameIndexedPlane {
    stream_cursor: u64,
    generation: u64,
    violation_count: u64,
    last_violation: Option<FrameProductionViolation>,
}

impl FrameIndexedPlane {
    fn new(generation: u64) -> Self {
        Self {
            stream_cursor: 0,
            generation,
            violation_count: 0,
            last_violation: None,
        }
    }

    fn reactivate(&mut self, generation: u64) {
        self.stream_cursor = 0;
        self.generation = generation;
        self.violation_count = 0;
        self.last_violation = None;
    }

    fn note_violation(&mut self, violation: FrameProductionViolation) {
        self.violation_count = self.violation_count.saturating_add(1);
        self.last_violation = Some(violation);
    }
}

/// The per-activation staging ring: `depth` in/out slot stages.
/// Allocated once per successful `Activate` (non-RT) at
/// `max_frames × WIRE_MAX_CHANNELS` per slot — the channel count is
/// only known at `process` time, so the wire bound is the reserve.
pub(crate) struct Staging {
    /// Per-channel sample capacity of one slot (the activated
    /// `max_frames`).
    pub(crate) frame_capacity: usize,
    /// The activated `min_frames` — host-owned activation metadata
    /// used by the crate-internal frame-indexed plane. It is not a
    /// wire or shm payload field.
    pub(crate) min_frames: u32,
    /// Which ring generation this is — the host bumps it at every
    /// successful `Activate`. [`Submit`]s carry it so the driver can
    /// drop submissions queued before a re-activation swapped the
    /// ring (see [`armed_for`]).
    pub(crate) generation: u64,
    pub(crate) ins: Vec<InStage>,
    pub(crate) outs: Vec<OutStage>,
    /// Frame-addressable output storage, allocated with the ring even
    /// though only the explicit crate-internal frame-indexed mode reads
    /// it for output. Keeping ownership here ties the ring lifetime to
    /// the activation generation: a reactivated staging ring cannot
    /// expose the previous generation's samples or tags.
    pub(crate) frame_output: FrameOutputRing,
}

impl Staging {
    /// Allocates the ring — non-RT only (runs inside the `Activate`
    /// command path). `generation` is the host-side ring counter —
    /// see [`Staging::generation`].
    pub(crate) fn new(depth: u32, max_frames: u32, generation: u64) -> Self {
        let frame_capacity = max_frames as usize;
        let samples = frame_capacity * wire::WIRE_MAX_CHANNELS as usize;
        let events = wire::WIRE_MAX_EVENTS as usize * shm::EVENT_WIRE_SIZE;
        let atomics_u32 =
            |cap: usize| -> Vec<AtomicU32> { (0..cap).map(|_| AtomicU32::new(0)).collect() };
        let atomics_u8 =
            |cap: usize| -> Vec<AtomicU8> { (0..cap).map(|_| AtomicU8::new(0)).collect() };
        let ins = (0..depth)
            .map(|_| InStage {
                frames: AtomicU32::new(0),
                channels: AtomicU32::new(0),
                event_count: AtomicU32::new(0),
                flags: AtomicU32::new(0),
                transport: atomics_u8(shm::TRANSPORT_LEN),
                events: atomics_u8(events),
                samples: atomics_u32(samples),
            })
            .collect();
        let outs = (0..depth)
            .map(|_| OutStage {
                seq: AtomicU64::new(0),
                frames: AtomicU32::new(0),
                channels: AtomicU32::new(0),
                result: AtomicU64::new(pack_result(ProcessResult::CONTINUE)),
                samples: atomics_u32(samples),
            })
            .collect();
        Self {
            frame_capacity,
            min_frames: 1,
            generation,
            ins,
            outs,
            frame_output: FrameOutputRing::new(depth, max_frames),
        }
    }

    /// Allocates the ring with the activation frame contract —
    /// non-RT only. `min_frames` stays host-owned metadata; the
    /// wire/shm payload and child protocol are unchanged.
    pub(crate) fn new_with_frame_contract(
        depth: u32,
        min_frames: u32,
        max_frames: u32,
        generation: u64,
    ) -> Self {
        let mut staging = Self::new(depth, max_frames, generation);
        staging.min_frames = min_frames;
        staging
    }
}

/// The block shape + payload the RT caller hands one in-slot stage —
/// dims are validated once in [`RtLeg::process`] and bundled so the
/// staging writer stays under the argument-count limit.
struct BlockData<'a> {
    frames: u32,
    channels: u32,
    events: EventList<'a>,
    transport: Option<TransportInfo>,
    inputs: &'a [HostInput<'a>],
}

/// Serializes one staged in-slot into the shm slot record — the
/// driver's half of the data plane (non-RT). `slot` is the
/// `wire::shm`-layout byte region for `seq`; `stage` is the
/// `seq % depth` [`InStage`]. Mirrors the child's `write_out_slot`
/// byte for byte; unused regions (in-slot `result`, the transport
/// tail) are zero-filled.
pub(crate) fn write_in_slot(slot: &mut [u8], seq: u64, stage: &InStage, frame_capacity: usize) {
    put_u64(slot, shm::SLOT_OFF_SEQ, seq);
    let frames = stage.frames.load(Ordering::Relaxed);
    let channels = stage.channels.load(Ordering::Relaxed);
    let event_count = stage.event_count.load(Ordering::Relaxed);
    let flags = stage.flags.load(Ordering::Relaxed);
    put_u32(slot, shm::SLOT_OFF_FRAMES, frames);
    put_u32(slot, shm::SLOT_OFF_CHANNELS, channels);
    put_u32(slot, shm::SLOT_OFF_EVENT_COUNT, event_count);
    put_u32(slot, shm::SLOT_OFF_FLAGS, flags);
    for (i, b) in slot[shm::TRANSPORT_OFF..shm::TRANSPORT_OFF + shm::TRANSPORT_LEN]
        .iter_mut()
        .enumerate()
    {
        *b = stage.transport[i].load(Ordering::Relaxed);
    }
    // `result` is an out-slot field — zeroed here like the child's
    // zero-fill of unused regions.
    slot[shm::RESULT_OFF..shm::RESULT_OFF + shm::RESULT_LEN].fill(0);
    for record in 0..event_count as usize {
        let base = shm::EVENTS_OFF + record * shm::EVENT_WIRE_SIZE;
        for (j, b) in slot[base..base + shm::EVENT_WIRE_SIZE]
            .iter_mut()
            .enumerate()
        {
            *b = stage.events[record * shm::EVENT_WIRE_SIZE + j].load(Ordering::Relaxed);
        }
    }
    let frames = frames as usize;
    for channel in 0..channels as usize {
        let base = shm::SAMPLES_OFF + channel * shm::SAMPLE_STRIDE;
        for frame in 0..frames {
            let bits = stage.samples[channel * frame_capacity + frame].load(Ordering::Relaxed);
            slot[base + frame * 4..base + frame * 4 + 4].copy_from_slice(&bits.to_le_bytes());
        }
    }
}

/// Deserializes one shm out-slot into the staged out-slot — the
/// reader's half (non-RT). Returns `false` — nothing is published —
/// when the slot's `seq` field does not echo the doorbell, or when
/// the child-published `frames`/`channels` exceed the activated
/// contract: `stage.samples` holds exactly `frame_capacity ×
/// WIRE_MAX_CHANNELS`, so `frames > frame_capacity` or
/// `channels > WIRE_MAX_CHANNELS` would index it out of bounds —
/// a protocol violation handled exactly like the seq mismatch (the
/// RT leg's seq-tag check fails closed → defined pass-through), not
/// a truncation case. On success the `seq` tag is stored last
/// (`Release`) so the RT side only ever reads a fully-published
/// stage.
pub(crate) fn read_out_slot(
    slot: &[u8],
    seq: u64,
    stage: &OutStage,
    frame_capacity: usize,
    result: ProcessResult,
) -> bool {
    let slot_seq = get_u64(slot, shm::SLOT_OFF_SEQ);
    if slot_seq != seq {
        return false;
    }
    // Reject dims beyond the activated contract — `frame_capacity`
    // is the activated `max_frames` (already ≤ `WIRE_MAX_FRAMES`),
    // so the bounds below keep the copy inside both the staging
    // buffer and the wire sample region. A child that reports dims
    // past the negotiated bounds is a protocol violation; withhold
    // the result rather than truncate it into a corrupted publish.
    let frames = get_u32(slot, shm::SLOT_OFF_FRAMES);
    let channels = get_u32(slot, shm::SLOT_OFF_CHANNELS);
    if frames as usize > frame_capacity || channels > wire::WIRE_MAX_CHANNELS {
        return false;
    }
    stage.frames.store(frames, Ordering::Relaxed);
    stage.channels.store(channels, Ordering::Relaxed);
    stage.result.store(pack_result(result), Ordering::Relaxed);
    for channel in 0..channels as usize {
        let base = shm::SAMPLES_OFF + channel * shm::SAMPLE_STRIDE;
        for frame in 0..frames as usize {
            let bytes: [u8; 4] = slot[base + frame * 4..base + frame * 4 + 4]
                .try_into()
                .expect("f32 sample is 4 bytes");
            stage.samples[channel * frame_capacity + frame]
                .store(u32::from_le_bytes(bytes), Ordering::Relaxed);
        }
    }
    // Publish last — the acquiring side checks this tag first.
    stage.seq.store(slot_seq, Ordering::Release);
    true
}

/// Transposes one validated contiguous child output block into the
/// host-owned frame-addressable ring. `stream_start_frame` and
/// `frame_length` are host-authored placement metadata; neither the
/// child nor the wire/shm payload supplies them. The transpose is
/// fail-closed: result errors, shape mismatches, impossible spans and
/// stale/duplicate overwrite attempts publish nothing. Channels the
/// child did not produce are written as silence across the fixed ring
/// stride so a later positive copy can never observe samples left by
/// an older wrapped occupant.
///
/// This runs on the non-RT reader thread. Its loops are bounded by
/// the activated frame/channel contract and it performs no allocation.
pub(crate) fn transpose_frame_output(
    stage: &OutStage,
    ring: &FrameOutputRing,
    stream_start_frame: u64,
    frame_length: u32,
    expected_channels: u32,
    frame_capacity: usize,
    result: ProcessResult,
) -> FrameTransposeOutcome {
    if matches!(result.status, ProcessStatus::Error) {
        return FrameTransposeOutcome::RejectedResult;
    }
    let frames = stage.frames.load(Ordering::Relaxed);
    let channels = stage.channels.load(Ordering::Relaxed);
    let len = frame_length as usize;
    let span_invalid = frame_length == 0
        || len > frame_capacity
        || len > ring.max_block_frames
        || stream_start_frame
            .checked_add(u64::from(frame_length))
            .is_none()
        || FrameOutputRing::provisional_tag(stream_start_frame + u64::from(frame_length) - 1)
            .is_none();
    if span_invalid {
        return FrameTransposeOutcome::RejectedSpan;
    }
    let shape_invalid = frames != frame_length
        || channels == 0
        || channels != expected_channels
        || channels as usize > ring.channel_stride;
    if shape_invalid {
        return FrameTransposeOutcome::RejectedShape;
    }
    if ring.overwrite_conflict(stream_start_frame, len) {
        return FrameTransposeOutcome::RejectedOverwrite;
    }

    for channel in 0..ring.channel_stride {
        let copy_channel = channel < channels as usize;
        let stage_base = channel * frame_capacity;
        for frame in 0..len {
            let bits = if copy_channel {
                stage.samples[stage_base + frame].load(Ordering::Relaxed)
            } else {
                0
            };
            ring.write_sample(channel, stream_start_frame + frame as u64, bits);
        }
    }
    // Samples for the whole block precede every tag. Each Release tag
    // is therefore the sole publication edge an RT reader can accept;
    // a partially transposed block still has unpublished frames and an
    // output window containing them fails closed as a whole.
    for frame in 0..len {
        ring.publish_frame(stream_start_frame + frame as u64);
    }
    FrameTransposeOutcome::Published
}

/// Wire-encode scratch capacity — sized so every encode `stage_in`
/// performs fits without a grow: an `Event` record encodes to
/// exactly [`shm::EVENT_WIRE_SIZE`] bytes and a `TransportInfo`
/// record is bounded by [`shm::TRANSPORT_LEN`] (the wire slot layout
/// already reserves `TRANSPORT_LEN` for it — see the `wire.rs`
/// `TRANSPORT_LEN >= 91` assertion). `stage_in` `clear()`s the
/// scratch before each encode, so `len` can never exceed
/// `capacity` and the `Vec` `push`/`extend` inside the codecs
/// provably never reallocate: the RT path is allocation-free by
/// construction, not just by observation.
const SCRATCH_CAP: usize = if shm::TRANSPORT_LEN > shm::EVENT_WIRE_SIZE {
    shm::TRANSPORT_LEN
} else {
    shm::EVENT_WIRE_SIZE
};

/// The leg-side writer halves of an audio instance's observability
/// counters (Issue #121) — `Clone` shares the cells the
/// `InstKind::Audio` arm owns, so a leg checked out to an endpoint
/// or restored after a ring swap keeps writing into the same
/// counters the non-RT query surface reads. The sixth counter
/// (`results_dropped`, the reader-side `push_result` `try_push`
/// failure) is not leg-side — the `InstShared` arm owns it.
///
/// **RT contract:** `increment` is a `Relaxed` `fetch_add` —
/// wait-free, no-alloc, bounded.
#[derive(Clone, Debug)]
pub(crate) struct RtLegCounters {
    /// Host-side state capture gate and exact receipt ledger for this mint.
    pub(crate) capture: Arc<CaptureTracker>,
    /// Blocks whose doorbell was accepted into the submit channel —
    /// paired with `dropped_submits`, this is the host-side audio
    /// callback activity oracle the non-RT monitor reads. It is not
    /// proof the child rendered anything.
    pub(crate) submitted_blocks: Counter,
    /// Blocks whose submit was dropped — a still-busy slot or a full
    /// submit channel (`try_push` failure); at most +1 per block
    /// because a busy slot never reaches `try_push`. The aggregate
    /// of the two cause counters below (Issue #895) — `dropped_submits`
    /// == `dropped_submits_slot_busy` + `dropped_submits_chan_full`
    /// holds by construction: every drop arm increments both this
    /// counter and its own cause.
    pub(crate) dropped_submits: Counter,
    /// Of [`RtLegCounters::dropped_submits`], the blocks whose slot
    /// was still busy — the strict-alternation gate returned before
    /// `try_push` was reached (Issue #895).
    pub(crate) dropped_submits_slot_busy: Counter,
    /// Of [`RtLegCounters::dropped_submits`], the blocks whose slot
    /// gate passed but `submit.try_push` failed on a full channel
    /// (Issue #895). Unreachable while the channel capacity equals
    /// `depth` — a full channel implies every slot busy — so this
    /// is the defensive arm that must stay zero; a nonzero read
    /// means the capacity/slot invariant broke.
    pub(crate) dropped_submits_chan_full: Counter,
    /// Blocks that produced substituted output — incremented inside
    /// [`RtLeg::pass_through`] so every caller (underrun, dropped
    /// submit, missing/failed result, endpoint arm anomaly) counts,
    /// warmup included.
    pub(crate) passthrough_submits: Counter,
    /// `RESULT_FAILED` elements first popped off the result channel
    /// — stale/held-bound elements count once at `try_pop`; a
    /// re-extraction from `held` adds nothing.
    pub(crate) results_failed_observed: Counter,
}

impl RtLegCounters {
    /// Fresh, unshared pairs — for test/harness legs with no
    /// `InstShared` owner to clone from. **Non-RT** (allocates the
    /// cells).
    #[cfg(test)]
    pub(crate) fn fresh() -> Self {
        let (submitted_blocks, _) = ruviform_observability::counter();
        let (dropped_submits, _) = ruviform_observability::counter();
        let (dropped_submits_slot_busy, _) = ruviform_observability::counter();
        let (dropped_submits_chan_full, _) = ruviform_observability::counter();
        let (passthrough_submits, _) = ruviform_observability::counter();
        let (results_failed_observed, _) = ruviform_observability::counter();
        Self {
            capture: Arc::new(CaptureTracker::default()),
            submitted_blocks,
            dropped_submits,
            dropped_submits_slot_busy,
            dropped_submits_chan_full,
            passthrough_submits,
            results_failed_observed,
        }
    }
}

/// The RT leg: the caller-thread end of the data plane. Holds the
/// `submit` producer / `result` consumer endpoints, the staging
/// `Arc`, the strict-alternation bookkeeping (`last_pushed`,
/// `cleared`), the early-result stash (`held`), the `last_output`
/// pass-through history and the reusable encode scratch — every
/// buffer preallocated at `new`/`arm`, so `process` never
/// allocates, locks, touches pipes or touches shm.
pub(crate) struct RtLeg {
    submit: Producer<Submit>,
    result: Consumer<u64>,
    staging: Option<Arc<Staging>>,
    /// `D` — the shm slot count, fixed at spawn as `lookahead + 1`.
    depth: u32,
    lookahead: u32,
    /// Monotone block counter (unflagged — the wire seq is
    /// `n | BLOCK_SEQ_FLAG`). Never resets across activations, so a
    /// stale in-flight reply can never alias a re-armed seq.
    next_block: u64,
    /// Last wire seq pushed per slot (`None` until first use) — the
    /// producer-side strict-alternation gate input.
    last_pushed: Vec<Option<u64>>,
    /// Last done wire seq observed per slot (drained results).
    cleared: Vec<u64>,
    /// Wire seqs popped early (`> expected`) kept for their turn —
    /// bounded by the channel capacity.
    held: Vec<u64>,
    /// `(frames, channels)` submitted per slot — the authoritative
    /// dims of the block a done seq answers.
    submit_dims: Vec<(u32, u32)>,
    /// Last submit disposition per slot — `(wire seq, non-delivery reason)`.
    /// The entry lives for at least `depth` blocks so the lookahead horizon
    /// distinguishes a gate-excluded block from a missing child completion.
    submit_states: Vec<Option<(u64, Option<ProcessOutcomeSubstitution>)>>,
    /// Explicit crate-internal metadata gate. `Disabled` leaves the
    /// legacy block-count path as the only externally visible behavior.
    frame_metadata_mode: FrameMetadataMode,
    /// Bounded frame-coordinate cursor/violation state, present only
    /// when the crate-internal mode is enabled outside the RT path.
    frame_indexed: Option<FrameIndexedPlane>,
    /// Shared fixed-depth per-submit metadata table. The allocation is
    /// part of leg construction (non-RT), so enabling the metadata mode
    /// and every RT use are bounded indexed atomic accesses only.
    frame_metadata: Arc<FrameMetadataTable>,
    /// Pass-through history: the last real output block received,
    /// channel-major at `frame_capacity` stride.
    last_output: Vec<f32>,
    frame_capacity: usize,
    last_frames: u32,
    last_channels: u32,
    have_output: bool,
    /// Reusable wire-encode scratch (one event record or one
    /// transport record at a time); capacity reserved at `new` to
    /// [`SCRATCH_CAP`] — ≥ the largest encode the wire format can
    /// emit — and never regrown on the RT path (see the constant).
    scratch: Vec<u8>,
    /// Opt-in observer control shared with the non-RT bridge control.
    frame_ring_diagnostics_control: FrameRingDiagnosticsControl,
    /// Latest fixed-size host observation. Rewritten only while the
    /// observer is enabled; cleared again when it is disabled.
    last_frame_ring_observation: Option<FrameRingCallObservation>,
    frame_ring_promotions_total: u64,
    frame_ring_invalidations_total: u64,
    frame_ring_submit_drops_total: u64,
    frame_ring_fallbacks_total: u64,
    /// Latest completion element classified by the bounded result drain in
    /// this physical call. Reset by every drain so a record can never alias
    /// ordering evidence from an earlier call.
    frame_ring_drained_completion: Option<(u64, FrameCompletionState)>,
    /// The leg-side counter writers — `Relaxed` increments only, so
    /// `process`/`pass_through`/`drain_to` stay wait-free and
    /// allocation-free.
    counters: RtLegCounters,
}

impl RtLeg {
    /// Builds the leg around the channel endpoints — non-RT only
    /// (allocates the bookkeeping buffers). `depth` is the shm slot
    /// count; the staging ring arrives via [`RtLeg::arm`] on
    /// `Activate`.
    pub(crate) fn new(
        depth: u32,
        lookahead: u32,
        submit: Producer<Submit>,
        result: Consumer<u64>,
        counters: RtLegCounters,
    ) -> Self {
        let depth = depth.max(1);
        let leg = Self {
            submit,
            result,
            staging: None,
            depth,
            lookahead,
            next_block: 0,
            last_pushed: vec![None; depth as usize],
            cleared: vec![0; depth as usize],
            held: Vec::with_capacity(depth as usize),
            submit_dims: vec![(0, 0); depth as usize],
            submit_states: vec![None; depth as usize],
            frame_metadata_mode: FrameMetadataMode::Disabled,
            frame_indexed: None,
            frame_metadata: Arc::new(FrameMetadataTable::new(depth)),
            last_output: Vec::new(),
            frame_capacity: 0,
            last_frames: 0,
            last_channels: 0,
            have_output: false,
            scratch: Vec::with_capacity(SCRATCH_CAP),
            frame_ring_diagnostics_control: FrameRingDiagnosticsControl::new(),
            last_frame_ring_observation: None,
            frame_ring_promotions_total: 0,
            frame_ring_invalidations_total: 0,
            frame_ring_submit_drops_total: 0,
            frame_ring_fallbacks_total: 0,
            frame_ring_drained_completion: None,
            counters,
        };
        // The encode bound the whole RT path relies on: every codec
        // output stays inside the preallocated capacity, so
        // `extend`/`push` can never reallocate inside `process`.
        debug_assert!(leg.scratch.capacity() >= SCRATCH_CAP);
        leg
    }

    /// Selects the crate-internal metadata mode. The fixed-depth entry
    /// table already exists, so this only resets bounded state; it is
    /// still attach/test setup rather than an RT-path operation.
    /// Production attach leaves the mode `Disabled` in impl-s2.
    pub(crate) fn set_frame_metadata_mode(&mut self, mode: FrameMetadataMode) {
        self.frame_metadata_mode = mode;
        match mode {
            FrameMetadataMode::Disabled => {
                self.frame_metadata.set_active(false);
                self.frame_indexed = None;
                self.frame_metadata.clear();
                self.last_frame_ring_observation = None;
            }
            FrameMetadataMode::FrameIndexedPcmV1 => {
                if self.frame_indexed.is_none() {
                    self.frame_metadata.clear();
                    self.frame_indexed = Some(FrameIndexedPlane::new(self.armed_generation()));
                    self.frame_metadata.set_active(true);
                }
            }
        }
    }

    /// Clones the shared host-owned metadata table for the non-RT
    /// driver/reader registry. This is instance setup plumbing only;
    /// no wire or shm payload is derived from it.
    pub(crate) fn frame_metadata_table(&self) -> Arc<FrameMetadataTable> {
        Arc::clone(&self.frame_metadata)
    }

    /// Records a caller/contract violation observed outside the data
    /// plane (for example the endpoint channel-shape pre-gate). This
    /// is bounded metadata only and does not alter the legacy error.
    pub(crate) fn note_frame_indexed_violation(&mut self, violation: FrameProductionViolation) {
        if let Some(plane) = &mut self.frame_indexed {
            plane.note_violation(violation);
        }
    }

    fn reactivate_frame_indexed(&mut self, generation: u64) {
        if let Some(plane) = &mut self.frame_indexed {
            self.frame_metadata.reactivate();
            self.last_frame_ring_observation = None;
            plane.reactivate(generation);
        }
    }

    fn record_frame_indexed_submit(
        &mut self,
        seq: u64,
        generation: u64,
        frame_length: u32,
        mut violation: Option<FrameProductionViolation>,
        submit_disposition: FrameSubmitDisposition,
    ) {
        let Some(plane) = &mut self.frame_indexed else {
            return;
        };
        let stream_start_frame = plane.stream_cursor;
        if violation.is_none() {
            if generation == plane.generation {
                if let Some(next) = plane.stream_cursor.checked_add(u64::from(frame_length)) {
                    plane.stream_cursor = next;
                } else {
                    violation = Some(FrameProductionViolation::CursorOverflow);
                    plane.note_violation(FrameProductionViolation::CursorOverflow);
                }
            } else {
                violation = Some(FrameProductionViolation::GenerationMismatch);
                plane.note_violation(FrameProductionViolation::GenerationMismatch);
            }
        }
        self.frame_metadata.record_submit(
            seq,
            FrameSubmitMetadata {
                seq,
                stream_start_frame,
                generation,
                frame_length,
                submit_disposition,
                completion_state: if submit_disposition == FrameSubmitDisposition::Submitted {
                    FrameCompletionState::Pending
                } else {
                    FrameCompletionState::SubmitDropped
                },
                production_violation: violation,
                cutoff: false,
                prior_completion_state: FrameCompletionState::Empty,
            },
        );
    }

    fn update_frame_indexed_submit_disposition(
        &mut self,
        seq: u64,
        submit_disposition: FrameSubmitDisposition,
    ) {
        if self.frame_indexed.is_some() {
            self.frame_metadata
                .update_submit_disposition(seq, submit_disposition);
        }
    }

    fn note_frame_indexed_completion(&mut self, seq: u64, failed: bool, expected: Option<u64>) {
        let Some(plane) = &self.frame_indexed else {
            return;
        };
        let prior_completion_state = self
            .frame_metadata
            .entry(seq)
            .map(|entry| entry.completion_state);
        self.frame_metadata
            .note_completion(seq, failed, expected, plane.generation);
        if let Some(entry) = self.frame_metadata.entry(seq) {
            self.frame_ring_drained_completion = Some((seq, entry.completion_state));
        }
        // Reader transpose happens before the completion can pass the
        // RT ordering horizon, so completion state is part of ring tag
        // validity. Exact-frame promotion/invalidation is bounded by the
        // activated `max_frames` in placement metadata and uses CAS so a
        // newer wrapped occupant is never erased or promoted by stale
        // completion bookkeeping.
        if let Some(entry) = self.frame_metadata.entry(seq)
            && let Some(staging) = &self.staging
        {
            match entry.completion_state {
                FrameCompletionState::Completed => {
                    staging
                        .frame_output
                        .promote_span(entry.stream_start_frame, entry.frame_length);
                    if prior_completion_state != Some(FrameCompletionState::Completed) {
                        self.frame_ring_promotions_total =
                            self.frame_ring_promotions_total.saturating_add(1);
                    }
                }
                FrameCompletionState::Late | FrameCompletionState::ResultFailed => {
                    staging
                        .frame_output
                        .invalidate_span(entry.stream_start_frame, entry.frame_length);
                    if prior_completion_state != Some(entry.completion_state) {
                        self.frame_ring_invalidations_total =
                            self.frame_ring_invalidations_total.saturating_add(1);
                    }
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn frame_metadata_mode(&self) -> FrameMetadataMode {
        self.frame_metadata_mode
    }

    #[cfg(test)]
    pub(crate) fn frame_indexed_stream_position(&self) -> Option<(u64, u64)> {
        self.frame_indexed
            .as_ref()
            .map(|plane| (plane.generation, plane.stream_cursor))
    }

    #[cfg(test)]
    pub(crate) fn frame_indexed_entry(&self, seq: u64) -> Option<FrameSubmitMetadata> {
        self.frame_indexed.as_ref()?;
        self.frame_metadata.entry(seq)
    }

    #[cfg(test)]
    pub(crate) fn frame_indexed_completion_state(&self, seq: u64) -> Option<FrameCompletionState> {
        self.frame_indexed.as_ref()?;
        let slot = usize::try_from(seq % u64::from(self.depth)).ok()?;
        let entry = self.frame_metadata.entry(seq);
        if let Some(entry) = entry
            && entry.submit_disposition != FrameSubmitDisposition::Empty
        {
            return Some(entry.completion_state);
        }
        // A reused slot retains only the previous occupant's terminal
        // classification. Read that bounded prior state directly from
        // the shared slot when exact-seq publication has advanced.
        let raw = self.frame_metadata.entries.get(slot)?;
        let snapshot = raw.snapshot();
        if snapshot.seq.checked_sub(u64::from(self.depth)) == Some(seq)
            && snapshot.prior_completion_state != FrameCompletionState::Empty
        {
            return Some(snapshot.prior_completion_state);
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn frame_indexed_violations(
        &self,
    ) -> Option<(u64, Option<FrameProductionViolation>)> {
        self.frame_indexed
            .as_ref()
            .map(|plane| (plane.violation_count, plane.last_violation))
    }

    #[cfg(test)]
    pub(crate) fn frame_indexed_completion_positive(&self, seq: u64) -> bool {
        let Some(plane) = &self.frame_indexed else {
            return false;
        };
        self.frame_metadata.entry(seq).is_some_and(|entry| {
            entry.generation == plane.generation
                && entry.submit_disposition == FrameSubmitDisposition::Submitted
                && entry.completion_state == FrameCompletionState::Completed
                && entry.production_violation.is_none()
                && !entry.cutoff
        })
    }

    /// Installs a fresh staging ring on a successful `Activate` —
    /// non-RT only (the command path). Re-activation swaps the ring
    /// and resets the per-slot gate and pass-through history;
    /// `next_block` stays monotone so a stale done can never alias a
    /// re-armed seq.
    pub(crate) fn arm(&mut self, staging: Arc<Staging>) {
        self.frame_capacity = staging.frame_capacity;
        let generation = staging.generation;
        self.last_output.clear();
        self.last_output.resize(
            staging.frame_capacity * wire::WIRE_MAX_CHANNELS as usize,
            0.0,
        );
        self.staging = Some(staging);
        self.reactivate_frame_indexed(generation);
        self.last_pushed.fill(None);
        self.cleared.fill(0);
        self.held.clear();
        self.submit_dims.fill((0, 0));
        self.submit_states.fill(None);
        self.last_frames = 0;
        self.last_channels = 0;
        self.have_output = false;
        self.counters.capture.arm(generation);
    }

    /// The endpoint-side ring swap — **RT-suitable** twin of
    /// [`RtLeg::arm`], called by `L1Endpoint`'s `process` drain for
    /// a newer-generation `Arc<Staging>` arriving on the arm
    /// channel. Unlike `arm` (the host-side `Activate` path), only
    /// the ring-binding state resets: `staging`/`frame_capacity`/
    /// the `last_output` contents/`last_frames`/`last_channels`/
    /// `have_output`. The displaced ring goes to `retirer` — a
    /// push onto the retire channel, so no `Staging` destructor
    /// runs on this thread.
    ///
    /// The seq-space bookkeeping (`last_pushed`/`cleared`/`held`/
    /// `submit_dims`/`submit_states`/`next_block`/`depth`/`lookahead`) **persists**
    /// across the swap: blocks submitted under the old ring can
    /// still be in flight, so the strict-alternation invariant
    /// `cleared[i] >= last_pushed[i] ⇒ slot i free` must not be
    /// lost, and a stale done must never alias a re-armed seq
    /// (`next_block` stays monotone as before).
    ///
    /// `last_output` is cleared and resized inside the capacity
    /// `L1Instance::prepare_endpoint` reserved
    /// (`bound.max_frames × WIRE_MAX_CHANNELS` — re-arms above the
    /// bound are rejected by the control-side `Activate` gate plus
    /// the endpoint drain's `frame_capacity > bound` backstop), so
    /// the `resize` below never reallocs on the RT path.
    pub(crate) fn arm_apply(&mut self, arm: Arc<Staging>, retirer: &mut Retirer<Arc<Staging>>) {
        self.frame_capacity = arm.frame_capacity;
        let generation = arm.generation;
        self.last_output.clear();
        debug_assert!(
            self.last_output.capacity() >= arm.frame_capacity * wire::WIRE_MAX_CHANNELS as usize,
            "arm_apply resize must fit the prepare_endpoint reserve"
        );
        self.last_output
            .resize(arm.frame_capacity * wire::WIRE_MAX_CHANNELS as usize, 0.0);
        if let Some(old) = self.staging.replace(arm) {
            retirer.retire(old);
        }
        self.reactivate_frame_indexed(generation);
        self.last_frames = 0;
        self.last_channels = 0;
        self.have_output = false;
        self.counters.capture.arm(generation);
    }

    /// The generation of the currently armed ring — `0` when
    /// unarmed (`staging_generation` starts at 1, so an unarmed
    /// leg accepts the first arm offered). The endpoint drain's
    /// `generation > armed` monotone-apply gate reads this; the
    /// private `staging` field is not visible outside this module.
    pub(crate) fn armed_generation(&self) -> u64 {
        self.staging
            .as_ref()
            .map_or(0, |staging| staging.generation)
    }

    /// Instantaneous host-side admission gate observation, not a proof
    /// of child readiness or completed capture.
    pub(crate) fn capture_admission_closed(&self) -> bool {
        self.counters.capture.admission_closed()
    }

    /// Per-channel sample capacity of the currently armed ring —
    /// `0` when unarmed. `EndpointInner::L1::process` runs the
    /// per-block dims pre-gate (`frames ≤ armed capacity`) against
    /// this so `block_data`'s `Err(Ipc)` for the same condition
    /// never surfaces on the endpoint's public face.
    pub(crate) fn armed_frame_capacity(&self) -> usize {
        self.staging
            .as_ref()
            .map_or(0, |staging| staging.frame_capacity)
    }

    /// Ensures `last_output` capacity covers `sample_count` samples
    /// — called once by `L1Instance::prepare_endpoint` (non-RT)
    /// with `bound.max_frames × WIRE_MAX_CHANNELS`, after which
    /// [`RtLeg::arm_apply`]'s `resize` always fits inside capacity
    /// and never reallocs on the RT path.
    pub(crate) fn reserve_last_output(&mut self, sample_count: usize) {
        self.last_output
            .reserve(sample_count.saturating_sub(self.last_output.len()));
    }

    /// Clones the opt-in observer control for non-RT control-plane
    /// plumbing. The RT leg itself only performs a relaxed load.
    pub(crate) fn frame_ring_diagnostics_control(&self) -> FrameRingDiagnosticsControl {
        self.frame_ring_diagnostics_control.clone()
    }

    /// Starts a fresh attach-scoped observer session at endpoint checkout.
    /// Replacing the shared control — rather than only clearing its flag —
    /// makes every control clone held by a previous endpoint or consumer
    /// permanently inert for this reused leg. Observation and diagnostics
    /// counters are attach-session state so they cannot cross endpoint or
    /// graph-node identity.
    ///
    /// **RT contract:** non-RT only — allocates the fresh shared atomic.
    pub(crate) fn reset_frame_ring_diagnostics_session(&mut self) {
        self.frame_ring_diagnostics_control = FrameRingDiagnosticsControl::new();
        self.last_frame_ring_observation = None;
        self.frame_ring_promotions_total = 0;
        self.frame_ring_invalidations_total = 0;
        self.frame_ring_submit_drops_total = 0;
        self.frame_ring_fallbacks_total = 0;
        self.frame_ring_drained_completion = None;
    }

    /// Latest enabled-mode frame-ring observation for this leg.
    ///
    /// **RT contract:** RT-suitable — fixed `Copy` read.
    pub(crate) fn frame_ring_observation(&self) -> Option<FrameRingCallObservation> {
        self.last_frame_ring_observation
    }

    /// Clears the previous observation at the start of a new endpoint
    /// dispatch so an early lifecycle/config rejection can never alias the
    /// prior call's state.
    ///
    /// **RT contract:** RT-suitable — fixed write.
    pub(crate) fn clear_frame_ring_observation(&mut self) {
        self.last_frame_ring_observation = None;
    }

    /// Bounded per-frame scan of exactly the output source span. Runs
    /// only when the opt-in observer is enabled.
    fn scan_frame_ring_coverage(
        ring: &FrameOutputRing,
        source_start: u64,
        frames: u32,
    ) -> FrameRingCoverage {
        let mut coverage = FrameRingCoverage::default();
        for frame in 0..frames {
            let absolute = source_start + u64::from(frame);
            match ring.diagnostics_tag_state(absolute) {
                FrameRingTagState::Validated => coverage.validated_frames += 1,
                FrameRingTagState::Provisional => coverage.provisional_frames += 1,
                FrameRingTagState::Missing => {
                    if ring.diagnostics_invalidated(absolute) {
                        coverage.invalidated_frames += 1;
                    } else {
                        coverage.missing_frames += 1;
                    }
                }
                FrameRingTagState::Stale => coverage.stale_frames += 1,
                FrameRingTagState::Mismatched => coverage.mismatched_frames += 1,
            }
        }
        coverage
    }

    fn frame_ring_completion_state_observation(
        state: FrameCompletionState,
    ) -> FrameRingCompletionObservation {
        match state {
            FrameCompletionState::Empty => FrameRingCompletionObservation::Missing,
            FrameCompletionState::Pending => FrameRingCompletionObservation::Pending,
            FrameCompletionState::Held => FrameRingCompletionObservation::Held,
            FrameCompletionState::Completed => FrameRingCompletionObservation::Completed,
            FrameCompletionState::ResultFailed => FrameRingCompletionObservation::ResultFailed,
            FrameCompletionState::Late => FrameRingCompletionObservation::Late,
            FrameCompletionState::StaleGeneration => {
                FrameRingCompletionObservation::StaleGeneration
            }
            FrameCompletionState::SubmitDropped => FrameRingCompletionObservation::SubmitDropped,
        }
    }

    fn frame_ring_completion_observation(
        &self,
        expected: Option<u64>,
    ) -> FrameRingCompletionObservation {
        let Some(expected) = expected else {
            return FrameRingCompletionObservation::NotApplicable;
        };
        let Some(entry) = self.frame_metadata.entry(expected) else {
            return FrameRingCompletionObservation::Missing;
        };
        Self::frame_ring_completion_state_observation(entry.completion_state)
    }

    fn frame_ring_output_observation(
        coverage: FrameRingCoverage,
        frames: u32,
        production_violation: bool,
        completion: FrameRingCompletionObservation,
        outcome: EndpointProcessOutcome,
    ) -> FrameRingOutputObservation {
        if frames != 0 && coverage.warmup_frames == frames {
            return FrameRingOutputObservation::Warmup;
        }
        if production_violation {
            return FrameRingOutputObservation::ProductionRejected;
        }
        if completion == FrameRingCompletionObservation::SubmitDropped
            || matches!(
                outcome.provenance,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
            )
        {
            return FrameRingOutputObservation::SubmitDropped;
        }
        if coverage.validated_frames == frames
            && frames != 0
            && matches!(outcome.provenance, ProcessOutcomeProvenance::Observed)
        {
            return FrameRingOutputObservation::Validated;
        }
        if coverage.invalidated_frames != 0 {
            return FrameRingOutputObservation::Invalidated;
        }
        if coverage.provisional_frames != 0 {
            return FrameRingOutputObservation::Provisional;
        }
        if coverage.stale_frames != 0 || coverage.mismatched_frames != 0 {
            return FrameRingOutputObservation::StaleOrMismatched;
        }
        if coverage.missing_frames == frames && frames != 0 {
            return FrameRingOutputObservation::Missing;
        }
        if coverage.classified_frames() == 0 {
            FrameRingOutputObservation::NotApplicable
        } else {
            FrameRingOutputObservation::Mixed
        }
    }

    /// Captures the fixed-size observation after the output decision.
    /// Disabled mode is one relaxed atomic load and leaves the previous
    /// observation cleared; enabled mode performs bounded arithmetic,
    /// bounded ring-tag loads and no allocation.
    fn note_frame_ring_observation(
        &mut self,
        staging: &Staging,
        expected: Option<u64>,
        call: FrameOutputCall,
        outcome: EndpointProcessOutcome,
    ) {
        if !self.frame_ring_diagnostics_control.enabled() {
            self.last_frame_ring_observation = None;
            return;
        }
        let Some(plane) = &self.frame_indexed else {
            self.last_frame_ring_observation = None;
            return;
        };
        let latency_frames = u64::from(self.lookahead) * staging.frame_capacity as u64;
        let output_source_start = call.output_start.saturating_sub(latency_frames);
        let warmup_frames = if call.output_start < latency_frames {
            u32::try_from((latency_frames - call.output_start).min(u64::from(call.frames)))
                .unwrap_or(call.frames)
        } else {
            0
        };
        let real_frames = call.frames - warmup_frames;
        let mut coverage = if real_frames == 0 {
            FrameRingCoverage::default()
        } else if warmup_frames == 0 {
            Self::scan_frame_ring_coverage(&staging.frame_output, output_source_start, real_frames)
        } else {
            // A straddling span starts in negative stream time. Its real
            // portion always begins at absolute frame zero.
            Self::scan_frame_ring_coverage(&staging.frame_output, 0, real_frames)
        };
        coverage.warmup_frames = warmup_frames;
        if call.frames == 0 {
            coverage = FrameRingCoverage::default();
        }
        let completion = self.frame_ring_completion_observation(expected);
        let (drained_completion_sequence, drained_completion) =
            self.frame_ring_drained_completion.map_or(
                (0, FrameRingCompletionObservation::NotApplicable),
                |(seq, state)| (seq, Self::frame_ring_completion_state_observation(state)),
            );
        if !matches!(outcome.provenance, ProcessOutcomeProvenance::Observed) {
            self.frame_ring_fallbacks_total = self.frame_ring_fallbacks_total.saturating_add(1);
        }
        let output = Self::frame_ring_output_observation(
            coverage,
            call.frames,
            call.production_violation.is_some(),
            completion,
            outcome,
        );
        let mut observation = FrameRingCallObservation::default();
        observation.activation_generation = plane.generation;
        observation.physical_block_index = call.block_index;
        observation.stream_cursor_before = call.output_start;
        observation.stream_cursor_after = plane.stream_cursor;
        observation.production_input_start = call.output_start;
        observation.production_input_frames = call.frames;
        observation.output_source_start = output_source_start;
        observation.output_source_frames = call.frames;
        observation.fixed_latency_frames = latency_frames;
        observation.ring_capacity_frames = staging.frame_output.capacity_frames as u64;
        observation.expected_sequence = expected.unwrap_or(0);
        observation.coverage = coverage;
        observation.completion = completion;
        observation.drained_completion_sequence = drained_completion_sequence;
        observation.drained_completion = drained_completion;
        observation.transpose = expected.map_or(
            FrameRingTransposeObservation::NotApplicable,
            |seq| match self.frame_metadata.transpose_outcome(seq) {
                FrameTransposeOutcome::None => FrameRingTransposeObservation::NotApplicable,
                FrameTransposeOutcome::Published => FrameRingTransposeObservation::Published,
                FrameTransposeOutcome::NotPublished => FrameRingTransposeObservation::NotPublished,
                FrameTransposeOutcome::RejectedShape => {
                    FrameRingTransposeObservation::RejectedShape
                }
                FrameTransposeOutcome::RejectedOverwrite => {
                    FrameRingTransposeObservation::RejectedOverwrite
                }
                FrameTransposeOutcome::RejectedResult => {
                    FrameRingTransposeObservation::RejectedResult
                }
                FrameTransposeOutcome::RejectedSpan => FrameRingTransposeObservation::RejectedSpan,
            },
        );
        observation.output = output;
        observation.promotions_total = self.frame_ring_promotions_total;
        observation.invalidations_total = self.frame_ring_invalidations_total;
        observation.submit_drops_total = self.frame_ring_submit_drops_total;
        observation.fallbacks_total = self.frame_ring_fallbacks_total;
        self.last_frame_ring_observation = Some(observation);
    }

    /// The `process` equivalent — RT-suitable: bounded atomic
    /// staging writes, `try_push`/`try_pop` only, no locks, no shm,
    /// no allocation. `mirror` is the const-cheap lifecycle snapshot
    /// (the shared atomic), keeping this method unit-testable
    /// without a child.
    ///
    /// Decision table: see the module docs — every non-success path
    /// is either the defined `Err` for a caller contract violation
    /// (`Lifecycle` outside `Processing`, `Ipc` for an
    /// unrepresentable block) or `Ok(CONTINUE)` with substituted
    /// output.
    pub(crate) fn process(
        &mut self,
        mirror: LifecycleState,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
    ) -> Result<ProcessResult, HostError> {
        self.process_with_provenance(mirror, inputs, outputs, events, transport)
            .map(EndpointProcessOutcome::into_result)
    }

    /// The provenance-preserving form of [`RtLeg::process`]. This is the
    /// endpoint-facing implementation; the legacy wrapper above remains
    /// for the host's in-place L1 path.
    /// Stages and submits one block under strict alternation, recording
    /// frame-indexed placement metadata before the doorbell can enter the
    /// submit channel. Returns whether backpressure dropped the block.
    fn submit_staged_block(
        &mut self,
        staging: &Staging,
        slot: usize,
        seq: u64,
        block_data: &BlockData<'_>,
        production_violation: Option<FrameProductionViolation>,
    ) -> bool {
        if self.last_pushed[slot].is_none_or(|p| self.cleared[slot] >= p) {
            self.record_frame_indexed_submit(
                seq,
                staging.generation,
                block_data.frames,
                production_violation,
                FrameSubmitDisposition::Submitted,
            );
            self.stage_in(staging, slot, block_data);
            if self
                .submit
                .try_push(Submit {
                    seq,
                    generation: staging.generation,
                })
                .is_ok()
            {
                self.counters.capture.submitted(seq);
                self.counters.submitted_blocks.increment();
                self.last_pushed[slot] = Some(seq);
                self.submit_dims[slot] = (block_data.frames, block_data.channels);
                false
            } else {
                self.update_frame_indexed_submit_disposition(
                    seq,
                    FrameSubmitDisposition::DroppedSubmitChannelFull,
                );
                self.counters.capture.backpressure_drop();
                self.counters.dropped_submits.increment();
                self.counters.dropped_submits_chan_full.increment();
                self.frame_ring_submit_drops_total =
                    self.frame_ring_submit_drops_total.saturating_add(1);
                true
            }
        } else {
            self.record_frame_indexed_submit(
                seq,
                staging.generation,
                block_data.frames,
                production_violation,
                FrameSubmitDisposition::DroppedSlotBusy,
            );
            self.counters.capture.backpressure_drop();
            self.counters.dropped_submits.increment();
            self.counters.dropped_submits_slot_busy.increment();
            self.frame_ring_submit_drops_total =
                self.frame_ring_submit_drops_total.saturating_add(1);
            true
        }
    }

    pub(crate) fn process_with_provenance(
        &mut self,
        mirror: LifecycleState,
        inputs: &[HostInput<'_>],
        outputs: &mut [HostOutput<'_>],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
    ) -> Result<EndpointProcessOutcome, HostError> {
        // (1) The const-cheap lifecycle gate — `Failed` is the
        // defined silence path; anything else outside `Processing`
        // is the same `Lifecycle` error L0 returns.
        if mirror.is_failed() {
            Self::silence(outputs);
            return Ok(EndpointProcessOutcome::new(
                ProcessResult::CONTINUE,
                ProcessOutcomeProvenance::Substituted(
                    ProcessOutcomeSubstitution::FailedConvergence,
                ),
            ));
        }
        if !mirror.accepts_processing() {
            return Err(HostError::Lifecycle(LifecycleError::IllegalTransition {
                from: mirror,
                event: LifecycleEvent::Process,
            }));
        }
        let Some(staging) = self.staging.clone() else {
            // `Processing` implies a successful `Activate`, hence an
            // armed staging — unreachable in-protocol.
            return Err(HostError::Ipc);
        };
        let (frames, channels) = Self::block_shape(inputs, outputs);
        let production_violation = if self.frame_indexed.is_some() {
            let plane_generation = self
                .frame_indexed
                .as_ref()
                .map_or(0, |plane| plane.generation);
            let violation = Self::frame_production_violation(
                &staging,
                plane_generation,
                frames,
                channels,
                events.len(),
            );
            if let Some(violation) = violation {
                self.note_frame_indexed_violation(violation);
            }
            violation
        } else {
            None
        };
        // The frame-indexed output span is the same half-open stream
        // span this production call consumes. Capture its start before
        // `record_frame_indexed_submit` advances the cursor; a call
        // carrying a production violation never becomes positive
        // evidence even when the legacy physical submit path continues.
        let frame_output_start = self.frame_indexed.as_ref().map(|plane| plane.stream_cursor);
        let block_data = Self::block_data(inputs, outputs, events, transport, &staging)?;
        // The one-shot admission RMW linearizes with the non-RT lease.
        // Keep the RAII guard through all staging and result bookkeeping.
        let admission = self.counters.capture.enter();

        // (2) Stage the input into `ins[seq % D]` and submit the
        // doorbell — only while the slot's previous occupant is done
        // (strict alternation, producer-side).
        let block = self.next_block;
        self.next_block += 1;
        // Block counters live below both result-channel rejection
        // flags; their packing and the seq partition rely on it.
        debug_assert!(block < RESULT_STATE_OPERATION);
        let seq = block | BLOCK_SEQ_FLAG;
        let slot =
            usize::try_from(seq % u64::from(self.depth)).expect("slot index always fits usize");
        let substitution = if admission.denied {
            // Do not stage events or PCM and do not ring a doorbell. Advance
            // the ordinary pipeline horizon so a later release cannot replay
            // a stale physical block under the current time.
            self.record_frame_indexed_submit(
                seq,
                staging.generation,
                block_data.frames,
                production_violation,
                FrameSubmitDisposition::StateCaptureExcluded,
            );
            self.frame_ring_submit_drops_total =
                self.frame_ring_submit_drops_total.saturating_add(1);
            Some(ProcessOutcomeSubstitution::StateOperationInProgress)
        } else {
            self.submit_staged_block(&staging, slot, seq, &block_data, production_violation)
                .then_some(ProcessOutcomeSubstitution::SubmitDropped)
        };
        self.submit_states[slot] = Some((seq, substitution));

        // (3) The block this call may output is `block - lookahead`
        // — underflow means none exists yet (defined silence), but
        // the drain still runs so `cleared` stays fresh.
        let Some(expected) = block.checked_sub(u64::from(self.lookahead)) else {
            self.drain_to(None);
            self.pass_through(outputs);
            let outcome = EndpointProcessOutcome::new(
                ProcessResult::CONTINUE,
                ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup),
            );
            self.note_frame_ring_observation(
                &staging,
                None,
                FrameOutputCall {
                    block_index: block,
                    output_start: frame_output_start.unwrap_or(0),
                    frames: block_data.frames,
                    production_violation,
                },
                outcome,
            );
            return Ok(outcome);
        };
        let expected = expected | BLOCK_SEQ_FLAG;

        // (4) Drain the result channel up to `expected`: stale (`<`)
        // seqs are discarded, future (`>`) seqs are stashed, and the
        // drain is bounded by the channel capacity.
        let resolved = self.drain_to(Some(expected));

        if self.frame_indexed.is_some() {
            return Ok(self.resolve_frame_indexed_output(
                &staging,
                expected,
                resolved,
                outputs,
                FrameOutputCall {
                    block_index: block,
                    output_start: frame_output_start.unwrap_or(0),
                    frames: block_data.frames,
                    production_violation,
                },
            ));
        }
        Ok(self.resolve_output(&staging, expected, resolved, outputs))
    }

    /// Whether the physical horizon completion is valid positive
    /// evidence for the currently armed frame-indexed generation.
    /// The frame ring itself still has to validate every source frame;
    /// this check only binds the completion ordering horizon to the
    /// host-authored placement metadata.
    fn frame_completion_positive(&self, seq: u64, staging_generation: u64) -> bool {
        let Some(plane) = &self.frame_indexed else {
            return false;
        };
        self.frame_metadata.entry(seq).is_some_and(|entry| {
            entry.generation == plane.generation
                && entry.generation == staging_generation
                && entry.submit_disposition == FrameSubmitDisposition::Submitted
                && entry.completion_state == FrameCompletionState::Completed
                && entry.production_violation.is_none()
                && !entry.cutoff
        })
    }

    /// Copies a validated frame-indexed source span out of the
    /// host-owned ring. The first pass validates every absolute frame
    /// tag before any output sample is written, so a partial valid
    /// prefix never leaks into an output that must fall back. The
    /// loops are bounded by the activated `max_frames` and the output
    /// channel shape; no allocation, lock, pipe, shm access or scan of
    /// the ring outside `[start, start + frames)` occurs on the RT
    /// path.
    fn copy_frame_indexed_output(
        &mut self,
        staging: &Staging,
        source_start: u64,
        frames: u32,
        outputs: &mut [HostOutput<'_>],
    ) -> bool {
        let ring = &staging.frame_output;
        let len = frames as usize;
        if len == 0 || len > staging.frame_capacity {
            return false;
        }
        for frame in 0..len {
            if !ring.frame_valid(source_start + frame as u64) {
                return false;
            }
        }

        let mut output_channels = 0_usize;
        if let Some(output) = outputs.first_mut() {
            output_channels = output.channels().min(ring.channel_stride);
            for channel in 0..output.channels() {
                if let Some(dst) = output.channel_mut(channel) {
                    for (f, d) in dst.iter_mut().enumerate() {
                        *d = if f < len && channel < output_channels {
                            ring.sample(channel, source_start + f as u64)
                        } else {
                            0.0
                        };
                    }
                }
            }
        }

        self.last_frames = frames;
        self.last_channels = u32::try_from(output_channels).unwrap_or(u32::MAX);
        self.have_output = true;
        for channel in 0..output_channels {
            let base = channel * self.frame_capacity;
            for frame in 0..len {
                self.last_output[base + frame] = ring.sample(channel, source_start + frame as u64);
            }
        }
        true
    }

    /// Positive-mode output resolution. The full-duplex output span is
    /// the same stream span `[t, t+n)` as the valid production input
    /// span; its plugin-output source span is `[t-L, t-L+n)` for the
    /// fixed frame latency `L = lookahead_blocks × activated max_frames`.
    /// Every frame in that source span must carry an exact ring tag and
    /// the physical completion horizon must be positive. Any missing,
    /// stale, late, dropped, conflicting or otherwise untrustworthy
    /// evidence converges the whole output window to the existing
    /// deterministic pass-through fallback — never to a partial
    /// positive/fallback mix.
    fn resolve_frame_indexed_output(
        &mut self,
        staging: &Staging,
        expected: u64,
        resolved: Option<u64>,
        outputs: &mut [HostOutput<'_>],
        call: FrameOutputCall,
    ) -> EndpointProcessOutcome {
        let latency_frames = u64::from(self.lookahead) * staging.frame_capacity as u64;
        let out_slot = usize::try_from(expected % u64::from(self.depth))
            .expect("slot index always fits usize");
        let substitution = self.submit_substitution(out_slot, expected);
        let mut positive_result = None;
        let provenance = if call.output_start < latency_frames {
            self.pass_through(outputs);
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup)
        } else if call.production_violation.is_some() {
            self.pass_through(outputs);
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing)
        } else {
            let Some(el) = resolved else {
                self.pass_through(outputs);
                let provenance = substitution.map_or(
                    ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing),
                    ProcessOutcomeProvenance::Substituted,
                );
                let outcome = EndpointProcessOutcome::new(ProcessResult::CONTINUE, provenance);
                self.note_frame_ring_observation(staging, Some(expected), call, outcome);
                return outcome;
            };
            if el & RESULT_FAILED != 0 {
                self.pass_through(outputs);
                rejected_provenance(el)
            } else if let Some(reason) = substitution {
                self.pass_through(outputs);
                ProcessOutcomeProvenance::Substituted(reason)
            } else if !self.frame_completion_positive(expected, staging.generation) {
                self.pass_through(outputs);
                ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
            } else {
                let stage = &staging.outs[out_slot];
                #[allow(clippy::if_not_else)]
                if stage.seq.load(Ordering::Acquire) != expected {
                    self.pass_through(outputs);
                    ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
                } else {
                    let result = unpack_result(stage.result.load(Ordering::Relaxed));
                    if matches!(result.status, ProcessStatus::Error) {
                        self.pass_through(outputs);
                        ProcessOutcomeProvenance::Unobservable(
                            ProcessOutcomeUnobservability::Rejected,
                        )
                    } else {
                        let source_start = call.output_start - latency_frames;
                        if self.copy_frame_indexed_output(
                            staging,
                            source_start,
                            call.frames,
                            outputs,
                        ) {
                            positive_result = Some(result);
                            ProcessOutcomeProvenance::Observed
                        } else {
                            self.pass_through(outputs);
                            ProcessOutcomeProvenance::Unobservable(
                                ProcessOutcomeUnobservability::Mismatch,
                            )
                        }
                    }
                }
            }
        };
        let outcome = positive_result.map_or_else(
            || EndpointProcessOutcome::new(ProcessResult::CONTINUE, provenance),
            EndpointProcessOutcome::observed,
        );
        self.note_frame_ring_observation(staging, Some(expected), call, outcome);
        outcome
    }

    /// Resolves one expected block completion into either the observed
    /// child result or fallback output plus explicit non-observed
    /// provenance. Bounded atomics/copies only — the RT contract of
    /// [`RtLeg::process_with_provenance`].
    fn resolve_output(
        &mut self,
        staging: &Staging,
        expected: u64,
        resolved: Option<u64>,
        outputs: &mut [HostOutput<'_>],
    ) -> EndpointProcessOutcome {
        let out_slot = usize::try_from(expected % u64::from(self.depth))
            .expect("slot index always fits usize");
        if let Some(reason) = self.submit_substitution(out_slot, expected) {
            self.pass_through(outputs);
            return EndpointProcessOutcome::new(
                ProcessResult::CONTINUE,
                ProcessOutcomeProvenance::Substituted(reason),
            );
        }
        if let Some(el) = resolved {
            if el & RESULT_FAILED != 0 {
                self.pass_through(outputs);
                return EndpointProcessOutcome::new(
                    ProcessResult::CONTINUE,
                    rejected_provenance(el),
                );
            }
            let stage = &staging.outs[out_slot];
            if stage.seq.load(Ordering::Acquire) == expected {
                let (frames, channels) = self.submit_dims[out_slot];
                self.copy_out(staging, out_slot, frames, channels, outputs);
                return EndpointProcessOutcome::observed(unpack_result(
                    stage.result.load(Ordering::Relaxed),
                ));
            }
            self.pass_through(outputs);
            return EndpointProcessOutcome::new(
                ProcessResult::CONTINUE,
                ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch),
            );
        }
        self.pass_through(outputs);
        EndpointProcessOutcome::new(
            ProcessResult::CONTINUE,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing),
        )
    }

    fn submit_substitution(
        &self,
        slot: usize,
        expected: u64,
    ) -> Option<ProcessOutcomeSubstitution> {
        self.submit_states
            .get(slot)
            .and_then(|state| *state)
            .filter(|(seen, _)| *seen == expected)
            .and_then(|(_, reason)| reason)
    }

    /// Computes the legacy block shape from the first input/output
    /// bus. This remains the shared shape primitive for both the
    /// legacy submission path and the frame-indexed metadata plane.
    fn block_shape(inputs: &[HostInput<'_>], outputs: &[HostOutput<'_>]) -> (usize, usize) {
        let in_bus = inputs.first();
        let out_bus = outputs.first();
        let in_channels = in_bus.map_or(0, BufferView::channels);
        let out_channels = out_bus.map_or(0, BufferView::channels);
        let channels = match (in_bus.is_some(), out_bus.is_some()) {
            (true, true) => in_channels.min(out_channels),
            (true, false) => in_channels,
            (false, true) => out_channels,
            (false, false) => 0,
        };
        let frames =
            in_bus.map_or_else(|| out_bus.map_or(0, BufferView::frames), BufferView::frames);
        (frames, channels)
    }

    /// Classifies a production call under the frame-indexed
    /// activation contract. The legacy path still applies its own
    /// transport-capacity errors; this function only decides whether
    /// the call can consume positive stream-frame span metadata.
    fn frame_production_violation(
        staging: &Staging,
        plane_generation: u64,
        frames: usize,
        channels: usize,
        event_count: usize,
    ) -> Option<FrameProductionViolation> {
        if plane_generation != staging.generation {
            Some(FrameProductionViolation::GenerationMismatch)
        } else if frames == 0 {
            Some(FrameProductionViolation::ZeroLength)
        } else if frames < staging.min_frames as usize {
            Some(FrameProductionViolation::BelowMinFrames)
        } else if frames > staging.frame_capacity {
            Some(FrameProductionViolation::AboveMaxFrames)
        } else if channels == 0 || channels > wire::WIRE_MAX_CHANNELS as usize {
            Some(FrameProductionViolation::ChannelShape)
        } else if event_count > wire::WIRE_MAX_EVENTS as usize {
            Some(FrameProductionViolation::UnrepresentableBlock)
        } else {
            None
        }
    }

    /// Computes and bounds-checks the block shape — the wire
    /// Excess events are invalid input, not a failed transport.
    /// Frame and channel capacity retain their established error shape.
    fn block_data<'a>(
        inputs: &'a [HostInput<'a>],
        outputs: &[HostOutput<'_>],
        events: EventList<'a>,
        transport: Option<TransportInfo>,
        staging: &Staging,
    ) -> Result<BlockData<'a>, HostError> {
        let (frames, channels) = Self::block_shape(inputs, outputs);
        if events.len() > wire::WIRE_MAX_EVENTS as usize {
            return Err(HostError::InvalidValue);
        }
        if channels > wire::WIRE_MAX_CHANNELS as usize || frames > staging.frame_capacity {
            return Err(HostError::Ipc);
        }
        Ok(BlockData {
            frames: u32::try_from(frames).unwrap_or(u32::MAX),
            channels: u32::try_from(channels).unwrap_or(u32::MAX),
            events,
            transport,
            inputs,
        })
    }

    /// Stages one block's scalars, transport record, event records
    /// and samples into `staging.ins[slot]` — all `Relaxed`; the
    /// submit channel's release edge publishes them.
    ///
    /// Every plane `stage.channels` claims must carry defined
    /// samples: a channel without a source (an outputs-only block, or
    /// a bus exposing fewer channel slices than `block.channels`)
    /// zero-fills its range — never the previous occupant's stale
    /// data, which would otherwise be serialized to the child by
    /// [`write_in_slot`].
    ///
    /// The transport-encode failure is a defined *drop*, not an
    /// `Err`: `FLAG_TRANSPORT` simply stays clear, so the child sees
    /// a block without transport data. An encode failure means the
    /// `TransportInfo` variant is unrepresentable under this wire
    /// revision — a plugin-supplied side-channel record, not a block
    /// the wire cannot express — so `process` reports the block
    /// itself rather than failing the call.
    fn stage_in(&mut self, staging: &Staging, slot: usize, block: &BlockData<'_>) {
        let stage = &staging.ins[slot];
        stage.frames.store(block.frames, Ordering::Relaxed);
        stage.channels.store(block.channels, Ordering::Relaxed);
        for (i, event) in block.events.iter().enumerate() {
            self.scratch.clear();
            wire::encode_event_record(&event, &mut self.scratch);
            debug_assert_eq!(self.scratch.len(), shm::EVENT_WIRE_SIZE);
            let base = i * shm::EVENT_WIRE_SIZE;
            for (j, &b) in self.scratch.iter().take(shm::EVENT_WIRE_SIZE).enumerate() {
                stage.events[base + j].store(b, Ordering::Relaxed);
            }
        }
        stage.event_count.store(
            u32::try_from(block.events.len()).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );
        let mut flags = 0_u32;
        if let Some(info) = block.transport {
            self.scratch.clear();
            if wire::encode_transport(&info, &mut self.scratch).is_ok()
                && self.scratch.len() <= shm::TRANSPORT_LEN
            {
                flags = shm::FLAG_TRANSPORT;
                self.scratch.resize(shm::TRANSPORT_LEN, 0);
                for (i, &b) in self.scratch.iter().enumerate() {
                    stage.transport[i].store(b, Ordering::Relaxed);
                }
            }
        }
        stage.flags.store(flags, Ordering::Relaxed);
        // Defined samples for every claimed plane — a channel with
        // no source (no input bus, or a `channel` hole) zero-fills
        // its range instead of leaking the previous occupant's data.
        let first = block.inputs.first();
        for channel in 0..block.channels {
            let base = channel as usize * staging.frame_capacity;
            let src = first.and_then(|input| input.channel(channel as usize));
            for f in 0..block.frames as usize {
                let bits = src.and_then(|src| src.get(f)).map_or(0, |s| s.to_bits());
                stage.samples[base + f].store(bits, Ordering::Relaxed);
            }
        }
    }

    /// Pops the result channel until `expected` (a wire seq) is
    /// found, the channel empties, or the bounded drain count is
    /// exhausted. Every observed seq updates `cleared` (the
    /// alternation gate); seqs beyond `expected` are stashed for
    /// their turn; stale seqs are discarded. `None` drains without
    /// matching — the underflow call, where every drained seq is by
    /// definition still future and goes to `held`.
    fn drain_to(&mut self, expected: Option<u64>) -> Option<u64> {
        self.frame_ring_drained_completion = None;
        if let Some(expected) = expected
            && let Some(pos) = self.held.iter().position(|&el| el & SEQ_MASK == expected)
        {
            let el = self.held.remove(pos);
            self.note_frame_indexed_completion(
                el & SEQ_MASK,
                el & RESULT_FAILED != 0,
                Some(expected),
            );
            return Some(el);
        }
        for _ in 0..self.result.capacity() {
            match self.result.try_pop() {
                Err(_) => break,
                Ok(el) => {
                    // First-pop observation only — an element stashed
                    // into `held` and re-extracted later adds +0.
                    if el & RESULT_FAILED != 0 {
                        self.counters.results_failed_observed.increment();
                    }
                    let seq = el & SEQ_MASK;
                    let slot = usize::try_from(seq % u64::from(self.depth))
                        .expect("slot index always fits usize");
                    self.cleared[slot] = seq;
                    self.note_frame_indexed_completion(seq, el & RESULT_FAILED != 0, expected);
                    if Some(seq) == expected {
                        return Some(el);
                    }
                    let stale = expected.is_some_and(|expected| seq < expected);
                    if !stale && self.held.len() < self.held.capacity() {
                        self.held.push(el);
                    }
                }
            }
        }
        None
    }

    /// Copies the staged output block (at its submitted
    /// `(frames, channels)`) into `outputs` and records it as
    /// `last_output` — the pass-through source for later underruns.
    /// Regions the block does not cover are zeroed.
    fn copy_out(
        &mut self,
        staging: &Staging,
        slot: usize,
        frames: u32,
        channels: u32,
        outputs: &mut [HostOutput<'_>],
    ) {
        let stage = &staging.outs[slot];
        // Clamp to what the reader actually published — the staged
        // scalars are child-derived, so they bound the copy.
        let staged_frames = stage.frames.load(Ordering::Relaxed).min(frames);
        let staged_channels = stage.channels.load(Ordering::Relaxed).min(channels);
        if let Some(output) = outputs.first_mut() {
            for channel in 0..output.channels() {
                if let Some(dst) = output.channel_mut(channel) {
                    let c = u32::try_from(channel).unwrap_or(u32::MAX);
                    if c < staged_channels {
                        let base = c as usize * staging.frame_capacity;
                        let n = staged_frames as usize;
                        for (f, d) in dst.iter_mut().enumerate() {
                            *d = if f < n {
                                f32::from_bits(stage.samples[base + f].load(Ordering::Relaxed))
                            } else {
                                0.0
                            };
                        }
                    } else {
                        dst.fill(0.0);
                    }
                }
            }
        }
        // Record as pass-through history (the staged dims).
        self.last_frames = staged_frames;
        self.last_channels = staged_channels;
        self.have_output = true;
        for channel in 0..staged_channels as usize {
            let base = channel * self.frame_capacity;
            for f in 0..staged_frames as usize {
                self.last_output[base + f] =
                    f32::from_bits(stage.samples[base + f].load(Ordering::Relaxed));
            }
        }
    }

    /// `last_output` (or silence when nothing was ever received)
    /// into `outputs` — the pass-through fallback for underruns,
    /// dropped submissions, and missing or failed results.
    /// `pub(crate)` so `L1Endpoint::process` can converge a block
    /// the arm drain flagged unrepresentable onto the same defined
    /// output.
    pub(crate) fn pass_through(&mut self, outputs: &mut [HostOutput<'_>]) {
        self.counters.passthrough_submits.increment();
        for output in outputs.iter_mut() {
            for channel in 0..output.channels() {
                if let Some(dst) = output.channel_mut(channel) {
                    let c = u32::try_from(channel).unwrap_or(u32::MAX);
                    if self.have_output && c < self.last_channels {
                        let base = c as usize * self.frame_capacity;
                        for (f, d) in dst.iter_mut().enumerate() {
                            *d = if f < self.last_frames as usize {
                                self.last_output[base + f]
                            } else {
                                0.0
                            };
                        }
                    } else {
                        dst.fill(0.0);
                    }
                }
            }
        }
    }

    /// Zeroes every reachable output channel — the `Failed` path.
    fn silence(outputs: &mut [HostOutput<'_>]) {
        for output in outputs.iter_mut() {
            for channel in 0..output.channels() {
                if let Some(dst) = output.channel_mut(channel) {
                    dst.fill(0.0);
                }
            }
        }
    }
}

/// The pieces `L1Instance::prepare_endpoint` hands to
/// `crate::endpoint` for assembling the detached L1 endpoint —
/// everything the endpoint owns and nothing it must not. This is
/// the crate-free boundary type for the leg extraction: it lives
/// in `l1::data` (which resolves inside the `#[path]`-included
/// `tests/l1_proxy_e2e.rs` module tree) and names only
/// `l1`/external types — the `crate::endpoint` types it feeds
/// (`L1Endpoint`/`EndpointBounds`) are never named here.
///
/// - `leg`: the checked-out caller-thread data-plane half —
///   submit producer, result consumer, armed `Arc<Staging>`,
///   seq bookkeeping, `last_output` pass-through buffer.
/// - `mirror`: a clone of `InstShared::rt_state` — the same atomic,
///   so `set_mirror` publishes reach the endpoint with the same
///   monotonic behavior the host leg observed.
/// - `arm_rx`: consumer half of the per-attach arm channel
///   (capacity 2). `L1Instance::execute`/`prepare_endpoint`/
///   teardown push `Arc<Staging>` activations through the producer
///   the instance keeps; `L1Endpoint::process` drains it.
/// - `arm_retirer`: the endpoint's `Retirer` — every drained arm
///   (applied or stale) and every displaced ring is pushed here so
///   `Arc<Staging>` destructors never run on the RT thread; the
///   matching `DropCollector` lives on `L1Instance` and drains on
///   non-RT `&mut` entry points.
/// - `return_tx`: producer half of the leg-return channel
///   (capacity 1). `L1Endpoint::drop` `try_push`es the leg back;
///   on `Full` (already occupied — reachable only through a
///   double-drop anomaly) it recovers the leg via
///   `TryPushError::into_inner` and drops it on the dropping
///   thread instead.
pub(crate) struct EndpointLegParts {
    pub(crate) leg: RtLeg,
    pub(crate) mirror: Arc<AtomicU8>,
    pub(crate) arm_rx: Consumer<Arc<Staging>>,
    pub(crate) arm_retirer: Retirer<Arc<Staging>>,
    pub(crate) return_tx: Producer<RtLeg>,
}

#[cfg(test)]
mod tests {
    //! `RtLeg::arm_apply` contract tests — the endpoint-side ring
    //! swap (Issue #113 task 3): ring-binding reset vs seq-space
    //! bookkeeping persistence, retirement of the displaced ring
    //! and the no-allocation RT path.

    use super::*;

    /// A leg + armed gen-1 ring — bounded channels only; the
    /// channel peer ends are dropped (try-ops stay bounded).
    fn armed_leg(depth: u32, frames: u32) -> (RtLeg, Arc<Staging>) {
        let (submit_tx, _submit_rx) = ruviform_rt::channel::<Submit>(depth as usize);
        let (_result_tx, result_rx) = ruviform_rt::channel::<u64>(depth as usize);
        let mut leg = RtLeg::new(
            depth,
            depth - 1,
            submit_tx,
            result_rx,
            RtLegCounters::fresh(),
        );
        let staging = Arc::new(Staging::new(depth, frames, 1));
        leg.arm(Arc::clone(&staging));
        (leg, staging)
    }

    /// `arm_apply` replaces only the ring binding — `staging`,
    /// `frame_capacity`, `last_output` contents, `last_frames`,
    /// `last_channels`, `have_output` — while every seq-space
    /// counter (`next_block`/`last_pushed`/`cleared`/`held`/
    /// `submit_dims`) survives the swap so in-flight blocks of the
    /// old ring still resolve.
    #[test]
    fn arm_apply_swaps_ring_and_keeps_seq_bookkeeping() {
        let (mut leg, old_staging) = armed_leg(3, 512);
        let (mut retirer, mut collector) = ruviform_rt::retire_channel::<Arc<Staging>>(4);
        // Seq/bookkeeping state a swap must preserve.
        leg.next_block = 7;
        leg.last_pushed[1] = Some(9);
        leg.cleared[0] = 3;
        leg.held.push(5);
        leg.submit_dims[2] = (8, 2);
        // Ring-binding state a swap must reset.
        leg.have_output = true;
        leg.last_frames = 100;
        leg.last_channels = 2;

        let new_staging = Arc::new(Staging::new(3, 256, 2));
        leg.arm_apply(Arc::clone(&new_staging), &mut retirer);

        // The new ring is bound.
        assert_eq!(leg.armed_generation(), 2);
        assert_eq!(leg.armed_frame_capacity(), 256);
        assert_eq!(leg.frame_capacity, 256);
        assert_eq!(
            leg.last_output.len(),
            256 * wire::WIRE_MAX_CHANNELS as usize
        );
        // Output-history state resets with the ring.
        assert!(!leg.have_output);
        assert_eq!(leg.last_frames, 0);
        assert_eq!(leg.last_channels, 0);
        // Seq-space bookkeeping persists.
        assert_eq!(leg.next_block, 7);
        assert_eq!(leg.last_pushed[1], Some(9));
        assert_eq!(leg.cleared[0], 3);
        assert_eq!(leg.held, vec![5]);
        assert_eq!(leg.submit_dims[2], (8, 2));
        // The displaced ring went to the retirer — the collector's
        // drain is the only place it can drop.
        assert_eq!(collector.drain(), 1);
        assert_eq!(Arc::strong_count(&old_staging), 1);
        assert_eq!(Arc::strong_count(&new_staging), 2);
    }

    /// Issue #22 lane: `arm_apply` — `last_output` clear + resize
    /// inside the `prepare_endpoint` reserve, `staging` swap and
    /// the retire `try_push` — must not allocate. Fixture, the new
    /// ring and the reserve all sit outside the window.
    #[test]
    fn rt_l1_arm_apply_no_alloc() {
        let (mut leg, _old_staging) = armed_leg(3, 512);
        let (mut retirer, mut collector) = ruviform_rt::retire_channel::<Arc<Staging>>(4);
        let new_staging = Arc::new(Staging::new(3, 256, 2));
        // The `prepare_endpoint` reserve makes the resize free.
        leg.reserve_last_output(512 * wire::WIRE_MAX_CHANNELS as usize);
        // Warm-up outside the window.
        leg.arm_apply(Arc::clone(&new_staging), &mut retirer);
        let newer = Arc::new(Staging::new(3, 512, 3));
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..8 {
                leg.arm_apply(Arc::clone(&newer), &mut retirer);
            }
        });
        // Retirement ran inside the window — the bounded channel
        // drains at most its capacity per pass (overflow is the
        // design's leak-on-full signal, not an allocation).
        assert!(collector.drain() > 0);
        assert_eq!(leg.armed_generation(), 3);
    }

    // ---------------------------------------------------------------
    // Issue #121 counter pins — the design's approved nine-case
    // table. The `RtLegCounters` handle is the writer half; the
    // query surface's reader halves share the same cells, so
    // `Counter::read` asserts what `audio_counters` would report.
    // ---------------------------------------------------------------

    /// The shared 8-frame mono block `run_block` drives.
    const INPUT: [f32; 8] = [0.5_f32; 8];

    /// A leg + the live channel ends, with the counter cells kept
    /// by the caller — `lookahead` is `depth - 1` like every
    /// production mint. Keeps `submit_rx`/`result_tx` alive and
    /// returned so `try_push`/`try_pop` stay honest.
    fn counted_leg(
        depth: u32,
        counters: RtLegCounters,
    ) -> (RtLeg, Consumer<Submit>, Producer<u64>) {
        let (submit_tx, submit_rx) = ruviform_rt::channel::<Submit>(depth as usize);
        let (result_tx, result_rx) = ruviform_rt::channel::<u64>(depth as usize);
        let mut leg = RtLeg::new(depth, depth - 1, submit_tx, result_rx, counters);
        leg.arm(Arc::new(Staging::new(depth, 8, 1)));
        (leg, submit_rx, result_tx)
    }

    /// One `RtLeg::process` block under a `Processing` mirror over
    /// mono planar views — `endpoint.rs`'s `run_l1` shape.
    fn run_block(
        leg: &mut RtLeg,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<ProcessResult, HostError> {
        use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
        let in_list = [input];
        let input_view = PlanarBufferView::new(&in_list).unwrap();
        let inputs = [HostInput(&input_view)];
        let mut out_list = [&mut *output];
        let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
        let mut outputs = [HostOutput(&mut output_view)];
        leg.process(
            LifecycleState::Processing,
            &inputs,
            &mut outputs,
            EventList::empty(u32::try_from(input.len()).unwrap()),
            None,
        )
    }

    /// Warmup pass-through counts: the first `lookahead` blocks
    /// underflow `block - lookahead` and resolve substituted
    /// output — each is a real pass-through (+1) per the design's
    /// "output actually produced" semantics, submits intact (+0
    /// dropped).
    #[test]
    fn warmup_passthrough_blocks_each_count() {
        // depth 4 → lookahead 3: blocks 0..2 take the underflow arm.
        let counters = RtLegCounters::fresh();
        let (mut leg, _submit_rx, _result_tx) = counted_leg(4, counters.clone());
        let mut output = [0.0_f32; 8];
        for _ in 0..3 {
            run_block(&mut leg, &INPUT, &mut output).unwrap();
        }
        assert_eq!(counters.passthrough_submits.read(), 3);
        assert_eq!(counters.dropped_submits.read(), 0);
        assert_eq!(counters.dropped_submits_slot_busy.read(), 0);
        assert_eq!(counters.dropped_submits_chan_full.read(), 0);
        assert_eq!(counters.results_failed_observed.read(), 0);
    }

    /// A still-busy slot drops the block's submit — one counted
    /// drop per block (the alternation gate returns before
    /// `try_push` is ever reached), attributed to
    /// `dropped_submits_slot_busy` (Issue #895).
    #[test]
    fn slot_busy_drops_count_once_per_block() {
        // depth 2 → lookahead 1: block 0 fills slot 0, block 1
        // fills slot 1; block 2's slot is still busy → one drop.
        let counters = RtLegCounters::fresh();
        let (mut leg, _submit_rx, _result_tx) = counted_leg(2, counters.clone());
        let mut output = [0.0_f32; 8];
        for _ in 0..3 {
            run_block(&mut leg, &INPUT, &mut output).unwrap();
        }
        assert_eq!(counters.dropped_submits.read(), 1);
        assert_eq!(counters.dropped_submits_slot_busy.read(), 1);
        assert_eq!(counters.dropped_submits_chan_full.read(), 0);
        // Every block produced substituted output.
        assert_eq!(counters.passthrough_submits.read(), 3);
    }

    /// A `try_push` failure on a full submit channel counts the
    /// `dropped_submits_chan_full` arm (Issue #895). Channel
    /// capacity is `depth`, so in-protocol a full channel implies
    /// every slot busy and the gate intercepts first — this arm is
    /// defensive; the fixture reaches it by pre-filling the channel
    /// before the leg's first call (every slot still `None` → the
    /// gate passes → `try_push` fails).
    #[test]
    fn chan_full_drops_count_their_own_counter() {
        let counters = RtLegCounters::fresh();
        let (mut submit_tx, _submit_rx) = ruviform_rt::channel::<Submit>(2);
        let (_result_tx, result_rx) = ruviform_rt::channel::<u64>(2);
        // Fill the capacity-2 channel — the elements only occupy
        // space; no driver ever drains them.
        for seq in 0..2 {
            submit_tx
                .try_push(Submit {
                    seq: BLOCK_SEQ_FLAG | seq,
                    generation: 1,
                })
                .unwrap();
        }
        let mut leg = RtLeg::new(2, 1, submit_tx, result_rx, counters.clone());
        leg.arm(Arc::new(Staging::new(2, 8, 1)));
        let mut output = [0.0_f32; 8];
        run_block(&mut leg, &INPUT, &mut output).unwrap();
        assert_eq!(counters.dropped_submits.read(), 1);
        assert_eq!(counters.dropped_submits_slot_busy.read(), 0);
        assert_eq!(counters.dropped_submits_chan_full.read(), 1);
        assert_eq!(counters.passthrough_submits.read(), 1);
        let boundary = counters.capture.watermark();
        assert_eq!(boundary.backpressure_drops, 1);
        assert_eq!(boundary.submitted, 0);
        assert_eq!(boundary.settled, 0);
        assert_eq!(boundary.capture_denials, 0);
    }

    /// Multiple failure causes on ONE block count at most once —
    /// a busy slot never reaches `try_push`, so "slot busy" and
    /// "channel full" cannot co-increment (the design's structural
    /// invariant, not a coincidence of this fixture): the split
    /// counters attribute the drop to the gate alone (Issue #895).
    #[test]
    fn same_block_multiple_failures_count_max_once() {
        // depth 1 → lookahead 0, capacity 1: block 0's submit fills
        // the channel; block 1's slot is busy AND its `try_push`
        // would have failed — still exactly one count.
        let counters = RtLegCounters::fresh();
        let (mut leg, _submit_rx, _result_tx) = counted_leg(1, counters.clone());
        let mut output = [0.0_f32; 8];
        for _ in 0..2 {
            run_block(&mut leg, &INPUT, &mut output).unwrap();
        }
        assert_eq!(counters.dropped_submits.read(), 1);
        assert_eq!(counters.dropped_submits_slot_busy.read(), 1);
        assert_eq!(counters.dropped_submits_chan_full.read(), 0);
        assert_eq!(counters.passthrough_submits.read(), 2);
    }

    /// A `RESULT_FAILED` element counts at its first `try_pop` —
    /// the block then resolves as the defined pass-through.
    #[test]
    fn result_failed_first_pop_counts() {
        let counters = RtLegCounters::fresh();
        let (mut leg, _submit_rx, mut result_tx) = counted_leg(2, counters.clone());
        let mut output = [0.0_f32; 8];
        run_block(&mut leg, &INPUT, &mut output).unwrap();
        // The child's rejection lands before block 1's drain — the
        // block-0 doorbell's `Reply{seq, Err}` shape.
        result_tx.try_push(mark_failed(BLOCK_SEQ_FLAG)).unwrap();
        run_block(&mut leg, &INPUT, &mut output).unwrap();
        assert_eq!(counters.results_failed_observed.read(), 1);
        assert_eq!(counters.passthrough_submits.read(), 2);
    }

    /// A `RESULT_FAILED` element stashed into `held` counts once
    /// at first pop — re-extracting it for its own block adds
    /// nothing (no double-count across the stash boundary).
    #[test]
    fn held_result_failed_reextraction_adds_nothing() {
        // depth 3 → lookahead 2: block 2's rejection arrives early
        // and is stashed during block 0's warmup drain.
        let counters = RtLegCounters::fresh();
        let (mut leg, mut submit_rx, mut result_tx) = counted_leg(3, counters.clone());
        let mut output = [0.0_f32; 8];
        result_tx.try_push(BLOCK_SEQ_FLAG).unwrap();
        result_tx.try_push(BLOCK_SEQ_FLAG | 1).unwrap();
        result_tx.try_push(mark_failed(BLOCK_SEQ_FLAG | 2)).unwrap();
        // Blocks 0..=4: block 4's drain resolves expected seq 2 out
        // of `held`. Draining the submit channel keeps every push
        // landing — no drops expected.
        for _ in 0..5 {
            run_block(&mut leg, &INPUT, &mut output).unwrap();
            while submit_rx.try_pop().is_ok() {}
        }
        assert_eq!(counters.results_failed_observed.read(), 1);
        assert_eq!(counters.dropped_submits.read(), 0);
        assert_eq!(counters.dropped_submits_slot_busy.read(), 0);
        assert_eq!(counters.dropped_submits_chan_full.read(), 0);
        assert_eq!(counters.passthrough_submits.read(), 5);
    }

    /// The counter cells live outside the leg — a checked-out,
    /// swapped or restored leg keeps writing into the same pairs
    /// the query surface reads; accumulation never resets.
    #[test]
    fn counters_accumulate_across_leg_instances() {
        let counters = RtLegCounters::fresh();
        let mut output = [0.0_f32; 8];
        {
            let (mut leg, _submit_rx, _result_tx) = counted_leg(3, counters.clone());
            run_block(&mut leg, &INPUT, &mut output).unwrap();
        }
        // A second leg minted from the same cells — the endpoint
        // checkout/restore shape — continues the totals.
        let (mut leg, _submit_rx, _result_tx) = counted_leg(3, counters.clone());
        run_block(&mut leg, &INPUT, &mut output).unwrap();
        assert_eq!(counters.passthrough_submits.read(), 2);
    }

    // ---------------------------------------------------------------
    // rf#1206 impl-s1 — crate-internal frame-indexed metadata plane.
    // These tests pin coordinates, correlation and fallback states only;
    // they are not positive evidence for the unswitched output data plane.
    // ---------------------------------------------------------------

    /// A leg armed with an explicit activation frame contract and the
    /// crate-internal frame-indexed mode enabled. The mode is selected
    /// after `arm`, the same ordering the composite attach seam uses.
    fn metadata_leg_staging(
        depth: u32,
        min_frames: u32,
        max_frames: u32,
    ) -> (RtLeg, Consumer<Submit>, Producer<u64>, Arc<Staging>) {
        let (submit_tx, submit_rx) = ruviform_rt::channel::<Submit>(depth as usize);
        let (result_tx, result_rx) = ruviform_rt::channel::<u64>(depth as usize);
        let mut leg = RtLeg::new(
            depth,
            depth - 1,
            submit_tx,
            result_rx,
            RtLegCounters::fresh(),
        );
        let staging = Arc::new(Staging::new_with_frame_contract(
            depth, min_frames, max_frames, 1,
        ));
        leg.arm(Arc::clone(&staging));
        leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        (leg, submit_rx, result_tx, staging)
    }

    fn metadata_leg(
        depth: u32,
        min_frames: u32,
        max_frames: u32,
    ) -> (RtLeg, Consumer<Submit>, Producer<u64>) {
        let (leg, submit_rx, result_tx, _staging) =
            metadata_leg_staging(depth, min_frames, max_frames);
        (leg, submit_rx, result_tx)
    }

    /// One provenance-preserving block whose length is the slice length.
    fn run_block_len(
        leg: &mut RtLeg,
        input: &[f32],
        output: &mut [f32],
    ) -> Result<EndpointProcessOutcome, HostError> {
        use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
        let in_list = [input];
        let input_view = PlanarBufferView::new(&in_list).unwrap();
        let inputs = [HostInput(&input_view)];
        let mut out_list = [&mut *output];
        let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
        let mut outputs = [HostOutput(&mut output_view)];
        leg.process_with_provenance(
            LifecycleState::Processing,
            &inputs,
            &mut outputs,
            EventList::empty(u32::try_from(input.len()).unwrap()),
            None,
        )
    }

    /// Variable valid lengths consume half-open stream-frame spans.
    /// The wire seq stays a monotone correlation key; after the first
    /// tiny block it no longer equals the stream-frame position.
    #[test]
    fn frame_indexed_cursor_tracks_valid_variable_lengths() {
        const DEPTH: u32 = 8;
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(DEPTH, 1, 128);
        let input = [0.5_f32; 128];
        let mut output = [0.0_f32; 128];
        let lengths = [1_usize, 127, 1, 100, 99];
        let starts = [0_u64, 1, 128, 129, 229];

        for (index, (&length, &start)) in lengths.iter().zip(&starts).enumerate() {
            run_block_len(&mut leg, &input[..length], &mut output[..length]).unwrap();
            let seq = BLOCK_SEQ_FLAG | index as u64;
            let entry = leg.frame_indexed_entry(seq).unwrap();
            assert_eq!(entry.stream_start_frame, start);
            assert_eq!(entry.frame_length, u32::try_from(length).unwrap());
            assert_eq!(entry.generation, 1);
            assert_eq!(entry.submit_disposition, FrameSubmitDisposition::Submitted);
            assert_eq!(entry.completion_state, FrameCompletionState::Pending);
            assert_eq!(entry.production_violation, None);
            if index >= 2 {
                assert_ne!(entry.stream_start_frame, index as u64);
            }
        }

        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 328)));
        assert_eq!(leg.next_block, lengths.len() as u64);
        assert_eq!(leg.frame_metadata.len(), DEPTH as usize);
    }

    /// Contract-invalid calls leave provenance metadata but do not
    /// consume stream-frame span. A later valid call starts at the
    /// uncompacted cursor — invalid stream time is never requantized.
    #[test]
    fn frame_indexed_contract_violations_do_not_advance_cursor() {
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(4, 4, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];

        run_block_len(&mut leg, &input[..2], &mut output[..2]).unwrap();
        let below_min = leg.frame_indexed_entry(BLOCK_SEQ_FLAG).unwrap();
        assert_eq!(
            below_min.production_violation,
            Some(FrameProductionViolation::BelowMinFrames)
        );
        assert_eq!(below_min.stream_start_frame, 0);
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 0)));

        run_block_len(&mut leg, &input[..0], &mut output[..0]).unwrap();
        let zero = leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 1).unwrap();
        assert_eq!(
            zero.production_violation,
            Some(FrameProductionViolation::ZeroLength)
        );
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 0)));

        let mut long_output = [0.0_f32; 9];
        let long_input = [0.5_f32; 9];
        assert!(matches!(
            run_block_len(&mut leg, &long_input, &mut long_output),
            Err(HostError::Ipc)
        ));
        assert_eq!(leg.next_block, 2);
        assert!(leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 2).is_none());
        assert_eq!(
            leg.frame_indexed_violations(),
            Some((3, Some(FrameProductionViolation::AboveMaxFrames)))
        );

        run_block_len(&mut leg, &input[..4], &mut output[..4]).unwrap();
        let valid = leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 2).unwrap();
        assert_eq!(valid.stream_start_frame, 0);
        assert_eq!(valid.frame_length, 4);
        assert_eq!(valid.production_violation, None);
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 4)));
    }

    /// The production validator is generation- and shape-aware even
    /// though normal reactivation resets the plane before the next
    /// call. These are fail-closed classifications, never silent
    /// legacy requantization.
    #[test]
    fn frame_production_violation_covers_generation_shape_and_wire_bounds() {
        let staging = Staging::new_with_frame_contract(3, 2, 8, 7);
        assert_eq!(
            RtLeg::frame_production_violation(&staging, 6, 4, 1, 0),
            Some(FrameProductionViolation::GenerationMismatch)
        );
        assert_eq!(
            RtLeg::frame_production_violation(&staging, 7, 4, 0, 0),
            Some(FrameProductionViolation::ChannelShape)
        );
        assert_eq!(
            RtLeg::frame_production_violation(
                &staging,
                7,
                4,
                1,
                wire::WIRE_MAX_EVENTS as usize + 1,
            ),
            Some(FrameProductionViolation::UnrepresentableBlock)
        );
        assert_eq!(
            RtLeg::frame_production_violation(&staging, 7, 4, 1, 0),
            None
        );
    }

    /// Strict-alternation budget exhaustion is a defined submit drop.
    /// Host-accepted stream time still advances; the cursor is not
    /// rewound to compact later frames into the dropped span.
    #[test]
    fn frame_indexed_slot_busy_is_submit_drop_and_cursor_still_advances() {
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(2, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        for (index, start) in [0_u64, 8, 16].iter().enumerate() {
            run_block_len(&mut leg, &input, &mut output).unwrap();
            let entry = leg
                .frame_indexed_entry(BLOCK_SEQ_FLAG | index as u64)
                .unwrap();
            assert_eq!(entry.stream_start_frame, *start);
        }

        let dropped = leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 2).unwrap();
        assert_eq!(
            dropped.submit_disposition,
            FrameSubmitDisposition::DroppedSlotBusy
        );
        assert_eq!(
            dropped.completion_state,
            FrameCompletionState::SubmitDropped
        );
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG | 2));
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 24)));
        assert_eq!(leg.frame_metadata.len(), 2);
    }

    /// The defensive submit-channel-full arm records its own drop
    /// disposition without changing the public fallback schema.
    #[test]
    fn frame_indexed_submit_channel_full_is_distinct_submit_drop() {
        let (mut submit_tx, _submit_rx) = ruviform_rt::channel::<Submit>(2);
        let (_result_tx, result_rx) = ruviform_rt::channel::<u64>(2);
        for seq in 0..2 {
            submit_tx
                .try_push(Submit {
                    seq: BLOCK_SEQ_FLAG | seq,
                    generation: 1,
                })
                .unwrap();
        }
        let mut leg = RtLeg::new(2, 1, submit_tx, result_rx, RtLegCounters::fresh());
        leg.arm(Arc::new(Staging::new_with_frame_contract(2, 1, 8, 1)));
        leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let entry = leg.frame_indexed_entry(BLOCK_SEQ_FLAG).unwrap();
        assert_eq!(
            entry.submit_disposition,
            FrameSubmitDisposition::DroppedSubmitChannelFull
        );
        assert_eq!(entry.completion_state, FrameCompletionState::SubmitDropped);
        assert_eq!(entry.stream_start_frame, 0);
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 8)));
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG));
    }

    /// Completion correlation follows the seq into host metadata: an
    /// early completion is `Held`, extraction at its own horizon is
    /// `Completed`, and `RESULT_FAILED` remains non-positive evidence.
    #[test]
    fn frame_indexed_completion_states_track_held_completed_and_failed() {
        let (mut leg, mut submit_rx, mut result_tx) = metadata_leg(3, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];

        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        result_tx.try_push(BLOCK_SEQ_FLAG).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        let held = leg.frame_indexed_entry(BLOCK_SEQ_FLAG).unwrap();
        assert_eq!(held.completion_state, FrameCompletionState::Held);
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG));

        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        assert_eq!(
            leg.frame_indexed_entry(BLOCK_SEQ_FLAG)
                .unwrap()
                .completion_state,
            FrameCompletionState::Completed
        );
        assert!(leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG));

        result_tx.try_push(mark_failed(BLOCK_SEQ_FLAG | 1)).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        assert_eq!(
            leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 1)
                .unwrap()
                .completion_state,
            FrameCompletionState::ResultFailed
        );
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG | 1));
    }

    /// A completion first observed after its own output horizon is
    /// `Late`: it still updates ordering/correlation bookkeeping but
    /// can never become positive evidence.
    #[test]
    fn frame_indexed_late_completion_is_distinct_and_non_positive() {
        let (mut leg, mut submit_rx, mut result_tx) = metadata_leg(3, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];

        for _ in 0..3 {
            run_block_len(&mut leg, &input, &mut output).unwrap();
            while submit_rx.try_pop().is_ok() {}
        }
        assert_eq!(
            leg.frame_indexed_entry(BLOCK_SEQ_FLAG)
                .unwrap()
                .completion_state,
            FrameCompletionState::Pending
        );

        result_tx.try_push(BLOCK_SEQ_FLAG).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        assert_eq!(
            leg.frame_indexed_completion_state(BLOCK_SEQ_FLAG),
            Some(FrameCompletionState::Late)
        );
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG));
    }

    /// Reactivation resets the stream cursor but not the monotone seq
    /// counter. The old generation's entries are cutoff metadata, and
    /// a late old-generation completion cannot become new-generation
    /// positive evidence.
    #[test]
    fn frame_indexed_reactivation_separates_cursor_generation_and_seq() {
        let (mut leg, mut submit_rx, mut result_tx) = metadata_leg(3, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 8)));

        leg.arm(Arc::new(Staging::new_with_frame_contract(3, 1, 8, 2)));
        assert!(
            !leg.staging
                .as_ref()
                .expect("rearmed staging")
                .frame_output
                .frame_valid(0)
        );
        assert_eq!(leg.frame_indexed_stream_position(), Some((2, 0)));
        let old = leg.frame_indexed_entry(BLOCK_SEQ_FLAG).unwrap();
        assert!(old.cutoff);

        result_tx.try_push(BLOCK_SEQ_FLAG).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        let stale = leg.frame_indexed_entry(BLOCK_SEQ_FLAG).unwrap();
        assert_eq!(
            stale.completion_state,
            FrameCompletionState::StaleGeneration
        );
        assert!(stale.cutoff);
        assert!(!leg.frame_indexed_completion_positive(BLOCK_SEQ_FLAG));

        let new = leg.frame_indexed_entry(BLOCK_SEQ_FLAG | 1).unwrap();
        assert_eq!(new.generation, 2);
        assert_eq!(new.stream_start_frame, 0);
        assert_eq!(new.frame_length, 8);
        assert!(new.seq > stale.seq);
        assert_eq!(leg.next_block, 2);
        assert_eq!(leg.frame_indexed_stream_position(), Some((2, 8)));
    }

    /// Publishes a successful staged output block the way the reader
    /// would: payload and result first, the seq tag last.
    fn publish_success_output(staging: &Staging, depth: u32, seq: u64, value: f32) {
        let slot = usize::try_from(seq % u64::from(depth)).unwrap();
        let stage = &staging.outs[slot];
        stage.frames.store(8, Ordering::Relaxed);
        stage.channels.store(1, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);
        for sample in &stage.samples[..8] {
            sample.store(value.to_bits(), Ordering::Relaxed);
        }
        stage.seq.store(seq, Ordering::Release);
    }

    /// Runs the existing current-window copy path once, with one real
    /// staged completion at the block-count horizon.
    fn copy_path_scenario(
        frame_indexed: bool,
    ) -> (EndpointProcessOutcome, [f32; 8], Vec<f32>, u32, u32) {
        const DEPTH: u32 = 3;
        let (submit_tx, _submit_rx) = ruviform_rt::channel::<Submit>(DEPTH as usize);
        let (mut result_tx, result_rx) = ruviform_rt::channel::<u64>(DEPTH as usize);
        let mut leg = RtLeg::new(
            DEPTH,
            DEPTH - 1,
            submit_tx,
            result_rx,
            RtLegCounters::fresh(),
        );
        let staging = Arc::new(Staging::new_with_frame_contract(DEPTH, 1, 8, 1));
        leg.arm(Arc::clone(&staging));
        if frame_indexed {
            leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        }
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        publish_success_output(&staging, DEPTH, BLOCK_SEQ_FLAG, 0.75);
        result_tx.try_push(BLOCK_SEQ_FLAG).unwrap();
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        (
            outcome,
            output,
            leg.last_output.clone(),
            leg.last_frames,
            leg.last_channels,
        )
    }

    /// Legacy disabled mode remains the pre-impl-s3 current-window copy
    /// path byte-for-byte. This is the non-switch half of the impl-s2
    /// boundary oracle.
    #[test]
    fn legacy_disabled_mode_keeps_current_window_copy_path() {
        let legacy = copy_path_scenario(false);
        assert_eq!(legacy.0.provenance, ProcessOutcomeProvenance::Observed);
        assert!(
            legacy
                .1
                .iter()
                .all(|&sample| sample.to_bits() == 0.75_f32.to_bits())
        );
        let mut expected_history = vec![0.0; legacy.2.len()];
        expected_history[..8].fill(0.75);
        assert_eq!(legacy.2, expected_history);
        assert_eq!(legacy.3, 8);
        assert_eq!(legacy.4, 1);
    }

    /// The internal positive gate switches the copy path. With no valid
    /// ring occupant the same completion is not contiguous positive data.
    #[test]
    fn internal_positive_mode_switches_copy_path_and_fails_closed() {
        let indexed = copy_path_scenario(true);
        assert_eq!(
            indexed.0.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
        );
        assert!(indexed.1.iter().all(|&sample| sample == 0.0));
    }

    /// Unique deterministic identity for one absolute source frame.
    fn frame_value(frame: u64) -> f32 {
        f32::from(u16::try_from(frame + 1).expect("test frames fit exact f32 range"))
    }

    /// Test-local ring oracle written directly against the stored tag and
    /// invalidation words. It deliberately does not call the production
    /// diagnostics classifier, so the tests compare implementation output
    /// with independent expected span algebra.
    fn independent_frame_ring_coverage(
        ring: &FrameOutputRing,
        source_start: u64,
        frames: u32,
    ) -> FrameRingCoverage {
        let mut coverage = FrameRingCoverage::default();
        for frame in 0..frames {
            let absolute = source_start + u64::from(frame);
            let offset = usize::try_from(absolute % ring.capacity_frames as u64).unwrap();
            let tag = ring.tags[offset].load(Ordering::Acquire);
            let invalidated = ring.diagnostic_invalidated[offset].load(Ordering::Acquire);
            let provisional = (absolute + 1) << 1;
            if tag == provisional | 1 {
                coverage.validated_frames += 1;
            } else if tag == provisional {
                coverage.provisional_frames += 1;
            } else if tag == 0 {
                if invalidated == absolute + 1 {
                    coverage.invalidated_frames += 1;
                } else {
                    coverage.missing_frames += 1;
                }
            } else {
                let occupant = ((tag & !1) >> 1) - 1;
                if occupant < absolute {
                    coverage.stale_frames += 1;
                } else {
                    coverage.mismatched_frames += 1;
                }
            }
        }
        coverage
    }

    /// Writes one ring tag directly for a production-scan fixture. This is
    /// not the oracle classifier; it only arranges occupant state that the
    /// production scanner must classify.
    fn write_ring_tag(ring: &FrameOutputRing, absolute: u64, validated: bool) {
        let offset = usize::try_from(absolute % ring.capacity_frames as u64).unwrap();
        let provisional = (absolute + 1) << 1;
        ring.tags[offset].store(provisional | u64::from(validated), Ordering::Release);
    }

    /// Stages one submitted block through the same contiguous slot
    /// publication and host-authored frame transpose the reader performs
    /// before completion publication.
    fn stage_frame_output(leg: &RtLeg, staging: &Staging, seq: u64, transpose: bool) {
        let entry = leg
            .frame_indexed_entry(seq)
            .expect("fresh exact frame metadata");
        let slot = usize::try_from(seq % u64::from(leg.depth)).unwrap();
        let stage = &staging.outs[slot];
        stage.frames.store(entry.frame_length, Ordering::Relaxed);
        stage.channels.store(1, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);
        for (frame, sample) in stage.samples[..entry.frame_length as usize]
            .iter()
            .enumerate()
        {
            sample.store(
                frame_value(entry.stream_start_frame + frame as u64).to_bits(),
                Ordering::Relaxed,
            );
        }
        stage.seq.store(seq, Ordering::Release);
        if transpose {
            let outcome = transpose_frame_output(
                stage,
                &staging.frame_output,
                entry.stream_start_frame,
                entry.frame_length,
                1,
                staging.frame_capacity,
                ProcessResult::CONTINUE,
            );
            leg.frame_metadata.note_transpose(seq, outcome);
            assert!(outcome.published());
        }
    }

    fn complete_frame_output(
        leg: &RtLeg,
        result_tx: &mut Producer<u64>,
        staging: &Staging,
        seq: u64,
        transpose: bool,
    ) {
        stage_frame_output(leg, staging, seq, transpose);
        result_tx.try_push(seq).unwrap();
    }

    fn complete_next_frame_output(
        leg: &RtLeg,
        submit_rx: &mut Consumer<Submit>,
        result_tx: &mut Producer<u64>,
        staging: &Staging,
        transpose: bool,
    ) {
        let submit = submit_rx.try_pop().expect("one submit per process call");
        complete_frame_output(leg, result_tx, staging, submit.seq, transpose);
    }

    /// Drives an in-order variable-shape stream. Every span start is the
    /// stream cursor before that call, so assertions derive `[t-L,t-L+n)`.
    fn drive_positive_stream(
        leg: &mut RtLeg,
        submit_rx: &mut Consumer<Submit>,
        result_tx: &mut Producer<u64>,
        staging: &Staging,
        lengths: &[usize],
    ) -> Vec<(u64, ProcessOutcomeProvenance, Vec<f32>)> {
        let mut records = Vec::new();
        for &length in lengths {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            let output_start = leg.frame_indexed_stream_position().unwrap().1;
            let outcome = run_block_len(leg, &input, &mut output).unwrap();
            complete_next_frame_output(leg, submit_rx, result_tx, staging, true);
            records.push((output_start, outcome.provenance, output));
        }
        records
    }

    /// Validates every observed sample against its unique absolute frame;
    /// warmup and fallback records are not positive evidence.
    fn assert_positive_frame_oracle(
        records: &[(u64, ProcessOutcomeProvenance, Vec<f32>)],
        latency: u64,
    ) -> usize {
        let mut observed = 0;
        for &(output_start, provenance, ref samples) in records {
            if provenance != ProcessOutcomeProvenance::Observed {
                continue;
            }
            observed += 1;
            let source_start = output_start - latency;
            for (offset, &sample) in samples.iter().enumerate() {
                let source_frame = source_start + offset as u64;
                assert_eq!(sample.to_bits(), frame_value(source_frame).to_bits());
            }
        }
        observed
    }

    /// Positive control W128/B100: output spans cross input-block
    /// boundaries and every sample carries its absolute frame identity.
    #[test]
    fn frame_indexed_positive_control_w128_b100_crosses_block_slices() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let records = drive_positive_stream(
            &mut leg,
            &mut submit_rx,
            &mut result_tx,
            &staging,
            &[100, 100, 100, 100, 100, 100],
        );
        let latency = u64::from(DEPTH - 1) * u64::from(MAX);
        assert!(assert_positive_frame_oracle(&records, latency) >= 3);
        let positive = records
            .iter()
            .find(|(_, provenance, _)| *provenance == ProcessOutcomeProvenance::Observed)
            .unwrap();
        let source_start = positive.0 - latency;
        assert!(source_start < 100 && source_start + positive.2.len() as u64 > 100);
    }

    /// Tiny-edge W128/B127 chains the end of one block and the start of
    /// the next at the large-edge shape.
    #[test]
    fn frame_indexed_tiny_edge_w128_b127_chains_127_1_boundary() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let records = drive_positive_stream(
            &mut leg,
            &mut submit_rx,
            &mut result_tx,
            &staging,
            &[127, 127, 127, 127],
        );
        let latency = u64::from(DEPTH - 1) * u64::from(MAX);
        assert!(assert_positive_frame_oracle(&records, latency) >= 1);
        let positive = records
            .iter()
            .find(|(_, provenance, _)| *provenance == ProcessOutcomeProvenance::Observed)
            .unwrap();
        let source_start = positive.0 - latency;
        assert!(source_start < 127 && source_start + positive.2.len() as u64 > 127);
    }

    /// Tiny-edge W128/B1 preserves independent one-frame positions in
    /// order rather than collapsing them into a block quantum.
    #[test]
    fn frame_indexed_tiny_edge_w128_b1_preserves_independent_positions() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let lengths = vec![1_usize; 270];
        let records =
            drive_positive_stream(&mut leg, &mut submit_rx, &mut result_tx, &staging, &lengths);
        let latency = u64::from(DEPTH - 1) * u64::from(MAX);
        assert!(assert_positive_frame_oracle(&records, latency) >= 10);
        let first = records
            .iter()
            .position(|(_, provenance, _)| *provenance == ProcessOutcomeProvenance::Observed)
            .unwrap();
        assert_eq!(records[first].2, vec![frame_value(0)]);
        assert_eq!(records[first + 1].2, vec![frame_value(1)]);
    }

    /// Alternating one-frame and max-minus-one blocks exercise both the
    /// `1+127` and `127+1` boundaries without duplicated or missing frames.
    #[test]
    fn frame_indexed_alternating_tiny_edges_have_no_duplicate_or_gap() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let mut lengths = Vec::new();
        for _ in 0..150 {
            lengths.push(1_usize);
            lengths.push(127_usize);
        }
        let records =
            drive_positive_stream(&mut leg, &mut submit_rx, &mut result_tx, &staging, &lengths);
        let latency = u64::from(DEPTH - 1) * u64::from(MAX);
        assert!(assert_positive_frame_oracle(&records, latency) >= 20);
    }

    /// A small logical ring (`C = D × M`) wraps repeatedly while positive
    /// output remains tied to absolute frame tags, never physical indices.
    #[test]
    fn frame_indexed_ring_wraparound_preserves_absolute_frame_identity() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 8;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let lengths = vec![1_usize; 61];
        let records =
            drive_positive_stream(&mut leg, &mut submit_rx, &mut result_tx, &staging, &lengths);
        let latency = u64::from(DEPTH - 1) * u64::from(MAX);
        assert!(assert_positive_frame_oracle(&records, latency) >= 40);
        assert!(61 > 2 * staging.frame_output.capacity_frames);
    }

    /// Variable-shape adversarial ordering: a block that completes after
    /// its physical horizon may already have been transposed by the
    /// reader, but its frames remain inside the fixed frame latency for
    /// later tiny output calls. The first drain that classifies it Late
    /// must invalidate those exact ring tags before the output copy.
    #[test]
    fn frame_indexed_late_variable_contributor_never_enters_positive_output() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        // seq0 consumes frame 0 but is never made available to the block-2
        // horizon. seq1 completes normally and is held as future evidence.
        run_len(&mut leg, 1);
        let seq0 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq0, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 127);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_len(&mut leg, 127);

        // The reader transposes seq0 before pushing its late completion.
        // seq2 then completes normally so the next non-warmup call has a
        // valid physical horizon while frame 0 is the sole source frame.
        complete_frame_output(&leg, &mut result_tx, &staging, seq0, true);
        run_len(&mut leg, 1);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        assert!(staging.frame_output.frame_provisional(0));
        assert!(!staging.frame_output.frame_valid(0));

        let input = [0.25_f32];
        let mut output = [0.0_f32];
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            leg.frame_indexed_completion_state(seq0),
            Some(FrameCompletionState::Late)
        );
        assert!(!staging.frame_output.frame_valid(0));
        assert_eq!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
        );
        assert_ne!(output[0].to_bits(), frame_value(0).to_bits());
    }

    /// The same variable-shape window must not depend on result-channel
    /// scan order: when the physical-horizon completion is ahead of a
    /// still-pending contributor completion, the contributor remains
    /// provisional and cannot satisfy the output copy.
    #[test]
    fn frame_indexed_pending_variable_contributor_never_enters_positive_output() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        run_len(&mut leg, 1);
        let seq0 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq0, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 127);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_len(&mut leg, 127);
        stage_frame_output(&leg, &staging, seq0, true);
        run_len(&mut leg, 1);

        // Push the physical-horizon seq2 before the late seq0. The next
        // drain returns at seq2 without classifying seq0, so frame 0 is
        // transposed but still completion-pending when it is sourced.
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        result_tx.try_push(seq0).unwrap();
        assert!(staging.frame_output.frame_provisional(0));

        let input = [0.25_f32];
        let mut output = [0.0_f32];
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            leg.frame_indexed_completion_state(seq0),
            Some(FrameCompletionState::Pending)
        );
        assert!(!staging.frame_output.frame_valid(0));
        assert_eq!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
        );
        assert_ne!(output[0].to_bits(), frame_value(0).to_bits());
    }

    /// A future completion is `Held` before its own ordering horizon. Its
    /// reader-transposed frames remain non-positive while held and are
    /// promoted only when strict extraction classifies them `Completed`.
    #[test]
    fn frame_indexed_held_variable_contributor_waits_for_ordering_promotion() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 8;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        run_len(&mut leg, 8);
        assert_eq!(submit_rx.try_pop().unwrap().seq, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 8);
        assert_eq!(submit_rx.try_pop().unwrap().seq, BLOCK_SEQ_FLAG | 1);
        run_len(&mut leg, 1);
        let seq2 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq2, BLOCK_SEQ_FLAG | 2);
        complete_frame_output(&leg, &mut result_tx, &staging, seq2, true);

        // At the seq1 horizon seq2 is future ordering evidence and is
        // held. It starts at frame 16 after the two full-size blocks.
        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq2),
            Some(FrameCompletionState::Held)
        );
        assert!(staging.frame_output.frame_provisional(16));
        assert!(!staging.frame_output.frame_valid(16));

        // The seq2 horizon extracts the held element before output
        // resolution; only that strict transition promotes frame 16.
        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq2),
            Some(FrameCompletionState::Completed)
        );
        assert!(staging.frame_output.frame_valid(16));
    }

    /// Future completion is ordering evidence only for its own horizon:
    /// it cannot rescue the currently missing output, but once strictly
    /// extracted and transposed it can serve its own source span.
    #[test]
    fn frame_indexed_out_of_order_completion_preserves_strict_ordering() {
        const DEPTH: u32 = 3;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let seq0 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq0, BLOCK_SEQ_FLAG);
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);

        output.fill(-1.0);
        let missing = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            missing.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing)
        );
        let observed = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(observed.provenance, ProcessOutcomeProvenance::Observed);
        assert!(output
            .iter()
            .enumerate()
            .all(|(frame, &sample)| sample.to_bits()
                == frame_value(8 + frame as u64).to_bits()));
    }

    /// A child-reported channel shape different from the host-staged
    /// production shape is a shape mismatch and publishes no ring frame.
    #[test]
    fn frame_indexed_transpose_rejects_channel_shape_mismatch() {
        let staging = Staging::new_with_frame_contract(3, 1, 8, 1);
        let stage = &staging.outs[0];
        stage.frames.store(1, Ordering::Relaxed);
        stage.channels.store(2, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);
        assert!(
            !transpose_frame_output(
                stage,
                &staging.frame_output,
                0,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        assert!(!staging.frame_output.frame_valid(0));
    }

    /// Once a newer absolute frame owns a wrapped physical position, a
    /// stale/late writer for the older frame cannot overwrite it.
    #[test]
    fn frame_indexed_ring_rejects_stale_late_overwrite() {
        let staging = Staging::new_with_frame_contract(3, 1, 8, 1);
        let stage = &staging.outs[0];
        stage.frames.store(1, Ordering::Relaxed);
        stage.channels.store(1, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);
        stage.samples[0].store(frame_value(0).to_bits(), Ordering::Relaxed);
        assert!(
            transpose_frame_output(
                stage,
                &staging.frame_output,
                0,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        stage.samples[0].store(frame_value(24).to_bits(), Ordering::Relaxed);
        assert!(
            transpose_frame_output(
                stage,
                &staging.frame_output,
                24,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        stage.samples[0].store(frame_value(0).to_bits(), Ordering::Relaxed);
        assert!(
            !transpose_frame_output(
                stage,
                &staging.frame_output,
                0,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        assert_eq!(staging.frame_output.sample(0, 24), frame_value(24));
        assert!(!staging.frame_output.frame_valid(0));
    }

    /// Completion without a valid ring occupant (reader lag or transpose
    /// rejection) cannot be laundered into positive output.
    #[test]
    fn frame_indexed_missing_ring_occupant_falls_back() {
        const DEPTH: u32 = 3;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, false);
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
        );
    }

    /// A missing completion at the positive horizon remains Missing even
    /// if unrelated ring memory happens to be occupied.
    #[test]
    fn frame_indexed_missing_completion_falls_back() {
        const DEPTH: u32 = 3;
        let (mut leg, _submit_rx, _result_tx, _staging) = metadata_leg_staging(DEPTH, 1, 8);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing)
        );
    }

    /// Submit drops retain distinct provenance in the positive path.
    #[test]
    fn frame_indexed_submit_drop_is_not_positive_output() {
        const DEPTH: u32 = 2;
        let (mut submit_tx, _submit_rx_keep) = ruviform_rt::channel::<Submit>(DEPTH as usize);
        let (_result_tx, result_rx) = ruviform_rt::channel::<u64>(DEPTH as usize);
        for seq in 0..2 {
            submit_tx
                .try_push(Submit {
                    seq: BLOCK_SEQ_FLAG | seq,
                    generation: 1,
                })
                .unwrap();
        }
        let mut leg = RtLeg::new(
            DEPTH,
            DEPTH - 1,
            submit_tx,
            result_rx,
            RtLegCounters::fresh(),
        );
        leg.arm(Arc::new(Staging::new_with_frame_contract(DEPTH, 1, 8, 1)));
        leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            outcome.provenance,
            ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::SubmitDropped)
        );
    }

    /// Observer-off remains the fast path: no observation is constructed
    /// even though frame-indexed production metadata still exists.
    #[test]
    fn frame_ring_diagnostics_disabled_produces_no_observation() {
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(3, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        assert!(leg.frame_ring_observation().is_none());
    }

    /// Warmup records expose stream cursor, production span, fixed latency,
    /// ring capacity and warmup coverage without exposing PCM samples.
    #[test]
    fn frame_ring_diagnostics_warmup_records_stream_geometry() {
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.activation_generation, 1);
        assert_eq!(obs.stream_cursor_before, 0);
        assert_eq!(obs.stream_cursor_after, 8);
        assert_eq!(obs.production_input_start, 0);
        assert_eq!(obs.production_input_frames, 8);
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.output_source_frames, 8);
        assert_eq!(obs.fixed_latency_frames, 16);
        assert_eq!(obs.ring_capacity_frames, 24);
        assert_eq!(obs.coverage.warmup_frames, 8);
        assert_eq!(obs.coverage.classified_frames(), 8);
        assert_eq!(
            obs.completion,
            FrameRingCompletionObservation::NotApplicable
        );
        assert_eq!(obs.output, FrameRingOutputObservation::Warmup);
        assert_eq!(obs.fallbacks_total, 1);
    }

    /// A variable-length call can straddle negative stream time and real
    /// ring coverage. Only the negative portion is warmup; the real portion
    /// is scanned from absolute frame zero.
    #[test]
    fn frame_ring_diagnostics_warmup_straddle_scans_real_portion() {
        let (mut leg, _submit_rx, _result_tx, staging) = metadata_leg_staging(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        for absolute in 0..4 {
            write_ring_tag(&staging.frame_output, absolute, true);
        }
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input[..4], &mut output[..4]).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let scan = RtLeg::scan_frame_ring_coverage(&staging.frame_output, 0, 4);
        assert_eq!(scan.validated_frames, 4);
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.stream_cursor_before, 12);
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.output_source_frames, 8);
        assert_eq!(obs.fixed_latency_frames, 16);
        assert_eq!(obs.coverage.warmup_frames, 4);
        assert_eq!(obs.coverage.validated_frames, 4);
        assert_eq!(obs.coverage.missing_frames, 0);
        assert_eq!(obs.coverage.classified_frames(), 8);
        assert_eq!(obs.output, FrameRingOutputObservation::Mixed);
    }

    /// A positive validated span reports exact validated coverage and the
    /// ordering/transpose classifications independently from sample values.
    #[test]
    fn frame_ring_diagnostics_positive_span_reports_validated_coverage() {
        const DEPTH: u32 = 3;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let records = drive_positive_stream(
            &mut leg,
            &mut submit_rx,
            &mut result_tx,
            &staging,
            &[8, 8, 8],
        );
        assert!(assert_positive_frame_oracle(&records, 16) >= 1);
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.stream_cursor_before, 16);
        assert_eq!(obs.stream_cursor_after, 24);
        assert_eq!(obs.production_input_start, 16);
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.output_source_frames, 8);
        assert_eq!(obs.fixed_latency_frames, 16);
        assert_eq!(obs.ring_capacity_frames, 24);
        assert_eq!(obs.expected_sequence, BLOCK_SEQ_FLAG);
        assert_eq!(obs.coverage.validated_frames, 8);
        assert_eq!(obs.coverage.classified_frames(), 8);
        assert_eq!(obs.completion, FrameRingCompletionObservation::Completed);
        assert_eq!(obs.transpose, FrameRingTransposeObservation::Published);
        assert_eq!(obs.output, FrameRingOutputObservation::Validated);
        assert_eq!(obs.promotions_total, 1);
        assert_eq!(obs.invalidations_total, 0);
        assert_eq!(obs.submit_drops_total, 0);
        assert_eq!(obs.fallbacks_total, 2);
    }

    /// A missing horizon is represented as coverage/completion state, not
    /// inferred by consumers from absent records or sample contents.
    #[test]
    fn frame_ring_diagnostics_missing_completion_reports_missing_coverage() {
        let (mut leg, _submit_rx, _result_tx) = metadata_leg(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.completion, FrameRingCompletionObservation::Pending);
        assert_eq!(obs.output, FrameRingOutputObservation::Missing);
        assert_eq!(obs.coverage.missing_frames, 8);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.fallbacks_total, 3);
    }

    /// Reader shape rejection is a distinct transpose observation while the
    /// output coverage still fails closed as missing ring evidence.
    #[test]
    fn frame_ring_diagnostics_shape_rejection_is_distinct_from_coverage() {
        const DEPTH: u32 = 3;
        let (mut leg, _submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let seq = BLOCK_SEQ_FLAG;
        let entry = leg.frame_indexed_entry(seq).expect("seq0 metadata");
        let stage = &staging.outs[0];
        stage.frames.store(entry.frame_length, Ordering::Relaxed);
        stage.channels.store(2, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);
        stage.seq.store(seq, Ordering::Release);
        let transpose = transpose_frame_output(
            stage,
            &staging.frame_output,
            entry.stream_start_frame,
            entry.frame_length,
            1,
            staging.frame_capacity,
            ProcessResult::CONTINUE,
        );
        assert_eq!(transpose, FrameTransposeOutcome::RejectedShape);
        leg.frame_metadata.note_transpose(seq, transpose);
        result_tx.try_push(seq).unwrap();

        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert!(matches!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Mismatch)
        ));
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.completion, FrameRingCompletionObservation::Completed);
        assert_eq!(obs.transpose, FrameRingTransposeObservation::RejectedShape);
        assert_eq!(obs.coverage.missing_frames, 8);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.output, FrameRingOutputObservation::Missing);
    }

    /// Overwrite-conflict publication reaches the fixed record as the
    /// distinct transpose classification rather than collapsing into missing
    /// coverage. The independent wrapped-occupant oracle is the following
    /// newer/stale overwrite test.
    #[test]
    fn frame_ring_diagnostics_overwrite_conflict_reports_rejected_transpose() {
        const DEPTH: u32 = 3;
        let (mut leg, _submit_rx, _result_tx, _staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let seq = BLOCK_SEQ_FLAG;
        assert!(leg.frame_indexed_entry(seq).is_some());
        leg.frame_metadata
            .note_transpose(seq, FrameTransposeOutcome::RejectedOverwrite);
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.expected_sequence, seq);
        assert_eq!(
            obs.transpose,
            FrameRingTransposeObservation::RejectedOverwrite
        );
        assert_eq!(obs.coverage.missing_frames, 8);
        assert_eq!(obs.output, FrameRingOutputObservation::Missing);
    }

    /// Failed completion invalidation is visible as exact-span coverage and
    /// as an invalidation counter, separate from a merely missing occupant.
    #[test]
    fn frame_ring_diagnostics_failed_completion_reports_invalidated_span() {
        const DEPTH: u32 = 3;
        let (mut leg, _submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        let seq = BLOCK_SEQ_FLAG;
        stage_frame_output(&leg, &staging, seq, true);
        result_tx.try_push(mark_failed(seq)).unwrap();
        run_block_len(&mut leg, &input, &mut output).unwrap();
        assert_eq!(
            leg.frame_indexed_completion_state(seq),
            Some(FrameCompletionState::ResultFailed)
        );

        let outcome = run_block_len(&mut leg, &input, &mut output).unwrap();
        assert!(matches!(
            outcome.provenance,
            ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Rejected)
        ));
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.output, FrameRingOutputObservation::Invalidated);
        assert_eq!(obs.coverage.invalidated_frames, 8);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.invalidations_total, 1);
    }

    /// A deliberate state exclusion frees the slot and reports a
    /// stronger non-delivery result than an unknown plugin error in
    /// both data modes. A frame-indexed rejected span must never be
    /// promoted even if its staged bytes happen to match.
    #[test]
    fn state_operation_exclusion_is_explicit_in_both_data_modes() {
        const DEPTH: u32 = 3;
        let input = [0.5_f32; 8];
        let seq = BLOCK_SEQ_FLAG;
        for frame_indexed in [false, true] {
            let (mut leg, mut submit_rx, mut result_tx, staging) =
                metadata_leg_staging(DEPTH, 1, 8);
            if !frame_indexed {
                leg.set_frame_metadata_mode(FrameMetadataMode::Disabled);
            }
            let mut output = [0.0_f32; 8];
            run_block_len(&mut leg, &input, &mut output).unwrap();
            assert_eq!(submit_rx.try_pop().unwrap().seq, seq);
            if frame_indexed {
                stage_frame_output(&leg, &staging, seq, true);
            }
            result_tx.try_push(mark_state_operation(seq)).unwrap();
            run_block_len(&mut leg, &input, &mut output).unwrap();
            let outcome = assert_no_alloc::assert_no_alloc(|| {
                run_block_len(&mut leg, &input, &mut output).unwrap()
            });
            assert_eq!(
                outcome.provenance,
                ProcessOutcomeProvenance::Substituted(
                    ProcessOutcomeSubstitution::StateOperationInProgress
                )
            );
            if frame_indexed {
                assert_eq!(
                    leg.frame_indexed_completion_state(seq),
                    Some(FrameCompletionState::ResultFailed)
                );
                assert!(!staging.frame_output.frame_valid(0));
            }
            assert!(output.iter().all(|sample| *sample == 0.0));
        }
    }

    #[test]
    fn rt_quiesced_capture_refusal_is_explicit_and_allocation_free() {
        use super::super::capture::QuiescedCaptureError;
        let input = [0.5_f32; 8];
        for frame_indexed in [false, true] {
            let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(3, 1, 8);
            if !frame_indexed {
                leg.set_frame_metadata_mode(FrameMetadataMode::Disabled);
            }
            let tracker = Arc::clone(&leg.counters.capture);
            let lease = tracker.close().unwrap();
            let mut output = [0.0_f32; 8];
            let refused = assert_no_alloc::assert_no_alloc(|| {
                // Two warmup calls, then the first denied production's
                // horizon. No input/event may enter the actual submit queue.
                for _ in 0..2 {
                    run_block_len(&mut leg, &input, &mut output).unwrap();
                }
                run_block_len(&mut leg, &input, &mut output).unwrap()
            });
            assert_eq!(
                refused.provenance,
                ProcessOutcomeProvenance::Substituted(
                    ProcessOutcomeSubstitution::StateOperationInProgress
                )
            );
            assert!(submit_rx.try_pop().is_err());
            assert_eq!(tracker.watermark().capture_denials, 3);
            assert_eq!(tracker.watermark().submitted, 0);
            assert_eq!(lease.finish(), Err(QuiescedCaptureError::ProcessAttempted));
            assert!(!tracker.admission_closed());
            // Release does not reset the seq or replay a denied production.
            let _ = run_block_len(&mut leg, &input, &mut output).unwrap();
            let resumed = submit_rx.try_pop().unwrap();
            assert_eq!(resumed.seq, BLOCK_SEQ_FLAG | 3);
            if frame_indexed {
                stage_frame_output(&leg, &staging, resumed.seq, true);
            }
            result_tx.try_push(resumed.seq).unwrap();
        }
    }

    /// A reader-transposed contributor whose completion is still pending
    /// remains provisional in the exact output source span. The oracle is
    /// the independent stream algebra `[t-L,t-L+n)`, not the output bytes.
    #[test]
    fn frame_ring_diagnostics_pending_contributor_reports_provisional_span() {
        const DEPTH: u32 = 3;
        const MAX: u32 = 128;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, MAX);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        run_len(&mut leg, 1);
        let seq0 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq0, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 127);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_len(&mut leg, 127);
        stage_frame_output(&leg, &staging, seq0, true);
        run_len(&mut leg, 1);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        result_tx.try_push(seq0).unwrap();
        assert!(staging.frame_output.frame_provisional(0));

        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq0),
            Some(FrameCompletionState::Pending)
        );
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.stream_cursor_before, 256);
        assert_eq!(obs.production_input_start, 256);
        assert_eq!(obs.production_input_frames, 1);
        assert_eq!(obs.fixed_latency_frames, 256);
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.output_source_frames, 1);
        assert_eq!(obs.coverage.provisional_frames, 1);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.coverage.invalidated_frames, 0);
        assert_eq!(obs.coverage.classified_frames(), 1);
        assert_eq!(obs.output, FrameRingOutputObservation::Provisional);
        assert_eq!(obs.completion, FrameRingCompletionObservation::Completed);
        assert_eq!(obs.drained_completion_sequence, BLOCK_SEQ_FLAG | 2);
        assert_eq!(
            obs.drained_completion,
            FrameRingCompletionObservation::Completed
        );
    }

    /// A future completion is visible as drained `Held` ordering evidence
    /// before its strict horizon. Its transposed frames are provisional in
    /// an independent exact-span scan and promote only when the held element
    /// is extracted as `Completed`.
    #[test]
    fn frame_ring_diagnostics_held_completion_tracks_ordering_promotion() {
        const DEPTH: u32 = 3;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        run_len(&mut leg, 8);
        assert_eq!(submit_rx.try_pop().unwrap().seq, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 8);
        assert_eq!(submit_rx.try_pop().unwrap().seq, BLOCK_SEQ_FLAG | 1);
        run_len(&mut leg, 1);
        let seq2 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq2, BLOCK_SEQ_FLAG | 2);
        complete_frame_output(&leg, &mut result_tx, &staging, seq2, true);

        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq2),
            Some(FrameCompletionState::Held)
        );
        let held_obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(held_obs.output_source_start, 1);
        assert_eq!(held_obs.output_source_frames, 1);
        assert_eq!(held_obs.coverage.missing_frames, 1);
        assert_eq!(held_obs.completion, FrameRingCompletionObservation::Pending);
        assert_eq!(held_obs.drained_completion_sequence, seq2);
        assert_eq!(
            held_obs.drained_completion,
            FrameRingCompletionObservation::Held
        );
        let held_span = independent_frame_ring_coverage(&staging.frame_output, 16, 1);
        assert_eq!(held_span.provisional_frames, 1);
        assert_eq!(held_span.validated_frames, 0);

        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq2),
            Some(FrameCompletionState::Completed)
        );
        let completed_obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(completed_obs.drained_completion_sequence, seq2);
        assert_eq!(
            completed_obs.drained_completion,
            FrameRingCompletionObservation::Completed
        );
        let promoted_span = independent_frame_ring_coverage(&staging.frame_output, 16, 1);
        assert_eq!(promoted_span.validated_frames, 1);
        assert_eq!(promoted_span.provisional_frames, 0);
    }

    /// A late contributor can already occupy the ring when strict ordering
    /// classifies it. The first output call that scans its exact source span
    /// reports invalidated coverage and the cumulative invalidation count.
    #[test]
    fn frame_ring_diagnostics_late_invalidation_reports_exact_invalidated_span() {
        const DEPTH: u32 = 5;
        const MAX: u32 = 128;
        let (submit_tx, mut submit_rx) = ruviform_rt::channel::<Submit>(DEPTH as usize);
        let (mut result_tx, result_rx) = ruviform_rt::channel::<u64>(DEPTH as usize);
        let mut leg = RtLeg::new(DEPTH, 2, submit_tx, result_rx, RtLegCounters::fresh());
        let staging = Arc::new(Staging::new_with_frame_contract(DEPTH, 1, MAX, 1));
        leg.arm(Arc::clone(&staging));
        leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let run_len = |leg: &mut RtLeg, length: usize| {
            let input = vec![0.25_f32; length];
            let mut output = vec![0.0_f32; length];
            run_block_len(leg, &input, &mut output).unwrap();
        };

        run_len(&mut leg, 1);
        let seq0 = submit_rx.try_pop().unwrap().seq;
        assert_eq!(seq0, BLOCK_SEQ_FLAG);
        run_len(&mut leg, 127);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_len(&mut leg, 127);
        complete_frame_output(&leg, &mut result_tx, &staging, seq0, true);
        run_len(&mut leg, 1);
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        assert!(staging.frame_output.frame_provisional(0));

        run_len(&mut leg, 1);
        assert_eq!(
            leg.frame_indexed_completion_state(seq0),
            Some(FrameCompletionState::Late)
        );
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.stream_cursor_before, 256);
        assert_eq!(obs.fixed_latency_frames, 256);
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.output_source_frames, 1);
        assert_eq!(obs.coverage.invalidated_frames, 1);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.coverage.provisional_frames, 0);
        assert_eq!(obs.coverage.classified_frames(), 1);
        assert_eq!(obs.output, FrameRingOutputObservation::Invalidated);
        assert_eq!(obs.invalidations_total, 1);
    }

    /// After the ring wraps, an old exact occupant at the same physical
    /// position is stale evidence for the newer source span. The oracle is
    /// `frame 24` aliasing `frame 0` modulo `C = 24`.
    #[test]
    fn frame_ring_diagnostics_stale_wrapped_occupant_reports_exact_stale_span() {
        const DEPTH: u32 = 3;
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(DEPTH, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];

        run_block_len(&mut leg, &input, &mut output).unwrap();
        let seq0 = submit_rx.try_pop().unwrap().seq;
        complete_frame_output(&leg, &mut result_tx, &staging, seq0, true);
        for _ in 0..5 {
            run_block_len(&mut leg, &input, &mut output).unwrap();
        }

        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.stream_cursor_before, 40);
        assert_eq!(obs.fixed_latency_frames, 16);
        assert_eq!(obs.ring_capacity_frames, 24);
        assert_eq!(obs.output_source_start, 24);
        assert_eq!(obs.output_source_frames, 8);
        assert_eq!(obs.coverage.stale_frames, 8);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.coverage.mismatched_frames, 0);
        assert_eq!(obs.coverage.classified_frames(), 8);
        assert_eq!(obs.output, FrameRingOutputObservation::StaleOrMismatched);
    }

    /// A newer wrapped occupant is distinct from an older stale occupant,
    /// and a stale writer cannot overwrite it. This direct ring oracle uses
    /// one physical position shared by frames `0` and `24` modulo `C = 24`.
    #[test]
    fn frame_ring_diagnostics_newer_wrapped_occupant_and_overwrite_conflict_are_distinct() {
        let staging = Staging::new_with_frame_contract(3, 1, 8, 1);
        let stage = &staging.outs[0];
        stage.frames.store(1, Ordering::Relaxed);
        stage.channels.store(1, Ordering::Relaxed);
        stage
            .result
            .store(pack_result(ProcessResult::CONTINUE), Ordering::Relaxed);

        stage.samples[0].store(frame_value(0).to_bits(), Ordering::Relaxed);
        assert!(
            transpose_frame_output(
                stage,
                &staging.frame_output,
                0,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        let initial = independent_frame_ring_coverage(&staging.frame_output, 0, 1);
        assert_eq!(initial.provisional_frames, 1);

        stage.samples[0].store(frame_value(24).to_bits(), Ordering::Relaxed);
        assert!(
            transpose_frame_output(
                stage,
                &staging.frame_output,
                24,
                1,
                1,
                8,
                ProcessResult::CONTINUE,
            )
            .published()
        );
        let newer_at_old_query = independent_frame_ring_coverage(&staging.frame_output, 0, 1);
        assert_eq!(newer_at_old_query.mismatched_frames, 1);
        assert_eq!(newer_at_old_query.stale_frames, 0);
        let newer_exact = independent_frame_ring_coverage(&staging.frame_output, 24, 1);
        assert_eq!(newer_exact.provisional_frames, 1);

        stage.samples[0].store(frame_value(0).to_bits(), Ordering::Relaxed);
        let rejected = transpose_frame_output(
            stage,
            &staging.frame_output,
            0,
            1,
            1,
            8,
            ProcessResult::CONTINUE,
        );
        assert_eq!(rejected, FrameTransposeOutcome::RejectedOverwrite);
        let after_reject_old = independent_frame_ring_coverage(&staging.frame_output, 0, 1);
        assert_eq!(after_reject_old.mismatched_frames, 1);
        let after_reject_new = independent_frame_ring_coverage(&staging.frame_output, 24, 1);
        assert_eq!(after_reject_new.provisional_frames, 1);
        assert_eq!(staging.frame_output.sample(0, 24), frame_value(24));
    }

    /// The output precedence is explicit: invalidation dominates ordering
    /// provisional evidence, provisional evidence dominates occupant
    /// conflicts, occupant conflicts dominate missing evidence, and a
    /// validated/missing mixture is `Mixed`.
    #[test]
    fn frame_ring_diagnostics_output_priority_truth_table() {
        fn coverage(
            validated: u32,
            provisional: u32,
            missing: u32,
            mismatched: u32,
            invalidated: u32,
        ) -> FrameRingCoverage {
            let mut coverage = FrameRingCoverage::default();
            coverage.validated_frames = validated;
            coverage.provisional_frames = provisional;
            coverage.missing_frames = missing;
            coverage.mismatched_frames = mismatched;
            coverage.invalidated_frames = invalidated;
            coverage
        }
        let outcome = EndpointProcessOutcome::observed(ProcessResult::CONTINUE);
        let classify = |coverage| {
            RtLeg::frame_ring_output_observation(
                coverage,
                4,
                false,
                FrameRingCompletionObservation::Completed,
                outcome,
            )
        };
        assert_eq!(
            classify(coverage(0, 1, 0, 0, 3)),
            FrameRingOutputObservation::Invalidated
        );
        assert_eq!(
            classify(coverage(0, 2, 0, 2, 0)),
            FrameRingOutputObservation::Provisional
        );
        assert_eq!(
            classify(coverage(0, 0, 2, 2, 0)),
            FrameRingOutputObservation::StaleOrMismatched
        );
        assert_eq!(
            classify(coverage(2, 0, 2, 0, 0)),
            FrameRingOutputObservation::Mixed
        );
        let mut full_warmup = FrameRingCoverage::default();
        full_warmup.warmup_frames = 4;
        assert_eq!(classify(full_warmup), FrameRingOutputObservation::Warmup);
        let mut straddled = FrameRingCoverage::default();
        straddled.warmup_frames = 2;
        straddled.validated_frames = 2;
        assert_eq!(classify(straddled), FrameRingOutputObservation::Mixed);
    }

    /// The production scanner and enabled observation expose a newer wrapped
    /// occupant as `mismatched_frames`, not only the test-local oracle.
    #[test]
    fn frame_ring_diagnostics_production_scan_reports_mismatched_newer_occupant() {
        let (mut leg, _submit_rx, _result_tx, staging) = metadata_leg_staging(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        for absolute in 24..32 {
            write_ring_tag(&staging.frame_output, absolute, true);
        }
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        for _ in 0..3 {
            run_block_len(&mut leg, &input, &mut output).unwrap();
        }

        let scan = RtLeg::scan_frame_ring_coverage(&staging.frame_output, 0, 8);
        assert_eq!(scan.mismatched_frames, 8);
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.coverage.mismatched_frames, 8);
        assert_eq!(obs.output, FrameRingOutputObservation::StaleOrMismatched);
    }

    /// The production scanner and enabled observation expose mixed validated
    /// and missing evidence as `Mixed` with exact per-category counts.
    #[test]
    fn frame_ring_diagnostics_production_scan_reports_mixed_validated_missing_span() {
        let (mut leg, _submit_rx, _result_tx, staging) = metadata_leg_staging(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        for absolute in 0..4 {
            write_ring_tag(&staging.frame_output, absolute, true);
        }
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];
        for _ in 0..3 {
            run_block_len(&mut leg, &input, &mut output).unwrap();
        }

        let scan = RtLeg::scan_frame_ring_coverage(&staging.frame_output, 0, 8);
        assert_eq!(scan.validated_frames, 4);
        assert_eq!(scan.missing_frames, 4);
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.output_source_start, 0);
        assert_eq!(obs.coverage.validated_frames, 4);
        assert_eq!(obs.coverage.missing_frames, 4);
        assert_eq!(obs.output, FrameRingOutputObservation::Mixed);
    }

    /// A submit that never enters the child queue is reported as a submit
    /// drop at its physical horizon, with the cumulative drop counter in the
    /// same fixed record.
    #[test]
    fn frame_ring_diagnostics_submit_drop_reports_horizon_and_counter() {
        const DEPTH: u32 = 2;
        let (mut submit_tx, mut submit_rx) = ruviform_rt::channel::<Submit>(DEPTH as usize);
        let (_result_tx, result_rx) = ruviform_rt::channel::<u64>(DEPTH as usize);
        for seq in 0..2 {
            submit_tx
                .try_push(Submit {
                    seq: BLOCK_SEQ_FLAG | seq,
                    generation: 1,
                })
                .unwrap();
        }
        let mut leg = RtLeg::new(
            DEPTH,
            DEPTH - 1,
            submit_tx,
            result_rx,
            RtLegCounters::fresh(),
        );
        leg.arm(Arc::new(Staging::new_with_frame_contract(DEPTH, 1, 8, 1)));
        leg.set_frame_metadata_mode(FrameMetadataMode::FrameIndexedPcmV1);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.25_f32; 8];
        let mut output = [0.0_f32; 8];

        run_block_len(&mut leg, &input, &mut output).unwrap();
        while submit_rx.try_pop().is_ok() {}
        run_block_len(&mut leg, &input, &mut output).unwrap();

        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.expected_sequence, BLOCK_SEQ_FLAG);
        assert_eq!(
            obs.completion,
            FrameRingCompletionObservation::SubmitDropped
        );
        assert_eq!(obs.output, FrameRingOutputObservation::SubmitDropped);
        assert_eq!(obs.submit_drops_total, 1);
        assert_eq!(obs.coverage.missing_frames, 8);
        assert_eq!(obs.coverage.validated_frames, 0);
    }

    /// Enabled diagnostics use the same bounded indexed RT path as the
    /// metadata plane: the warm positive call performs no allocation.
    #[test]
    fn rt_frame_ring_diagnostics_enabled_process_no_alloc() {
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(3, 1, 8);
        leg.frame_ring_diagnostics_control().set_enabled(true);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        let outcome = assert_no_alloc::assert_no_alloc(|| {
            run_block_len(&mut leg, &input, &mut output).unwrap()
        });
        assert_eq!(outcome.provenance, ProcessOutcomeProvenance::Observed);
        let obs = leg.frame_ring_observation().expect("enabled observation");
        assert_eq!(obs.output, FrameRingOutputObservation::Validated);
        assert_eq!(obs.coverage.validated_frames, 8);
    }

    /// Issue #22 lane supplement: enabling the metadata plane adds
    /// only bounded indexed writes to `process`; fixture setup and the
    /// warm-up call stay outside the no-allocation window.
    #[test]
    fn rt_frame_indexed_metadata_process_no_alloc() {
        let (mut leg, mut submit_rx, mut result_tx, staging) = metadata_leg_staging(3, 1, 8);
        let input = [0.5_f32; 8];
        let mut output = [0.0_f32; 8];
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        run_block_len(&mut leg, &input, &mut output).unwrap();
        complete_next_frame_output(&leg, &mut submit_rx, &mut result_tx, &staging, true);
        let outcome = assert_no_alloc::assert_no_alloc(|| {
            run_block_len(&mut leg, &input, &mut output).unwrap()
        });
        assert_eq!(outcome.provenance, ProcessOutcomeProvenance::Observed);
        assert_eq!(leg.frame_indexed_stream_position(), Some((1, 24)));
        assert!(
            output
                .iter()
                .enumerate()
                .all(|(frame, &sample)| sample.to_bits() == frame_value(frame as u64).to_bits())
        );
    }
}
