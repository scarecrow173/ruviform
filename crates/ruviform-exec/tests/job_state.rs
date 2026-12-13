//! Public contract of both job handles. A live body holds the worker until
//! explicitly released; timeouts are failure bounds, not scheduling oracles.
use ruviform_exec::{
    ExecutorConfig, JobError, JobEvent, JobExecutor, JobOutcome, JobScope, JobState, OfflineJob,
};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc::{Receiver, Sender, channel},
};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(5);

fn pool() -> JobExecutor {
    JobExecutor::new(ExecutorConfig {
        workers: 1,
        queue_capacity: 1,
    })
    .unwrap()
}

fn until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !ready() {
        assert!(Instant::now() < deadline, "worker did not advance");
        std::thread::yield_now();
    }
}

// Use one-way gates: unwinding a test drops its release sender, so no
// worker can be left waiting for a barrier the test will never reach.
fn gate() -> (Receiver<()>, Sender<()>, impl FnOnce() + Send + 'static) {
    let (started, entered) = channel();
    let (release, go) = channel();
    (entered, release, move || {
        started.send(()).unwrap();
        go.recv_timeout(LIMIT).unwrap();
    })
}

#[test]
fn queued_claim_reports_running() {
    let pool = pool();
    let (started, release, hold) = gate();
    let first = pool
        .submit(move |_| {
            hold();
            Ok::<_, ()>(())
        })
        .unwrap();
    started.recv_timeout(LIMIT).unwrap();
    let (entered, finish, run) = gate();
    let mut second = pool
        .submit(move |_| {
            run();
            Ok::<_, ()>(7)
        })
        .unwrap();
    assert_eq!(second.state(), JobState::Queued);
    release.send(()).unwrap();
    entered.recv_timeout(LIMIT).unwrap();
    assert_eq!(second.state(), JobState::Running);
    assert_eq!(second.events().try_recv(), Ok(JobEvent::Started));
    finish.send(()).unwrap();
    until(|| second.is_finished());
    assert_eq!(second.try_wait(), Some(Ok(7)));
    assert_eq!(second.try_wait(), None);
    assert_eq!(
        second.events().recv_timeout(LIMIT),
        Ok(JobEvent::Finished {
            outcome: JobOutcome::Completed
        })
    );
    first.wait().unwrap();
}

fn check_skipped(shutdown: bool) {
    let pool = Arc::new(pool());
    let (started, release, hold) = gate();
    let first = pool
        .submit(move |_| {
            hold();
            Ok::<_, ()>(())
        })
        .unwrap();
    started.recv_timeout(LIMIT).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&count);
    let mut second = pool
        .submit(move |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            Ok::<_, ()>(())
        })
        .unwrap();
    let shutdown_thread = if shutdown {
        let pool = Arc::clone(&pool);
        let thread = std::thread::spawn(move || pool.shutdown());
        until(|| first.cancel_token().is_cancelled() && second.cancel_token().is_cancelled());
        assert_eq!(first.state(), JobState::Cancelling);
        Some(thread)
    } else {
        let token = second.cancel_token().clone();
        token.cancel();
        token.cancel();
        None
    };
    assert_eq!(second.state(), JobState::Cancelling);
    assert_eq!(second.try_wait(), None);
    release.send(()).unwrap();
    if let Some(thread) = shutdown_thread {
        thread.join().unwrap();
    }
    until(|| first.is_finished() && second.is_finished());
    assert_eq!(first.wait(), Ok(()));
    assert_eq!(second.try_wait(), Some(Err(JobError::Cancelled)));
    assert_eq!(second.try_wait(), None);
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert_eq!(
        second.events().recv_timeout(LIMIT),
        Ok(JobEvent::Finished {
            outcome: JobOutcome::Cancelled
        })
    );
    assert_eq!(
        second.events().recv_timeout(LIMIT),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn queued_external_cancel_skips_body() {
    check_skipped(false);
}

#[test]
fn shutdown_projects_live_cancellation() {
    check_skipped(true);
}

fn run_body(case: u8) -> Result<u8, &'static str> {
    match case {
        0 => Ok(7),
        1 => Err("stopped"),
        _ => panic!("worker panic fixture"),
    }
}

// Exercise the same externally observable API without introducing a new
// production trait or relying on the dedicated worker's internal state.
macro_rules! check_external_cancel {
    ($spawn:expr) => {
        for cancel_early in [true, false] {
            for case in 0..=2 {
                let (entered, release, hold) = gate();
                let mut job = ($spawn)(move |_: &JobScope| {
                    hold();
                    run_body(case)
                });
                entered.recv_timeout(LIMIT).unwrap();
                let token = job.cancel_token().clone();
                if cancel_early {
                    token.cancel();
                    assert_eq!(job.state(), JobState::Cancelling);
                }
                assert_eq!(job.try_wait(), None);
                release.send(()).unwrap();
                until(|| job.is_finished());
                token.cancel();
                assert_eq!(job.state(), JobState::Finished);
                let expected = match case {
                    0 => Ok(7),
                    1 => Err(JobError::Operation("stopped")),
                    _ => Err(JobError::Panicked),
                };
                assert_eq!(job.try_wait(), Some(expected));
                assert_eq!(job.try_wait(), None);
                let outcome = match (case, cancel_early) {
                    (0, _) => JobOutcome::Completed,
                    (_, true) => JobOutcome::Cancelled,
                    (_, false) => JobOutcome::Failed,
                };
                assert_eq!(job.events().recv_timeout(LIMIT), Ok(JobEvent::Started));
                assert_eq!(
                    job.events().recv_timeout(LIMIT),
                    Ok(JobEvent::Finished { outcome })
                );
                assert_eq!(
                    job.events().recv_timeout(LIMIT),
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
                );
            }
        }
    };
}

#[test]
fn queued_external_cancel_preserves_body_result() {
    let pool = pool();
    check_external_cancel!(|body| pool.submit(body).unwrap());
}

#[test]
fn offline_external_cancel_preserves_body_result() {
    check_external_cancel!(OfflineJob::spawn);
}
