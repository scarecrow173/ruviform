//! Actual GPUI `TestAppContext` prompts; no operating-system input is claimed.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::TestAppContext;
use ruviform_ui::view::{AttachEpoch, ViewHost, ViewSpec};
use ruviform_ui::{
    CloseDecision, DriverEvent, ViewInstanceId, WindowDriver, WindowLifecycle, WindowSpec,
};

use super::{
    ConfirmationDialogAnswer, ConfirmationDialogRequest, GpuiDriver, LocalDialogError,
    PathDialogAnswer, PathDialogRequest, ViewMountPin,
};
use crate::ViewMount;
use crate::gpui_driver::{drain, on_should_close};

type Replies<T> = Rc<RefCell<Vec<Result<T, LocalDialogError>>>>;

fn spec() -> ViewSpec {
    serde_json::from_str(include_str!(
        "../../../../ruviform-ui-test/tests/support/transport.json"
    ))
    .unwrap()
}

fn reserve(driver: &mut GpuiDriver, identity: u64) -> ViewMountPin {
    let view = ViewInstanceId::new(identity).unwrap();
    let attach_epoch = AttachEpoch::new(identity);
    let mut host = ViewHost::new(view, attach_epoch);
    host.mount(spec()).unwrap();
    let generation = host.generation();
    let window = driver
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    ViewMountPin::new(window, view, attach_epoch, generation)
}

fn chooser(
    driver: &GpuiDriver,
    pin: ViewMountPin,
    request: PathDialogRequest,
) -> Replies<PathDialogAnswer> {
    let out = Replies::default();
    let sink = Rc::clone(&out);
    driver
        .queue_open_paths(pin, request, move |result| sink.borrow_mut().push(result))
        .unwrap();
    out
}

fn confirm_request() -> ConfirmationDialogRequest {
    ConfirmationDialogRequest::new(
        "Apply fixture choices?".into(),
        "Only these already shown rows.".into(),
        "Apply".into(),
        "Keep previous".into(),
    )
    .unwrap()
}

fn confirmation(driver: &GpuiDriver, pin: ViewMountPin) -> Replies<ConfirmationDialogAnswer> {
    let out = Replies::default();
    let sink = Rc::clone(&out);
    driver
        .queue_confirmation(pin, confirm_request(), move |result| {
            sink.borrow_mut().push(result);
        })
        .unwrap();
    out
}

fn turn(driver: &mut GpuiDriver, cx: &mut TestAppContext) {
    driver.settle_for_test(cx, |_, _| {});
}

#[test]
fn local_dialog_picker_selection_and_dismissal_are_typed() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    let first = chooser(&driver, pin, PathDialogRequest::Files);
    assert!(!cx.platform().did_prompt_for_paths());
    turn(&mut driver, &mut cx);
    assert!(cx.platform().did_prompt_for_paths());
    assert!(first.borrow().is_empty());
    let root = std::env::current_dir().unwrap();
    let expected = vec![root.join("second"), root.join("first")];
    cx.platform().simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories && options.multiple);
        Some(expected.clone())
    });
    turn(&mut driver, &mut cx);
    turn(&mut driver, &mut cx);
    assert_eq!(*first.borrow(), [Ok(PathDialogAnswer::Selected(expected))]);

    let second = chooser(&driver, pin, PathDialogRequest::Directory);
    turn(&mut driver, &mut cx);
    assert!(cx.platform().did_prompt_for_paths());
    cx.platform().simulate_path_prompt_response(|options| {
        assert!(!options.files && options.directories && !options.multiple);
        None
    });
    turn(&mut driver, &mut cx);
    assert_eq!(*second.borrow(), [Ok(PathDialogAnswer::Cancelled)]);
}

#[test]
fn local_dialog_confirmation_named_buttons_and_single_owner_slot() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let first = reserve(&mut driver, 1);
    let second = reserve(&mut driver, 2);
    turn(&mut driver, &mut cx);
    let approve = confirmation(&driver, first);
    assert_eq!(
        driver.queue_open_paths(second, PathDialogRequest::File, |_| panic!(
            "no queued reply"
        )),
        Err(LocalDialogError::Busy)
    );
    turn(&mut driver, &mut cx);
    assert_eq!(
        cx.platform().pending_prompt(),
        Some((
            "Apply fixture choices?".into(),
            "Only these already shown rows.".into()
        ))
    );
    assert_eq!(
        driver.queue_confirmation(second, confirm_request(), |_| panic!("no active reply")),
        Err(LocalDialogError::Busy)
    );
    assert!(approve.borrow().is_empty());
    cx.platform().simulate_prompt_answer("Apply");
    turn(&mut driver, &mut cx);
    assert_eq!(*approve.borrow(), [Ok(ConfirmationDialogAnswer::Confirmed)]);
    assert!(!cx.platform().has_pending_prompt());

    let decline = confirmation(&driver, second);
    turn(&mut driver, &mut cx);
    assert!(cx.platform().has_pending_prompt());
    cx.platform().simulate_prompt_answer("Keep previous");
    turn(&mut driver, &mut cx);
    assert_eq!(*decline.borrow(), [Ok(ConfirmationDialogAnswer::Cancelled)]);
}

#[test]
fn local_dialog_wrong_mount_refuses_before_asking_gpui() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let first = reserve(&mut driver, 1);
    let second = reserve(&mut driver, 2);
    turn(&mut driver, &mut cx);
    let wrong = ViewMountPin {
        window: second.window,
        ..first
    };
    let result = confirmation(&driver, wrong);
    turn(&mut driver, &mut cx);
    assert!(!cx.platform().has_pending_prompt());
    assert_eq!(*result.borrow(), [Err(LocalDialogError::MountMismatch)]);
}

#[test]
fn local_dialog_before_ready_refuses_without_deferral() {
    let cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    let _create = driver.inner.borrow_mut().ops.pop_front().unwrap();
    let result = chooser(&driver, pin, PathDialogRequest::File);
    cx.update(|app| drain(&driver.inner, &driver, app));
    assert!(!cx.platform().did_prompt_for_paths());
    assert_eq!(*result.borrow(), [Err(LocalDialogError::ViewNotMounted)]);
}

#[test]
fn local_dialog_old_affirmative_reply_does_not_follow_remount() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let original = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    let reply = confirmation(&driver, original);
    turn(&mut driver, &mut cx);
    assert!(cx.platform().has_pending_prompt());

    let view = driver.view_for_test(&mut cx, original.window).unwrap();
    let next = cx.update(|app| {
        view.update(app, |view, cx| {
            let host = view.host_mut();
            host.unmount();
            host.mount(spec()).unwrap();
            let pin = ViewMountPin {
                generation: host.generation(),
                ..original
            };
            view.flush_events(cx);
            pin
        })
    });
    assert_ne!(next.generation, original.generation);
    cx.platform().simulate_prompt_answer("Apply");
    turn(&mut driver, &mut cx);
    assert_eq!(*reply.borrow(), [Err(LocalDialogError::MountMismatch)]);

    let fresh = confirmation(&driver, next);
    turn(&mut driver, &mut cx);
    cx.platform().simulate_prompt_answer("Keep previous");
    turn(&mut driver, &mut cx);
    assert_eq!(*fresh.borrow(), [Ok(ConfirmationDialogAnswer::Cancelled)]);
    assert_eq!(reply.borrow().len(), 1);
}

#[test]
fn local_dialog_close_veto_cannot_restore_either_retired_request() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    let veto = |event, driver: &mut dyn WindowDriver| {
        if let DriverEvent::Windowed {
            window,
            event: WindowLifecycle::CloseRequested,
        } = event
        {
            driver.respond_close(window, CloseDecision::Veto).unwrap();
        }
    };
    driver.settle_for_test(&mut cx, veto);

    for native in [false, true] {
        let reply = confirmation(&driver, pin);
        driver.settle_for_test(&mut cx, veto);
        assert!(cx.platform().has_pending_prompt());
        if native {
            assert!(!on_should_close(&driver.inner, &driver, pin.window));
        } else {
            driver.request_close(pin.window);
            driver.settle_for_test(&mut cx, veto);
        }
        assert!(driver.windows().contains(&pin.window));
        assert!(!driver.inner.borrow().windows[&pin.window].close.pending);
        assert_eq!(
            driver.queue_confirmation(pin, confirm_request(), |_| panic!(
                "retired physical slot occupied"
            )),
            Err(LocalDialogError::Busy)
        );
        cx.platform().simulate_prompt_answer("Apply");
        turn(&mut driver, &mut cx);
        assert_eq!(*reply.borrow(), [Err(LocalDialogError::WindowClosing)]);
    }
}

#[test]
fn local_dialog_destroyed_owner_never_gets_late_chosen_paths() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let destroyed = reserve(&mut driver, 1);
    let survivor = reserve(&mut driver, 2);
    turn(&mut driver, &mut cx);
    let reply = chooser(&driver, destroyed, PathDialogRequest::File);
    turn(&mut driver, &mut cx);
    assert!(cx.platform().did_prompt_for_paths());
    driver.destroy_window(destroyed.window).unwrap();
    turn(&mut driver, &mut cx);
    assert!(!driver.windows().contains(&destroyed.window));
    assert!(driver.windows().contains(&survivor.window));
    cx.platform().simulate_path_prompt_response(|_| {
        Some(vec![std::env::current_dir().unwrap().join("chosen")])
    });
    turn(&mut driver, &mut cx);
    assert_eq!(*reply.borrow(), [Err(LocalDialogError::WindowUnavailable)]);
    let fresh = confirmation(&driver, survivor);
    turn(&mut driver, &mut cx);
    cx.platform().simulate_prompt_answer("Apply");
    turn(&mut driver, &mut cx);
    assert_eq!(*fresh.borrow(), [Ok(ConfirmationDialogAnswer::Confirmed)]);
}

#[test]
fn local_dialog_stale_internal_receipt_cannot_clear_active_lease() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    let reply = confirmation(&driver, pin);
    turn(&mut driver, &mut cx);
    let foreign_issuer = Rc::new(());
    assert_eq!(
        cx.read(|app| driver.finish_dialog(
            &foreign_issuer,
            app,
            Ok(ConfirmationDialogAnswer::Confirmed),
        )),
        Err(LocalDialogError::MountMismatch),
    );
    cx.platform().simulate_prompt_answer("Apply");
    turn(&mut driver, &mut cx);
    assert_eq!(*reply.borrow(), [Ok(ConfirmationDialogAnswer::Confirmed)]);
}

#[test]
fn local_dialog_requested_during_close_never_opens_after_veto() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    driver.request_close(pin.window);
    let reply = confirmation(&driver, pin);
    driver.settle_for_test(&mut cx, |event, driver| {
        if let DriverEvent::Windowed {
            window,
            event: WindowLifecycle::CloseRequested,
        } = event
        {
            driver.respond_close(window, CloseDecision::Veto).unwrap();
        }
    });
    assert!(driver.windows().contains(&pin.window));
    assert!(!cx.platform().has_pending_prompt());
    assert_eq!(*reply.borrow(), [Err(LocalDialogError::WindowClosing)]);
}

#[test]
fn local_dialog_invalid_chooser_result_does_not_leave_slot_occupied() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    let reply = chooser(&driver, pin, PathDialogRequest::File);
    turn(&mut driver, &mut cx);
    // The pinned GPUI test platform panics before delivering multiple
    // files to a single-file picker. An empty positive response reaches
    // the real adapter; the neutral tests separately cover excess paths.
    cx.platform()
        .simulate_path_prompt_response(|_| Some(Vec::new()));
    turn(&mut driver, &mut cx);
    assert_eq!(*reply.borrow(), [Err(LocalDialogError::InvalidSelection)]);
    let next = confirmation(&driver, pin);
    turn(&mut driver, &mut cx);
    cx.platform().simulate_prompt_answer("Keep previous");
    turn(&mut driver, &mut cx);
    assert_eq!(*next.borrow(), [Ok(ConfirmationDialogAnswer::Cancelled)]);
}

#[test]
fn local_dialog_drained_callback_can_queue_next_owned_request() {
    let mut cx = TestAppContext::single();
    let mut driver = GpuiDriver::new();
    let pin = reserve(&mut driver, 1);
    turn(&mut driver, &mut cx);
    let weak = Rc::downgrade(&driver.inner);
    let surface = driver.surface.clone();
    let out: Replies<ConfirmationDialogAnswer> = Replies::default();
    let next = Rc::clone(&out);
    driver
        .queue_open_paths(pin, PathDialogRequest::File, move |reply| {
            assert_eq!(reply, Ok(PathDialogAnswer::Cancelled));
            let driver = GpuiDriver {
                inner: weak.upgrade().unwrap(),
                surface,
            };
            driver
                .queue_confirmation(pin, confirm_request(), move |reply| {
                    next.borrow_mut().push(reply);
                })
                .unwrap();
        })
        .unwrap();
    turn(&mut driver, &mut cx);
    cx.platform().simulate_path_prompt_response(|_| None);
    turn(&mut driver, &mut cx);
    assert!(cx.platform().has_pending_prompt());
    cx.platform().simulate_prompt_answer("Apply");
    turn(&mut driver, &mut cx);
    assert_eq!(*out.borrow(), [Ok(ConfirmationDialogAnswer::Confirmed)]);
}
