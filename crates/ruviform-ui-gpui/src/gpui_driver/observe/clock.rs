//! Bounded turns on the observer's own GPUI test scheduler.
use super::{GpuiObserver, drain, flush_events};
use gpui::BackgroundExecutor;
use ruviform_ui_test::ScenarioError;
use std::time::Duration;

const MAX_INTERVAL: Duration = Duration::from_hours(24);
const MAX_STEPS: u32 = 1024;
const MAX_TICKS: u32 = 4096;

/// A timer on one test session. Dropping the ticket cancels a pending
/// callback. This does not provide a wall-clock or native event source.
#[must_use = "keep the ticket until the callback should have run"]
pub struct ObserverTimer {
    task: gpui::Task<()>,
}

impl ObserverTimer {
    /// Whether the callback has returned, not whether any window update
    /// it requested has been accepted. Assert the resulting projection.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.task.is_ready()
    }
}

/// Failure to advance or observe a condition on the GPUI test clock.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ObserverClockError {
    /// The session does not provide a GPUI test scheduler.
    Unsupported,
    /// The driver has pending operations but no handler installed yet.
    /// First call `settle` to establish event delivery.
    NotStarted,
    /// Duration, step count or total time exceeds the supported budget.
    InvalidBudget,
    /// Runnable work did not park within the scheduler budget. No rollback.
    QueueLimit,
    /// All requested observation points were reached without a match.
    TimedOut,
    /// The probe failed rather than observing a non-matching value.
    Observation(ScenarioError),
}

impl std::fmt::Display for ObserverClockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GPUI test clock: {self:?}")
    }
}

impl std::error::Error for ObserverClockError {}

impl GpuiObserver {
    /// Whether this session exposes a GPUI test clock. No claim about
    /// application, media, host, or wall-clock time domains.
    #[must_use]
    pub fn supports_gpui_test_clock(&self) -> bool {
        self.executor(Duration::ZERO).is_ok()
    }

    fn executor(&self, duration: Duration) -> Result<BackgroundExecutor, ObserverClockError> {
        let executor = self.cx.read(|app| app.background_executor().clone());
        if executor.dispatcher().as_test().is_none() {
            return Err(ObserverClockError::Unsupported);
        }
        if duration > MAX_INTERVAL || executor.now().checked_add(duration).is_none() {
            return Err(ObserverClockError::InvalidBudget);
        }
        Ok(executor)
    }

    /// Schedule a one-shot callback on the session's foreground executor.
    /// To cancel it, drop the returned ticket. Large clock jumps make all
    /// elapsed timers runnable at the new time, not at intermediate times.
    ///
    /// # Errors
    /// Unsupported test clock or delay exceeding one day.
    pub fn schedule_after(
        &self,
        delay: Duration,
        callback: impl FnOnce() + 'static,
    ) -> Result<ObserverTimer, ObserverClockError> {
        let timer = self.executor(delay)?.timer(delay);
        let task = self.cx.read(|app| {
            app.foreground_executor().spawn(async move {
                timer.await;
                callback();
            })
        });
        Ok(ObserverTimer { task })
    }

    /// Is any work queued on this test scheduler or driver? Includes
    /// unexpired timer slots (even after callback cancellation). Not an
    /// oracle for pending futures parked on external sources.
    ///
    /// # Errors
    /// The backend does not expose a test scheduler.
    pub fn has_pending_work(&self) -> Result<bool, ObserverClockError> {
        let executor = self.executor(Duration::ZERO)?;
        let test = executor
            .dispatcher()
            .as_test()
            .ok_or(ObserverClockError::Unsupported)?;
        let state = self.driver.inner.borrow();
        Ok(test.scheduler().has_pending_tasks()
            || !state.ops.is_empty()
            || !state.events.is_empty())
    }

    /// Drain ready tasks, advance this test clock by exactly `by`, then
    /// drain again. Zero only pumps ready work. Uses the event handler
    /// installed by the last `settle`. Does not advance the app runtime,
    /// audio, MIDI, external futures, or the OS clock.
    ///
    /// # Errors
    /// Missing handler for pending operations, unsupported test scheduler,
    /// interval over one day or queue limit exceeded (4096 scheduler ticks
    /// per call). Cooperative only: cannot preempt a callback, driver turn
    /// or a task that fails to yield.
    pub fn advance_clock(&mut self, by: Duration) -> Result<(), ObserverClockError> {
        self.drive_clock(1, by, |_, step| Ok(step == 1)).map(|_| ())
    }

    /// Pump current work and probe at time zero, then after each of at
    /// most `steps` clock jumps. Returns the number of jumps taken. A
    /// zero step duration never advances time. Use a read-only probe;
    /// do not drive the clock or pump the session recursively.
    ///
    /// # Errors
    /// In addition to [`Self::advance_clock`] errors: more than 1024
    /// jumps, total duration above one day, probe failure or timeout.
    /// The cooperative 4096-tick queue limit spans the entire call.
    pub fn settle_until(
        &mut self,
        steps: u32,
        step: Duration,
        mut probe: impl FnMut(&mut Self) -> Result<bool, ScenarioError>,
    ) -> Result<u32, ObserverClockError> {
        self.drive_clock(steps, step, |this, _| probe(this))
    }

    fn drive_clock(
        &mut self,
        steps: u32,
        step: Duration,
        mut probe: impl FnMut(&mut Self, u32) -> Result<bool, ScenarioError>,
    ) -> Result<u32, ObserverClockError> {
        if steps > MAX_STEPS || step > MAX_INTERVAL {
            return Err(ObserverClockError::InvalidBudget);
        }
        let total = step
            .checked_mul(steps)
            .ok_or(ObserverClockError::InvalidBudget)?;
        let executor = self.executor(total)?;
        let test = executor
            .dispatcher()
            .as_test()
            .ok_or(ObserverClockError::Unsupported)?;
        let mut ticks = MAX_TICKS;
        for index in 0..=steps {
            if index != 0 {
                // TestDispatcher::advance_clock runs an unbounded drain.
                // Move the same clock directly; tick wakes expired timers.
                test.scheduler().clock().advance(step);
            }
            self.pump(&executor, &mut ticks)?;
            if probe(self, index).map_err(ObserverClockError::Observation)? {
                return Ok(index);
            }
        }
        Err(ObserverClockError::TimedOut)
    }

    fn pump(
        &mut self,
        executor: &BackgroundExecutor,
        ticks: &mut u32,
    ) -> Result<(), ObserverClockError> {
        let driver = &self.driver;
        loop {
            *ticks = ticks.checked_sub(1).ok_or(ObserverClockError::QueueLimit)?;
            let state = driver.inner.borrow();
            if state.ops.is_empty() && state.events.is_empty() {
                drop(state);
                if !executor.tick() {
                    return Ok(());
                }
            } else {
                if state.handler.is_none() {
                    return Err(ObserverClockError::NotStarted);
                }
                drop(state);
                self.cx.update(|app| drain(&driver.inner, driver, app));
                flush_events(&driver.inner, driver);
                executor.tick();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::poll_fn, task::Poll};

    #[test]
    fn exhausted_run_queue_neither_advances_nor_observes_success() {
        let mut observer = GpuiObserver::new();
        let delay = Duration::from_millis(10);
        let timer = observer.schedule_after(delay, || {}).unwrap();
        // Cooperative but constantly runnable, stopping just past the cap.
        let task = observer.cx.read(|app| {
            let mut left = MAX_TICKS + 8;
            app.foreground_executor().spawn(poll_fn(move |cx| {
                if left == 0 {
                    return Poll::Ready(());
                }
                left -= 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            }))
        });
        assert_eq!(
            observer.settle_until(1, delay, |_| panic!("not parked")),
            Err(ObserverClockError::QueueLimit)
        );
        assert!(!task.is_ready());
        observer.advance_clock(Duration::ZERO).unwrap();
        assert!(task.is_ready());
        assert!(!timer.finished());
        observer.advance_clock(delay).unwrap();
        assert!(timer.finished());
    }
}
