//! Contract tests for `ruviform_plugin_host::editor_session`
//! (`PluginEditorSession` / `PluginEditorSessions` /
//! `EditorSessionOps` / `InProcessEditorOps` / `L1EditorOps`).
//!
//! Fake ops pin the state machine, request-generation and terminal-once
//! invariants; the L0 `InProcessEditorOps` tests drive the real
//! `InProcessHost` `OpenGui`/`CloseGui` path behind a stub plugin. These
//! are contract-level results — **not** a real Dock PASS (no GPUI
//! window, OS parent or real plugin). The L1 adapter routes the GUI
//! verb family under the child's negotiated mechanism bits
//! (`GUI_FLOATING`/`GUI_DOCKED`, wire v15 per-command satisfaction)
//! — an unadvertised child keeps the defined `Unsupported` and
//! the ops never degrades to L0.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, EventList, FailureCause, GuiFocusTarget, GuiHandle, GuiKeyDirection,
    GuiKeyEvent, GuiModifiers, GuiPopupKind, GuiSize, HostInput, HostOutput, LifecycleState,
    ParamInfo, ParentLease, PluginDescriptor, PrepareError, ProcessConfig, ProcessContext,
    ProcessResult, ProcessStatus, TransportInfo,
};
use ruviform_plugin_host::{
    AttachMode, DiagnosticQuery, EditorCapabilities, EditorOpError, EditorSessionError,
    EditorSessionEvent, EditorSessionOps, EditorSessionState, EditorSize, HostCommand, HostError,
    HostReply, InProcessEditorOps, InProcessHost, L1EditorOps, LeaseRedeemer, OpenOutcome,
    OutOfProcessSpec, ParentSlotLease, Plugin, PluginEditorSessionId, PluginEditorSessions,
    PluginFactory, PluginHandle, PluginHost, SessionClock, SessionDeadlinePolicy, SessionFailCause,
    SpawnPhase, Support, erase,
};

// ---- shared fixtures -------------------------------------------------

const SIZE: EditorSize = EditorSize {
    width: 800.0,
    height: 600.0,
};

fn lease() -> ParentSlotLease {
    // The session side treats the payload as fully opaque — a fake
    // driver-encoded value stands in for a real `SlotLease::encode`.
    ParentSlotLease::new(0xA5A5_0001_0000_0000)
}

fn instance() -> PluginHandle {
    // `#[doc(hidden)]` constructor — tests mint handles directly.
    PluginHandle::new(3, 0)
}

// A controllable fake `EditorSessionOps` for state-machine tests.
struct FakeOps {
    open_result: Result<(), EditorOpError>,
    close_result: Result<(), EditorOpError>,
    size_result: Result<(), EditorOpError>,
    visibility_result: Result<(), EditorOpError>,
    reattach_result: Result<(), EditorOpError>,
    focus_result: Result<(), EditorOpError>,
    key_result: Result<(), EditorOpError>,
    caps: EditorCapabilities,
    open_calls: usize,
}

impl FakeOps {
    fn ok() -> Self {
        Self {
            open_result: Ok(()),
            close_result: Ok(()),
            size_result: Ok(()),
            visibility_result: Ok(()),
            reattach_result: Ok(()),
            focus_result: Ok(()),
            key_result: Ok(()),
            caps: EditorCapabilities {
                dock: Support::Supported,
                close: Support::Supported,
                ..EditorCapabilities::default()
            },
            open_calls: 0,
        }
    }

    fn open(mut self, result: Result<(), EditorOpError>) -> Self {
        self.open_result = result;
        self
    }
}

impl EditorSessionOps for FakeOps {
    fn capabilities(
        &self,
        _session: PluginEditorSessionId,
    ) -> Result<EditorCapabilities, EditorOpError> {
        Ok(self.caps)
    }

    fn open(
        &mut self,
        _session: PluginEditorSessionId,
        _lease: &ParentSlotLease,
        _size: EditorSize,
        _mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorOpError> {
        self.open_calls += 1;
        self.open_result.map(|()| self.caps)
    }

    fn close(&mut self, _session: PluginEditorSessionId) -> Result<(), EditorOpError> {
        self.close_result
    }

    fn set_size(
        &mut self,
        _session: PluginEditorSessionId,
        _size: EditorSize,
    ) -> Result<(), EditorOpError> {
        self.size_result
    }

    fn set_visibility(
        &mut self,
        _session: PluginEditorSessionId,
        _visible: bool,
    ) -> Result<(), EditorOpError> {
        self.visibility_result
    }

    fn reattach(
        &mut self,
        _session: PluginEditorSessionId,
        _lease: &ParentSlotLease,
    ) -> Result<(), EditorOpError> {
        self.reattach_result
    }

    fn set_focus(
        &mut self,
        _session: PluginEditorSessionId,
        _focused: bool,
    ) -> Result<(), EditorOpError> {
        self.focus_result
    }

    fn send_key(
        &mut self,
        _session: PluginEditorSessionId,
        _event: GuiKeyEvent,
    ) -> Result<(), EditorOpError> {
        self.key_result
    }
}

// ---- state machine (fake ops) ---------------------------------------

#[test]
fn open_attaches_and_emits_attached() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .expect("open");
    let session = sessions.session_mut(id).unwrap();
    assert_eq!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Docked
        }
    );
    assert_eq!(
        session.drain_events(),
        vec![EditorSessionEvent::Attached {
            mode: AttachMode::Docked
        }]
    );
}

#[test]
fn hide_show_cycles_between_attached_and_hidden() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.drain_events();
    session.set_visibility(&mut ops, false).unwrap();
    assert!(matches!(session.state(), EditorSessionState::Hidden { .. }));
    session.set_visibility(&mut ops, true).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached { .. }
    ));
    assert_eq!(
        session.drain_events(),
        vec![
            EditorSessionEvent::Hidden,
            EditorSessionEvent::Shown {
                mode: AttachMode::Docked
            },
        ]
    );
}

#[test]
fn detach_and_reattach_roundtrip() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.drain_events();
    session.reattach(&mut ops, &lease()).expect("reattach");
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached { .. }
    ));
    // Sync and async paths share the `[Detached, Reattached]` vocabulary.
    assert_eq!(
        session.drain_events(),
        vec![
            EditorSessionEvent::Detached,
            EditorSessionEvent::Reattached {
                mode: AttachMode::Docked
            }
        ]
    );
}

#[test]
fn close_is_terminal_and_idempotent_double_close_rejected() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.close(&mut ops).expect("close");
    assert_eq!(session.state(), EditorSessionState::Closed);
    // Second close on a Closed session is a defined rejection.
    assert_eq!(
        session.close(&mut ops),
        Err(EditorSessionError::InvalidState)
    );
    // A concluded session is dead — it can never be re-opened (else the
    // registry could retire a live session and run two editors).
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
    assert_eq!(
        session.begin_open(AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
    assert_eq!(
        session.drain_events(),
        vec![
            EditorSessionEvent::Attached {
                mode: AttachMode::Docked
            },
            EditorSessionEvent::Closed,
        ]
    );
}

#[test]
fn double_open_is_rejected() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    // begin_open on a non-Closed session is a defined rejection — the
    // ops layer is never reached.
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Floating),
        Err(EditorSessionError::InvalidState)
    );
    assert_eq!(ops.open_calls, 1, "ops was not re-invoked");
}

#[test]
fn stale_completion_request_is_ignored() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let session = sessions.session_mut(id).unwrap();
    // Drive the low-level API: begin a request, then complete with a
    // stale id — it is ignored and state is unchanged.
    let request = session.begin_open(AttachMode::Docked).unwrap();
    assert_eq!(
        session.complete_attach(request + 1, Ok(())),
        Err(EditorSessionError::StaleRequest)
    );
    assert!(matches!(
        session.state(),
        EditorSessionState::Creating { .. }
    ));
    // The real request still completes.
    session.complete_attach(request, Ok(())).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached { .. }
    ));
}

#[test]
fn notify_terminated_fires_once_and_late_callbacks_ignored() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.drain_events();
    session.notify_terminated(SessionFailCause::HostLost);
    assert_eq!(session.state(), EditorSessionState::Closed);
    session.notify_terminated(SessionFailCause::WindowLost);
    assert_eq!(
        session.drain_events(),
        vec![EditorSessionEvent::Terminated {
            cause: SessionFailCause::HostLost
        }],
        "exactly one terminal event"
    );
    // A terminated session can never be re-opened.
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
}

#[test]
fn terminate_during_inflight_open_fires_once_and_rejects_late_completion() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let session = sessions.session_mut(id).unwrap();
    let request = session.begin_open(AttachMode::Docked).unwrap();
    session.notify_terminated(SessionFailCause::HostLost);
    assert_eq!(
        session.drain_events(),
        vec![EditorSessionEvent::Terminated {
            cause: SessionFailCause::HostLost
        }]
    );
    // The driver's late attach callback must not revive the session.
    assert_eq!(
        session.complete_attach(request, Ok(())),
        Err(EditorSessionError::StaleRequest)
    );
    session.notify_terminated(SessionFailCause::HostLost);
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert_eq!(session.drain_events(), vec![]);
    assert_eq!(
        session.begin_open(AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
}

#[test]
fn terminate_during_inflight_recover_fires_once_and_rejects_late_completion() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let session = sessions.session_mut(id).unwrap();
    let mut ops = FakeOps::ok().open(Err(EditorOpError::Timeout));
    let _ = session.open(&mut ops, &lease(), SIZE, AttachMode::Docked);
    let request = session.begin_recover(AttachMode::Docked).unwrap();
    session.drain_events();
    session.notify_terminated(SessionFailCause::WindowLost);
    assert_eq!(
        session.drain_events(),
        vec![EditorSessionEvent::Terminated {
            cause: SessionFailCause::WindowLost
        }]
    );
    assert_eq!(
        session.complete_attach(request, Ok(())),
        Err(EditorSessionError::StaleRequest)
    );
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert_eq!(session.drain_events(), vec![]);
}

#[test]
fn reattach_refusal_does_not_commit_detach_or_duplicate_a_live_editor() {
    for started in [false, true] {
        let mut sessions = PluginEditorSessions::new();
        let id = sessions.begin_session(instance()).unwrap();
        let session = sessions.session_mut(id).unwrap();
        let mut ops = FakeOps {
            reattach_result: Err(EditorOpError::LeaseRejected),
            close_result: Err(EditorOpError::Timeout),
            ..FakeOps::ok()
        };
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Floating)
            .unwrap();
        session.drain_events();
        let request = started.then(|| session.begin_detach().unwrap());
        assert_eq!(
            session.reattach(&mut ops, &lease()),
            Err(EditorSessionError::Ops(EditorOpError::LeaseRejected))
        );
        assert!(
            matches!(
                session.drain_events().as_slice(),
                [EditorSessionEvent::Failed { .. }]
            ),
            "detach never committed"
        );
        if let Some(request) = request {
            assert_eq!(
                session.complete_detach(request, Ok(())),
                Err(EditorSessionError::StaleRequest)
            );
        }
        // An ambiguous old attachment bars a second open even on recovery.
        assert_eq!(
            session.recover(&mut ops, &lease(), SIZE, AttachMode::Floating),
            Err(EditorSessionError::Ops(EditorOpError::Timeout))
        );
        assert_eq!(ops.open_calls, 1);
        assert_eq!(
            session.drain_events(),
            [EditorSessionEvent::Failed {
                cause: SessionFailCause::Timeout
            }]
        );
        ops.close_result = Ok(());
        ops.open_result = Err(EditorOpError::Unsupported);
        assert!(
            session
                .recover(&mut ops, &lease(), SIZE, AttachMode::Floating)
                .is_err()
        );
        assert_eq!(ops.open_calls, 2);
        // Cleanup already committed. A failed new open left no live editor.
        ops.close_result = Err(EditorOpError::Plugin);
        ops.open_result = Ok(());
        session.drain_events();
        session
            .recover(&mut ops, &lease(), SIZE, AttachMode::Floating)
            .unwrap();
        assert_eq!(ops.open_calls, 3);
        assert_eq!(
            session.drain_events(),
            [EditorSessionEvent::Recovered {
                mode: AttachMode::Floating
            }]
        );
        ops.close_result = Ok(());
        session.close(&mut ops).unwrap();
        sessions.end_session(id).unwrap();
    }
}

#[test]
fn externally_started_reattach_commits_once_and_retires_the_old_request() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let session = sessions.session_mut(id).unwrap();
    let mut ops = FakeOps::ok();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Floating)
        .unwrap();
    session.drain_events();
    let request = session.begin_detach().unwrap();
    session.reattach(&mut ops, &lease()).unwrap();
    assert_eq!(
        session.complete_detach(request, Ok(())),
        Err(EditorSessionError::StaleRequest)
    );
    assert_eq!(
        session.drain_events(),
        [
            EditorSessionEvent::Detached,
            EditorSessionEvent::Reattached {
                mode: AttachMode::Floating
            },
        ]
    );
}

#[test]
fn failed_reattach_keeps_live_editor_and_closes_through_adapter() {
    // A refused re-attach may leave the editor alive, so the close must
    // still reach the adapter (and its refusal surfaces, not a silent
    // conclusion).
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let session = sessions.session_mut(id).unwrap();
    let mut ops = FakeOps {
        reattach_result: Err(EditorOpError::Plugin),
        close_result: Err(EditorOpError::HostLost),
        ..FakeOps::ok()
    };
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    assert_eq!(
        session.reattach(&mut ops, &lease()),
        Err(EditorSessionError::Ops(EditorOpError::Plugin))
    );
    assert_eq!(
        session.close(&mut ops),
        Err(EditorSessionError::Ops(EditorOpError::HostLost))
    );
    assert_eq!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::HostLost
        }
    );
}

fn assert_open_adapter_failure(error: EditorOpError, cause: SessionFailCause) {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok().open(Err(error));
    let session = sessions.session_mut(id).unwrap();
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
        Err(EditorSessionError::Ops(error))
    );
    assert_eq!(session.state(), EditorSessionState::Failed { cause });
}

#[test]
fn ops_unsupported_maps_to_failed_cause() {
    assert_open_adapter_failure(EditorOpError::Unsupported, SessionFailCause::Unsupported);
}

#[test]
fn ops_lease_rejected_maps_to_lease_invalid() {
    assert_open_adapter_failure(EditorOpError::LeaseRejected, SessionFailCause::LeaseInvalid);
}

#[test]
fn ops_timeout_maps_to_timeout_cause() {
    assert_open_adapter_failure(EditorOpError::Timeout, SessionFailCause::Timeout);
}

#[test]
fn failed_session_recovers_to_attached() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok().open(Err(EditorOpError::Timeout));
    let session = sessions.session_mut(id).unwrap();
    let _ = session.open(&mut ops, &lease(), SIZE, AttachMode::Docked);
    assert!(matches!(session.state(), EditorSessionState::Failed { .. }));
    // Recovery re-opens under the same ops (now succeeding).
    let mut ok_ops = FakeOps::ok();
    session
        .recover(&mut ok_ops, &lease(), SIZE, AttachMode::Floating)
        .expect("recover");
    assert_eq!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Floating
        }
    );
    assert_eq!(
        session.drain_events(),
        vec![
            EditorSessionEvent::Failed {
                cause: SessionFailCause::Timeout
            },
            EditorSessionEvent::Recovered {
                mode: AttachMode::Floating
            },
        ]
    );
}

#[test]
fn resize_rejection_is_non_fatal_and_observable() {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    ops.size_result = Err(EditorOpError::Plugin);
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    assert_eq!(
        session.set_size(
            &mut ops,
            EditorSize {
                width: 640.0,
                height: 480.0
            }
        ),
        Err(EditorSessionError::Ops(EditorOpError::Plugin))
    );
    // Session survives the rejected resize.
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached { .. }
    ));
}

#[test]
fn observed_window_loss_terminates_once_for_every_live_session_verb() {
    // The failing verb is the first observation in each independent session.
    // No synthetic normal Hidden or Closed transition may follow it.
    for verb in 0..5 {
        let mut sessions = PluginEditorSessions::new();
        let id = sessions.begin_session(instance()).unwrap();
        let mut ops = FakeOps::ok();
        let session = sessions.session_mut(id).unwrap();
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .unwrap();
        ops.size_result = Err(EditorOpError::WindowLost);
        ops.visibility_result = Err(EditorOpError::WindowLost);
        ops.focus_result = Err(EditorOpError::WindowLost);
        ops.key_result = Err(EditorOpError::WindowLost);
        ops.close_result = Err(EditorOpError::WindowLost);
        let result = match verb {
            0 => session.set_size(&mut ops, SIZE),
            1 => session.set_visibility(&mut ops, false),
            2 => session.set_focus(&mut ops, true),
            3 => session.send_key(
                &mut ops,
                GuiKeyEvent {
                    direction: GuiKeyDirection::Down,
                    key: 'a',
                    key_code: 0x41,
                    modifiers: GuiModifiers::NONE,
                },
            ),
            _ => session.close(&mut ops),
        };
        assert_eq!(
            result,
            Err(EditorSessionError::Ops(EditorOpError::WindowLost))
        );
        assert_eq!(session.state(), EditorSessionState::Closed);
        assert!(session.concluded());
        assert_eq!(
            session.close(&mut ops),
            Err(EditorSessionError::InvalidState)
        );
        session.notify_terminated(SessionFailCause::WindowLost);
        assert_eq!(
            session.drain_events(),
            vec![
                EditorSessionEvent::Attached {
                    mode: AttachMode::Docked
                },
                EditorSessionEvent::Terminated {
                    cause: SessionFailCause::WindowLost
                },
            ]
        );
        assert!(sessions.end_session(id).is_ok());
        assert!(sessions.begin_session(instance()).is_ok());
    }
}

#[test]
fn second_live_session_on_instance_is_session_busy() {
    let mut sessions = PluginEditorSessions::new();
    let instance = instance();
    let first = sessions.begin_session(instance).unwrap();
    // A second live session for the same instance is refused.
    assert_eq!(
        sessions.begin_session(instance),
        Err(EditorSessionError::SessionBusy)
    );
    // Once the first closes, a new session may begin.
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(first).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.close(&mut ops).unwrap();
    // A concluded session is dead — the re-open attack that would have
    // let `begin_session` retire a live session is refused.
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
    let second = sessions.begin_session(instance).expect("after close");
    assert_ne!(first, second);
    // The recycled slot bumps its generation.
    assert_eq!(first.slot(), second.slot());
    assert!(second.generation() > first.generation());
}

#[test]
fn end_session_refuses_live_sessions_and_retires_closed_ones() {
    let mut sessions = PluginEditorSessions::new();
    let instance = instance();
    let id = sessions.begin_session(instance).unwrap();
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    // Retiring a live Attached session would orphan the plugin editor —
    // it must be closed or converged first.
    assert_eq!(
        sessions.end_session(id),
        Err(EditorSessionError::InvalidState)
    );
    assert!(sessions.session(id).is_some());
    sessions.session_mut(id).unwrap().close(&mut ops).unwrap();
    sessions.end_session(id).expect("retire closed session");
    assert!(sessions.session(id).is_none());
    assert!(sessions.session_for_instance(instance).is_none());
}

#[test]
fn terminate_on_never_opened_session_poisons_it() {
    let mut sessions = PluginEditorSessions::new();
    let instance = instance();
    let id = sessions.begin_session(instance).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    // Born-Closed: nothing live to terminate — no event, but the
    // session is poisoned so it can never be opened later.
    session.notify_terminated(SessionFailCause::HostLost);
    assert_eq!(session.drain_events(), Vec::<EditorSessionEvent>::new());
    assert_eq!(
        session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
        Err(EditorSessionError::InvalidState)
    );
    // The registry may retire it and mint a fresh session.
    sessions.end_session(id).unwrap();
    assert!(sessions.begin_session(instance).is_ok());
}

#[test]
fn notify_terminated_on_registry_converges_instance_sessions() {
    let mut sessions = PluginEditorSessions::new();
    let instance = instance();
    let id = sessions.begin_session(instance).unwrap();
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    sessions.session_mut(id).unwrap().drain_events();
    sessions.notify_terminated(instance, SessionFailCause::HostLost);
    let session = sessions.session_mut(id).unwrap();
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert_eq!(
        session.drain_events(),
        vec![EditorSessionEvent::Terminated {
            cause: SessionFailCause::HostLost
        }]
    );
    // The instance is freed for a fresh session.
    assert!(sessions.session_for_instance(instance).is_none());
    assert!(sessions.begin_session(instance).is_ok());
}

// ---- L0 `InProcessEditorOps` (real InProcessHost path) ---------------

const GAIN_ID: &str = "org.ruviform.test.gain";

const GAIN_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: GAIN_ID,
    name: "Test Gain",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

/// One plugin-side GUI verb call recorded by [`GuiPlugin`].
#[derive(Debug, PartialEq)]
enum GuiVerb {
    /// `set_gui_size` — the logical size the plugin received.
    Size(GuiSize),
    /// `set_gui_visibility` — the show/hide flag.
    Visibility(bool),
    /// `set_gui_parent` — the redeemed parent payload the plugin saw.
    Parent(u64),
    /// `set_gui_focus` — the focus flag.
    Focus(bool),
    /// `send_gui_key` — the key event the plugin received.
    Key(GuiKeyEvent),
    /// `set_gui_focus_target` — the focus target (Issue #630).
    FocusTarget(GuiFocusTarget),
    /// `set_gui_popup` — the popup kind and open flag (Issue #630).
    Popup(GuiPopupKind, bool),
}

/// A plain `a`-key event — the fixture event the L0 key/focus tests
/// send and assert on.
fn key_a(direction: GuiKeyDirection) -> GuiKeyEvent {
    GuiKeyEvent {
        direction,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::default(),
    }
}

/// Minimal `PluginProcessor` + `Plugin` whose `open_gui` is switchable
/// and whose GUI verbs record into an optional shared log.
struct GuiPlugin {
    gui_supported: bool,
    verbs_supported: bool,
    verbs: Option<Rc<RefCell<Vec<GuiVerb>>>>,
}

impl ruviform_plugin_core::PluginProcessor for GuiPlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        _inputs: &[I],
        _outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        ProcessResult::new(ProcessStatus::Continue, ProcessResult::TAIL_NONE)
    }
}

impl Plugin for GuiPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        GAIN_DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }

    fn open_gui(&mut self, _parent: ParentLease) -> Result<GuiHandle, HostError> {
        if self.gui_supported {
            Ok(GuiHandle::new(7))
        } else {
            Err(HostError::Unsupported)
        }
    }

    fn close_gui(&mut self) -> Result<(), HostError> {
        if self.gui_supported {
            Ok(())
        } else {
            Err(HostError::Unsupported)
        }
    }

    fn set_gui_size(&mut self, size: GuiSize) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Size(size));
        }
        Ok(())
    }

    fn set_gui_visibility(&mut self, visible: bool) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Visibility(visible));
        }
        Ok(())
    }

    fn set_gui_parent(&mut self, parent: ParentLease) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Parent(parent.payload()));
        }
        Ok(())
    }

    fn set_gui_focus(&mut self, focused: bool) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Focus(focused));
        }
        Ok(())
    }

    fn send_gui_key(&mut self, event: GuiKeyEvent) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Key(event));
        }
        Ok(())
    }

    fn set_gui_focus_target(&mut self, target: GuiFocusTarget) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::FocusTarget(target));
        }
        Ok(())
    }

    fn set_gui_popup(&mut self, kind: GuiPopupKind, open: bool) -> Result<(), HostError> {
        if !self.verbs_supported {
            return Err(HostError::Unsupported);
        }
        if let Some(verbs) = &self.verbs {
            verbs.borrow_mut().push(GuiVerb::Popup(kind, open));
        }
        Ok(())
    }
}

struct GuiFactory {
    gui_supported: bool,
    verbs_supported: bool,
    verbs: Option<Rc<RefCell<Vec<GuiVerb>>>>,
}

impl PluginFactory for GuiFactory {
    fn descriptor(&self) -> PluginDescriptor {
        GAIN_DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ruviform_plugin_host::ErasedPlugin> {
        erase(GuiPlugin {
            gui_supported: self.gui_supported,
            verbs_supported: self.verbs_supported,
            verbs: self.verbs.clone(),
        })
    }
}

fn host_with_plugin(gui_supported: bool) -> InProcessHost {
    host_with_plugin_full(gui_supported, true, None)
}

fn host_with_plugin_verbs(
    gui_supported: bool,
    verbs: Option<Rc<RefCell<Vec<GuiVerb>>>>,
) -> InProcessHost {
    host_with_plugin_full(gui_supported, true, verbs)
}

/// `verbs_supported = false` models a plugin whose GUI opens but
/// whose resize/visibility/reparent hooks decline — the defined
/// `Unsupported` the adapter must surface honestly.
fn host_with_plugin_no_verbs(gui_supported: bool) -> InProcessHost {
    host_with_plugin_full(gui_supported, false, None)
}

fn host_with_plugin_full(
    gui_supported: bool,
    verbs_supported: bool,
    verbs: Option<Rc<RefCell<Vec<GuiVerb>>>>,
) -> InProcessHost {
    let mut host = InProcessHost::new();
    host.register_factory(Box::new(GuiFactory {
        gui_supported,
        verbs_supported,
        verbs,
    }));
    host
}

/// Stands in for the OS-adapter issuer: maps the lease payload to the
/// raw parent token the plugin receives. The real issuer validates the
/// lease first (see `l0_redeemer_refusal_blocks_open_and_never_issues_opengui`).
fn token_redeemer() -> Box<LeaseRedeemer<'static>> {
    Box::new(|lease: &ParentSlotLease| Ok(ParentLease::new(0, lease.raw())))
}

fn instantiate(host: &mut InProcessHost) -> PluginHandle {
    match host
        .execute(HostCommand::Instantiate {
            plugin_id: GAIN_ID.to_owned(),
        })
        .unwrap()
    {
        HostReply::Instantiated { handle } => handle,
        _ => panic!("unexpected reply"),
    }
}

#[test]
fn l0_inprocess_ops_opens_and_closes_real_gui_path() {
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open via InProcessHost");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
        session.close(&mut ops).expect("close via InProcessHost");
        assert_eq!(session.state(), EditorSessionState::Closed);
    }
}

#[test]
fn l0_floating_open_is_explicitly_unsupported_not_faked() {
    // The L0 command surface carries a plain docked open only — a
    // Floating request must be a defined refusal, never a docked open
    // recorded as a float.
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        assert_eq!(
            session.open(&mut ops, &lease(), SIZE, AttachMode::Floating),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(session.state(), EditorSessionState::Failed { .. }));
    }
}

#[test]
fn l0_unsupported_open_gui_maps_to_failed_not_pass() {
    let mut host = host_with_plugin(false);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        assert_eq!(
            session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert_eq!(
            session.state(),
            EditorSessionState::Failed {
                cause: SessionFailCause::Unsupported
            }
        );
    }
}

#[test]
fn l0_advertises_no_capability_before_an_accepted_open() {
    // The L0 surface cannot query plugin GUI support, so nothing may be
    // claimed before an open proves dock/close.
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    let ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
    assert_eq!(
        ops.capabilities(PluginEditorSessionId::new(0, 0)),
        Ok(EditorCapabilities::default())
    );
}

#[test]
fn refused_open_closes_without_adapter_op_and_frees_instance() {
    // A refused open never produced a plugin editor, so the session
    // must conclude without calling `CloseGui` (which the plugin would
    // refuse too). Otherwise the `Failed` session pins the instance:
    // `begin_session` would return `SessionBusy` for every later editor.
    let mut host = host_with_plugin(false);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        let session = sessions.session_mut(id).unwrap();
        assert!(
            session
                .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
                .is_err()
        );
        session
            .close(&mut ops)
            .expect("closing a never-attached session needs no adapter op");
        assert_eq!(session.state(), EditorSessionState::Closed);
    }
    sessions.end_session(id).expect("concluded session retires");
    sessions
        .begin_session(instance)
        .expect("instance is free for a new editor session");
}

#[test]
fn l0_redeemer_refusal_blocks_open_and_never_issues_opengui() {
    // The adapter-backed redeemer is the staleness boundary: a rejected
    // lease must fail the open before `OpenGui` ever reaches the plugin.
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(
            &mut host,
            instance,
            Box::new(|_lease| Err(EditorOpError::LeaseRejected)),
        );
        assert_eq!(
            session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
            Err(EditorSessionError::Ops(EditorOpError::LeaseRejected))
        );
        assert_eq!(
            session.state(),
            EditorSessionState::Failed {
                cause: SessionFailCause::LeaseInvalid
            }
        );
    }
}

#[test]
fn l0_redeemer_token_reaches_plugin_open_gui() {
    // The adapter-backed redeemer maps the opaque lease payload to the
    // generation-bound `ParentLease` the plugin sees — distinct from
    // pass-through.
    use std::cell::Cell;
    use std::rc::Rc;

    struct TokenProbe {
        seen: Rc<Cell<Option<ParentLease>>>,
    }
    impl ruviform_plugin_core::PluginProcessor for TokenProbe {
        fn prepare(
            &mut self,
            _config: &ProcessConfig,
            _context: &mut ProcessContext,
        ) -> Result<(), PrepareError> {
            Ok(())
        }
        fn process<I, O>(
            &mut self,
            _inputs: &[I],
            _outputs: &mut [O],
            _events: EventList<'_>,
            _transport: Option<TransportInfo>,
            _context: &mut ProcessContext,
        ) -> ProcessResult
        where
            I: BufferView,
            O: BufferViewMut,
        {
            ProcessResult::new(ProcessStatus::Continue, ProcessResult::TAIL_NONE)
        }
    }
    impl Plugin for TokenProbe {
        fn descriptor(&self) -> PluginDescriptor {
            GAIN_DESCRIPTOR
        }
        fn params(&self) -> &[ParamInfo] {
            &[]
        }
        fn open_gui(&mut self, parent: ParentLease) -> Result<GuiHandle, HostError> {
            self.seen.set(Some(parent));
            Ok(GuiHandle::new(9))
        }
        fn close_gui(&mut self) -> Result<(), HostError> {
            Ok(())
        }
    }
    struct ProbeFactory {
        seen: Rc<Cell<Option<ParentLease>>>,
    }
    impl PluginFactory for ProbeFactory {
        fn descriptor(&self) -> PluginDescriptor {
            GAIN_DESCRIPTOR
        }
        fn create(&self) -> Box<dyn ruviform_plugin_host::ErasedPlugin> {
            erase(TokenProbe {
                seen: self.seen.clone(),
            })
        }
    }

    let seen = Rc::new(Cell::new(None));
    let mut host = InProcessHost::new();
    host.register_factory(Box::new(ProbeFactory { seen: seen.clone() }));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        // The adapter redeems lease 0xAAAA… into token 0xBBBB… — not
        // the pass-through value.
        let mut ops = InProcessEditorOps::with_redeemer(
            &mut host,
            instance,
            Box::new(|_lease| Ok(ParentLease::new(0x1234, 0xBBBB))),
        );
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open via redeemer");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(seen.get(), Some(ParentLease::new(0x1234, 0xBBBB)));
}

#[test]
fn l0_set_size_reaches_plugin_through_setguisize() {
    // The L0 verb chain: session.set_size → InProcessEditorOps →
    // HostCommand::SetGuiSize → plugin.set_gui_size — the plugin
    // sees the same logical size the session requested.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session.set_size(&mut ops, SIZE).expect("set_size");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(
        verbs.borrow().as_slice(),
        &[GuiVerb::Size(GuiSize {
            width: 800.0,
            height: 600.0
        })]
    );
}

#[test]
fn l0_set_visibility_cycles_hidden_shown_through_host() {
    // hide → Hidden{Docked}+Hidden event; show → Attached+Shown —
    // both land as real plugin `set_gui_visibility` calls.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session.set_visibility(&mut ops, false).expect("hide");
        assert!(matches!(session.state(), EditorSessionState::Hidden { .. }));
        session.set_visibility(&mut ops, true).expect("show");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(
        verbs.borrow().as_slice(),
        &[GuiVerb::Visibility(false), GuiVerb::Visibility(true),]
    );
}

#[test]
fn l0_reattach_redeems_lease_and_reaches_set_gui_parent() {
    // reattach runs the same issuer-side redeem as open: the plugin
    // sees the `ParentLease` the redeemer minted, and the session
    // emits the `[Detached, Reattached]` vocabulary.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(
            &mut host,
            instance,
            Box::new(|lease: &ParentSlotLease| Ok(ParentLease::new(0x777, lease.raw()))),
        );
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session.reattach(&mut ops, &lease()).expect("reattach");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    // token_redeemer is not used here — the custom redeemer maps the
    // opaque payload straight through, so the plugin sees the lease
    // raw value as the parent payload.
    assert_eq!(verbs.borrow().as_slice(), &[GuiVerb::Parent(lease().raw())]);
}

#[test]
fn l0_set_focus_reaches_plugin_through_setguifocus() {
    // The L0 verb chain: session.set_focus → InProcessEditorOps →
    // HostCommand::SetGuiFocus → plugin.set_gui_focus — the plugin
    // sees the focus flag the session requested.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session.set_focus(&mut ops, true).expect("focus");
        session.set_focus(&mut ops, false).expect("unfocus");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(
        verbs.borrow().as_slice(),
        &[GuiVerb::Focus(true), GuiVerb::Focus(false)]
    );
}

#[test]
fn l0_send_key_reaches_plugin_through_sendguikey() {
    // The L0 verb chain: session.send_key → InProcessEditorOps →
    // HostCommand::SendGuiKey → plugin.send_gui_key — the plugin sees
    // the same key event the session sent.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session
            .send_key(&mut ops, key_a(GuiKeyDirection::Down))
            .expect("key down");
        session
            .send_key(&mut ops, key_a(GuiKeyDirection::Up))
            .expect("key up");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(
        verbs.borrow().as_slice(),
        &[
            GuiVerb::Key(key_a(GuiKeyDirection::Down)),
            GuiVerb::Key(key_a(GuiKeyDirection::Up)),
        ]
    );
}

#[test]
fn l0_editor_verbs_reach_the_plugin_through_the_v8_commands() {
    // The wire-v8 verb chain (Issue #630): session.set_focus_target →
    // InProcessEditorOps → HostCommand::SetGuiFocusTarget →
    // plugin.set_gui_focus_target, and session.set_popup →
    // HostCommand::SetGuiPopup → plugin.set_gui_popup — the plugin
    // sees the boundary vocabulary verbatim.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        // Non-attached calls are the same `InvalidState` the rest of
        // the GUI family answers — nothing reaches the plugin.
        assert_eq!(
            session.set_focus_target(&mut ops, GuiFocusTarget::Editor),
            Err(EditorSessionError::InvalidState)
        );
        assert_eq!(
            session.set_popup(&mut ops, GuiPopupKind::Dialog, true),
            Err(EditorSessionError::InvalidState)
        );
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        session
            .set_focus_target(&mut ops, GuiFocusTarget::EditorElement { element: 42 })
            .expect("focus element");
        session
            .set_focus_target(&mut ops, GuiFocusTarget::HostWindow)
            .expect("focus host window");
        session
            .set_popup(&mut ops, GuiPopupKind::ChildWindow, true)
            .expect("popup open");
        session
            .set_popup(&mut ops, GuiPopupKind::ChildWindow, false)
            .expect("popup close");
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
    assert_eq!(
        verbs.borrow().as_slice(),
        &[
            GuiVerb::FocusTarget(GuiFocusTarget::EditorElement { element: 42 }),
            GuiVerb::FocusTarget(GuiFocusTarget::HostWindow),
            GuiVerb::Popup(GuiPopupKind::ChildWindow, true),
            GuiVerb::Popup(GuiPopupKind::ChildWindow, false),
        ]
    );
}

#[test]
fn l0_focus_and_key_verbs_require_an_attached_editor() {
    // Neither verb may reach the plugin before an attach — the
    // session rejects them as InvalidState and the verb log stays
    // empty.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        assert_eq!(
            session.set_focus(&mut ops, true),
            Err(EditorSessionError::InvalidState)
        );
        assert_eq!(
            session.send_key(&mut ops, key_a(GuiKeyDirection::Down)),
            Err(EditorSessionError::InvalidState)
        );
    }
    assert!(verbs.borrow().is_empty());
}

#[test]
fn l0_redeemer_refusal_blocks_reattach_before_setguiparent() {
    // A redeemer that accepts the open lease then rejects the
    // reattach lease must stop the verb before `SetGuiParent` can
    // reach the plugin — the same staleness boundary `open` has.
    let verbs = Rc::new(RefCell::new(Vec::new()));
    let mut host = host_with_plugin_verbs(true, Some(verbs.clone()));
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let calls = Rc::new(Cell::new(0usize));
    let session = sessions.session_mut(id).unwrap();
    {
        let redeem_calls = calls.clone();
        let mut ops = InProcessEditorOps::with_redeemer(
            &mut host,
            instance,
            Box::new(move |lease: &ParentSlotLease| {
                let n = redeem_calls.get();
                redeem_calls.set(n + 1);
                if n == 0 {
                    Ok(ParentLease::new(0, lease.raw()))
                } else {
                    Err(EditorOpError::LeaseRejected)
                }
            }),
        );
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        assert_eq!(
            session.reattach(&mut ops, &lease()),
            Err(EditorSessionError::Ops(EditorOpError::LeaseRejected))
        );
        assert_eq!(calls.get(), 2);
    }
    assert!(verbs.borrow().is_empty());
}

#[test]
fn l0_plugin_verb_refusal_maps_to_unsupported_non_fatally() {
    // A plugin whose GUI opens but declines the verbs surfaces the
    // defined `Unsupported` — `set_size` is a non-fatal rejection
    // (the session stays attached), `reattach` lands `Failed` per
    // the session's reattach contract.
    let mut host = host_with_plugin_no_verbs(true);
    let instance = instantiate(&mut host);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    let session = sessions.session_mut(id).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open");
        assert_eq!(
            session.set_size(&mut ops, SIZE),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
        assert_eq!(
            session.set_visibility(&mut ops, false),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
        assert_eq!(
            session.set_focus(&mut ops, true),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
        assert_eq!(
            session.send_key(&mut ops, key_a(GuiKeyDirection::Down)),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
        // The wire-v8 editor verbs refuse the same way — non-fatal,
        // no state change.
        assert_eq!(
            session.set_focus_target(&mut ops, GuiFocusTarget::Editor),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert_eq!(
            session.set_popup(&mut ops, GuiPopupKind::Dialog, true),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        assert!(matches!(
            session.state(),
            EditorSessionState::Attached { .. }
        ));
    }
}

/// The descriptor `l1-test-worker` reports for `Scan` — the child
/// advertises `Hello.capabilities: 0`, so the whole GUI verb family
/// is the negotiated gate's defined `Unsupported` on it.
const L1_WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

/// Bound on `Instantiate` retries after a pre-mint
/// `SpawnFailed{Timeout}` — the rf#841 C1 signature the #933
/// `l1_fault_test_plugin_e2e` lanes pin: the failure is an
/// environment deadline event (a stalled `spawn_timeout`-bounded
/// wait), not a contract verdict — `SpawnFailed` is pre-mint only,
/// so a fresh attempt is the defined recovery. The bound keeps a
/// persistent stall an honest failure instead of an absorbed flake.
const SPAWN_TIMEOUT_RETRIES: u32 = 3;

/// `Instantiate` on the L1 route with a bounded retry on the
/// pre-mint `SpawnFailed{cause: Timeout}` signature — `cause ==
/// Timeout` AND the retained record is `Found` with `phase` in the
/// `spawn_timeout`-bounded waits' freeze set AND `record.cause ==
/// Some(Timeout)` — `{PreSpawn, Spawn, DrainInit, Handshake, Live}`,
/// every variant the enum currently declares. `Live` is eligible —
/// and only inside this signature — because `SpawnFailed` is
/// definitionally pre-mint while the phase tracks *child* lifecycle
/// and goes `Live` the instant `Hello` passes, so the
/// `Scan`/`CreateInstance` waits freeze `Live` records on both a
/// fresh child and a pooled re-mint. A non-`Timeout` cause or an
/// `Evicted`/`NotFound` query result is signature-missed and fails
/// at once — never retried. Bound exhaustion is an honest failure —
/// the flake is never absorbed silently.
fn instantiate_l1(host: &mut PluginHost) -> PluginHandle {
    for attempt in 0..=SPAWN_TIMEOUT_RETRIES {
        match host.execute(HostCommand::Instantiate {
            plugin_id: L1_WORKER_DESCRIPTOR.id.to_owned(),
        }) {
            Ok(HostReply::Instantiated { handle }) => return handle,
            Ok(other) => panic!("unexpected reply: {other:?}"),
            Err(HostError::SpawnFailed {
                cause,
                diagnostics_id,
            }) => {
                let query = host.diagnostics_query(diagnostics_id);
                let (phase, record_cause) = match &query {
                    DiagnosticQuery::Found(record) => (Some(record.phase), record.cause),
                    _ => (None, None),
                };
                let _ = writeln!(
                    std::io::stderr(),
                    "instantiate SpawnFailed trace: plugin={} \
                     attempt={attempt} cause={cause:?} \
                     diagnostics_id={diagnostics_id} phase={phase:?} \
                     record_cause={record_cause:?}",
                    L1_WORKER_DESCRIPTOR.id
                );
                let signature = cause == FailureCause::Timeout
                    && matches!(
                        &query,
                        DiagnosticQuery::Found(record)
                            if matches!(
                                record.phase,
                                SpawnPhase::PreSpawn
                                    | SpawnPhase::Spawn
                                    | SpawnPhase::DrainInit
                                    | SpawnPhase::Handshake
                                    | SpawnPhase::Live
                            ) && record.cause == Some(FailureCause::Timeout)
                    );
                assert!(
                    signature,
                    "instantiate failed: SpawnFailed{{cause:{cause:?}, \
                     diagnostics_id:{diagnostics_id}}} is outside the \
                     pre-mint timeout signature (phase={phase:?} \
                     record_cause={record_cause:?}) — not retried"
                );
                assert!(
                    attempt < SPAWN_TIMEOUT_RETRIES,
                    "instantiate failed: the pre-mint \
                     SpawnFailed{{cause:Timeout}} signature persisted \
                     through the {SPAWN_TIMEOUT_RETRIES}-retry bound \
                     (phase={phase:?}) — an honest environment \
                     failure, not an absorbed flake"
                );
            }
            Err(error) => panic!("instantiate failed: {error:?}"),
        }
    }
    unreachable!("the loop exits only through `return` or `panic!`")
}

/// A `PluginHost` with one `OutOfProcess` instance minted on the
/// `l1-test-worker` child — the real spawn path, so the negotiated
/// mask is the child's genuine `0` advertisement.
fn l1_host() -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        L1_WORKER_DESCRIPTOR,
        std::ffi::OsString::from(env!("CARGO_BIN_EXE_l1-test-worker")),
    ))
    .unwrap();
    let handle = instantiate_l1(&mut host);
    (host, handle)
}

/// An unadvertised child (`Hello.capabilities: 0`) gets the defined
/// `Unsupported` on every GUI op — the negotiated gate refuses
/// before the wire, `Docked` and `reattach` refuse at the ops
/// layer regardless of advertisement, and a refused `open` never
/// spends a lease.
#[test]
fn l1_editor_ops_refuses_every_op_on_an_unadvertised_child() {
    let (mut host, instance) = l1_host();
    let redeemed = Rc::new(Cell::new(0usize));
    let redeemed_in_ops = Rc::clone(&redeemed);
    let mut ops = L1EditorOps::with_redeemer(
        &mut host,
        instance,
        Box::new(move |_lease| {
            redeemed_in_ops.set(redeemed_in_ops.get() + 1);
            Ok(ParentLease::new(1, 0))
        }),
    );
    let session_id = PluginEditorSessionId::new(0, 0);
    assert_eq!(
        ops.capabilities(session_id),
        Err(EditorOpError::Unsupported)
    );
    // `Docked` is an ops-layer refusal; `Floating` reaches the
    // negotiated gate — both are the defined `Unsupported` here.
    for mode in [AttachMode::Docked, AttachMode::Floating] {
        assert_eq!(
            ops.open(session_id, &lease(), SIZE, mode),
            Err(EditorOpError::Unsupported)
        );
    }
    assert_eq!(ops.close(session_id), Err(EditorOpError::Unsupported));
    assert_eq!(
        ops.set_size(session_id, SIZE),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.set_visibility(session_id, false),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.reattach(session_id, &lease()),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.set_focus(session_id, true),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.send_key(session_id, key_a(GuiKeyDirection::Down)),
        Err(EditorOpError::Unsupported)
    );
    // The wire-v8 editor verbs sit under the same negotiated GUI
    // mechanism bits — the gate refuses them identically.
    assert_eq!(
        ops.set_focus_target(session_id, GuiFocusTarget::Editor),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.set_popup(session_id, GuiPopupKind::ChildWindow, true),
        Err(EditorOpError::Unsupported)
    );
    // The negotiated check precedes the redeem — no refused `open`
    // consumed a lease.
    assert_eq!(redeemed.get(), 0);
}

#[test]
fn session_surface_names_no_gui_toolkit_or_os_window_handle() {
    // The session module is the driver-neutral surface: it must not name
    // a GUI toolkit or an OS window handle. The raw parent token exists
    // only behind the adapter-side `LeaseRedeemer` seam.
    let source = include_str!("../src/editor_session.rs");
    for banned in [
        "gpui",
        "wry",
        "winit",
        "HWND",
        "NSView",
        "XID",
        "raw_window_handle",
    ] {
        assert!(
            !source.contains(banned),
            "editor_session names `{banned}` on its public surface"
        );
    }
}

// ---- hardening: deadline timeout (fake clock) ------------------------
//
// SH-xx cases pin `f0fccbd03243:docs/test-specs/issue-389-session-hardening.md`:
// bounded request deadlines via an injected `SessionClock`, explicit
// `Degraded` outcomes, and the distinct `GraphicsLost` cause. All
// contract-level — no real wall-clock, plugin, GPU or OS surface.

/// A manually advanced clock — `Rc<Cell>` so one clock can be shared
/// across sessions and policies.
#[derive(Clone, Default)]
struct FakeClock {
    now: Rc<Cell<Duration>>,
}

impl FakeClock {
    fn advance(&self, by: Duration) {
        self.now.set(self.now.get() + by);
    }
}

impl SessionClock for FakeClock {
    fn now(&self) -> Duration {
        self.now.get()
    }
}

fn fake_policy(clock: &FakeClock, timeout: Duration) -> SessionDeadlinePolicy {
    SessionDeadlinePolicy {
        timeout,
        clock: Box::new(clock.clone()),
    }
}

/// A session in `sessions` bound to `handle` with `timeout` armed
/// against `clock`.
fn timed_session(
    sessions: &mut PluginEditorSessions,
    handle: PluginHandle,
    clock: &FakeClock,
    timeout: Duration,
) -> PluginEditorSessionId {
    let id = sessions.begin_session(handle).unwrap();
    sessions
        .session_mut(id)
        .unwrap()
        .set_deadline_policy(Some(fake_policy(clock, timeout)));
    id
}

fn bare_session() -> (PluginEditorSessions, PluginEditorSessionId) {
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    (sessions, id)
}

#[test]
fn sh01_open_request_times_out_to_failed_timeout() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let request = sessions
        .session_mut(id)
        .unwrap()
        .begin_open(AttachMode::Docked)
        .unwrap();
    clock.advance(Duration::from_secs(6));
    let session = sessions.session_mut(id).unwrap();
    assert!(session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    let events = session.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        EditorSessionEvent::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    // A late completion is stale — the timeout already terminated
    // the request; no duplicate terminal event.
    assert!(matches!(
        session.complete_attach(request, Ok(())),
        Err(EditorSessionError::StaleRequest)
    ));
    assert_eq!(session.drain_events().len(), 0);
}

#[test]
fn sh02_tick_before_deadline_is_a_noop() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let session = sessions.session_mut(id).unwrap();
    let request = session.begin_open(AttachMode::Docked).unwrap();
    clock.advance(Duration::from_secs(4));
    assert!(!session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Creating { .. }
    ));
    assert_eq!(session.drain_events().len(), 0);
    // The request still completes normally after the early tick.
    session.complete_attach(request, Ok(())).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Docked
        }
    ));
}

#[test]
fn sh03_disarmed_policy_leaves_requests_unbounded() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let session = sessions.session_mut(id).unwrap();
    session.begin_open(AttachMode::Docked).unwrap();
    // Disarm mid-flight — the in-flight request loses its deadline.
    session.set_deadline_policy(None);
    assert!(session.request_deadline().is_none());
    clock.advance(Duration::from_secs(3600));
    assert!(!session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Creating { .. }
    ));
}

#[test]
fn sh04_close_request_timeout_keeps_adapter_close_path() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    sessions.session_mut(id).unwrap().begin_close().unwrap();
    clock.advance(Duration::from_secs(6));
    let session = sessions.session_mut(id).unwrap();
    assert!(session.tick());
    // `complete_close` has no error channel — a timed-out close
    // fails the session, but `editor_live` stays set so a later
    // `close` still reaches the adapter.
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    session.close(&mut ops).unwrap();
    assert!(matches!(session.state(), EditorSessionState::Closed));
}

#[test]
fn sh05_detach_request_timeout_emits_no_detached() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    sessions.session_mut(id).unwrap().begin_detach().unwrap();
    sessions.session_mut(id).unwrap().drain_events();
    clock.advance(Duration::from_secs(6));
    let session = sessions.session_mut(id).unwrap();
    assert!(session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    // The detach never completed — no `Detached` event, only the
    // single `Failed` terminal.
    let events = session.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        EditorSessionEvent::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
}

#[test]
fn sh06_recover_request_timeout_refails_with_timeout() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let mut ops = FakeOps::ok().open(Err(EditorOpError::Plugin));
    assert!(
        sessions
            .session_mut(id)
            .unwrap()
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .is_err()
    );
    let session = sessions.session_mut(id).unwrap();
    session.begin_recover(AttachMode::Docked).unwrap();
    clock.advance(Duration::from_secs(6));
    assert!(session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
}

#[test]
fn sh07_post_detach_reattach_request_times_out() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let id = timed_session(&mut sessions, instance(), &clock, Duration::from_secs(5));
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    let detach = session.begin_detach().unwrap();
    // `complete_detach(Ok)` mints the re-attach request — it carries
    // its own deadline.
    let reattach = session.complete_detach(detach, Ok(())).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Creating { request } if request == reattach
    ));
    clock.advance(Duration::from_secs(6));
    assert!(session.tick());
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
}

#[test]
fn sh08_tick_all_times_out_only_expired_sessions() {
    let mut sessions = PluginEditorSessions::new();
    let clock = FakeClock::default();
    let expired = timed_session(
        &mut sessions,
        PluginHandle::new(3, 0),
        &clock,
        Duration::from_secs(5),
    );
    let healthy = timed_session(
        &mut sessions,
        PluginHandle::new(4, 0),
        &clock,
        Duration::from_secs(50),
    );
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(expired)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    sessions
        .session_mut(healthy)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    // Both sessions now have a detach request in flight.
    sessions
        .session_mut(expired)
        .unwrap()
        .begin_detach()
        .unwrap();
    sessions
        .session_mut(healthy)
        .unwrap()
        .begin_detach()
        .unwrap();
    clock.advance(Duration::from_secs(10));
    assert_eq!(sessions.tick_all(), 1);
    let session = sessions.session_mut(expired).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    // The healthy session's deadline (50s) has not elapsed.
    assert!(matches!(
        sessions.session(healthy).unwrap().state(),
        EditorSessionState::Detaching { .. }
    ));
    assert_eq!(sessions.tick_all(), 0);
}

// ---- hardening: explicit degrade --------------------------------------

/// Fake ops whose `open` result depends on the requested `AttachMode`
/// and records every mode it was asked to open — pins degrade paths.
struct ModeOps {
    results: HashMap<AttachMode, Result<(), EditorOpError>>,
    open_modes: Vec<AttachMode>,
    caps: EditorCapabilities,
}

impl ModeOps {
    fn new() -> Self {
        Self {
            results: HashMap::new(),
            open_modes: Vec::new(),
            caps: EditorCapabilities {
                dock: Support::Supported,
                float: Support::Supported,
                ..EditorCapabilities::default()
            },
        }
    }

    /// Refuses `open` for `mode` with `error`.
    fn refusing(mut self, mode: AttachMode, error: EditorOpError) -> Self {
        self.results.insert(mode, Err(error));
        self
    }
}

impl EditorSessionOps for ModeOps {
    fn capabilities(
        &self,
        _session: PluginEditorSessionId,
    ) -> Result<EditorCapabilities, EditorOpError> {
        Ok(self.caps)
    }

    fn open(
        &mut self,
        _session: PluginEditorSessionId,
        _lease: &ParentSlotLease,
        _size: EditorSize,
        mode: AttachMode,
    ) -> Result<EditorCapabilities, EditorOpError> {
        self.open_modes.push(mode);
        self.results
            .get(&mode)
            .copied()
            .unwrap_or(Ok(()))
            .map(|()| self.caps)
    }

    fn close(&mut self, _session: PluginEditorSessionId) -> Result<(), EditorOpError> {
        Ok(())
    }

    fn set_size(
        &mut self,
        _session: PluginEditorSessionId,
        _size: EditorSize,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }

    fn set_visibility(
        &mut self,
        _session: PluginEditorSessionId,
        _visible: bool,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }

    fn reattach(
        &mut self,
        _session: PluginEditorSessionId,
        _lease: &ParentSlotLease,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }

    fn set_focus(
        &mut self,
        _session: PluginEditorSessionId,
        _focused: bool,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }

    fn send_key(
        &mut self,
        _session: PluginEditorSessionId,
        _event: GuiKeyEvent,
    ) -> Result<(), EditorOpError> {
        Ok(())
    }
}

#[test]
fn sh09_preferred_unsupported_degrades_to_floating_explicitly() {
    let (mut sessions, id) = bare_session();
    let mut ops = ModeOps::new().refusing(AttachMode::Docked, EditorOpError::Unsupported);
    let outcome = sessions
        .session_mut(id)
        .unwrap()
        .open_or_degrade(
            &mut ops,
            &lease(),
            SIZE,
            AttachMode::Docked,
            AttachMode::Floating,
        )
        .unwrap();
    assert!(matches!(
        outcome,
        OpenOutcome::Degraded {
            mode: AttachMode::Floating,
            ..
        }
    ));
    let session = sessions.session_mut(id).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Floating
        }
    ));
    // The degrade is its own terminal — `Attached`/`Recovered` never
    // fire, so it cannot be mistaken for a requested-mode attach.
    let events = session.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        EditorSessionEvent::Degraded {
            mode: AttachMode::Floating
        }
    ));
    assert_eq!(ops.open_modes, [AttachMode::Docked, AttachMode::Floating]);
}

#[test]
fn sh10_preferred_supported_never_retries() {
    let (mut sessions, id) = bare_session();
    let mut ops = ModeOps::new();
    let outcome = sessions
        .session_mut(id)
        .unwrap()
        .open_or_degrade(
            &mut ops,
            &lease(),
            SIZE,
            AttachMode::Docked,
            AttachMode::Floating,
        )
        .unwrap();
    assert!(matches!(outcome, OpenOutcome::Attached(_)));
    let session = sessions.session_mut(id).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Docked
        }
    ));
    let events = session.drain_events();
    assert_eq!(events.len(), 1);
    assert!(matches!(
        events[0],
        EditorSessionEvent::Attached {
            mode: AttachMode::Docked
        }
    ));
    assert_eq!(ops.open_modes, [AttachMode::Docked]);
}

#[test]
fn sh11_non_unsupported_preferred_error_never_retries() {
    let (mut sessions, id) = bare_session();
    let mut ops = ModeOps::new().refusing(AttachMode::Docked, EditorOpError::Plugin);
    let result = sessions.session_mut(id).unwrap().open_or_degrade(
        &mut ops,
        &lease(),
        SIZE,
        AttachMode::Docked,
        AttachMode::Floating,
    );
    assert!(matches!(
        result,
        Err(EditorSessionError::Ops(EditorOpError::Plugin))
    ));
    let session = sessions.session_mut(id).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::PluginFailed
        }
    ));
    assert_eq!(ops.open_modes, [AttachMode::Docked]);
}

#[test]
fn sh12_fallback_failure_terminates_failed() {
    let (mut sessions, id) = bare_session();
    let mut ops = ModeOps::new()
        .refusing(AttachMode::Docked, EditorOpError::Unsupported)
        .refusing(AttachMode::Floating, EditorOpError::HostLost);
    let result = sessions.session_mut(id).unwrap().open_or_degrade(
        &mut ops,
        &lease(),
        SIZE,
        AttachMode::Docked,
        AttachMode::Floating,
    );
    assert!(matches!(
        result,
        Err(EditorSessionError::Ops(EditorOpError::HostLost))
    ));
    let session = sessions.session_mut(id).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::HostLost
        }
    ));
    assert_eq!(ops.open_modes, [AttachMode::Docked, AttachMode::Floating]);
}

#[test]
fn sh13_equal_modes_degenerate_to_plain_open() {
    let (mut sessions, id) = bare_session();
    let mut ops = ModeOps::new();
    let outcome = sessions
        .session_mut(id)
        .unwrap()
        .open_or_degrade(
            &mut ops,
            &lease(),
            SIZE,
            AttachMode::Docked,
            AttachMode::Docked,
        )
        .unwrap();
    assert!(matches!(outcome, OpenOutcome::Attached(_)));
    assert_eq!(ops.open_modes, [AttachMode::Docked]);
}

#[test]
fn sh14_async_degrade_lands_degraded_not_recovered() {
    let (mut sessions, id) = bare_session();
    let mut failing = FakeOps::ok().open(Err(EditorOpError::Unsupported));
    assert!(
        sessions
            .session_mut(id)
            .unwrap()
            .open(&mut failing, &lease(), SIZE, AttachMode::Docked)
            .is_err()
    );
    let session = sessions.session_mut(id).unwrap();
    let request = session.begin_degrade(AttachMode::Floating).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Recovering { .. }
    ));
    session.complete_attach(request, Ok(())).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Attached {
            mode: AttachMode::Floating
        }
    ));
    let events = session.drain_events();
    // `[Failed{Unsupported}, Degraded{Floating}]` — no `Recovered`.
    assert_eq!(events.len(), 2);
    assert!(matches!(
        events[1],
        EditorSessionEvent::Degraded {
            mode: AttachMode::Floating
        }
    ));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EditorSessionEvent::Recovered { .. }))
    );
}

#[test]
fn sh15_failed_degrade_does_not_poison_later_recover() {
    let (mut sessions, id) = bare_session();
    let mut failing = FakeOps::ok().open(Err(EditorOpError::Unsupported));
    assert!(
        sessions
            .session_mut(id)
            .unwrap()
            .open(&mut failing, &lease(), SIZE, AttachMode::Docked)
            .is_err()
    );
    let session = sessions.session_mut(id).unwrap();
    let request = session.begin_degrade(AttachMode::Floating).unwrap();
    assert!(matches!(
        session.complete_attach(request, Err(EditorOpError::Timeout)),
        Err(EditorSessionError::Ops(EditorOpError::Timeout))
    ));
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::Timeout
        }
    ));
    // The degrade flag was cleared by the failure — a plain recover
    // emits `Recovered`, not `Degraded`.
    let mut ops = FakeOps::ok();
    session
        .recover(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    let events = session.drain_events();
    assert!(matches!(
        events.last(),
        Some(EditorSessionEvent::Recovered {
            mode: AttachMode::Docked
        })
    ));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EditorSessionEvent::Degraded { .. }))
    );
}

// ---- hardening: graphics-lost cause ------------------------------------

#[test]
fn sh16_graphics_lost_maps_to_distinct_fail_cause() {
    let (mut sessions, id) = bare_session();
    let mut ops = FakeOps::ok().open(Err(EditorOpError::GraphicsLost));
    let result =
        sessions
            .session_mut(id)
            .unwrap()
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked);
    assert!(matches!(
        result,
        Err(EditorSessionError::Ops(EditorOpError::GraphicsLost))
    ));
    let session = sessions.session_mut(id).unwrap();
    assert!(matches!(
        session.state(),
        EditorSessionState::Failed {
            cause: SessionFailCause::GraphicsLost
        }
    ));
    let events = session.drain_events();
    assert!(matches!(
        events.as_slice(),
        [EditorSessionEvent::Failed {
            cause: SessionFailCause::GraphicsLost
        }]
    ));
}

#[test]
fn sh17_notify_terminated_graphics_lost_fires_once() {
    let (mut sessions, id) = bare_session();
    let mut ops = FakeOps::ok();
    sessions
        .session_mut(id)
        .unwrap()
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    let session = sessions.session_mut(id).unwrap();
    session.notify_terminated(SessionFailCause::GraphicsLost);
    session.notify_terminated(SessionFailCause::GraphicsLost);
    let events = session.drain_events();
    assert!(matches!(
        events.as_slice(),
        [
            EditorSessionEvent::Attached { .. },
            EditorSessionEvent::Terminated {
                cause: SessionFailCause::GraphicsLost
            }
        ]
    ));
}

// ---- contract edges ---------------------------------------------------

#[test]
fn visibility_noop_emits_no_event() {
    // A `set_visibility` matching the current state is a defined no-op:
    // the ops call still happens, but no event is emitted — event
    // consumers count real state changes only.
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance()).unwrap();
    let mut ops = FakeOps::ok();
    let session = sessions.session_mut(id).unwrap();
    session
        .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
        .unwrap();
    session.drain_events();
    session.set_visibility(&mut ops, true).unwrap();
    session.set_visibility(&mut ops, false).unwrap();
    session.set_visibility(&mut ops, false).unwrap();
    assert_eq!(session.drain_events(), vec![EditorSessionEvent::Hidden]);
    assert!(matches!(session.state(), EditorSessionState::Hidden { .. }));
}

// ---- DSP/RT independence (L0 real path) -------------------------------
//
// Contract rule (design D7 / spec RT contract): editor-session ops are
// UI-side only — they must never disturb the DSP instance's lifecycle
// or `process` results. These cases drive a real `InProcessHost`
// instance to `Processing` and run session ops around `process`
// blocks; widget teardown — graceful close *and* abnormal termination
// — and refused opens must leave the audio path untouched.

/// Initialize → Activate → `StartProcessing` — the same command series
/// the composite E2E uses to reach `Processing`.
fn drive_to_processing(host: &mut InProcessHost, instance: PluginHandle) {
    host.execute(HostCommand::Initialize { handle: instance })
        .unwrap();
    host.execute(HostCommand::Activate {
        handle: instance,
        config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 512).unwrap(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle: instance })
        .unwrap();
}

/// One `process` block over mono planar views — the stub plugin
/// answers `Continue`.
fn process_block(host: &mut InProcessHost, instance: PluginHandle) -> ProcessResult {
    let input = [0.5_f32; 8];
    let mut output = [0.0_f32; 8];
    let in_list = [&input[..]];
    let input_view = PlanarBufferView::new(&in_list).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut out_list = [&mut output[..]];
    let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
    let mut outputs = [HostOutput(&mut output_view)];
    host.process(instance, &inputs, &mut outputs, EventList::empty(8), None)
        .expect("process must keep working across editor-session ops")
}

/// The instance is still `Processing` and `process` still answers
/// `Continue` — the session side never reached the DSP path.
fn assert_dsp_untouched(host: &mut InProcessHost, instance: PluginHandle) {
    assert_eq!(
        host.lifecycle_state(instance),
        Some(LifecycleState::Processing)
    );
    assert_eq!(
        process_block(host, instance).status,
        ProcessStatus::Continue
    );
}

#[test]
fn l0_session_open_close_leaves_dsp_processing_untouched() {
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    drive_to_processing(&mut host, instance);
    assert_dsp_untouched(&mut host, instance);

    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        let session = sessions.session_mut(id).unwrap();
        session
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open while processing");
        // An accepted non-lifecycle op is equally non-fatal and
        // changes nothing DSP-side either — the session lands
        // `Hidden` and `process` keeps answering `Continue`.
        session
            .set_visibility(&mut ops, false)
            .expect("hide while processing");
        assert!(matches!(session.state(), EditorSessionState::Hidden { .. }));
        session.close(&mut ops).expect("close while processing");
    }
    assert_dsp_untouched(&mut host, instance);
}

#[test]
fn l0_session_abnormal_termination_leaves_dsp_processing_untouched() {
    // `notify_terminated` is the window-loss/host-crash/child-exit
    // vocabulary — converging the session must not touch the DSP path.
    let mut host = host_with_plugin(true);
    let instance = instantiate(&mut host);
    drive_to_processing(&mut host, instance);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        sessions
            .session_mut(id)
            .unwrap()
            .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
            .expect("open while processing");
    }
    sessions.notify_terminated(instance, SessionFailCause::HostLost);
    let session = sessions.session_mut(id).unwrap();
    assert_eq!(session.state(), EditorSessionState::Closed);
    assert!(matches!(
        session.drain_events().last(),
        Some(EditorSessionEvent::Terminated {
            cause: SessionFailCause::HostLost
        })
    ));
    assert_dsp_untouched(&mut host, instance);
}

#[test]
fn l0_refused_open_leaves_dsp_processing_untouched() {
    // A plugin whose `open_gui` is the default `Unsupported` produces a
    // `Failed` session that closes without an adapter op — the refused
    // open must not disturb the DSP path either.
    let mut host = host_with_plugin(false);
    let instance = instantiate(&mut host);
    drive_to_processing(&mut host, instance);
    let mut sessions = PluginEditorSessions::new();
    let id = sessions.begin_session(instance).unwrap();
    {
        let mut ops = InProcessEditorOps::with_redeemer(&mut host, instance, token_redeemer());
        let session = sessions.session_mut(id).unwrap();
        assert_eq!(
            session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        session
            .close(&mut ops)
            .expect("refused-open close needs no adapter op");
    }
    assert_dsp_untouched(&mut host, instance);
}
