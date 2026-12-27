//! Public application-owned real-window scenario seam. No physical input or
//! pixels are claimed: only the application can emit the acknowledgements.
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

use ruviform_ui::behavior::CommandIntent;
use ruviform_ui::dock::ViewInstanceId;
use ruviform_ui::view::{AttachEpochAllocator, ComponentKey, ViewHost};
use ruviform_ui::{
    CloseDecision, DriverEvent, UiError, WindowDriver, WindowId, WindowLifecycle, WindowSpec,
};
use ruviform_ui_gpui::{
    COMMAND_INTENT_OP, RealOsGuiTest, RealWindowOptions, ViewMount, WindowLifecycleEvent,
};
use ruviform_ui_test::{SemanticGuiTest, TargetQuery, settle_until};

#[test]
fn setup_failure_is_typed_and_never_enters_the_body() {
    type Handler = fn(DriverEvent, &mut dyn WindowDriver);
    let _session = super::session::begin();
    let caller = thread::current().id();
    let outcome = RealOsGuiTest::run_with_app(
        RealWindowOptions::default(),
        move |_| -> Result<Handler, UiError> {
            assert_ne!(thread::current().id(), caller);
            Err(UiError::unsupported(
                "test_setup",
                "deliberate setup refusal",
            ))
        },
        |_, _| panic!("body must not run after setup failed"),
    );
    assert!(matches!(
        outcome,
        Err(UiError::Unsupported { capability, message })
            if capability == "test_setup" && message == "deliberate setup refusal"
    ));
}

#[derive(Debug, PartialEq, Eq)]
enum Ack {
    Play {
        window: WindowId,
        command: String,
        count: u32,
    },
    Veto(WindowId),
}

#[test]
fn non_send_application_dispatches_in_one_real_session_and_owns_close() {
    let _session = super::session::begin();
    let (reserved_tx, reserved_rx) = mpsc::channel();
    let (ack_tx, ack_rx) = mpsc::channel();
    let view = ViewInstanceId::new(426).unwrap();
    let caller = thread::current().id();
    RealOsGuiTest::run_with_app(
        RealWindowOptions::default(),
        move |driver| {
            let owner_thread = thread::current().id();
            assert_ne!(owner_thread, caller);
            let play_count = Rc::new(Cell::new(0_u32));
            let had_tick = Cell::new(false);
            let mut epochs = AttachEpochAllocator::new();
            let mut host = ViewHost::new(view, epochs.mint());
            host.mount(
                serde_json::from_str(include_str!(
                    "../../../ruviform-ui-test/tests/support/transport.json"
                ))
                .unwrap(),
            )
            .unwrap();
            let first = driver
                .create_view_window(&WindowSpec::default(), ViewMount { host, theme: None })?;
            let sentinel = driver.create_window(&WindowSpec::default())?;
            reserved_tx.send([first, sentinel]).unwrap();
            Ok(move |event: DriverEvent, driver: &mut dyn WindowDriver| {
                assert_eq!(thread::current().id(), owner_thread);
                match event {
                    DriverEvent::Tick => had_tick.set(true),
                    DriverEvent::Windowed {
                        window,
                        event: WindowLifecycle::Action(action),
                    } if window == first && action.op == COMMAND_INTENT_OP => {
                        assert!(had_tick.get());
                        let command = serde_json::from_value::<CommandIntent>(
                            action.params["intent"].clone(),
                        )
                        .unwrap();
                        let CommandIntent::Action {
                            action: name,
                            target,
                            params,
                            ..
                        } = command
                        else {
                            panic!("expected a discrete Play command");
                        };
                        assert_eq!(name, "play");
                        assert_eq!(target, "transport");
                        assert_eq!(params, Some(serde_json::json!({ "from": 480 })));
                        play_count.set(play_count.get() + 1);
                        ack_tx
                            .send(Ack::Play {
                                window,
                                command: action.id,
                                count: play_count.get(),
                            })
                            .unwrap();
                    }
                    DriverEvent::Windowed {
                        window,
                        event: WindowLifecycle::CloseRequested,
                    } if window == first => {
                        driver.respond_close(window, CloseDecision::Veto).unwrap();
                        ack_tx.send(Ack::Veto(window)).unwrap();
                    }
                    _ => {}
                }
            })
        },
        |gui, ids| assert_app_dispatch(gui, ids, view, &reserved_rx, &ack_rx),
    )
    .expect("real-window application session (an interactive desktop or Xvfb is required)");
}

fn assert_app_dispatch(
    gui: &mut RealOsGuiTest,
    ids: &[WindowId],
    view: ViewInstanceId,
    reserved_rx: &mpsc::Receiver<[WindowId; 2]>,
    ack_rx: &mpsc::Receiver<Ack>,
) {
    let [window, sentinel] = reserved_rx.try_recv().unwrap();
    assert_eq!(ids, &[window, sentinel]);
    assert!(
        settle_until(
            gui,
            |g| {
                ids.iter()
                    .all(|id| g.window_events(*id).contains(&WindowLifecycleEvent::Ready))
            },
            60
        )
        .unwrap()
    );
    let target = gui.resolve_target(&TargetQuery::new(window, view)).unwrap();
    gui.invoke(&target, &ComponentKey::from("transport_play"))
        .unwrap();
    gui.settle().unwrap();
    let intents = gui.drain_intents();
    assert_eq!(intents.len(), 1);
    assert_eq!(
        ack_rx.try_recv().unwrap(),
        Ack::Play {
            window,
            command: intents[0].command_id.clone(),
            count: 1,
        }
    );

    assert!(
        gui.try_arm_close_response(window, CloseDecision::Approve)
            .is_err()
    );
    gui.arm_close_response(window, CloseDecision::Approve);
    gui.request_close(window).unwrap();
    gui.settle().unwrap();
    assert_eq!(ack_rx.try_recv().unwrap(), Ack::Veto(window));
    assert!(gui.respond_close(window, CloseDecision::Approve).is_err());
    gui.settle().unwrap();
    assert!(
        ack_rx.try_recv().is_err(),
        "no duplicate application deliveries"
    );
    let events = gui.window_events(window);
    assert_eq!(
        events
            .iter()
            .filter(|e| **e == WindowLifecycleEvent::CloseRequested)
            .count(),
        1
    );
    assert!(!events.contains(&WindowLifecycleEvent::Destroyed));
    assert!(gui.resolve_target(&TargetQuery::new(window, view)).is_ok());
}

// The callback owns only the driver-neutral port. Reserve a genuine
// content-bearing window after startup and replace its spec before Ready.
#[test]
fn application_can_mount_and_update_a_second_window_through_the_driver_port() {
    let _session = super::session::begin();
    let (created_tx, created_rx) = mpsc::channel();
    let view = ViewInstanceId::new(1907).unwrap();
    RealOsGuiTest::run_with_app(
        RealWindowOptions {
            startup_settle_ticks: super::STARTUP_SETTLE_TICKS,
            ..RealWindowOptions::default()
        },
        move |driver| {
            let first = driver.create_window(&WindowSpec::default())?;
            let mut epochs = AttachEpochAllocator::new();
            let mut created = false;
            Ok(move |event, driver: &mut dyn WindowDriver| {
                if !created
                    && matches!(
                        event,
                        DriverEvent::Windowed {
                            window,
                            event: WindowLifecycle::Ready,
                        } if window == first
                    )
                {
                    let fixture =
                        include_str!("../../../ruviform-ui-test/tests/support/transport.json");
                    let mut host = ViewHost::new(view, epochs.mint());
                    host.mount(serde_json::from_str(fixture).unwrap()).unwrap();
                    let window = driver
                        .create_mounted_window(&WindowSpec::default(), host)
                        .unwrap();
                    let update = fixture.replace("transport_play", "transport_play_updated");
                    driver
                        .update_mounted_window(window, serde_json::from_str(&update).unwrap())
                        .unwrap();
                    assert!(matches!(
                        driver.update_mounted_window(first, serde_json::from_str(fixture).unwrap()),
                        Err(UiError::Unsupported { .. })
                    ));
                    created = true;
                    created_tx.send(window).unwrap();
                }
            })
        },
        |gui, ids| {
            let window = created_rx
                .recv_timeout(std::time::Duration::from_secs(15))
                .expect("consumer created the second window");
            assert_ne!(window, ids[0]);
            assert!(
                settle_until(
                    gui,
                    |g| {
                        g.window_events(window)
                            .contains(&WindowLifecycleEvent::Ready)
                    },
                    60
                )
                .unwrap()
            );
            gui.settle().unwrap();
            let target = gui.resolve_target(&TargetQuery::new(window, view)).unwrap();
            assert!(
                gui.observe(&target, &ComponentKey::from("transport_play"))
                    .is_err()
            );
            gui.invoke(&target, &ComponentKey::from("transport_play_updated"))
                .unwrap();
            gui.settle().unwrap();
            let actions = gui.drain_intents();
            assert_eq!(actions.len(), 1);
        },
    )
    .expect("content mounts require a real OS session");
}
