//! Actual GPUI driver drainage with host-minted actions and exact identity.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::TestAppContext;
use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::ipc::Intent;
use ruviform_ui::view::{AttachEpoch, ComponentKey, ViewHost, ViewSpec};
use ruviform_ui::{
    DriverEvent, HostPopupAnchor, HostPopupSpec, LogicalRect, LogicalSize, PopupActivation,
    PopupAnchorPoint, PopupClipPolicy, PopupGravity, PopupOffset, PopupOwnerScope,
    PopupTransientLifecycle, UiError, ViewInstanceId, WindowDriver, WindowId, WindowLifecycle,
    WindowSpec,
};

use super::{GpuiDriver, MountedAction, Op};
use crate::{COMMAND_INTENT_OP, ViewMount};

struct Fixture {
    cx: TestAppContext,
    driver: GpuiDriver,
    window: WindowId,
    seen: Rc<RefCell<Vec<MountedAction>>>,
    raw: Rc<RefCell<Vec<Intent>>>,
}

fn spec() -> ViewSpec {
    serde_json::from_str(include_str!(
        "../../../ruviform-ui-test/tests/support/transport.json"
    ))
    .unwrap()
}

impl Fixture {
    fn new() -> Self {
        Self::with_target("transport", false)
    }

    fn with_target(target: &str, invoke_first: bool) -> Self {
        let mut driver = GpuiDriver::new();
        let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
        host.mount(spec()).unwrap();
        if invoke_first {
            host.invoke(host.generation(), &ComponentKey::from("transport_play"))
                .unwrap();
        }
        let window = driver
            .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
            .unwrap();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let captured = Rc::clone(&seen);
        let driver_state = Rc::downgrade(&driver.inner);
        driver
            .bind_mounted_action_target(window, target.into(), move |action| {
                // Prove delivery does not hold a driver borrow.
                assert!(driver_state.upgrade().unwrap().try_borrow_mut().is_ok());
                captured.borrow_mut().push(action);
            })
            .unwrap();
        assert!(
            driver
                .bind_mounted_action_target(window, "ignored".into(), |_| panic!("rebound"))
                .is_err()
        );
        let mut fixture = Self {
            cx: TestAppContext::single(),
            driver,
            window,
            seen,
            raw: Rc::new(RefCell::new(Vec::new())),
        };
        fixture.drain();
        fixture
    }

    fn drain(&mut self) {
        let raw = Rc::clone(&self.raw);
        self.driver.settle_for_test(&mut self.cx, move |event, _| {
            if let DriverEvent::Windowed {
                event: WindowLifecycle::Action(intent),
                ..
            } = event
            {
                raw.borrow_mut().push(intent);
            }
        });
    }

    fn queue_action(&mut self, remount_before_flush: bool) {
        let view = self
            .driver
            .view_for_test(&mut self.cx, self.window)
            .unwrap();
        self.cx.update(|app| {
            view.update(app, |view, cx| {
                let host = view.host_mut();
                host.invoke(host.generation(), &ComponentKey::from("transport_play"))
                    .unwrap();
                if remount_before_flush {
                    host.unmount();
                    host.mount(spec()).unwrap();
                }
                view.flush_events(cx);
            });
        });
    }
}

#[test]
fn mounted_action_refuses_old_queued_origin_even_before_flush() {
    let mut f = Fixture::new();
    f.queue_action(true);
    f.drain();
    assert!(f.seen.borrow().is_empty());
    assert!(
        f.raw.borrow().is_empty(),
        "stale scoped input must not fall back"
    );

    f.queue_action(false);
    f.drain();
    f.drain();
    let mut received = f.seen.borrow_mut();
    assert_eq!(received.len(), 1);
    let action = received.pop().unwrap();
    assert_eq!(action.pin().window, f.window);
    assert_eq!(action.pin().view, ViewInstanceId::new(1).unwrap());
    assert_eq!(action.pin().attach_epoch, AttachEpoch::new(1));
    assert!(action.pin().generation > 1);
    assert!(!action.command_id().is_empty());
    assert!(matches!(
        action.into_intent(),
        CommandIntent::Action { target, action, params, .. }
        if target == "transport" && action == "play" && params == Some(serde_json::json!({"from":480}))
    ));
    assert!(
        f.raw.borrow().is_empty(),
        "fresh scoped action must not be delivered twice"
    );
}

#[test]
fn mounted_action_refuses_already_flushed_input_from_before_remount() {
    let mut f = Fixture::new();
    let view = f.driver.view_for_test(&mut f.cx, f.window).unwrap();
    let driver = &f.driver;
    f.cx.update(|app| {
        view.update(app, |view, cx| {
            let pending_deliveries = || {
                driver
                    .inner
                    .borrow()
                    .ops
                    .iter()
                    .filter(|op| matches!(op, Op::CommitViews(_)))
                    .count()
            };
            let before = pending_deliveries();
            let old_generation = view.host().generation();
            view.host_mut()
                .invoke(old_generation, &ComponentKey::from("transport_play"))
                .unwrap();
            view.flush_events(cx);
            assert_eq!(
                pending_deliveries(),
                before + 1,
                "old Action must already be queued for driver delivery"
            );

            // The driver has not had a turn since flush_events: change the
            // live mount only after we proved the old Action is in its queue.
            let host = view.host_mut();
            host.unmount();
            host.mount(spec()).unwrap();
            assert_ne!(host.generation(), old_generation);
            assert_eq!(pending_deliveries(), before + 1);
        });
    });
    f.drain();
    assert!(f.seen.borrow().is_empty());
    assert!(
        f.raw.borrow().is_empty(),
        "retired selected target must not fall back"
    );

    f.queue_action(false);
    f.drain();
    f.drain();
    assert_eq!(f.seen.borrow().len(), 1);
    assert!(f.raw.borrow().is_empty());
}

#[test]
fn mounted_action_does_not_promote_raw_sink_or_a_queued_close() {
    let mut f = Fixture::new();
    // Identical shape and target through the public raw ingress. It must
    // reach the normal handler only; there is no authority in JSON.
    f.queue_action(false);
    f.drain();
    let raw = {
        let mut captured = f.seen.borrow_mut();
        let real = captured.pop().unwrap();
        Intent::new(
            real.command_id().to_owned(),
            COMMAND_INTENT_OP,
            serde_json::json!({
                "command_id": real.command_id(),
                "expect_receipt": real.expects_receipt(),
                "intent": real.into_intent(),
            }),
        )
    };
    f.driver.intent_sink(f.window).send(raw);
    f.drain();
    assert!(f.seen.borrow().is_empty());
    assert_eq!(f.raw.borrow().len(), 1);

    f.queue_action(false);
    f.driver.request_close(f.window);
    f.drain();
    assert!(f.seen.borrow().is_empty());
    assert_eq!(
        f.raw.borrow().len(),
        1,
        "late scoped input must not become raw"
    );
}

#[test]
fn mounted_action_never_adopts_pending_input_from_before_window_binding() {
    let mut f = Fixture::with_target("transport", true);
    // The genuine ViewHost command predates the driver binding. Flush it
    // explicitly on the real window so the test would catch restamping.
    let view = f.driver.view_for_test(&mut f.cx, f.window).unwrap();
    f.cx.update(|app| view.update(app, |view, cx| view.flush_events(cx)));
    f.drain();
    assert!(f.seen.borrow().is_empty());
    assert!(f.raw.borrow().is_empty());
    f.queue_action(false);
    f.drain();
    assert_eq!(f.seen.borrow().len(), 1);
}

#[test]
fn mounted_action_leaves_non_selected_host_targets_on_the_legacy_wire() {
    let mut f = Fixture::with_target("other_target", false);
    f.queue_action(false);
    f.drain();
    f.drain();

    assert!(f.seen.borrow().is_empty());
    let raw = f.raw.borrow();
    assert_eq!(raw.len(), 1);
    let wire = &raw[0];
    assert!(!wire.id.is_empty());
    assert_eq!(wire.op, COMMAND_INTENT_OP);
    assert_eq!(wire.params["command_id"], wire.id);
    assert_eq!(wire.params.as_object().unwrap().len(), 3);
    assert!(wire.params["expect_receipt"].is_boolean());
    let command: CommandIntent = serde_json::from_value(wire.params["intent"].clone()).unwrap();
    assert!(matches!(
        command,
        CommandIntent::Action { target, action, params, .. }
        if target == "transport" && action == "play" && params == Some(serde_json::json!({"from":480}))
    ));
}

#[test]
fn mounted_action_does_not_adopt_an_owner_forwarded_popup() {
    let mut f = Fixture::new();
    let owner = f.window;
    f.driver.inner.borrow_mut().popup_geometry_override.insert(
        owner,
        super::super::capture::OsWindowGeometry {
            origin_x: 100,
            origin_y: 200,
            width: 600,
            height: 450,
            scale_factor: 1.0,
        },
    );
    // Match the live owner's logical tuple exactly; only the actual
    // driver slot distinguishes these otherwise identical view hosts.
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    host.mount(spec()).unwrap();
    let popup = f
        .driver
        .open_host_popup(
            HostPopupSpec {
                anchor: HostPopupAnchor::WindowRect {
                    window: owner,
                    rect: LogicalRect {
                        x: 10.0,
                        y: 20.0,
                        width: 40.0,
                        height: 10.0,
                    },
                },
                size: LogicalSize {
                    width: 100,
                    height: 50,
                },
                anchor_point: PopupAnchorPoint::Bottom,
                gravity: PopupGravity::Bottom,
                offset: PopupOffset { x: 0.0, y: 0.0 },
                activation: PopupActivation::Activate,
                owner_scope: PopupOwnerScope::SameProcessOwnerWindow,
                clip: PopupClipPolicy::CloseWhenAnchorHidden,
                lifecycle: PopupTransientLifecycle::menu(),
            },
            ViewMount { host, theme: None },
        )
        .unwrap();
    let popup_window = f.driver.inner.borrow().popups.get(&popup).unwrap().window;
    assert!(matches!(
        f.driver
            .bind_mounted_action_target(popup_window, "transport".into(), |_| panic!(
                "popup typed"
            )),
        Err(UiError::Unsupported { .. })
    ));
    f.drain();
    assert!(f.driver.host_popup_placement(popup).is_some());

    let owner_view = f.driver.view_for_test(&mut f.cx, owner).unwrap();
    let view = f.driver.view_for_test(&mut f.cx, popup_window).unwrap();
    f.cx.update(|app| {
        assert_eq!(
            live_origin_tuple(owner_view.read(app).host()),
            live_origin_tuple(view.read(app).host()),
            "both actually mounted views must have the same logical origin tuple"
        );
        view.update(app, |view, cx| {
            let host = view.host_mut();
            host.invoke(host.generation(), &ComponentKey::from("transport_play"))
                .unwrap();
            view.flush_events(cx);
        });
    });
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&forwarded);
    f.driver.settle_for_test(&mut f.cx, move |event, _| {
        if let DriverEvent::Windowed {
            window,
            event: WindowLifecycle::Action(intent),
        } = event
        {
            captured.borrow_mut().push((window, intent));
        }
    });
    assert!(f.seen.borrow().is_empty(), "popup is not its owner mount");
    let records = forwarded.borrow();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].0, owner);
    assert_popup_transport_wire(&records[0].1);
    drop(records);

    f.queue_action(false);
    f.drain();
    f.drain();
    assert_eq!(f.seen.borrow().len(), 1);
    assert!(f.raw.borrow().is_empty());
}

fn live_origin_tuple(host: &ViewHost) -> (ViewInstanceId, AttachEpoch, u64) {
    assert!(host.spec().is_some());
    (host.view_id(), host.attach_epoch(), host.generation())
}

fn assert_popup_transport_wire(wire: &Intent) {
    assert_eq!(wire.op, COMMAND_INTENT_OP);
    assert!(!wire.id.is_empty());
    assert_eq!(wire.params.as_object().unwrap().len(), 3);
    assert_eq!(wire.params["command_id"], wire.id);
    assert_eq!(wire.params["expect_receipt"].as_bool(), Some(true));
    let command: CommandIntent = serde_json::from_value(wire.params["intent"].clone()).unwrap();
    assert!(matches!(
        command,
        CommandIntent::Action {
            target,
            action,
            control_id,
            sequence,
            origin_view,
            source,
            params,
            ..
        } if target == "transport"
            && action == "play"
            && control_id == "transport_play"
            && sequence == 1
            && origin_view.as_deref() == Some("view-1")
            && source.is_none()
            && params == Some(serde_json::json!({"from":480}))
    ));
}

#[test]
fn mounted_action_refuses_binding_after_the_window_mount_is_live() {
    let mut driver = GpuiDriver::new();
    let mut host = ViewHost::new(ViewInstanceId::new(1).unwrap(), AttachEpoch::new(1));
    host.mount(spec()).unwrap();
    let window = driver
        .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })
        .unwrap();
    let mut cx = TestAppContext::single();
    driver.settle_for_test(&mut cx, |_, _| {});
    assert!(driver.view_for_test(&mut cx, window).is_some());
    assert!(
        driver
            .bind_mounted_action_target(window, "transport".into(), |_| panic!("late binding"))
            .is_err()
    );
}
