//! RF#1731 B2 async GUI-dispatch prototype — generic dispatcher core.
//!
//! This module is the test-only mechanics half of the B2 experiment:
//! a bounded request queue in front of one dedicated non-RT dispatcher
//! thread that owns every dangerous GUI-plane call (open/resize/focus/
//! close and the Win32 `SetFocus`/`SetParent`/`ShowWindow`/`DestroyWindow`/
//! owner Z-order/activation family). The host main/UI-thread stand-in
//! (the harness orchestrator thread) only *submits* requests; it never
//! waits inside a dangerous call. The mechanics every request carries:
//!
//! - **request ID** — monotone, unique per submission, even when the
//!   operation is coalesced away (the submission then names the surviving
//!   canonical request it merged into);
//! - **generation** — bumped by the client when the target context is
//!   replaced (session end, instance failure); queued requests from an
//!   older generation are skipped and in-flight completions that cross a
//!   bump are flagged so the client can reject them as stale;
//! - **deadline** — a request that is still queued when its deadline
//!   passes is skipped rather than executed late; a completion delivered
//!   after its deadline is marked `late` so the client can reject it;
//! - **coalesce** — same-key requests still queued behind a busy worker
//!   merge into the newest one (resize/visibility/focus are the classic
//!   collapse families); every merge is recorded with both request IDs;
//! - **bounded queue** — submission fails closed with `QueueFull` instead
//!   of growing memory or blocking the submitter;
//! - **stale-reply rejection** — [`classify_reply`] is the single client-
//!   side verdict function: wrong id/generation, stale generation, expired
//!   deadline, or a non-finished completion are all explicit rejections.
//!
//! The module is platform-neutral pure `std` so its unit tests run
//! everywhere. The Windows-only backend that executes real host/wire/Win32
//! operations lives in `b2_host.rs`; the lane wiring lives in `b0.rs`.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![cfg_attr(not(all(windows, feature = "b0-poc")), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Operation dispatch policy. Operations whose effect is
/// last-write-wins (resize, visibility, focus) return a stable coalesce
/// key; everything else returns `None` and is never merged.
pub(crate) trait Coalesce {
    /// Stable merge key, or `None` for never-coalesced operations.
    fn coalesce_key(&self) -> Option<u64> {
        None
    }

    /// Queue priority — higher values jump ahead of queued lower-priority
    /// operations (never ahead of equal/higher ones, so same-priority
    /// FIFO order is preserved). Control-plane operations (kill,
    /// lifecycle, failure detection) use this to escape head-of-line
    /// blocking behind wedged GUI-plane operations; nothing can preempt
    /// the one in-flight execution, which is the experiment's documented
    /// residual serialization bound.
    fn priority(&self) -> u8 {
        0
    }
}

/// Worker-owned backend. `B` is constructed inside the dispatcher thread
/// and never leaves it, so backends may hold `!Send` host objects — that
/// is the entire point of the experiment.
pub(crate) trait Execute<Op> {
    /// One execution's output payload; must be `Send` to cross back.
    type Output;
    /// Runs one operation on the dispatcher thread.
    fn execute(&mut self, op: Op) -> Self::Output;
}

/// Identity and timing envelope every submission receives.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RequestMeta {
    /// Monotone unique request id.
    pub id: u64,
    /// Generation stamped at submission time.
    pub generation: u32,
    /// When the request entered the queue.
    pub enqueued_at: Instant,
    /// Client-chosen execution/delivery deadline.
    pub deadline: Instant,
}

/// Successful submission result.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SubmitOutcome {
    /// The request was queued (or started) as its own execution.
    Accepted {
        /// Envelope evidence for the accepted request.
        meta: RequestMeta,
    },
    /// The request merged into an older still-queued same-key request.
    /// The merged operation is dropped; the surviving canonical request
    /// executes the *newest* operation payload.
    Coalesced {
        /// Envelope evidence for the merged-away request.
        meta: RequestMeta,
        /// Surviving canonical request id this submission merged into.
        into: u64,
    },
}

/// Fail-closed submission rejection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubmitError {
    /// The dispatcher is shut down; nothing is accepted anymore.
    Shutdown,
    /// The bounded queue is full; the submitter is never blocked.
    QueueFull {
        /// Configured capacity that was already reached.
        capacity: usize,
    },
}

/// Why a queued request never executed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkipReason {
    /// Its deadline passed while still queued.
    Expired,
    /// Its generation was invalidated before execution began.
    StaleGeneration,
    /// The dispatcher shut down with the request still queued.
    Shutdown,
}

/// Terminal disposition of one request.
pub(crate) enum CompletionKind<Out> {
    /// The backend executed the operation.
    Finished {
        /// Backend output payload.
        output: Out,
        /// Completion was delivered after the request deadline.
        late: bool,
        /// A generation bump crossed the in-flight execution — the
        /// output describes an old world and must be rejected as stale.
        stale_generation: bool,
    },
    /// The request never executed.
    Skipped {
        /// Why execution never happened.
        reason: SkipReason,
    },
    /// The backend panicked; the worker drained the rest of the queue
    /// as shutdown-skipped and exited. Output carries panic text when
    /// the payload was a string.
    Panicked {
        /// Panic payload rendered as text when possible.
        payload: Option<String>,
    },
}

/// One completion record — the evidence atom of the experiment.
pub(crate) struct Completion<Out> {
    /// Envelope of the canonical (executed or skipped) request.
    pub meta: RequestMeta,
    /// Ids of every later request that coalesced into this one.
    pub coalesced_ids: Vec<u64>,
    /// Time from enqueue to execution start (or skip decision).
    pub queue_lag: Duration,
    /// Execution wall time, when execution happened.
    pub execution: Option<Duration>,
    /// Terminal disposition.
    pub kind: CompletionKind<Out>,
}

/// Client-side stale-reply verdict — the single place the rejection
/// policy lives so no caller re-implements it piecemeal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReplyVerdict {
    /// Completion is in-generation, on-time, and finished: usable.
    Accepted,
    /// Completion id/generation does not match the request being waited
    /// on — belongs to another request entirely.
    MismatchedRequest,
    /// The generation moved on; the reply describes an old world.
    StaleGeneration,
    /// The reply arrived after its deadline.
    Expired,
    /// The request never finished (skipped or panicked).
    NotFinished,
}

/// Classifies one completion against the request the client is
/// harvesting. `expected_generation` is the client's *current*
/// generation for the target context — pass the completion's own
/// generation when no bump is in effect for that context.
pub(crate) fn classify_reply<Out>(
    completion: &Completion<Out>,
    expected_id: u64,
    expected_generation: u32,
) -> ReplyVerdict {
    if completion.meta.id != expected_id {
        return ReplyVerdict::MismatchedRequest;
    }
    if completion.meta.generation != expected_generation {
        return ReplyVerdict::StaleGeneration;
    }
    match &completion.kind {
        CompletionKind::Finished {
            late,
            stale_generation,
            ..
        } => {
            if *stale_generation {
                ReplyVerdict::StaleGeneration
            } else if *late {
                ReplyVerdict::Expired
            } else {
                ReplyVerdict::Accepted
            }
        }
        CompletionKind::Skipped { .. } | CompletionKind::Panicked { .. } => {
            ReplyVerdict::NotFinished
        }
    }
}

struct Queued<Op> {
    meta: RequestMeta,
    coalesce_key: Option<u64>,
    coalesced_ids: Vec<u64>,
    op: Op,
}

struct SharedInner<Op> {
    queue: VecDeque<Queued<Op>>,
    generation: u32,
    invalidated_generations: Vec<u32>,
    stopping: bool,
}

struct Shared<Op> {
    inner: Mutex<SharedInner<Op>>,
    wake: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Bounded async dispatcher in front of one worker thread. Dropping
/// without [`shutdown`](Self::shutdown) still stops and joins the worker
/// — a leaked wedged backend thread is never left detached.
pub(crate) struct Dispatcher<Op, Out> {
    shared: std::sync::Arc<Shared<Op>>,
    next_id: AtomicU64,
    capacity: usize,
    completions: mpsc::Receiver<Completion<Out>>,
    worker: Option<JoinHandle<()>>,
}

impl<Op, Out> Dispatcher<Op, Out> {
    /// Spawns the dispatcher thread; `factory` runs *inside* that thread
    /// so the backend and everything it owns (the `!Send` host object
    /// graph) is born on — and never leaves — the worker.
    pub(crate) fn spawn<B, F>(capacity: usize, factory: F) -> Self
    where
        Op: Coalesce + Send + 'static,
        Out: Send + 'static,
        B: Execute<Op, Output = Out> + 'static,
        F: FnOnce() -> B + Send + 'static,
    {
        let shared = std::sync::Arc::new(Shared {
            inner: Mutex::new(SharedInner {
                queue: VecDeque::new(),
                generation: 0,
                invalidated_generations: Vec::new(),
                stopping: false,
            }),
            wake: Condvar::new(),
        });
        let (completions_tx, completions_rx) = mpsc::channel::<Completion<Out>>();
        let worker_shared = std::sync::Arc::clone(&shared);
        let worker = thread::spawn(move || {
            let _exit_guard = WorkerExitGuard {
                shared: std::sync::Arc::clone(&worker_shared),
                completions: completions_tx.clone(),
            };
            let mut backend = factory();
            worker_loop(&worker_shared, &mut backend, &completions_tx);
        });
        Self {
            shared,
            next_id: AtomicU64::new(1),
            capacity,
            completions: completions_rx,
            worker: Some(worker),
        }
    }

    /// The generation new submissions are stamped with.
    pub(crate) fn generation(&self) -> u32 {
        lock(&self.shared.inner).generation
    }

    /// Invalidates every older generation: queued requests stamped with
    /// them are skipped, in-flight executions that cross the bump are
    /// flagged stale. Returns the new current generation.
    pub(crate) fn bump_generation(&self) -> u32 {
        let mut inner = lock(&self.shared.inner);
        let previous = inner.generation;
        inner.generation = previous + 1;
        inner.invalidated_generations.push(previous);
        inner.generation
    }

    /// Non-blocking submission. The caller thread never waits inside a
    /// dangerous operation — a full queue or a shutdown dispatcher is a
    /// fail-closed error, never a block.
    pub(crate) fn submit(&self, op: Op, deadline: Instant) -> Result<SubmitOutcome, SubmitError>
    where
        Op: Coalesce,
    {
        let meta = RequestMeta {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            generation: lock(&self.shared.inner).generation,
            enqueued_at: Instant::now(),
            deadline,
        };
        let coalesce_key = op.coalesce_key();
        let mut inner = lock(&self.shared.inner);
        if inner.stopping {
            return Err(SubmitError::Shutdown);
        }
        if let Some(key) = coalesce_key
            && let Some(existing) = inner.queue.iter_mut().rev().find(|queued| {
                queued.coalesce_key == Some(key) && queued.meta.generation == meta.generation
            })
        {
            existing.coalesced_ids.push(meta.id);
            existing.op = op;
            return Ok(SubmitOutcome::Coalesced {
                meta,
                into: existing.meta.id,
            });
        }
        if inner.queue.len() >= self.capacity {
            return Err(SubmitError::QueueFull {
                capacity: self.capacity,
            });
        }
        let priority = op.priority();
        let position = inner
            .queue
            .iter()
            .position(|queued| queued.op.priority() < priority)
            .unwrap_or(inner.queue.len());
        inner.queue.insert(
            position,
            Queued {
                meta,
                coalesce_key,
                coalesced_ids: Vec::new(),
                op,
            },
        );
        drop(inner);
        self.shared.wake.notify_one();
        Ok(SubmitOutcome::Accepted { meta })
    }

    /// Non-blocking completion harvest.
    pub(crate) fn try_recv_completion(&self) -> Option<Completion<Out>> {
        self.completions.try_recv().ok()
    }

    /// Bounded blocking harvest — the only place a client ever waits,
    /// and always with an explicit timeout.
    pub(crate) fn recv_completion(&self, timeout: Duration) -> Option<Completion<Out>> {
        self.completions.recv_timeout(timeout).ok()
    }

    /// `true` when the worker thread has exited (panic or shutdown).
    pub(crate) fn worker_exited(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops accepting, drains the queue as shutdown-skipped, and joins
    /// the worker. An in-flight wedged operation cannot be preempted —
    /// the join is the caller's bounded-choice problem; this is the
    /// documented residual synchronous-wait surface of the experiment.
    pub(crate) fn shutdown(&mut self) {
        {
            let mut inner = lock(&self.shared.inner);
            inner.stopping = true;
        }
        self.shared.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl<Op, Out> Drop for Dispatcher<Op, Out> {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Worker-exit guard: whatever kills the thread — a factory panic the
/// `catch_unwind` in the loop never sees, an unwinding bug outside the
/// backend call, or a normal shutdown return — the dispatcher must end
/// in the stopped state with nothing left queued. Setting `stopping`
/// and draining under one lock hold is what closes the race against a
/// concurrent `submit`: either the submission landed first and is
/// drained here as shutdown-skipped, or it arrives after and is
/// rejected fail-closed. Nothing is ever accepted into a dead worker.
struct WorkerExitGuard<Op, Out> {
    shared: std::sync::Arc<Shared<Op>>,
    completions: mpsc::Sender<Completion<Out>>,
}

/// Renders one never-to-be-executed request as its shutdown-skip
/// completion — the terminal evidence that it did not vanish.
fn send_shutdown_skip<Op, Out>(
    completions: &mpsc::Sender<Completion<Out>>,
    mut queued: Queued<Op>,
) {
    let lag = Instant::now().saturating_duration_since(queued.meta.enqueued_at);
    let _ = completions.send(Completion {
        meta: queued.meta,
        coalesced_ids: std::mem::take(&mut queued.coalesced_ids),
        queue_lag: lag,
        execution: None,
        kind: CompletionKind::Skipped {
            reason: SkipReason::Shutdown,
        },
    });
}

/// Atomically marks the dispatcher stopped and takes every queued
/// request out — one lock hold, so a concurrent `submit` either landed
/// first (and is drained here) or arrives after (and is rejected).
fn stop_and_drain<Op>(shared: &std::sync::Arc<Shared<Op>>) -> Vec<Queued<Op>> {
    let mut inner = lock(&shared.inner);
    inner.stopping = true;
    inner.queue.drain(..).collect()
}

impl<Op, Out> Drop for WorkerExitGuard<Op, Out> {
    fn drop(&mut self) {
        for queued in stop_and_drain(&self.shared) {
            send_shutdown_skip(&self.completions, queued);
        }
    }
}

fn worker_loop<Op, Out, B>(
    shared: &std::sync::Arc<Shared<Op>>,
    backend: &mut B,
    completions: &mpsc::Sender<Completion<Out>>,
) where
    B: Execute<Op, Output = Out>,
{
    loop {
        let queued = {
            let mut inner = lock(&shared.inner);
            loop {
                if let Some(queued) = inner.queue.pop_front() {
                    break Some(queued);
                }
                if inner.stopping {
                    break None;
                }
                inner = shared
                    .wake
                    .wait(inner)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };
        let Some(mut queued) = queued else {
            return;
        };
        let stopping = lock(&shared.inner).stopping;
        let now = Instant::now();
        let queue_lag = now.saturating_duration_since(queued.meta.enqueued_at);
        let skipped = if stopping {
            Some(SkipReason::Shutdown)
        } else if lock(&shared.inner)
            .invalidated_generations
            .contains(&queued.meta.generation)
        {
            Some(SkipReason::StaleGeneration)
        } else if now >= queued.meta.deadline {
            Some(SkipReason::Expired)
        } else {
            None
        };
        if let Some(reason) = skipped {
            let _ = completions.send(Completion {
                meta: queued.meta,
                coalesced_ids: std::mem::take(&mut queued.coalesced_ids),
                queue_lag,
                execution: None,
                kind: CompletionKind::Skipped { reason },
            });
            if stopping && lock(&shared.inner).queue.is_empty() {
                return;
            }
            continue;
        }
        let started = Instant::now();
        let executed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| backend.execute(queued.op)));
        let execution = started.elapsed();
        match executed {
            Ok(output) => {
                let finished_at = Instant::now();
                let stale_generation = lock(&shared.inner)
                    .invalidated_generations
                    .contains(&queued.meta.generation);
                let _ = completions.send(Completion {
                    meta: queued.meta,
                    coalesced_ids: std::mem::take(&mut queued.coalesced_ids),
                    queue_lag,
                    execution: Some(execution),
                    kind: CompletionKind::Finished {
                        output,
                        late: finished_at > queued.meta.deadline,
                        stale_generation,
                    },
                });
                if stopping && lock(&shared.inner).queue.is_empty() {
                    return;
                }
            }
            Err(payload) => {
                let payload = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned());
                // Stop accepting and drain the remainder atomically
                // *before* the panicked completion is visible: a client
                // reacting to that completion must already see a
                // fail-closed dispatcher. The exit guard repeats this
                // harmlessly for the empty queue.
                let drained = stop_and_drain(shared);
                let _ = completions.send(Completion {
                    meta: queued.meta,
                    coalesced_ids: std::mem::take(&mut queued.coalesced_ids),
                    queue_lag,
                    execution: Some(execution),
                    kind: CompletionKind::Panicked { payload },
                });
                for drained in drained {
                    send_shutdown_skip(completions, drained);
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc as sync_mpsc;

    enum TestOp {
        Gate,
        Resize(u32),
        Touch(u32),
        Explode,
    }

    impl Coalesce for TestOp {
        fn coalesce_key(&self) -> Option<u64> {
            match self {
                Self::Resize(_) => Some(1),
                Self::Gate | Self::Touch(_) | Self::Explode => None,
            }
        }
    }

    enum TestOut {
        Resize(u32),
        Touch(u32),
        GateDone,
    }

    struct TestBackend {
        gate_entered: sync_mpsc::Sender<()>,
        gate_release: sync_mpsc::Receiver<()>,
    }

    impl Execute<TestOp> for TestBackend {
        type Output = TestOut;
        fn execute(&mut self, op: TestOp) -> TestOut {
            match op {
                TestOp::Gate => {
                    let _ = self.gate_entered.send(());
                    let _ = self.gate_release.recv();
                    TestOut::GateDone
                }
                TestOp::Resize(size) => TestOut::Resize(size),
                TestOp::Touch(value) => TestOut::Touch(value),
                TestOp::Explode => panic!("deliberate backend explosion for the worker-death test"),
            }
        }
    }

    struct Fixture {
        dispatcher: Dispatcher<TestOp, TestOut>,
        gate_entered: sync_mpsc::Receiver<()>,
        gate_release: sync_mpsc::Sender<()>,
    }

    fn spawn_fixture(capacity: usize) -> Fixture {
        let (entered_tx, entered_rx) = sync_mpsc::channel();
        let (release_tx, release_rx) = sync_mpsc::channel();
        let dispatcher = Dispatcher::spawn(capacity, move || TestBackend {
            gate_entered: entered_tx,
            gate_release: release_rx,
        });
        Fixture {
            dispatcher,
            gate_entered: entered_rx,
            gate_release: release_tx,
        }
    }

    fn deadline(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn coalesces_same_key_operations_behind_a_busy_worker() {
        let fixture = spawn_fixture(16);
        let gate = fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate accepted");
        assert!(matches!(gate, SubmitOutcome::Accepted { .. }));
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");

        let first = fixture
            .dispatcher
            .submit(TestOp::Resize(100), deadline(5_000))
            .expect("first resize accepted");
        let first_id = match first {
            SubmitOutcome::Accepted { meta } => meta.id,
            SubmitOutcome::Coalesced { .. } => panic!("first resize must not coalesce"),
        };
        let second = fixture
            .dispatcher
            .submit(TestOp::Resize(200), deadline(5_000))
            .expect("second resize accepted");
        match second {
            SubmitOutcome::Coalesced { meta, into } => {
                assert_eq!(into, first_id);
                assert!(meta.id > first_id);
            }
            SubmitOutcome::Accepted { .. } => panic!("second resize must coalesce"),
        }
        let third = fixture
            .dispatcher
            .submit(TestOp::Resize(300), deadline(5_000))
            .expect("third resize accepted");
        assert!(matches!(third, SubmitOutcome::Coalesced { into, .. } if into == first_id));

        fixture.gate_release.send(()).expect("release gate");
        let mut resize_completions = Vec::new();
        for _ in 0..2 {
            let completion = fixture
                .dispatcher
                .recv_completion(Duration::from_secs(2))
                .expect("gate + merged-resize completions");
            if let CompletionKind::Finished {
                output: TestOut::Resize(size),
                ..
            } = &completion.kind
            {
                resize_completions.push((
                    completion.meta.id,
                    *size,
                    completion.coalesced_ids.clone(),
                ));
            }
        }
        assert!(
            fixture.dispatcher.try_recv_completion().is_none(),
            "coalesced requests produce no extra completions"
        );
        assert_eq!(resize_completions.len(), 1, "exactly one resize executes");
        let (id, size, merged) = resize_completions.remove(0);
        assert_eq!(id, first_id);
        assert_eq!(size, 300, "newest payload wins the merge");
        assert_eq!(merged.len(), 2, "both merged ids are recorded");
    }

    #[test]
    fn never_coalesces_keyless_or_cross_generation_operations() {
        let fixture = spawn_fixture(16);
        let gate = fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate");
        assert!(matches!(gate, SubmitOutcome::Accepted { .. }));
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        let one = fixture
            .dispatcher
            .submit(TestOp::Touch(1), deadline(5_000))
            .expect("touch 1");
        let two = fixture
            .dispatcher
            .submit(TestOp::Touch(2), deadline(5_000))
            .expect("touch 2");
        assert!(matches!(one, SubmitOutcome::Accepted { .. }));
        assert!(matches!(two, SubmitOutcome::Accepted { .. }));

        fixture
            .dispatcher
            .submit(TestOp::Resize(100), deadline(5_000))
            .expect("resize pre-bump");
        fixture.dispatcher.bump_generation();
        let post_bump = fixture
            .dispatcher
            .submit(TestOp::Resize(200), deadline(5_000))
            .expect("resize post-bump");
        assert!(
            matches!(post_bump, SubmitOutcome::Accepted { .. }),
            "a generation bump must split the coalesce domain"
        );
        // Same-generation keyless operations must still execute
        // individually — non-merge is proven by both payloads arriving.
        fixture
            .dispatcher
            .submit(TestOp::Touch(3), deadline(5_000))
            .expect("touch 3 post-bump");
        fixture
            .dispatcher
            .submit(TestOp::Touch(4), deadline(5_000))
            .expect("touch 4 post-bump");
        fixture.gate_release.send(()).expect("release");
        let mut touch_values = Vec::new();
        let mut resize_values = Vec::new();
        let mut skips = 0_u32;
        for _ in 0..7 {
            let completion = fixture
                .dispatcher
                .recv_completion(Duration::from_secs(2))
                .expect("keyless-test completions");
            match completion.kind {
                CompletionKind::Finished {
                    output: TestOut::Touch(value),
                    ..
                } => touch_values.push(value),
                CompletionKind::Finished {
                    output: TestOut::Resize(value),
                    ..
                } => resize_values.push(value),
                CompletionKind::Skipped { .. } => skips += 1,
                _ => {}
            }
        }
        assert_eq!(
            touch_values,
            vec![3, 4],
            "keyless operations never merge, even in one generation"
        );
        assert_eq!(
            resize_values,
            vec![200],
            "the pre-bump resize is stale-skipped rather than merged or executed"
        );
        assert_eq!(
            skips, 3,
            "every generation-0 queue entry skips once generation 0 invalidates"
        );
    }

    #[test]
    fn bounded_queue_rejects_instead_of_blocking() {
        let fixture = spawn_fixture(2);
        fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate");
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        fixture
            .dispatcher
            .submit(TestOp::Touch(1), deadline(5_000))
            .expect("queued 1");
        fixture
            .dispatcher
            .submit(TestOp::Touch(2), deadline(5_000))
            .expect("queued 2");
        let third = fixture.dispatcher.submit(TestOp::Touch(3), deadline(5_000));
        assert_eq!(
            third.err(),
            Some(SubmitError::QueueFull { capacity: 2 }),
            "the third queued request must fail closed"
        );
        fixture.gate_release.send(()).expect("release");
    }

    #[test]
    fn stale_generation_requests_are_skipped_not_executed() {
        let fixture = spawn_fixture(16);
        fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate");
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        let stale = fixture
            .dispatcher
            .submit(TestOp::Touch(7), deadline(5_000))
            .expect("queued");
        let stale_id = match stale {
            SubmitOutcome::Accepted { meta } => meta.id,
            SubmitOutcome::Coalesced { .. } => unreachable!(),
        };
        fixture.dispatcher.bump_generation();
        fixture.gate_release.send(()).expect("release");
        let mut saw_skip = false;
        for _ in 0..2 {
            let completion = fixture
                .dispatcher
                .recv_completion(Duration::from_secs(2))
                .expect("gate + skipped-stale completions");
            if completion.meta.id == stale_id {
                assert!(matches!(
                    completion.kind,
                    CompletionKind::Skipped {
                        reason: SkipReason::StaleGeneration
                    }
                ));
                saw_skip = true;
            }
        }
        assert!(saw_skip, "the stale request must be reported skipped");
    }

    #[test]
    fn expired_queued_requests_are_skipped_not_executed_late() {
        let fixture = spawn_fixture(16);
        fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate");
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        let doomed = fixture
            .dispatcher
            .submit(TestOp::Touch(9), deadline(1))
            .expect("queued with 1ms deadline");
        let doomed_id = match doomed {
            SubmitOutcome::Accepted { meta } => meta.id,
            SubmitOutcome::Coalesced { .. } => unreachable!(),
        };
        thread::sleep(Duration::from_millis(30));
        fixture.gate_release.send(()).expect("release");
        let mut saw_expired = false;
        for _ in 0..2 {
            let completion = fixture
                .dispatcher
                .recv_completion(Duration::from_secs(2))
                .expect("gate + expired-skip completions");
            if completion.meta.id == doomed_id {
                assert!(matches!(
                    completion.kind,
                    CompletionKind::Skipped {
                        reason: SkipReason::Expired
                    }
                ));
                saw_expired = true;
            }
        }
        assert!(saw_expired, "the expired request must be reported skipped");
    }

    #[test]
    fn classify_reply_rejects_stale_late_and_unfinished() {
        let fixture = spawn_fixture(16);
        let accepted = fixture
            .dispatcher
            .submit(TestOp::Touch(1), deadline(5_000))
            .expect("accepted");
        let meta = match accepted {
            SubmitOutcome::Accepted { meta } => meta,
            SubmitOutcome::Coalesced { .. } => unreachable!(),
        };
        let completion = fixture
            .dispatcher
            .recv_completion(Duration::from_secs(2))
            .expect("completion");
        assert_eq!(
            classify_reply(&completion, meta.id, meta.generation),
            ReplyVerdict::Accepted
        );
        assert_eq!(
            classify_reply(&completion, meta.id + 1, meta.generation),
            ReplyVerdict::MismatchedRequest
        );
        assert_eq!(
            classify_reply(&completion, meta.id, meta.generation + 1),
            ReplyVerdict::StaleGeneration
        );
        let fabricated = Completion {
            meta,
            coalesced_ids: Vec::new(),
            queue_lag: Duration::ZERO,
            execution: Some(Duration::ZERO),
            kind: CompletionKind::Finished {
                output: TestOut::Touch(1),
                late: true,
                stale_generation: false,
            },
        };
        assert_eq!(
            classify_reply(&fabricated, meta.id, meta.generation),
            ReplyVerdict::Expired
        );
        let skipped: Completion<TestOut> = Completion {
            meta,
            coalesced_ids: Vec::new(),
            queue_lag: Duration::ZERO,
            execution: None,
            kind: CompletionKind::Skipped {
                reason: SkipReason::Expired,
            },
        };
        assert_eq!(
            classify_reply(&skipped, meta.id, meta.generation),
            ReplyVerdict::NotFinished
        );
    }

    enum PrioOp {
        Gate,
        Low(u32),
        High(u32),
    }

    impl Coalesce for PrioOp {
        fn priority(&self) -> u8 {
            match self {
                Self::High(_) => 10,
                Self::Gate | Self::Low(_) => 0,
            }
        }
    }

    struct PrioBackend {
        gate_entered: sync_mpsc::Sender<()>,
        gate_release: sync_mpsc::Receiver<()>,
        executed: sync_mpsc::Sender<PrioOp>,
    }

    impl Execute<PrioOp> for PrioBackend {
        type Output = ();
        fn execute(&mut self, op: PrioOp) {
            if matches!(op, PrioOp::Gate) {
                let _ = self.gate_entered.send(());
                let _ = self.gate_release.recv();
            }
            let _ = self.executed.send(op);
        }
    }

    #[test]
    fn higher_priority_operations_jump_queued_lower_priority_ones() {
        let (entered_tx, entered_rx) = sync_mpsc::channel();
        let (release_tx, release_rx) = sync_mpsc::channel();
        let (executed_tx, executed_rx) = sync_mpsc::channel::<PrioOp>();
        let dispatcher: Dispatcher<PrioOp, ()> = Dispatcher::spawn(16, move || PrioBackend {
            gate_entered: entered_tx,
            gate_release: release_rx,
            executed: executed_tx,
        });
        dispatcher
            .submit(PrioOp::Gate, deadline(5_000))
            .expect("gate");
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        dispatcher
            .submit(PrioOp::Low(1), deadline(5_000))
            .expect("low");
        dispatcher
            .submit(PrioOp::High(2), deadline(5_000))
            .expect("high");
        dispatcher
            .submit(PrioOp::Low(3), deadline(5_000))
            .expect("low 3");
        release_tx.send(()).expect("release");
        let mut order = Vec::new();
        for _ in 0..4 {
            match executed_rx
                .recv_timeout(Duration::from_secs(2))
                .expect("execution")
            {
                PrioOp::Gate => order.push("gate".to_string()),
                PrioOp::Low(value) => order.push(format!("low{value}")),
                PrioOp::High(value) => order.push(format!("high{value}")),
            }
        }
        assert_eq!(
            order,
            vec!["gate", "high2", "low1", "low3"],
            "the high-priority op jumps queued lows but never the in-flight gate; same-priority FIFO holds"
        );
    }

    #[test]
    fn worker_death_stops_acceptance_and_drains_the_queue() {
        // Regression: a panicked backend used to leave `stopping` false,
        // so submissions after the worker's death were accepted into a
        // queue nobody would ever drain — they simply never completed.
        let fixture = spawn_fixture(16);
        fixture
            .dispatcher
            .submit(TestOp::Gate, deadline(5_000))
            .expect("gate");
        fixture
            .gate_entered
            .recv_timeout(Duration::from_secs(2))
            .expect("gate executing");
        fixture
            .dispatcher
            .submit(TestOp::Explode, deadline(5_000))
            .expect("explode queued");
        let orphaned = fixture
            .dispatcher
            .submit(TestOp::Touch(7), deadline(5_000))
            .expect("orphan queued behind the explosion");
        let SubmitOutcome::Accepted { meta: orphan_meta } = orphaned else {
            panic!("orphan submission must be accepted while the worker is alive");
        };
        fixture.gate_release.send(()).expect("release");

        let mut saw_panicked = false;
        let mut orphan_skip: Option<SkipReason> = None;
        for _ in 0..3 {
            let completion = fixture
                .dispatcher
                .recv_completion(Duration::from_secs(2))
                .expect("gate/panic/drain completions");
            match completion.kind {
                CompletionKind::Panicked { .. } => saw_panicked = true,
                CompletionKind::Skipped { reason } if completion.meta.id == orphan_meta.id => {
                    orphan_skip = Some(reason);
                }
                _ => {}
            }
        }
        assert!(
            saw_panicked,
            "the exploding backend must surface as Panicked"
        );
        assert_eq!(
            orphan_skip,
            Some(SkipReason::Shutdown),
            "a request still queued when the worker died must complete as shutdown-skipped, never vanish"
        );

        // Once the death is observable, every later submission fails
        // closed instead of disappearing into the dead queue.
        let deadline_at = Instant::now() + Duration::from_secs(5);
        let rejected = loop {
            match fixture.dispatcher.submit(TestOp::Touch(8), deadline(5_000)) {
                Err(SubmitError::Shutdown) => break true,
                Ok(_) if Instant::now() < deadline_at => {
                    thread::sleep(Duration::from_millis(1));
                }
                Ok(_) => break false,
                Err(other) => panic!("unexpected submit error {other:?}"),
            }
        };
        assert!(
            rejected,
            "submissions after worker death must be rejected fail-closed"
        );
    }

    #[test]
    fn factory_panic_also_fails_closed() {
        // The worker thread dying before `worker_loop` even starts (the
        // backend factory itself panics) is the same contract: queued
        // work drains as shutdown-skipped and later submissions reject.
        let dispatcher: Dispatcher<TestOp, TestOut> = Dispatcher::spawn(16, || -> TestBackend {
            panic!("deliberate factory explosion for the worker-death test")
        });
        let deadline_at = Instant::now() + Duration::from_secs(5);
        loop {
            if dispatcher.worker_exited() {
                break;
            }
            assert!(
                Instant::now() < deadline_at,
                "worker must die from the factory panic"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let outcome = dispatcher.submit(TestOp::Touch(1), deadline(5_000));
        assert_eq!(
            outcome.err(),
            Some(SubmitError::Shutdown),
            "submissions after a factory panic must be rejected fail-closed"
        );
    }
}
