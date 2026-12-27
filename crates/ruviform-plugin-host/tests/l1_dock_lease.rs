//! Host-side lease/capability agreement over a real IPC connection. The
//! opt-in worker checks the command payload; it does not create a window.
use std::cell::Cell;
use std::rc::Rc;
use std::task::Poll;
use std::time::{Duration, Instant};

use ruviform_audio_core::SampleRate;
use ruviform_plugin_core::{ParentLease, ProcessConfig};
use ruviform_plugin_host::{
    AttachMode, EditorOpError, EditorSessionError, EditorSessionEvent, EditorSessionOps,
    EditorSessionState, EditorSize, EndpointBounds, HostCommand, HostError, HostReply, L1EditorOps,
    L1GuiIssuer, L1GuiOp, L1GuiOutcome, L1GuiReceipt, L1GuiRetirement, L1GuiTicket,
    OutOfProcessIsolation, OutOfProcessSpec, ParentSlotLease, PluginEditorSessions, PluginHandle,
    PluginHost, QuiescedCaptureError, SessionFailCause, Support,
};

mod l1_worker;
use l1_worker::{WORKER_DESCRIPTOR, worker_spec};

const SIZE: EditorSize = EditorSize {
    width: 320.0,
    height: 240.0,
};

fn worker(floating: bool) -> (PluginHost, PluginHandle) {
    configured(floating, &[], Duration::from_secs(10))
}

fn configured(floating: bool, args: &[&str], timeout: Duration) -> (PluginHost, PluginHandle) {
    let mut spec = worker_spec();
    spec.command_timeout = timeout;
    spec.args.extend(args.iter().map(Into::into));
    spec.args.push("--dock-lease-probe".into());
    if floating {
        spec.args.push("--gui-capable".into());
    }
    initialized_worker(spec)
}

fn initialized_worker(spec: OutOfProcessSpec) -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.into(),
        })
        .unwrap()
    else {
        panic!("expected instance");
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    (host, handle)
}

#[test]
fn delayed_resize_revalidates_lease_and_never_applies_after_loss() {
    let (mut host, h) = configured(false, &["--probe-delay-ms=100"], Duration::from_secs(5));
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut open = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    assert!(matches!(
        terminal(&mut sessions, &mut host, &mut open),
        L1GuiOutcome::Opened(_)
    ));
    for op in [L1GuiOp::Focus(true), L1GuiOp::Visibility(false)] {
        assert!(matches!(
            sessions.submit_l1_gui(&mut host, &id, op),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        ));
    }
    for bad in [
        f64::NAN,
        f64::INFINITY,
        -1.0,
        0.0,
        0.49,
        f64::from(i32::MAX) + 1.0,
    ] {
        for invalid in [
            EditorSize { width: bad, ..SIZE },
            EditorSize {
                height: bad,
                ..SIZE
            },
        ] {
            assert!(matches!(
                sessions.submit_l1_gui(&mut host, &id, L1GuiOp::Resize(invalid)),
                Err(EditorSessionError::InvalidValue)
            ));
        }
    }
    let op = L1GuiOp::Resize(SIZE);
    let mut resize = sessions.submit_l1_gui(&mut host, &id, op).unwrap();
    assert!(matches!(
        sessions.submit_l1_gui(&mut host, &id, op),
        Err(EditorSessionError::SessionBusy)
    ));
    assert!(
        sessions
            .poll_l1_gui(&mut host, &mut resize)
            .unwrap()
            .is_pending()
    );
    issuer.lost.set(true);
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut resize),
        L1GuiOutcome::Failed(EditorOpError::WindowLost)
    );
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    assert_eq!(
        sessions.session(id.id()).unwrap().state(),
        EditorSessionState::Closed
    );
    host.execute(HostCommand::Destroy { handle: h }).unwrap();
}

#[test]
fn delayed_dock_is_not_applied_on_drop_or_window_loss() {
    for abandon in [true, false] {
        let (mut host, h) = configured(false, &["--probe-delay-ms=150"], Duration::from_secs(3));
        let issuer = Rc::new(Issuer::default());
        let mut sessions = PluginEditorSessions::new();
        assert!(
            sessions
                .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(9))
                .is_err()
        );
        let id = sessions
            .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
            .unwrap();
        let mut ticket = sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
            .unwrap();
        assert!(
            sessions
                .poll_l1_gui(&mut host, &mut ticket)
                .unwrap()
                .is_pending()
        );
        assert!(matches!(
            sessions.session(id.id()).unwrap().state(),
            EditorSessionState::Creating { .. }
        ));
        if abandon {
            drop(ticket);
            let until = Instant::now() + Duration::from_secs(5);
            while issuer.retired.get().is_none() {
                sessions.drive_l1_gui(&mut host);
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(1));
            }
        } else {
            issuer.lost.set(true);
            assert_eq!(
                terminal(&mut sessions, &mut host, &mut ticket),
                L1GuiOutcome::Failed(EditorOpError::WindowLost)
            );
        }
        assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
        assert_eq!(
            sessions.session(id.id()).unwrap().state(),
            EditorSessionState::Closed
        );
        assert!(
            !sessions
                .session_mut(id.id())
                .unwrap()
                .drain_events()
                .iter()
                .any(|event| matches!(event, EditorSessionEvent::Attached { .. }))
        );
    }
}

#[test]
fn dropping_registry_transfers_the_waiter_and_keeps_the_mint_fenced() {
    let (mut host, h) = configured(false, &["--probe-delay-ms=100"], Duration::from_secs(5));
    let issuer = Rc::new(Issuer::default());
    let mut sessions = PluginEditorSessions::new();
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let _ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    drop(sessions);
    assert!(issuer.revoked.get());
    assert!(matches!(
        host.execute(HostCommand::Destroy { handle: h }),
        Err(HostError::StateOperationInProgress)
    ));
    let until = Instant::now() + Duration::from_secs(5);
    while host.drive_abandoned_l1_gui() != 0 {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    host.execute(HostCommand::Destroy { handle: h }).unwrap();
}

#[test]
fn recycled_parent_and_close_intent_cannot_publish_a_late_attach() {
    for close in [true, false] {
        let (mut host, h) = configured(false, &["--probe-delay-ms=100"], Duration::from_secs(5));
        let issuer = Rc::new(Issuer::default());
        let mut sessions = PluginEditorSessions::new();
        let id = sessions
            .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
            .unwrap();
        let mut ticket = sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
            .unwrap();
        let expected = if close {
            assert!(matches!(
                sessions.submit_l1_gui(&mut host, &id, L1GuiOp::Close),
                Err(EditorSessionError::SessionBusy)
            ));
            L1GuiOutcome::Cancelled
        } else {
            issuer.generation.set(2);
            L1GuiOutcome::Failed(EditorOpError::WindowLost)
        };
        assert_eq!(sessions.tick_all(), 0);
        assert_eq!(terminal(&mut sessions, &mut host, &mut ticket), expected);
        assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
        assert_eq!(
            sessions.session(id.id()).unwrap().state(),
            EditorSessionState::Closed
        );
    }
}

#[test]
fn terminated_manager_retains_mint_until_the_runner_acknowledges_close() {
    let (mut host, h) = configured(false, &["--probe-delay-ms=100"], Duration::from_secs(5));
    let issuer = Rc::new(Issuer::default());
    let mut sessions = PluginEditorSessions::new();
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    sessions.notify_terminated(h, SessionFailCause::WindowLost);
    assert!(sessions.end_session(id.id()).is_err());
    assert!(sessions.begin_session(h).is_err());
    assert!(
        PluginEditorSessions::new()
            .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
            .is_err()
    );
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Failed(EditorOpError::WindowLost)
    );
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    sessions.end_session(id.id()).unwrap();
}

#[test]
fn floating_only_and_destroyed_mints_cannot_reserve_a_dock() {
    let mut spec = worker_spec();
    spec.args.push("--gui-capable".into());
    let (mut host, handle) = initialized_worker(spec);
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let slot = ParentSlotLease::new(8);
    assert!(matches!(
        sessions.begin_l1_session(&mut host, handle, issuer.clone(), slot),
        Err(EditorSessionError::Ops(EditorOpError::Unsupported))
    ));
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert!(matches!(
        sessions.begin_l1_session(&mut host, handle, issuer.clone(), slot),
        Err(EditorSessionError::Ops(EditorOpError::HostLost))
    ));
    assert!(!issuer.revoked.get());
    assert_eq!(issuer.attempts.get(), 0);
}

#[test]
fn child_exit_during_open_delivers_one_host_loss_for_the_original_ticket() {
    // Scan, CreateInstance, Initialize, then exit before dispatching Open.
    let (mut host, handle) = configured(false, &["--crash-after-msgs=4"], Duration::from_secs(5));
    let issuer = Rc::new(Issuer::default());
    let mut sessions = PluginEditorSessions::new();
    let target = sessions
        .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &target, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    let receipt = poll_receipt(&mut sessions, &mut host, &mut ticket);
    assert!(receipt.belongs_to(&target));
    assert_eq!(receipt.instance, handle);
    assert_eq!(receipt.operation, L1GuiOp::OpenDocked(SIZE));
    assert_eq!(
        receipt.outcome,
        L1GuiOutcome::Failed(EditorOpError::HostLost)
    );
    assert_eq!(receipt.retirement, Some(Ok(L1GuiRetirement::HostLost)));
    assert!(matches!(
        sessions.poll_l1_gui(&mut host, &mut ticket),
        Err(EditorSessionError::StaleRequest)
    ));
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::HostLost));
    assert_eq!(issuer.attempts.get(), 1);
    assert_eq!(
        sessions.session(target.id()).unwrap().state(),
        EditorSessionState::Closed
    );
    assert_eq!(
        host.lifecycle_state(handle),
        Some(ruviform_plugin_core::LifecycleState::Failed)
    );
    assert!(matches!(
        host.try_recv_notification(),
        Some(ruviform_plugin_host::HostNotification::InstanceFailed { handle: failed, exit, .. })
            if failed == handle && exit.code == Some(3)
    ));
    assert!(host.try_recv_notification().is_none());
    sessions.end_session(target.id()).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
fn actual_expiry_converges_without_ui_poll_and_returns_one_timeout() {
    let (mut host, h) = configured(
        false,
        &["--probe-delay-ms=4000"],
        Duration::from_millis(500),
    );
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while host.lifecycle_state(h) != Some(ruviform_plugin_core::LifecycleState::Failed) {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Timeout
    );
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::HostLost));
    assert!(
        matches!(host.try_recv_notification(),Some(ruviform_plugin_host::HostNotification::InstanceFailed{handle,cause:ruviform_plugin_host::FailureCause::Timeout,..}) if handle==h)
    );
    assert!(host.try_recv_notification().is_none());
}

#[test]
fn late_poll_accepts_on_time_reply_and_close_refusal_keeps_reservation() {
    let (mut host, h) = configured(false, &["--refuse-first-close"], Duration::from_millis(500));
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    std::thread::sleep(Duration::from_millis(650));
    let L1GuiOutcome::Opened(caps) = terminal(&mut sessions, &mut host, &mut ticket) else {
        panic!("on-time open lost")
    };
    assert_eq!(caps.float, Support::Unsupported);
    assert!(
        sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::Focus(true))
            .is_err()
    );
    let mut close = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::Close)
        .unwrap();
    let refused = poll_receipt(&mut sessions, &mut host, &mut close);
    assert_eq!(refused.outcome, L1GuiOutcome::Failed(EditorOpError::Plugin));
    assert!(sessions.poll_l1_gui(&mut host, &mut close).is_err());
    assert!(issuer.retired.get().is_none());
    assert!(host.execute(HostCommand::Destroy { handle: h }).is_err());
    sessions.drive_l1_gui(&mut host);
    let mut retry = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::Close)
        .unwrap();
    let applied = poll_receipt(&mut sessions, &mut host, &mut retry);
    assert_eq!(applied.outcome, L1GuiOutcome::Applied);
    assert!(sessions.poll_l1_gui(&mut host, &mut retry).is_err());
    assert!(refused.belongs_to(&id) && applied.belongs_to(&id));
    assert!(!refused.completes(&retry) && !applied.completes(&close));
    assert!(applied.request > refused.request);
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
}

fn processing_dock_worker() -> (PluginHost, PluginHandle) {
    let mut spec = worker_spec();
    spec.isolation = OutOfProcessIsolation::Dedicated;
    spec.args.extend(
        [
            "--dock-lease-probe",
            "--ambiguous-first-open",
            "--refuse-first-close",
        ]
        .map(Into::into),
    );
    let (mut host, handle) = initialized_worker(spec);
    host.execute(HostCommand::Activate {
        handle,
        config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    (host, handle)
}

#[test]
fn dropped_ticket_alone_retries_refused_compensation_and_releases_capture() {
    let (mut host, handle) = processing_dock_worker();
    let endpoint = host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: 512,
                channels: 2,
            },
        )
        .unwrap();
    let token = endpoint.detach_token().unwrap();
    host.prepare_quiesced_state_capture(handle, token).unwrap();
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let id = sessions
        .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let open = L1GuiOp::OpenDocked(SIZE);
    drop(sessions.submit_l1_gui(&mut host, &id, open).unwrap());
    let limit = Instant::now() + Duration::from_secs(5);
    let mut refused = false;
    while issuer.retired.get().is_none() {
        if matches!(
            sessions.session(id.id()).unwrap().state(),
            EditorSessionState::Failed {
                cause: SessionFailCause::PluginFailed
            }
        ) {
            refused = true;
            assert!(matches!(
                host.prepare_quiesced_state_capture(handle, token),
                Err(QuiescedCaptureError::Unsupported)
            ));
            assert!(matches!(
                host.execute(HostCommand::Destroy { handle }),
                Err(HostError::StateOperationInProgress)
            ));
        }
        sessions.drive_l1_gui(&mut host);
        assert!(
            Instant::now() < limit,
            "owner did not finish cleanup after refusal: {refused}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(refused);
    sessions.drive_l1_gui(&mut host);
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    assert_eq!(
        sessions.session(id.id()).unwrap().state(),
        EditorSessionState::Closed
    );
    sessions.end_session(id.id()).unwrap();
    host.prepare_quiesced_state_capture(handle, token).unwrap();
    let fresh = sessions
        .begin_l1_session(
            &mut host,
            handle,
            Rc::new(Issuer::default()),
            ParentSlotLease::new(8),
        )
        .unwrap();
    let mut ticket = sessions.submit_l1_gui(&mut host, &fresh, open).unwrap();
    assert!(matches!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Opened(_)
    ));
    let mut close = sessions
        .submit_l1_gui(&mut host, &fresh, L1GuiOp::Close)
        .unwrap();
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut close),
        L1GuiOutcome::Applied
    );
    sessions.end_session(fresh.id()).unwrap();
    drop(endpoint);
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_ne!(id.id(), fresh.id());
}

#[test]
fn ambiguous_open_with_refused_compensation_still_needs_close_on_drop() {
    let (mut host, h) = configured(
        false,
        &["--ambiguous-first-open", "--refuse-first-close"],
        Duration::from_secs(5),
    );
    let issuer = Rc::new(Issuer::default());
    let mut sessions = PluginEditorSessions::new();
    let id = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Failed(EditorOpError::Plugin)
    );
    assert!(issuer.retired.get().is_none());
    drop(id);
    let limit = Instant::now() + Duration::from_secs(5);
    while issuer.retired.get().is_none() {
        sessions.drive_l1_gui(&mut host);
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
}

#[test]
fn synchronous_window_loss_keeps_the_mint_fenced_after_close_refusal() {
    let (mut host, handle) = configured(
        false,
        &["--window-lost-first-resize", "--refuse-first-close"],
        Duration::from_secs(5),
    );
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(handle).unwrap();
    let lease = ParentSlotLease::new(8);
    let issuer = Rc::new(Issuer::default());
    {
        let mut ops =
            L1EditorOps::with_redeemer(&mut host, handle, Box::new(|slot| issuer.redeem(slot)));
        let session = sessions.session_mut(id).unwrap();
        session
            .open(&mut ops, &lease, SIZE, AttachMode::Docked)
            .unwrap();
        assert_eq!(
            session.set_size(&mut ops, SIZE),
            Err(EditorSessionError::Ops(EditorOpError::WindowLost))
        );
        assert!(session.concluded());
    }
    sessions.end_session(id).unwrap();
    assert!(matches!(
        sessions.begin_l1_session(&mut host, handle, issuer, lease),
        Err(EditorSessionError::Ops(EditorOpError::InvalidState))
    ));
    // The worker refuses only the first Close. This explicit retry must succeed.
    assert!(matches!(
        host.execute(HostCommand::CloseGui { handle }),
        Ok(HostReply::Ok)
    ));
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
fn wire_resize_window_loss_requires_compensating_close() {
    // The wire reply alone originates the loss: the issuer never reports
    // one, and no explicit Close or cancel is ever sent.
    for refuse_close in [false, true] {
        let mut args = vec!["--window-lost-first-resize"];
        if refuse_close {
            args.push("--refuse-first-close");
        }
        let (mut host, handle) = configured(false, &args, Duration::from_secs(5));
        let issuer = Rc::new(Issuer::default());
        let mut sessions = PluginEditorSessions::new();
        let id = sessions
            .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
            .unwrap();
        let mut open = sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
            .unwrap();
        assert!(matches!(
            terminal(&mut sessions, &mut host, &mut open),
            L1GuiOutcome::Opened(_)
        ));
        let mut resize = sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::Resize(SIZE))
            .unwrap();
        let receipt = poll_receipt(&mut sessions, &mut host, &mut resize);
        assert!(receipt.belongs_to(&id));
        assert_eq!(receipt.instance, handle);
        assert_eq!(receipt.session, id.id());
        assert_eq!(receipt.request, 2);
        assert_eq!(receipt.operation, L1GuiOp::Resize(SIZE));
        assert!(!issuer.lost.get());
        assert!(issuer.revoked.get());
        assert!(matches!(
            sessions.poll_l1_gui(&mut host, &mut resize),
            Err(EditorSessionError::StaleRequest)
        ));
        if refuse_close {
            assert_eq!(receipt.outcome, L1GuiOutcome::Failed(EditorOpError::Plugin));
            assert_eq!(receipt.retirement, None);
            assert_eq!(issuer.attempts.get(), 0);
            assert!(matches!(
                host.execute(HostCommand::Destroy { handle }),
                Err(HostError::StateOperationInProgress)
            ));
            let limit = Instant::now() + Duration::from_secs(5);
            while issuer.retired.get().is_none() {
                sessions.drive_l1_gui(&mut host);
                assert!(
                    Instant::now() < limit,
                    "compensation retry never retired the reservation"
                );
                std::thread::yield_now();
            }
        } else {
            assert_eq!(
                receipt.outcome,
                L1GuiOutcome::Failed(EditorOpError::WindowLost)
            );
            assert_eq!(receipt.retirement, Some(Ok(L1GuiRetirement::Detached)));
        }
        assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
        assert_eq!(
            sessions.session(id.id()).unwrap().state(),
            EditorSessionState::Closed
        );
        assert_eq!(issuer.attempts.get(), 1);
        sessions.drive_l1_gui(&mut host);
        assert_eq!(issuer.attempts.get(), 1);
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}

#[test]
fn refused_open_concludes_and_reopens_the_same_mint_after_retirement() {
    let (mut host, h) = configured(false, &["--refuse-first-open"], Duration::from_secs(5));
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    issuer.fail_retirement.set(true);
    let old = sessions
        .begin_l1_session(&mut host, h, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let open = L1GuiOp::OpenDocked(SIZE);
    let mut ticket = sessions.submit_l1_gui(&mut host, &old, open).unwrap();
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Failed(EditorOpError::Plugin)
    );
    let session = sessions.session(old.id()).unwrap();
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert!(session.concluded());
    assert!(issuer.revoked.get());
    assert!(issuer.retired.get().is_none());
    assert!(sessions.end_session(old.id()).is_err());
    assert!(sessions.begin_session(h).is_err());
    assert!(sessions.submit_l1_gui(&mut host, &old, open).is_err());
    assert!(issuer.retired.get().is_none());
    assert!(matches!(
        host.execute(HostCommand::Destroy { handle: h }),
        Err(HostError::StateOperationInProgress)
    ));
    sessions.drive_l1_gui(&mut host);
    sessions.drive_l1_gui(&mut host);
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Unused));
    let cause = SessionFailCause::PluginFailed;
    assert_eq!(
        sessions.session_mut(old.id()).unwrap().drain_events(),
        [
            EditorSessionEvent::Failed { cause },
            EditorSessionEvent::Terminated { cause }
        ]
    );
    sessions.end_session(old.id()).unwrap();

    let fresh = Rc::new(Issuer {
        slot: Some(10),
        ..Issuer::default()
    });
    let new = sessions
        .begin_l1_session(&mut host, h, fresh.clone(), ParentSlotLease::new(10))
        .unwrap();
    assert_ne!(old.id(), new.id());
    assert!(sessions.submit_l1_gui(&mut host, &old, open).is_err());
    let mut next = sessions.submit_l1_gui(&mut host, &new, open).unwrap();
    assert!(sessions.poll_l1_gui(&mut host, &mut ticket).is_err());
    assert!(sessions.cancel_l1_gui(&mut host, &ticket).is_err());
    assert!(matches!(
        terminal(&mut sessions, &mut host, &mut next),
        L1GuiOutcome::Opened(_)
    ));
    let mut close = sessions
        .submit_l1_gui(&mut host, &new, L1GuiOp::Close)
        .unwrap();
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut close),
        L1GuiOutcome::Applied
    );
    assert_eq!(fresh.retired.get(), Some(L1GuiRetirement::Detached));
    sessions.end_session(new.id()).unwrap();
    host.execute(HostCommand::Destroy { handle: h }).unwrap();
}

#[derive(Default)]
struct Issuer {
    forced_failure: Cell<Option<(u64, EditorOpError)>>,
    attempts: Cell<usize>,
    slot: Option<u64>,
    fail_retirement: Cell<bool>,
    reject_retirement: Cell<bool>,
    generation: Cell<u64>,
    lost: Cell<bool>,
    revoked: Cell<bool>,
    retired: Cell<Option<L1GuiRetirement>>,
}

impl L1GuiIssuer for Issuer {
    fn owner_generation(&self) -> u64 {
        self.generation.get()
    }
    fn redeem(&self, slot: &ParentSlotLease) -> Result<ParentLease, EditorOpError> {
        if self.lost.get() || self.revoked.get() || slot.raw() != self.slot.unwrap_or(8) {
            return Err(EditorOpError::LeaseRejected);
        }
        // IPC worker sentinel only, never passed to a native window.
        Ok(ParentLease::new(7, 42))
    }
    fn revoke(&self, generation: u64, _: &ParentSlotLease) {
        assert_eq!(generation, 0);
        assert!(!self.revoked.replace(true));
    }
    fn retire(
        &self,
        generation: u64,
        _: &ParentSlotLease,
        reason: L1GuiRetirement,
    ) -> Result<(), EditorOpError> {
        assert_eq!(generation, 0);
        assert!(self.revoked.get());
        self.attempts.set(self.attempts.get() + 1);
        if self.reject_retirement.get() {
            return Err(EditorOpError::LeaseRejected);
        }
        if let Some((_, error)) = self.forced_failure.get() {
            return Err(error);
        }
        if self.fail_retirement.replace(false) {
            return Err(EditorOpError::Io);
        }
        assert_eq!(self.retired.replace(Some(reason)), None);
        Ok(())
    }

    fn retirement_confirmed_after_error(
        &self,
        generation: u64,
        lease: &ParentSlotLease,
        reason: L1GuiRetirement,
        error: EditorOpError,
    ) -> bool {
        if self.reject_retirement.get() {
            assert_eq!(generation, 0);
            assert_eq!(lease.raw(), 8);
            assert_eq!(reason, L1GuiRetirement::Detached);
            assert_eq!(error, EditorOpError::LeaseRejected);
            return false;
        }
        let Some((saved_generation, saved_error)) = self.forced_failure.get() else {
            return false;
        };
        assert_eq!((generation, lease.raw()), (0, 8));
        assert_eq!(reason, L1GuiRetirement::Detached);
        assert_eq!(error, saved_error);
        saved_generation == generation
    }
}

#[test]
fn forced_retirement_releases_only_with_matching_proof() {
    for (error, proof_generation, expected_attempts) in [
        (EditorOpError::Timeout, 0, 1),
        (EditorOpError::Timeout, 1, 2),
        (EditorOpError::WindowLost, 0, 1),
        (EditorOpError::WindowLost, 1, 2),
    ] {
        let (mut host, handle) = worker(false);
        let mut sessions = PluginEditorSessions::new();
        let issuer = Rc::new(Issuer::default());
        issuer.forced_failure.set(Some((proof_generation, error)));
        let id = sessions
            .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
            .unwrap();
        let mut ticket = sessions
            .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
            .unwrap();
        sessions.cancel_l1_gui(&mut host, &ticket).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            if let Poll::Ready(receipt) = sessions.poll_l1_gui(&mut host, &mut ticket).unwrap() {
                assert_eq!(receipt.outcome, L1GuiOutcome::Cancelled);
                assert_eq!(receipt.retirement, Some(Err(error)));
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::yield_now();
        }
        assert!(matches!(
            sessions.poll_l1_gui(&mut host, &mut ticket),
            Err(EditorSessionError::StaleRequest)
        ));
        assert!(matches!(
            sessions.cancel_l1_gui(&mut host, &ticket),
            Err(EditorSessionError::StaleRequest)
        ));
        assert_eq!(issuer.attempts.get(), 1);
        if proof_generation != 0 {
            assert!(matches!(
                sessions.end_session(id.id()),
                Err(EditorSessionError::SessionBusy)
            ));
            assert!(matches!(
                host.execute(HostCommand::Destroy { handle }),
                Err(HostError::StateOperationInProgress)
            ));
            issuer.forced_failure.set(Some((0, error)));
            sessions.drive_l1_gui(&mut host);
        }
        sessions.end_session(id.id()).unwrap();
        sessions.drive_l1_gui(&mut host);
        assert_eq!(issuer.attempts.get(), expected_attempts);
        let next = sessions
            .begin_l1_session(
                &mut host,
                handle,
                Rc::new(Issuer::default()),
                ParentSlotLease::new(8),
            )
            .unwrap();
        for op in [L1GuiOp::OpenDocked(SIZE), L1GuiOp::Close] {
            let mut ticket = sessions.submit_l1_gui(&mut host, &next, op).unwrap();
            let outcome = terminal(&mut sessions, &mut host, &mut ticket);
            assert!(matches!(
                (op, outcome),
                (L1GuiOp::OpenDocked(_), L1GuiOutcome::Opened(_))
                    | (L1GuiOp::Close, L1GuiOutcome::Applied)
            ));
        }
        sessions.end_session(next.id()).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}

#[test]
fn forced_retirement_drains_abandoned_open_once() {
    let (mut host, handle) = worker(false);
    let issuer = Rc::new(Issuer::default());
    issuer.forced_failure.set(Some((0, EditorOpError::Timeout)));
    let mut sessions = PluginEditorSessions::new();
    let id = sessions
        .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let _ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    drop(sessions);
    let limit = Instant::now() + Duration::from_secs(5);
    while host.drive_abandoned_l1_gui() != 0 {
        assert_eq!(
            issuer.attempts.get(),
            0,
            "confirmed retirement still reserved"
        );
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert_eq!(host.drive_abandoned_l1_gui(), 0);
    assert_eq!(issuer.attempts.get(), 1);
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
fn rejected_retirement_keeps_original_reservation() {
    let (mut host, handle) = worker(false);
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    issuer.reject_retirement.set(true);
    let id = sessions
        .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let mut ticket = sessions
        .submit_l1_gui(&mut host, &id, L1GuiOp::OpenDocked(SIZE))
        .unwrap();
    sessions.cancel_l1_gui(&mut host, &ticket).unwrap();
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(receipt) = sessions.poll_l1_gui(&mut host, &mut ticket).unwrap() {
            assert_eq!(receipt.outcome, L1GuiOutcome::Cancelled);
            assert_eq!(receipt.retirement, Some(Err(EditorOpError::LeaseRejected)));
            break;
        }
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
    assert_eq!(issuer.attempts.get(), 1);
    for _ in 0..3 {
        let before = issuer.attempts.get();
        sessions.drive_l1_gui(&mut host);
        assert_eq!(issuer.attempts.get(), before + 1);
    }
    assert!(issuer.retired.get().is_none());
    assert!(matches!(
        sessions.end_session(id.id()),
        Err(EditorSessionError::SessionBusy)
    ));
    assert!(matches!(
        host.execute(HostCommand::Destroy { handle }),
        Err(HostError::StateOperationInProgress)
    ));
    issuer.reject_retirement.set(false);
    let before = issuer.attempts.get();
    sessions.drive_l1_gui(&mut host);
    assert_eq!(issuer.attempts.get(), before + 1);
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    sessions.end_session(id.id()).unwrap();
    sessions.drive_l1_gui(&mut host);
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(issuer.attempts.get(), before + 1);
}

fn poll_receipt(
    sessions: &mut PluginEditorSessions,
    host: &mut PluginHost,
    ticket: &mut L1GuiTicket,
) -> L1GuiReceipt {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(receipt) = sessions.poll_l1_gui(host, ticket).unwrap() {
            assert!(receipt.completes(ticket));
            return receipt;
        }
        assert!(Instant::now() < limit);
        std::thread::yield_now();
    }
}

fn terminal(
    sessions: &mut PluginEditorSessions,
    host: &mut PluginHost,
    ticket: &mut L1GuiTicket,
) -> L1GuiOutcome {
    let receipt = poll_receipt(sessions, host, ticket);
    assert!(sessions.poll_l1_gui(host, ticket).is_err());
    receipt.outcome
}

#[test]
fn dock_ticket_binds_host_and_drains_cancelled_open_before_reuse() {
    let (mut host, handle) = worker(false);
    let (mut other, same) = worker(false);
    assert_eq!(same, handle);
    let mut sessions = PluginEditorSessions::new();
    let issuer = Rc::new(Issuer::default());
    let id = sessions
        .begin_l1_session(&mut host, handle, issuer.clone(), ParentSlotLease::new(8))
        .unwrap();
    let open = L1GuiOp::OpenDocked(SIZE);
    assert!(matches!(
        sessions.submit_l1_gui(&mut other, &id, open),
        Err(EditorSessionError::StaleRequest)
    ));
    let mut ticket = sessions.submit_l1_gui(&mut host, &id, open).unwrap();
    assert!(matches!(
        sessions.poll_l1_gui(&mut other, &mut ticket),
        Err(EditorSessionError::StaleRequest)
    ));
    assert!(matches!(
        sessions.submit_l1_gui(&mut host, &id, open),
        Err(EditorSessionError::SessionBusy)
    ));
    assert!(matches!(
        host.execute(HostCommand::CloseGui { handle }),
        Err(HostError::StateOperationInProgress)
    ));
    sessions.cancel_l1_gui(&mut host, &ticket).unwrap();
    assert!(issuer.revoked.get());
    assert!(issuer.retired.get().is_none());
    assert_eq!(
        terminal(&mut sessions, &mut host, &mut ticket),
        L1GuiOutcome::Cancelled
    );
    assert_eq!(issuer.retired.get(), Some(L1GuiRetirement::Detached));
    assert_eq!(
        sessions.session(id.id()).unwrap().state(),
        EditorSessionState::Closed
    );
    host.execute(HostCommand::Destroy { handle }).unwrap();
    let HostReply::Instantiated { handle: new } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.into(),
        })
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(new.slot(), handle.slot());
    assert_ne!(new.generation(), handle.generation());
    assert!(sessions.submit_l1_gui(&mut host, &id, open).is_err());
}

#[test]
fn no_redeemer_refuses_dock_before_wire_but_keeps_standalone_floating() {
    let (mut host, handle) = worker(true);
    let id = PluginEditorSessions::new().begin_session(handle).unwrap();
    let lease = ParentSlotLease::new(8);
    let mut ops = L1EditorOps::new(&mut host, handle);
    // The worker answers InvalidValue to a null Dock parent. Unsupported
    // here is the host's refusal, not a child-side payload rejection.
    assert_eq!(
        ops.open(id, &lease, SIZE, AttachMode::Docked),
        Err(EditorOpError::Unsupported)
    );
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float),
        (Support::Unsupported, Support::Supported)
    );
    let opened = ops.open(id, &lease, SIZE, AttachMode::Floating).unwrap();
    assert_eq!(
        (opened.dock, opened.float, opened.resize),
        (Support::Unsupported, Support::Supported, Support::Supported)
    );
    assert_eq!(ops.capabilities(id), Ok(opened));
}

#[test]
fn explicit_redeemer_serves_dock_and_preserves_lease_rejection() {
    let (mut host, handle) = worker(false);
    let id = PluginEditorSessions::new().begin_session(handle).unwrap();
    let lease = ParentSlotLease::new(8);
    let mut ops = L1EditorOps::with_redeemer(
        &mut host,
        handle,
        Box::new(move |slot| {
            if *slot == lease {
                Ok(ParentLease::new(7, 42))
            } else {
                Err(EditorOpError::LeaseRejected)
            }
        }),
    );
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float),
        (Support::Supported, Support::Unsupported)
    );
    assert_eq!(
        ops.open(id, &ParentSlotLease::new(9), SIZE, AttachMode::Docked),
        Err(EditorOpError::LeaseRejected)
    );
    let opened = ops.open(id, &lease, SIZE, AttachMode::Docked).unwrap();
    assert_eq!(
        (opened.dock, opened.float, opened.resize),
        (Support::Supported, Support::Unsupported, Support::Supported)
    );
    assert_eq!(ops.capabilities(id), Ok(opened));

    // Post-open operations don't need to redeem the parent again. This
    // is how the Dock lanes drive a previously attached session.
    drop(ops);
    let mut ops = L1EditorOps::new(&mut host, handle);
    let pre = ops.capabilities(id).unwrap();
    assert_eq!(
        (pre.dock, pre.float, pre.close),
        (
            Support::Unsupported,
            Support::Unsupported,
            Support::Supported
        )
    );
    ops.close(id).unwrap();
}
