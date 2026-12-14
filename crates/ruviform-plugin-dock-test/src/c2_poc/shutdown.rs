//! One monotonic deadline for startup, shutdown, and actual thread exit.
use std::time::Duration;

pub(crate) trait StopProbe {
    fn elapsed(&self) -> Duration;
    fn ready(&self) -> Option<u32>;
    fn done(&self) -> bool;
    fn finished(&self) -> bool;
    fn post(&mut self, owner: u32) -> Result<(), String>;
    fn wait(&mut self, duration: Duration);
    fn join(&mut self) -> Result<(), String>;
}

/// Called after setting the cooperative stop flag. A terminal notification
/// prevents a stale post but does not prove it is safe to join.
pub(crate) fn wait_for_exit(worker: &mut impl StopProbe, timeout: Duration) -> Result<(), String> {
    let mut post = None;
    loop {
        if worker.finished() {
            let joined = worker.join();
            return match (post, joined) {
                (Some(Err(error)), Err(exit)) => Err(format!("{error}; {exit}")),
                (Some(Err(error)), _) => Err(error),
                (_, result) => result,
            };
        }
        let remaining = timeout.saturating_sub(worker.elapsed());
        if remaining.is_zero() {
            return Err(format!(
                "worker still alive at deadline; ready={:?}, done={}, quit={post:?}",
                worker.ready(),
                worker.done()
            ));
        }
        if post.is_none()
            && let Some(id) = worker.ready()
            && !worker.done()
            && !worker.finished()
        {
            post = Some(worker.post(id));
            continue;
        }
        worker.wait(remaining.min(Duration::from_millis(5)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        ms: u64,
        ready_at: Option<u64>,
        done_at: Option<u64>,
        finished_at: Option<u64>,
        post_error: bool,
        exit_error: Option<&'static str>,
        posts: u32,
        joins: u32,
    }

    impl StopProbe for Fake {
        fn elapsed(&self) -> Duration {
            Duration::from_millis(self.ms)
        }
        fn ready(&self) -> Option<u32> {
            self.ready_at.filter(|at| *at <= self.ms).map(|_| 17)
        }
        fn done(&self) -> bool {
            self.done_at.is_some_and(|at| at <= self.ms)
        }
        fn finished(&self) -> bool {
            self.finished_at.is_some_and(|at| at <= self.ms)
        }
        fn post(&mut self, owner: u32) -> Result<(), String> {
            assert_eq!(owner, 17);
            assert!(!self.finished());
            self.posts += 1;
            if self.post_error {
                Err("PostThreadMessageW: 1444".to_owned())
            } else {
                Ok(())
            }
        }
        fn wait(&mut self, duration: Duration) {
            self.ms += u64::try_from(duration.as_millis()).unwrap();
        }
        fn join(&mut self) -> Result<(), String> {
            assert!(self.finished());
            self.joins += 1;
            self.exit_error.map_or(Ok(()), |s| Err(s.to_owned()))
        }
    }

    const LIMIT: Duration = Duration::from_millis(23);

    #[test]
    fn stop_before_ready_needs_no_frame() {
        let mut w = Fake {
            ready_at: Some(5),
            done_at: Some(10),
            finished_at: Some(15),
            ..Fake::default()
        };
        wait_for_exit(&mut w, LIMIT).unwrap();
        assert_eq!((w.posts, w.joins, w.ms), (1, 1, 15));
    }

    #[test]
    fn readiness_and_failed_quit_share_one_deadline() {
        for ready_at in [None, Some(0), Some(15)] {
            let mut w = Fake {
                ready_at,
                post_error: true,
                ..Fake::default()
            };
            let error = wait_for_exit(&mut w, LIMIT).unwrap_err();
            assert!(error.contains("still alive"));
            assert_eq!(error.contains("1444"), ready_at.is_some());
            assert_eq!(
                (w.posts, w.joins, w.ms),
                (u32::from(ready_at.is_some()), 0, 23)
            );
        }
    }

    #[test]
    fn done_without_exit_never_permits_join() {
        let mut w = Fake {
            ready_at: Some(0),
            done_at: Some(5),
            ..Fake::default()
        };
        assert!(
            wait_for_exit(&mut w, LIMIT)
                .unwrap_err()
                .contains("done=true")
        );
        assert_eq!((w.posts, w.joins, w.ms), (1, 0, 23));
    }

    #[test]
    fn start_error_or_panic_survives_join_no_repost_to_a_finished_thread() {
        for exit_error in [Some("start failed"), Some("panic"), None] {
            let mut w = Fake {
                ready_at: Some(0),
                finished_at: Some(0),
                exit_error,
                ..Fake::default()
            };
            assert_eq!(wait_for_exit(&mut w, LIMIT).err().as_deref(), exit_error);
            assert_eq!((w.posts, w.joins), (0, 1));
        }
    }

    #[test]
    fn quit_failure_not_hidden_by_later_successful_exit() {
        let mut w = Fake {
            ready_at: Some(0),
            post_error: true,
            finished_at: Some(10),
            ..Fake::default()
        };
        assert!(wait_for_exit(&mut w, LIMIT).unwrap_err().contains("1444"));
        assert_eq!((w.posts, w.joins), (1, 1));
    }
}
