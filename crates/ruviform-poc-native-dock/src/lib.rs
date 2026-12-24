//! Non-OS callback bookkeeping shared by the native-dock verification harness.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Non-blocking, loss-accounted observation of messages from a native callback.
/// Used by the Windows hook; deterministic contention tests do not need a GUI.
pub struct HookMessageLog {
    messages: Mutex<Vec<(usize, u32)>>,
    lost: AtomicUsize,
}

impl Default for HookMessageLog {
    fn default() -> Self {
        Self::new()
    }
}

impl HookMessageLog {
    /// Create an empty message collector.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            messages: Mutex::new(Vec::new()),
            lost: AtomicUsize::new(0),
        }
    }

    /// Record without waiting or infallible allocation. Losing an observation
    /// increments a counter that the caller must inspect before claiming a PASS.
    pub fn record(&self, window: usize, message: u32) {
        if let Ok(mut entries) = self.messages.try_lock()
            && entries.try_reserve(1).is_ok()
        {
            entries.push((window, message));
        } else {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Return observations and the count of dropped observations. Called by
    /// the scenario, not within an OS callback.
    #[must_use]
    pub fn drain(&self) -> (Vec<(usize, u32)>, usize) {
        let mut entries = self
            .messages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let observations = std::mem::take(&mut *entries);
        let lost = self.lost.swap(0, Ordering::Relaxed);
        (observations, lost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reentrant_hook_log_drops_are_observable_without_blocking() {
        let log = HookMessageLog::new();
        {
            let _locked = log.messages.lock().unwrap();
            log.record(42, 0x100);
        }
        log.record(43, 0x100);
        assert_eq!(log.drain(), (vec![(43, 0x100)], 1));
        assert_eq!(log.drain(), (vec![], 0));
    }
}
