//! Fixture-only lifecycle states that a downstream caller cannot plant.

use std::cell::Cell;
use std::rc::Rc;

use gpui::TestAppContext;
use ruviform_ui::view::{ViewHost, ViewSpec};
use ruviform_ui::{WindowDriver, WindowSpec};

use super::{AttachEpoch, GpuiDriver, ViewInstanceId, ViewMountPin, ViewUpdateError, WindowId};
use crate::ViewMount;
use crate::gpui_driver::drain;

type Reply = Rc<Cell<Option<Result<(), ViewUpdateError>>>>;

fn spec() -> ViewSpec {
    serde_json::from_str(include_str!(
        "../../../ruviform-ui-test/tests/support/transport.json"
    ))
    .unwrap()
}

fn pin(window: WindowId) -> ViewMountPin {
    ViewMountPin::new(
        window,
        ViewInstanceId::new(1).unwrap(),
        AttachEpoch::new(1),
        0,
    )
}

fn queue(driver: &GpuiDriver, pin: ViewMountPin) -> Reply {
    let reply = Reply::default();
    let out = reply.clone();
    driver.queue_view_update(pin, spec(), move |result| {
        assert!(out.replace(Some(result)).is_none());
    });
    reply
}

#[test]
fn view_update_reserved_target_without_handle_is_not_deferred() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    host.mount(spec()).unwrap();
    let window = driver
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    // Hold just the Create op to reproduce asynchronous open before Ready.
    let create = driver.inner.borrow_mut().ops.pop_front().unwrap();
    let reply = queue(&driver, pin(window));
    assert!(reply.take().is_none());
    cx.update(|app| drain(&driver.inner, &driver, app));
    assert_eq!(reply.take(), Some(Err(ViewUpdateError::ViewNotMounted)));
    assert!(driver.inner.borrow().ops.is_empty());
    driver.inner.borrow_mut().ops.push_back(create);
    driver.settle_for_test(&mut cx, |_, _| {});
    assert!(driver.view_for_test(&mut cx, window).is_some());
    assert!(reply.take().is_none());
}

#[test]
fn view_update_unmounted_host_is_not_current_even_with_the_original_pin() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    host.mount(spec()).unwrap();
    let generation = host.generation();
    let window = driver
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    driver.settle_for_test(&mut cx, |_, _| {});
    let view = driver.view_for_test(&mut cx, window).unwrap();
    let pin = ViewMountPin {
        generation,
        ..pin(window)
    };
    let reply = queue(&driver, pin);
    cx.update(|app| {
        view.update(app, |view, cx| {
            view.host_mut().unmount();
            view.flush_events(cx);
        });
    });
    driver.settle_for_test(&mut cx, |_, _| {});
    assert_eq!(reply.take(), Some(Err(ViewUpdateError::ViewNotMounted)));
    assert!(cx.read(|app| view.read(app).host().spec().is_none()));
}

#[test]
fn view_update_stopped_but_drained_reports_stop_even_with_a_missing_window() {
    let cx = TestAppContext::single();
    let driver = GpuiDriver::new();
    let reply = queue(&driver, pin(WindowId::new(1).unwrap()));
    // Simulate the terminal state without quitting the toolkit test context.
    driver.inner.borrow_mut().exited = true;
    assert!(reply.take().is_none());
    cx.update(|app| drain(&driver.inner, &driver, app));
    assert_eq!(reply.take(), Some(Err(ViewUpdateError::DriverStopped)));
    cx.update(|app| drain(&driver.inner, &driver, app));
    assert!(reply.take().is_none());
}

#[test]
fn view_update_stopped_before_drain_never_reports_application() {
    let mut driver = GpuiDriver::new();
    let reply = queue(&driver, pin(WindowId::new(1).unwrap()));
    driver.exit();
    assert!(reply.take().is_none());
    drop(driver);
    assert!(reply.take().is_none());
}
