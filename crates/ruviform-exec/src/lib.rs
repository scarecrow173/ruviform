//! `ruviform-exec` — non-RT execution infrastructure for the Ruviform media
//! foundation: the OS thread-priority mechanism, `OfflineDriver`'s
//! offline batch / parallel driving with progress / cancellation tokens,
//! [`OfflineJob`]'s async-driving wrapper (spawn–observe–cancel–join)
//! for UI/CLI shells that cannot block on a synchronous run, and
//! [`JobExecutor`]'s bounded non-RT worker pool for queued job execution
//! (Issue #744). `OfflineDriver::run_parallel` workers stay scoped per
//! call and `OfflineJob` keeps one thread per job; [`JobExecutor`] is
//! the shared bounded pool — job registries, scheduling policy and
//! persistence remain application concerns.
//!
//! ## Execution boundaries
//!
//! [`OfflineDriver::run`] retains processor state across sequential chunks.
//! Use [`OfflineDriver::run_parallel`] for independent chunks only: output
//! order is preserved, but worker assignment is not deterministic. Both
//! reuse `ruviform-rt` processor traits and mint `RtContext` offline; this
//! does not provide real-time scheduling or deadline guarantees.
//!
//! Offline driving, job management and OS thread-priority operations are
//! non-RT only. Call [`promote_current_thread_to_realtime`] before entering
//! the RT interval and drop [`ThreadPriorityGuard`] or explicitly demote
//! only after leaving it. The OS backend (`audio_thread_priority`) is
//! private. See individual APIs for RT suitability of pure value types.
//!
//! `ruviform-exec` and `ruviform-media-core` must not depend on each other.
//!
//! Contract source: `f0fccbd03243:docs/designs/ruviform-architecture-design-baseline.md`
//! (crate table A.2, "RT／非 RT の分離方式") and
//! `f0fccbd03243:docs/adr/rt-foundation-primitives-implementation.md`.

// The public names below are the fixed API shape of the thread-priority
// mechanism: `ThreadPriority*` deliberately echoes its module
// (`thread_priority::ThreadPriorityParams`) while being re-exported flat at
// the crate root, mirroring the `ruviform-rt` pattern. Every public enum
// carries enum-level `#[non_exhaustive]` per
// `f0fccbd03243:docs/adr/public-enum-non-exhaustive-policy.md`.
#![allow(clippy::module_name_repetitions)]

pub mod executor;
pub mod job;
pub mod offline;
mod thread_priority;

pub use executor::{ExecutorConfig, ExecutorError, JobExecutor, QueuedJob, SubmitError};
pub use job::{JobError, JobEvent, JobOutcome, JobScope, JobState, OfflineJob};
pub use offline::{CancellationToken, OfflineConfig, OfflineDriver, OfflineError, Progress};
pub use thread_priority::{
    PriorityError, ThreadPriorityGuard, ThreadPriorityParams, demote_current_thread_from_realtime,
    promote_current_thread_to_realtime,
};

/// Returns the crate version string.
///
/// **RT contract:** RT-suitable — pure, allocation-free.
///
/// # Examples
///
/// ```
/// assert_ne!(ruviform_exec::version(), "");
/// ```
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_not_empty() {
        assert_ne!(version(), "");
    }
}
