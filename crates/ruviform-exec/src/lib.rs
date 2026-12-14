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
//! Holds no RT primitives. As part of its "hide OS thread details"
//! responsibility it owns the thread-priority mechanism —
//! [`promote_current_thread_to_realtime`],
//! [`demote_current_thread_from_realtime`], [`ThreadPriorityParams`],
//! [`ThreadPriorityGuard`] and [`PriorityError`] — exposing OS-provided
//! real-time scheduling (Windows MMCSS, macOS time-constraint policy,
//! Linux `SCHED_FIFO`) as a `non-RT only` self-promotion API.
//!
//! ## Allowed dependency layers
//!
//! Primitives (`ruviform-math`, `ruviform-rt`). No `path` dependencies are
//! declared yet; they are added by later implementation issues once the APIs
//! are fixed. `audio_thread_priority` is a private crates.io implementation
//! detail — no type, error or feature name of it appears in the public API.
//! `ruviform-exec` and `ruviform-media-core` must not depend on each other
//! (same-tier dependency is prohibited).
//!
//! ## RT constraints
//!
//! Non-RT only. Calling this crate from an RT path is a contract violation.
//! In particular `promote_*` / `demote_*` and `ThreadPriorityGuard`
//! creation / destruction perform OS syscalls: promotion must run before the
//! RT contract interval begins (before `RtContext` is minted and before the
//! first `process` call). Every public API carries an explicit
//! `**RT contract:**` label — `RT-suitable` for the pure value types and
//! `non-RT only` for the promotion mechanism — mirroring the RT ADR rule
//! that the guaranteed scope is defined per API. [`OfflineDriver`] is the
//! non-RT driver that mints `RtContext` tokens to batch- and parallel-drive
//! `Processor` kernels offline (Issue #24).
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
