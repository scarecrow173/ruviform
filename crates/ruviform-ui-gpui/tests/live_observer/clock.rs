//! No sleeps or OS timers. Exercise the production view through its
//! simulated input path, then use the session's existing executor.
use super::{button, click, inspect, mount};
use ruviform_ui_gpui::{DrawnPlan, GpuiGuiTest, GpuiObserver, ObserverClockError as Error};
use ruviform_ui_test::ScenarioError;
use std::{cell::Cell, rc::Rc, time::Duration};

const MS: Duration = Duration::from_millis(1);

#[test]
fn click_then_delayed_view_update_is_visible_at_the_deadline() {
    for _ in 0..2 {
        let mut gui = GpuiGuiTest::new();
        let target = mount(&mut gui, button(), 1);
        let frame = inspect(&mut gui, &target);
        let observer = gui.observer_mut();
        observer.simulate(&frame, click()).unwrap();
        observer.advance_clock(Duration::ZERO).unwrap();
        assert_eq!(observer.intents()[0].params["intent"]["action"], "play");
        let driver = observer.driver().clone();
        let window = target.window;
        let ticket = observer
            .schedule_after(10 * MS, move || {
                let mut spec = serde_json::to_value(button()).unwrap();
                spec["root"]["label"] = "Playing".into();
                driver
                    .update_view(window, serde_json::from_value(spec).unwrap())
                    .unwrap();
            })
            .unwrap();
        let label = |obs: &GpuiObserver| {
            let view = obs.drawn(window).unwrap();
            let DrawnPlan::Button { label } = &view.components[0].plan else {
                panic!("missing button");
            };
            label.clone()
        };
        observer.advance_clock(9 * MS).unwrap();
        assert!(observer.has_pending_work().unwrap());
        assert!(!ticket.finished());
        assert_eq!(label(observer), "Play");
        assert_eq!(
            observer.settle_until(4, MS, |obs| {
                obs.inspect_frame(&target)?;
                Ok(label(obs) == "Playing")
            }),
            Ok(1)
        );
        assert!(ticket.finished());
        assert_eq!(label(observer), "Playing");
        assert_eq!(observer.intents().len(), 1);
    }
}

#[test]
fn timeout_observation_error_and_bad_budget_are_distinct() {
    let mut observer = GpuiObserver::new();
    assert!(observer.supports_gpui_test_clock());
    let timer = observer.schedule_after(2 * MS, || {}).unwrap();
    assert_eq!(observer.settle_until(0, MS, |_| Ok(true)), Ok(0));
    assert_eq!(
        observer.settle_until(5, Duration::ZERO, |_| Ok(false)),
        Err(Error::TimedOut)
    );
    let err = ScenarioError::Driver("lost target".into());
    assert_eq!(
        observer.settle_until(3, MS, |_| Err(err.clone())),
        Err(Error::Observation(err))
    );
    assert_eq!(
        observer.advance_clock(Duration::MAX),
        Err(Error::InvalidBudget)
    );
    assert_eq!(
        observer.settle_until(u32::MAX, MS, |_| Ok(true)),
        Err(Error::InvalidBudget)
    );
    assert_eq!(
        observer.settle_until(2, Duration::from_secs(50_000), |_| Ok(true)),
        Err(Error::InvalidBudget)
    );
    assert!(matches!(
        observer.schedule_after(Duration::MAX, || {}),
        Err(Error::InvalidBudget)
    ));
    assert_eq!(
        observer.settle_until(1, MS, |_| Ok(timer.finished())),
        Err(Error::TimedOut)
    );
    assert!(!timer.finished());
    observer.advance_clock(MS).unwrap();
    assert!(timer.finished());
}

#[test]
fn cancellation_is_scoped_to_the_ticket_and_clocks_are_isolated() {
    let mut a = GpuiObserver::new();
    let mut b = GpuiObserver::new();
    let fired = Rc::new(Cell::new(0));
    let record = |obs: &GpuiObserver, n: u8| {
        let fired = fired.clone();
        obs.schedule_after(MS, move || fired.set(fired.get() + n))
            .unwrap()
    };
    let cancelled = record(&a, 1);
    let keep = record(&a, 2);
    let other = record(&b, 4);
    a.advance_clock(Duration::ZERO).unwrap();
    drop(cancelled);
    a.advance_clock(2 * MS).unwrap();
    assert_eq!(fired.get(), 2);
    assert!(keep.finished());
    assert!(!other.finished());
    b.advance_clock(MS).unwrap();
    assert!(other.finished());
    assert_eq!(fired.get(), 6);
    drop(a);
    b.advance_clock(2 * MS).unwrap();
    assert_eq!(fired.get(), 6);
}
