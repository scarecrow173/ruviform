//! Non-blocking liveness probe types for out-of-process instances.
//!
//! A probe is ordinary wire traffic, but its reply provenance is
//! preserved: a child-processed defined rejection still counts as an
//! acknowledgement, while host-side transport convergence never does.
//! The monitor layer combines this surface with process-death
//! notifications and audio counters; it never treats a kill request
//! itself as proof of death.

use std::fmt;

use crate::l1::{PendingWireReply, PendingWireReplyOutcome};

/// Which independent execution surface one probe exercises.
///
/// `PluginUiPump` uses a visibility command explicitly chosen by the
/// caller to be a no-op for the current UI state. In the production
/// runner GUI verbs are marshalled onto the UI thread and their
/// deferred reply is emitted only after that pump processes the
/// request, so even a rejection answers the pump-liveness question.
/// GUI-less instances should leave this probe disabled.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LivenessProbeKind {
    /// The child process's command serve loop, probed with the
    /// non-destructive runner-level scan.
    CommandIpc,
    /// The plugin UI pump, probed with `SetGuiVisibility` set to the
    /// caller-declared current visibility. `visible` must match the
    /// actual visibility so the challenge does not alter the UI.
    PluginUiPump {
        /// Current visibility, echoed back as the no-op challenge.
        visible: bool,
    },
}

/// The provenance-preserving state of one probe.
///
/// The enum is `#[non_exhaustive]` per the unified public-enum API
/// policy.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LivenessProbePoll {
    /// Neither a reply nor transport convergence has been observed.
    Pending,
    /// The child emitted the correlated reply. The reply may be a
    /// defined rejection; that still proves the targeted serve path
    /// processed the challenge.
    Answered,
    /// Host-side convergence ended the wait without a child reply.
    /// This is process/transport evidence, never a UI or command-loop
    /// acknowledgement.
    TransportLost,
}

/// One single-flight non-blocking probe. Dropping it does not remove
/// the wire correlation; a late reply is still consumed as belonging
/// to this probe instead of becoming a false protocol violation.
pub struct LivenessProbe {
    kind: LivenessProbeKind,
    pending: PendingWireReply,
}

impl LivenessProbe {
    pub(crate) fn new(kind: LivenessProbeKind, pending: PendingWireReply) -> Self {
        Self { kind, pending }
    }

    /// Which execution surface this probe exercises.
    #[must_use]
    pub fn kind(&self) -> LivenessProbeKind {
        self.kind
    }

    /// Polls without blocking. Terminal outcomes are monotonic —
    /// polling again after `Answered` or `TransportLost` returns the
    /// same classification.
    ///
    /// **RT contract:** non-RT only by call-site convention — one
    /// `try_recv` plus one atomic load, no blocking or allocation.
    #[must_use]
    pub fn poll(&self) -> LivenessProbePoll {
        match self.pending.poll_outcome() {
            PendingWireReplyOutcome::Pending => LivenessProbePoll::Pending,
            PendingWireReplyOutcome::Answered => LivenessProbePoll::Answered,
            PendingWireReplyOutcome::Converged => LivenessProbePoll::TransportLost,
        }
    }
}

impl fmt::Debug for LivenessProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LivenessProbe")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
