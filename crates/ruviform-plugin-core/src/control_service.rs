//! Coalesced requests from a plugin. No automatic transport or restart.
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

/// Read-only runner-side readiness token. Cloning is control-only.
#[derive(Clone, Debug)]
pub struct ServiceToken {
    bits: Arc<AtomicU8>,
    mask: u8,
}
impl ServiceToken {
    /// Watch selected bits of an adapter-owned mailbox without consuming them.
    #[must_use]
    pub fn new(bits: Arc<AtomicU8>, mask: u8) -> Self {
        Self { bits, mask }
    }
    /// One atomic observation only; not a reservation.
    #[must_use]
    pub fn pending(&self) -> bool {
        self.bits.load(Ordering::Acquire) & self.mask != 0
    }
}

/// Observations from one non-empty owner service, not acknowledgements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlService {
    /// A queued main-thread callback was dispatched.
    pub callback_dispatched: bool,
    /// The plugin asked the host to restart.
    pub restart_requested: bool,
    /// The plugin asked the host to run processing.
    pub process_requested: bool,
}
