//! Opt-in L1 host-side capture admission and correlated receipt accounting.
//!
//! No wire encoding: the worker still performs the existing read-only state
//! hook on its ABI owner. This proof covers the host's block/control boundary,
//! not arbitrary plugin-private mutation or consumer transport semantics.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ruviform_plugin_core::wire;
use ruviform_plugin_core::{
    HostError, LifecycleState, ParameterEnumerationStatus, ParameterSnapshot,
};

use super::L1Instance;
use super::data::EndpointDetachToken;

// The single RT producer adds ACTIVE and one call epoch in one RMW. The
// control owner adds CLOSED in one RMW; whichever operation won determines
// whether that call was admitted. A later close cannot miss an earlier call.
// All accepted/denied calls release ACTIVE only after their staging/bookkeeping.
const CLOSED: u64 = 1;
const ACTIVE: u64 = 2;
const CALL: u64 = 4;

/// One-shot host-minted request. Preparing a ticket does not suspend processing.
/// The ticket belongs to one endpoint attach and activation and expires without
/// ever opening a lease. Only the originating host can consume it.
#[derive(Debug)]
pub struct QuiescedCaptureTicket {
    pub(crate) endpoint: EndpointDetachToken,
    pub(crate) activation: u64,
    pub(crate) nonce: u64,
    pub(crate) expires: Instant,
}

/// Positive and negative delivery evidence frozen when the admission gate
/// is closed and every accepted submit has received a terminal *host* receipt.
/// Counts are mint-lifetime, not counts of applied MIDI or returned PCM. In
/// particular a child reply can be a rejection even when the RT horizon
/// already substituted its output.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuiescedCaptureWatermark {
    /// Valid data-plane calls admitted or refused by the host gate.
    pub calls: u64,
    /// Doorbells accepted into the driver's submit queue.
    pub submitted: u64,
    /// Every accepted submit's terminal receipt, including synthetic losses.
    pub settled: u64,
    /// Non-error child process completions. Not proof the RT consumer heard PCM.
    pub child_completed: u64,
    /// Explicit child error replies (no successful process acknowledgement).
    pub child_rejected: u64,
    /// Child returned an error `ProcessResult`; mutation may have occurred.
    pub child_process_error: u64,
    /// Accepted submits known to have never rung a doorbell.
    pub never_rung: u64,
    /// In-flight work lost at terminal convergence.
    pub abandoned: u64,
    /// Result-channel enqueue failures; receipt payload was not delivered.
    pub lost_results: u64,
    /// Valid calls dropped by the ordinary backpressure gate.
    pub backpressure_drops: u64,
    /// Calls denied before submit by a capture lease.
    pub capture_denials: u64,
    /// Highest accepted wire block sequence (None before any submit).
    pub last_submitted: Option<u64>,
    /// Highest non-error child-completed wire block sequence.
    pub last_child_completed: Option<u64>,
}

/// Read-only state capture's host-owned, non-serializable provenance.
/// It deliberately does not implement the legacy Agreed/AdHoc vocabulary.
#[derive(Debug)]
pub struct QuiescedCaptureProof {
    pub(crate) endpoint: EndpointDetachToken,
    pub(crate) activation: u64,
    pub(crate) nonce: u64,
    pub(crate) watermark: QuiescedCaptureWatermark,
}

impl QuiescedCaptureProof {
    /// The exact host run, instance generation and endpoint attach.
    #[must_use]
    pub const fn endpoint(&self) -> EndpointDetachToken {
        self.endpoint
    }

    /// Host-observed activation/ring epoch (lifecycle remains Processing).
    #[must_use]
    pub const fn activation(&self) -> u64 {
        self.activation
    }

    /// Frozen delivery boundary. The consumer still owns transport,
    /// scheduler, history and event-application verification.
    #[must_use]
    pub const fn watermark(&self) -> QuiescedCaptureWatermark {
        self.watermark
    }
}

/// Opaque state bytes with the host-published immutable parameter schema
/// observed unchanged around the read. This is not plugin-declared
/// agreement or a claim about private asynchronous mutation sources.
#[derive(Debug)]
pub struct QuiescedStateCapture {
    bytes: Vec<u8>,
    parameters: ParameterSnapshot,
    proof: QuiescedCaptureProof,
}

impl QuiescedStateCapture {
    /// Exact bytes returned by the successful plugin read. The image is
    /// immutable while its proof is retained.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The unchanged Current registry snapshot, not current parameter values.
    #[must_use]
    pub const fn parameters(&self) -> &ParameterSnapshot {
        &self.parameters
    }

    /// Host-side quiesced boundary, separate from legacy capture provenance.
    #[must_use]
    pub const fn proof(&self) -> &QuiescedCaptureProof {
        &self.proof
    }

    /// Consume this capture (including its proof) to obtain the opaque image.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Why a correlated read remained outstanding after the lease was released.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuiescedReadAbort {
    /// Caller cancelled.
    Cancelled,
    /// Finite deadline elapsed.
    Timeout,
    /// Another target call crossed the closed admission boundary.
    ProcessAttempted,
}

/// Defined refusal of an opt-in quiesced capture. A refusal never grants
/// positive capture provenance. No variant promises that a timed-out,
/// still-running plugin hook or an attempted RT fallback has preserved PCM.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuiescedCaptureError {
    /// The host, endpoint, lifecycle, activation or one-shot ticket changed.
    InvalidTicket,
    /// Existing runner mechanism cannot provide this independent boundary.
    Unsupported,
    /// The capture was cancelled before its positive boundary was established.
    Cancelled,
    /// The finite capture deadline expired before another wire read.
    Timeout,
    /// A read was already sent when the lease ended. The late reply remains
    /// correlated; the target may still be inside its state hook.
    ReadPending {
        /// Why this lease ended before the correlated response.
        cause: QuiescedReadAbort,
    },
    /// A new target process call raced the lease; its input was not admitted.
    ProcessAttempted,
    /// Accepted work could not be completely resolved to trustworthy receipts.
    ReceiptBoundary,
    /// The host did not observe the same Current parameter registry snapshot.
    ParameterBoundary,
    /// A previously issued state read is still pending; another read is refused.
    PreviousReadPending,
    /// A defined existing host or plugin refusal.
    Host(HostError),
}

impl std::fmt::Display for QuiescedCaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "quiesced capture: {self:?}")
    }
}

impl std::error::Error for QuiescedCaptureError {}

/// Shared per-mint tracking. The control/driver/reader side alone writes
/// settlement counters and serializes them under the existing demux lock.
/// RT owns only the call and accepted/drop counters.
#[derive(Debug, Default)]
pub(crate) struct CaptureTracker {
    state: AtomicU64,
    armed_activation: AtomicU64,
    submitted: AtomicU64,
    settled: AtomicU64,
    child_completed: AtomicU64,
    child_rejected: AtomicU64,
    child_process_error: AtomicU64,
    never_rung: AtomicU64,
    abandoned: AtomicU64,
    lost_results: AtomicU64,
    backpressure_drops: AtomicU64,
    capture_denials: AtomicU64,
    last_submitted: AtomicU64,
    last_child_completed: AtomicU64,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum CaptureSettlement {
    Completed,
    Rejected,
    ProcessError,
    NeverRung,
    Abandoned,
}

impl CaptureTracker {
    pub(crate) fn enter(self: &Arc<Self>) -> ProcessAdmission {
        // Exactly one data-plane caller owns this RtLeg through &mut. The
        // counter has the same finite lifetime assumption as its block seq
        // (< 2^61 calls); no spin, wait, lock or allocation on this path.
        let old = self.state.fetch_add(CALL + ACTIVE, Ordering::AcqRel);
        debug_assert_eq!(old & ACTIVE, 0);
        let denied = old & CLOSED != 0;
        if denied {
            self.capture_denials.fetch_add(1, Ordering::Relaxed);
        }
        ProcessAdmission {
            tracker: Arc::clone(self),
            denied,
        }
    }

    pub(crate) fn arm(&self, activation: u64) {
        self.armed_activation.store(activation, Ordering::Release);
    }

    pub(crate) fn submitted(&self, seq: u64) {
        self.last_submitted.store(seq, Ordering::Relaxed);
        self.submitted.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn backpressure_drop(&self) {
        self.backpressure_drops.fetch_add(1, Ordering::Relaxed);
    }

    // Called only at the existing exactly-once driver/reader receipt sites.
    // The terminal count is published last, after the result enqueue verdict.
    pub(crate) fn settle(&self, seq: u64, kind: CaptureSettlement, result_enqueued: bool) {
        match kind {
            CaptureSettlement::Completed => {
                self.last_child_completed.fetch_max(seq, Ordering::Relaxed);
                self.child_completed.fetch_add(1, Ordering::Relaxed);
            }
            CaptureSettlement::Rejected => {
                self.child_rejected.fetch_add(1, Ordering::Relaxed);
            }
            CaptureSettlement::ProcessError => {
                self.child_process_error.fetch_add(1, Ordering::Relaxed);
            }
            CaptureSettlement::NeverRung => {
                self.never_rung.fetch_add(1, Ordering::Relaxed);
            }
            CaptureSettlement::Abandoned => {
                self.abandoned.fetch_add(1, Ordering::Relaxed);
            }
        }
        if !result_enqueued {
            self.lost_results.fetch_add(1, Ordering::Relaxed);
        }
        self.settled.fetch_add(1, Ordering::Release);
    }

    pub(crate) fn close(self: &Arc<Self>) -> Option<CaptureLease> {
        let old = self.state.fetch_or(CLOSED, Ordering::AcqRel);
        (old & CLOSED == 0).then(|| CaptureLease {
            tracker: Arc::clone(self),
            calls: old / CALL,
            held: true,
        })
    }

    /// Used under the existing demux lock after the admitted call released
    /// ACTIVE. The lease rejects success if any newer call enters.
    pub(crate) fn watermark(&self) -> QuiescedCaptureWatermark {
        let read = |a: &AtomicU64| a.load(Ordering::Acquire);
        let submitted_seq = read(&self.last_submitted);
        let completed_seq = read(&self.last_child_completed);
        QuiescedCaptureWatermark {
            calls: read(&self.state) / CALL,
            submitted: read(&self.submitted),
            settled: read(&self.settled),
            child_completed: read(&self.child_completed),
            child_rejected: read(&self.child_rejected),
            child_process_error: read(&self.child_process_error),
            never_rung: read(&self.never_rung),
            abandoned: read(&self.abandoned),
            lost_results: read(&self.lost_results),
            backpressure_drops: read(&self.backpressure_drops),
            capture_denials: read(&self.capture_denials),
            last_submitted: (submitted_seq != 0).then_some(submitted_seq),
            last_child_completed: (completed_seq != 0).then_some(completed_seq),
        }
    }

    pub(crate) fn admission_closed(&self) -> bool {
        self.state.load(Ordering::Acquire) & CLOSED != 0
    }

    pub(crate) fn matches_released_boundary(&self, calls: u64) -> bool {
        self.state.load(Ordering::Acquire) == calls * CALL
    }
}

pub(crate) struct ProcessAdmission {
    tracker: Arc<CaptureTracker>,
    pub(crate) denied: bool,
}

impl Drop for ProcessAdmission {
    fn drop(&mut self) {
        self.tracker.state.fetch_sub(ACTIVE, Ordering::Release);
    }
}

/// Local RAII lease, never returned to a consumer. A forgotten prepared
/// ticket cannot hold this gate. The finite synchronous operation owns it.
pub(crate) struct CaptureLease {
    tracker: Arc<CaptureTracker>,
    calls: u64,
    held: bool,
}

impl CaptureLease {
    pub(crate) fn check_drained(&self) -> Result<bool, QuiescedCaptureError> {
        let state = self.tracker.state.load(Ordering::Acquire);
        if state / CALL != self.calls {
            return Err(QuiescedCaptureError::ProcessAttempted);
        }
        Ok(state & ACTIVE == 0)
    }

    pub(crate) fn finish(mut self) -> Result<(), QuiescedCaptureError> {
        let old = self.tracker.state.fetch_and(!CLOSED, Ordering::AcqRel);
        self.held = false;
        if old / CALL != self.calls || old & ACTIVE != 0 {
            return Err(QuiescedCaptureError::ProcessAttempted);
        }
        Ok(())
    }
}

impl Drop for CaptureLease {
    fn drop(&mut self) {
        if self.held {
            self.tracker.state.fetch_and(!CLOSED, Ordering::Release);
        }
    }
}

const CAPTURE_TTL: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(1);

impl L1Instance {
    pub(crate) fn invalidate_quiesced_capture(&mut self) {
        self.prepared_capture_nonce = None;
        self.last_capture_nonce = None;
    }

    /// A previous timed-out/cancelled read may still own the child's target
    /// state-operation gate. Keep its one original reply correlation and do
    /// not send another state or lifecycle verb until it actually completes.
    pub(crate) fn capture_read_pending(&mut self) -> bool {
        let pending = self
            .pending_capture_read
            .as_ref()
            .is_some_and(|reply| reply.try_recv_reply_once().is_none());
        if !pending {
            self.pending_capture_read = None;
        }
        pending
    }

    fn capture_target(
        &mut self,
        endpoint: EndpointDetachToken,
        activation: u64,
    ) -> Result<Arc<CaptureTracker>, QuiescedCaptureError> {
        self.drain_endpoint_channels();
        self.validate_wire_target()
            .map_err(QuiescedCaptureError::Host)?;
        if self.lifecycle_state() != LifecycleState::Processing
            || self.rt.is_some()
            || self.active_detach_token != Some(endpoint)
            || self.staging_generation != activation
            || activation == 0
        {
            return Err(QuiescedCaptureError::InvalidTicket);
        }
        if self.gui_reserved()
            || self.editor_exposure != super::EditorExposure::Closed
            || self.negotiated_capabilities() & wire::WIRE_CAPABILITY_PARAMETER_SNAPSHOT == 0
        {
            return Err(QuiescedCaptureError::Unsupported);
        }
        let inner = self.shared.lock();
        if inner
            .waiters
            .values()
            .any(|waiter| waiter.instance == self.instance)
        {
            return Err(QuiescedCaptureError::PreviousReadPending);
        }
        let tracker = inner
            .instances
            .get(&self.instance)
            .filter(|entry| entry.live() && Arc::ptr_eq(&entry.rt_state, &self.rt_state))
            .and_then(super::InstShared::capture_tracker)
            .ok_or(QuiescedCaptureError::InvalidTicket)?;
        if tracker.armed_activation.load(Ordering::Acquire) != activation {
            return Err(QuiescedCaptureError::InvalidTicket);
        }
        Ok(tracker)
    }

    pub(crate) fn prepare_quiesced_capture(
        &mut self,
        endpoint: EndpointDetachToken,
    ) -> Result<QuiescedCaptureTicket, QuiescedCaptureError> {
        self.invalidate_quiesced_capture();
        if self.capture_read_pending() {
            return Err(QuiescedCaptureError::PreviousReadPending);
        }
        self.capture_target(endpoint, self.staging_generation)?;
        self.capture_nonce = self
            .capture_nonce
            .checked_add(1)
            .ok_or(QuiescedCaptureError::InvalidTicket)?;
        self.prepared_capture_nonce = Some(self.capture_nonce);
        Ok(QuiescedCaptureTicket {
            endpoint,
            activation: self.staging_generation,
            nonce: self.capture_nonce,
            expires: Instant::now() + CAPTURE_TTL,
        })
    }

    // The existing demux lock serializes the reader/driver receipt ledger.
    // This checks the same live mint, every admitted submit and all registered
    // doorbells, not a guess from sleeps or the raw result-ring horizon.
    fn capture_watermark(
        &self,
        tracker: &CaptureTracker,
    ) -> Result<Option<QuiescedCaptureWatermark>, QuiescedCaptureError> {
        let inner = self.shared.lock();
        let entry = inner
            .instances
            .get(&self.instance)
            .filter(|entry| {
                entry.live()
                    && entry.mirror == LifecycleState::Processing
                    && Arc::ptr_eq(&entry.rt_state, &self.rt_state)
            })
            .ok_or(QuiescedCaptureError::Host(HostError::Failed))?;
        if !entry
            .capture_tracker()
            .is_some_and(|actual| std::ptr::eq(Arc::as_ptr(&actual), tracker))
        {
            return Err(QuiescedCaptureError::InvalidTicket);
        }
        let evidence = tracker.watermark();
        let classified = evidence
            .child_completed
            .checked_add(evidence.child_rejected)
            .and_then(|v| v.checked_add(evidence.child_process_error))
            .and_then(|v| v.checked_add(evidence.never_rung))
            .and_then(|v| v.checked_add(evidence.abandoned));
        if evidence.settled > evidence.submitted || classified != Some(evidence.settled) {
            return Err(QuiescedCaptureError::ReceiptBoundary);
        }
        let inflight = inner
            .block_in_flight
            .iter()
            .any(|(instance, _)| *instance == self.instance);
        if evidence.settled != evidence.submitted || inflight {
            return Ok(None);
        }
        Ok(Some(evidence))
    }

    fn wait_capture_boundary(
        &self,
        tracker: &CaptureTracker,
        lease: &CaptureLease,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<QuiescedCaptureWatermark, QuiescedCaptureError> {
        loop {
            check_deadline(deadline, cancel)?;
            if lease.check_drained()?
                && let Some(evidence) = self.capture_watermark(tracker)?
            {
                // A positive state read must not hide a lost terminal or
                // result receipt. A historical explicit rejection/drop stays
                // visible in the watermark; it is not converted to success.
                if evidence.abandoned != 0
                    || evidence.lost_results != 0
                    || evidence.child_process_error != 0
                {
                    return Err(QuiescedCaptureError::ReceiptBoundary);
                }
                return Ok(evidence);
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn capture_read(
        &mut self,
        cmd: wire::Command,
        lease: &CaptureLease,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<wire::Reply, QuiescedCaptureError> {
        check_deadline(deadline, cancel)?;
        lease.check_drained()?;
        let pending = self
            .begin_wire_probe(cmd)
            .map_err(QuiescedCaptureError::Host)?;
        loop {
            if let Some(reply) = pending.try_recv_reply_once() {
                check_deadline(deadline, cancel)?;
                lease.check_drained()?;
                return reply.map_err(QuiescedCaptureError::Host);
            }
            let abort = match check_deadline(deadline, cancel)
                .and_then(|()| lease.check_drained().map(|_| ()))
            {
                Ok(()) => None,
                Err(QuiescedCaptureError::Cancelled) => Some(QuiescedReadAbort::Cancelled),
                Err(QuiescedCaptureError::Timeout) => Some(QuiescedReadAbort::Timeout),
                Err(QuiescedCaptureError::ProcessAttempted) => {
                    Some(QuiescedReadAbort::ProcessAttempted)
                }
                Err(error) => return Err(error),
            };
            if let Some(cause) = abort {
                // Unlike request_timed, no waiter removal or process-wide
                // kill. A late response remains attributable to this exact
                // read; the next command can check its actual completion.
                self.pending_capture_read = Some(pending);
                return Err(QuiescedCaptureError::ReadPending { cause });
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn capture_parameter_snapshot(
        &mut self,
        lease: &CaptureLease,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<ParameterSnapshot, QuiescedCaptureError> {
        match self.capture_read(wire::Command::GetParameterSnapshot, lease, deadline, cancel)? {
            wire::Reply::ParameterSnapshot {
                status: ParameterEnumerationStatus::Current(snapshot),
            } => Ok(snapshot),
            _ => Err(QuiescedCaptureError::ParameterBoundary),
        }
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "Consume the uncloneable one-shot ticket at the transaction boundary."
    )]
    pub(crate) fn capture_quiesced(
        &mut self,
        ticket: QuiescedCaptureTicket,
        timeout: Duration,
        cancel: &AtomicBool,
    ) -> Result<QuiescedStateCapture, QuiescedCaptureError> {
        if self.prepared_capture_nonce != Some(ticket.nonce) {
            return Err(QuiescedCaptureError::InvalidTicket);
        }
        self.prepared_capture_nonce = None;
        self.last_capture_nonce = None;
        if Instant::now() >= ticket.expires {
            return Err(QuiescedCaptureError::InvalidTicket);
        }
        if self.capture_read_pending() {
            return Err(QuiescedCaptureError::PreviousReadPending);
        }
        let deadline = (Instant::now() + timeout.min(CAPTURE_TTL)).min(ticket.expires);
        check_deadline(deadline, cancel)?;
        let tracker = self.capture_target(ticket.endpoint, ticket.activation)?;
        let lease = tracker.close().ok_or(QuiescedCaptureError::InvalidTicket)?;
        let watermark = self.wait_capture_boundary(&tracker, &lease, deadline, cancel)?;
        let parameters = self.capture_parameter_snapshot(&lease, deadline, cancel)?;
        let wire::Reply::State { bytes } =
            self.capture_read(wire::Command::SaveState, &lease, deadline, cancel)?
        else {
            return Err(QuiescedCaptureError::Host(HostError::Ipc));
        };
        if self.capture_parameter_snapshot(&lease, deadline, cancel)? != parameters {
            return Err(QuiescedCaptureError::ParameterBoundary);
        }
        self.capture_target(ticket.endpoint, ticket.activation)?;
        if self.capture_watermark(&tracker)? != Some(watermark) {
            return Err(QuiescedCaptureError::ReceiptBoundary);
        }
        check_deadline(deadline, cancel)?;
        // One final RMW releases the gate *and* inspects the call epoch. A
        // newer target process racing even this last check invalidates proof.
        lease.finish()?;
        self.last_capture_nonce = Some(ticket.nonce);
        Ok(QuiescedStateCapture {
            bytes,
            parameters,
            proof: QuiescedCaptureProof {
                endpoint: ticket.endpoint,
                activation: ticket.activation,
                nonce: ticket.nonce,
                watermark,
            },
        })
    }

    pub(crate) fn validate_quiesced_capture(
        &mut self,
        proof: &QuiescedCaptureProof,
    ) -> Result<bool, QuiescedCaptureError> {
        if self.last_capture_nonce != Some(proof.nonce) || self.capture_read_pending() {
            return Ok(false);
        }
        let tracker = self.capture_target(proof.endpoint, proof.activation)?;
        Ok(tracker.matches_released_boundary(proof.watermark.calls)
            && self.capture_watermark(&tracker)? == Some(proof.watermark)
            && tracker.matches_released_boundary(proof.watermark.calls))
    }
}

fn check_deadline(deadline: Instant, cancel: &AtomicBool) -> Result<(), QuiescedCaptureError> {
    if cancel.load(Ordering::Acquire) {
        Err(QuiescedCaptureError::Cancelled)
    } else if Instant::now() >= deadline {
        Err(QuiescedCaptureError::Timeout)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_admission_linearizes_active_and_denied_calls() {
        let gate = Arc::new(CaptureTracker::default());
        let old_call = gate.enter();
        assert!(!old_call.denied);
        let lease = gate.close().unwrap();
        assert!(!lease.check_drained().unwrap());
        gate.submitted(17);
        drop(old_call);
        assert!(lease.check_drained().unwrap());
        assert_eq!(gate.watermark().submitted, 1);
        gate.settle(17, CaptureSettlement::Completed, true);
        assert_eq!(gate.watermark().settled, 1);
        assert!(lease.finish().is_ok());
        assert!(gate.matches_released_boundary(1));

        let lease = gate.close().unwrap();
        let denied = gate.enter();
        assert!(denied.denied);
        drop(denied);
        assert_eq!(lease.finish(), Err(QuiescedCaptureError::ProcessAttempted));
        let resumed = gate.enter();
        assert!(!resumed.denied);
        drop(resumed);
        assert_eq!(gate.watermark().capture_denials, 1);
        assert!(gate.matches_released_boundary(3));
    }

    #[test]
    fn capture_lease_drop_reopens_on_cancellation() {
        let gate = Arc::new(CaptureTracker::default());
        drop(gate.close().unwrap());
        assert!(!gate.enter().denied);
    }
}
