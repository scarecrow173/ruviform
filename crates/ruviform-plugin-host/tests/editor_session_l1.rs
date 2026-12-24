//! E2E: `L1EditorOps` over the real `ruviform-plugin-l1-runner`
//! child, routed through the composite `PluginHost` — spawn →
//! `Hello` (the `GUI_FLOATING` advertisement) →
//! `Instantiate`(`dev.ruviform.mock.gui`) → `Initialize` → session
//! `open(Floating)` → the floating verb family → `close`, plus the
//! defined refusals (`Docked` attach, `reattach`, the request
//! channel, `SetGuiParent`) and `pump_notifications`'s
//! `InstanceFailed` → `Terminated{HostLost}` delivery.
//!
//! The runner claims `WIRE_CAPABILITY_GUI_FLOATING` only where its
//! child-owned UI-thread mechanism exists (Windows): the advertised
//! path is `#[cfg(windows)]` and the unadvertised arm pins the same
//! verbs answering the negotiated gate's defined `Unsupported`
//! elsewhere. `GuiPlugin` is window-independent — what these tests
//! pin is the routing + reply vocabulary end to end, not a real
//! HWND (the Windows lane owns that).

use std::ffi::OsString;
use std::io::Write;

use ruviform_plugin_core::{
    FailureCause, GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPopupKind,
    GuiRequest, HostError, PluginDescriptor, resolve_workspace_fixture_artifact,
};
use ruviform_plugin_host::{
    AttachMode, DiagnosticQuery, EditorOpError, EditorSessionOps, EditorSize, HostCommand,
    HostReply, L1EditorOps, OutOfProcessSpec, ParentSlotLease, PluginEditorSessions, PluginHandle,
    PluginHost, SpawnPhase,
};

const SIZE: EditorSize = EditorSize {
    width: 320.0,
    height: 240.0,
};

/// The descriptor `ruviform-plugin-l1-runner`'s built-in `GuiPlugin`
/// reports — the `OutOfProcessSpec` oracle must field-match it.
const GUI_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "dev.ruviform.mock.gui",
    name: "Gui",
    vendor: "Ruviform",
    version: "1.0.0",
    features: &["test-fixture"],
};

/// The deterministic host-crate worker used where the test needs a
/// floating-only child even on Windows. Unlike the production runner,
/// `--gui-capable` without `--dock-lease-probe` advertises
/// `GUI_FLOATING` and deliberately not `GUI_DOCKED`.
const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

/// The `ruviform-plugin-l1-runner` executable — a
/// `ruviform-plugin-export` package bin, so `CARGO_BIN_EXE_*` cannot
/// name it here. `RUVIFORM_L1_RUNNER` wins verbatim; otherwise the
/// shared workspace-artifact resolution walks the test executable's
/// ancestors — cargo uplifts bins into `target/<profile>/` while test
/// executables live in Cargo's internal build directory, whose layout
/// is not a stable interface.
fn runner_program() -> OsString {
    if let Some(path) = std::env::var_os("RUVIFORM_L1_RUNNER") {
        return path;
    }
    let file_name = format!("ruviform-plugin-l1-runner{}", std::env::consts::EXE_SUFFIX);
    match resolve_workspace_fixture_artifact(None, &file_name) {
        Ok(path) => path.into_os_string(),
        Err(error) => panic!(
            "{error}; run `mise run test` (workspace test builds all member bins) \
             or set RUVIFORM_L1_RUNNER"
        ),
    }
}

/// Bound on `Instantiate` retries after a pre-mint
/// `SpawnFailed{Timeout}` — the rf#841 C1 signature the #933
/// `l1_fault_test_plugin_e2e` lanes pin: the failure is an
/// environment deadline event (a stalled `spawn_timeout`-bounded
/// wait), not a contract verdict — `SpawnFailed` is pre-mint only,
/// so a fresh attempt is the defined recovery. The bound keeps a
/// persistent stall an honest failure instead of an absorbed flake.
const SPAWN_TIMEOUT_RETRIES: u32 = 3;

/// `Instantiate` with a bounded retry on the pre-mint
/// `SpawnFailed{cause: Timeout}` signature — `cause == Timeout` AND
/// the retained record is `Found` with `phase` in the
/// `spawn_timeout`-bounded waits' freeze set AND `record.cause ==
/// Some(Timeout)` — `{PreSpawn, Spawn, DrainInit, Handshake, Live}`,
/// every variant the enum currently declares. `Live` is eligible —
/// and only inside this signature — because `SpawnFailed` is
/// definitionally pre-mint while the phase tracks *child* lifecycle
/// and goes `Live` the instant `Hello` passes, so the
/// `Scan`/`CreateInstance` waits freeze `Live` records on both a
/// fresh child and a pooled re-mint. A non-`Timeout` cause or an
/// `Evicted`/`NotFound` query result is signature-missed and fails
/// at once — never retried. Every attempt is traced to the real
/// stderr so the trace lands in lane logs even when a later attempt
/// recovers. Bound exhaustion is an honest failure — the flake is
/// never absorbed silently.
fn instantiate(host: &mut PluginHost) -> PluginHandle {
    for attempt in 0..=SPAWN_TIMEOUT_RETRIES {
        match host.execute(HostCommand::Instantiate {
            plugin_id: GUI_DESCRIPTOR.id.to_owned(),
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
                    GUI_DESCRIPTOR.id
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

/// A `PluginHost` with one `OutOfProcess` `dev.ruviform.mock.gui`
/// instance, spawned and `Initialize`d on the real runner child.
fn gui_host() -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(GUI_DESCRIPTOR, runner_program()))
        .unwrap();
    let handle = instantiate(&mut host);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    (host, handle)
}

#[cfg(windows)]
fn floating_only_worker_host() -> (PluginHost, PluginHandle) {
    let mut spec = OutOfProcessSpec::new(
        WORKER_DESCRIPTOR,
        env!("CARGO_BIN_EXE_l1-test-worker").into(),
    );
    spec.args.push("--gui-capable".into());
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.into(),
        })
        .unwrap()
    else {
        panic!("expected worker instance");
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    (host, handle)
}

fn lease() -> ParentSlotLease {
    ParentSlotLease::new(0xFEED)
}

fn key() -> GuiKeyEvent {
    GuiKeyEvent {
        direction: GuiKeyDirection::Down,
        key: 'a',
        key_code: 0x41,
        modifiers: GuiModifiers::NONE,
    }
}

/// The request channel has no wire verbs on any platform — the
/// ops' defined refusals hold even where `GUI_FLOATING` is
/// advertised.
#[test]
fn l1_editor_ops_keeps_the_request_channel_refused() {
    let (mut host, instance) = gui_host();
    let session = PluginEditorSessions::new().begin_session(instance).unwrap();
    let mut ops = L1EditorOps::new(&mut host, instance);
    let mut drained = Vec::new();
    assert_eq!(
        ops.drain_gui_requests(session, &mut drained),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(drained.len(), 0);
    assert_eq!(
        ops.adjudicate_gui_request(session, GuiRequest::Show),
        Err(EditorOpError::Unsupported)
    );
    assert_eq!(
        ops.reattach(session, &lease()),
        Err(EditorOpError::Unsupported)
    );
}

/// Off-Windows the runner advertises `0` — the negotiated gate
/// holds the defined `Unsupported` on the whole family and the ops
/// layer reports it verbatim.
#[cfg(not(windows))]
#[test]
fn l1_editor_ops_holds_the_gate_where_the_mechanism_is_absent() {
    let (mut host, instance) = gui_host();
    let mut sessions = PluginEditorSessions::new();
    let session = sessions.begin_session(instance).unwrap();
    {
        let mut ops = L1EditorOps::new(&mut host, instance);

        assert_eq!(ops.capabilities(session), Err(EditorOpError::Unsupported));
        for mode in [AttachMode::Docked, AttachMode::Floating] {
            assert_eq!(
                ops.open(session, &lease(), SIZE, mode),
                Err(EditorOpError::Unsupported)
            );
        }
        assert_eq!(ops.close(session), Err(EditorOpError::Unsupported));
        assert_eq!(ops.set_size(session, SIZE), Err(EditorOpError::Unsupported));
        assert_eq!(
            ops.set_visibility(session, true),
            Err(EditorOpError::Unsupported)
        );
        assert_eq!(
            ops.set_focus(session, true),
            Err(EditorOpError::Unsupported)
        );
        assert_eq!(
            ops.send_key(session, key()),
            Err(EditorOpError::Unsupported)
        );
        // The wire-v8 editor verbs ride the same negotiated GUI
        // mechanism bits — the gate refuses them before the wire too.
        assert_eq!(
            ops.set_focus_target(session, GuiFocusTarget::Editor),
            Err(EditorOpError::Unsupported)
        );
        assert_eq!(
            ops.set_popup(session, GuiPopupKind::Dialog, true),
            Err(EditorOpError::Unsupported)
        );
    }
    // The gate refused before the wire — the child still answers.
    assert_eq!(
        host.execute(HostCommand::SetGuiVisibility {
            handle: instance,
            visible: true,
        }),
        Err(HostError::Unsupported)
    );
}

// The deterministic executable speaks real L1 IPC and advertises the
// GUI vocabulary without needing a native display. These cases qualify
// lifecycle observation, not an editor ABI or physical window.
mod host_lifecycle {
    use std::thread;
    use std::time::{Duration, Instant};

    use ruviform_plugin_core::LifecycleState;
    use ruviform_plugin_host::{
        EditorSessionError, EditorSessionEvent, EditorSessionState, HostNotification,
        OutOfProcessIsolation, PluginEditorSessionId, RunnerSharing, SessionFailCause,
        pump_notifications,
    };

    use super::*;

    const DEADLINE: Duration = Duration::from_secs(10);

    fn bundled_worker() -> PluginHost {
        let mut spec = OutOfProcessSpec::new(
            WORKER_DESCRIPTOR,
            env!("CARGO_BIN_EXE_l1-test-worker").into(),
        );
        spec.isolation = OutOfProcessIsolation::Bundled;
        spec.args.push("--gui-capable".into());
        let mut host = PluginHost::new();
        host.register_out_of_process(spec).unwrap();
        host
    }

    fn mint(host: &mut PluginHost) -> PluginHandle {
        let HostReply::Instantiated { handle } = host
            .execute(HostCommand::Instantiate {
                plugin_id: WORKER_DESCRIPTOR.id.into(),
            })
            .unwrap()
        else {
            panic!("worker instance was not minted");
        };
        host.execute(HostCommand::Initialize { handle }).unwrap();
        handle
    }

    fn open(
        host: &mut PluginHost,
        sessions: &mut PluginEditorSessions,
        instance: PluginHandle,
    ) -> PluginEditorSessionId {
        let id = sessions.begin_session(instance).unwrap();
        let session = sessions.session_mut(id).unwrap();
        session
            .open(
                &mut L1EditorOps::new(host, instance),
                &lease(),
                SIZE,
                AttachMode::Floating,
            )
            .unwrap();
        assert_eq!(
            session.drain_events(),
            vec![EditorSessionEvent::Attached {
                mode: AttachMode::Floating
            }]
        );
        id
    }

    fn assert_host_lost(
        sessions: &mut PluginEditorSessions,
        id: PluginEditorSessionId,
        instance: PluginHandle,
    ) {
        let session = sessions.session_mut(id).unwrap();
        assert_eq!(
            session.drain_events(),
            vec![EditorSessionEvent::Terminated {
                cause: SessionFailCause::HostLost,
            }]
        );
        assert_eq!(session.state(), EditorSessionState::Closed);
        assert!(session.concluded());
        assert_eq!(session.drain_events(), [] as [EditorSessionEvent; 0]);
        assert_eq!(sessions.session_for_instance(instance), None);
    }

    #[test]
    fn bundled_death_reconciles_on_events_verbs_and_tick_without_manual_pump() {
        let mut host = bundled_worker();
        let handles = [mint(&mut host), mint(&mut host), mint(&mut host)];
        assert_eq!(
            host.runner_sharing(handles[0]),
            Ok(RunnerSharing::Bundled { co_residents: 2 })
        );
        let mut sessions = PluginEditorSessions::new();
        let ids = handles.map(|handle| open(&mut host, &mut sessions, handle));
        host.kill_child(handles[0]).unwrap();
        let deadline = Instant::now() + DEADLINE;
        while handles
            .iter()
            .any(|handle| host.lifecycle_state(*handle) != Some(LifecycleState::Failed))
        {
            assert!(
                Instant::now() < deadline,
                "child convergence did not arrive"
            );
            thread::sleep(Duration::from_millis(5));
        }

        // No tick, no manual pump, and no host verb after the child died.
        assert_host_lost(&mut sessions, ids[0], handles[0]);

        // A different consumer now drains the original notifications. It
        // receives all three despite the first session already terminating.
        let mut notices = Vec::new();
        let deadline = Instant::now() + DEADLINE;
        while notices.len() < handles.len() {
            if let Some(HostNotification::InstanceFailed { handle, .. }) =
                host.try_recv_notification()
            {
                assert!(!notices.contains(&handle));
                notices.push(handle);
            } else {
                assert!(Instant::now() < deadline, "missing host notification");
                thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(handles.iter().all(|handle| notices.contains(handle)));

        // First later verb sees the terminal mirror, rather than reviving
        // or indefinitely keeping a Failed session for this dead instance.
        assert_eq!(
            sessions
                .session_mut(ids[1])
                .unwrap()
                .set_visibility(&mut L1EditorOps::new(&mut host, handles[1]), false),
            Err(EditorSessionError::Ops(EditorOpError::HostLost))
        );
        assert_host_lost(&mut sessions, ids[1], handles[1]);

        // Existing GUI timer also works after the queue is empty, without
        // counting the terminal event as a request timeout.
        assert_eq!(sessions.tick_all(), 0);
        assert_host_lost(&mut sessions, ids[2], handles[2]);
        assert_eq!(pump_notifications(&mut host, &mut sessions), 0);
        for (id, handle) in ids.into_iter().zip(handles) {
            host.execute(HostCommand::Destroy { handle }).unwrap();
            let session = sessions.session_mut(id).unwrap();
            assert_eq!(session.drain_events(), [] as [EditorSessionEvent; 0]);
            sessions.end_session(id).unwrap();
        }
    }

    #[test]
    fn destroy_and_graceful_close_preserve_terminal_semantics_and_mint_identity() {
        let mut host = bundled_worker();
        let mut sessions = PluginEditorSessions::new();
        let first = mint(&mut host);
        let old = sessions.begin_session(first).unwrap();
        let session = sessions.session_mut(old).unwrap();

        // Bind during a refused open, then recover against that same
        // live mint. A recoverable editor failure is not host death.
        let mut ops = L1EditorOps::new(&mut host, first);
        assert_eq!(
            session.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
            Err(EditorSessionError::Ops(EditorOpError::Unsupported))
        );
        session
            .recover(&mut ops, &lease(), SIZE, AttachMode::Floating)
            .unwrap();
        drop(ops);
        assert_eq!(
            session.drain_events(),
            vec![
                EditorSessionEvent::Failed {
                    cause: SessionFailCause::Unsupported,
                },
                EditorSessionEvent::Recovered {
                    mode: AttachMode::Floating,
                },
            ]
        );

        // Explicitly destroying a still-live session is terminal loss of
        // that editor, but not a failed-child notification.
        host.execute(HostCommand::Destroy { handle: first })
            .unwrap();
        assert_host_lost(&mut sessions, old, first);
        assert!(host.try_recv_notification().is_none());

        let second = mint(&mut host);
        assert_eq!(second.slot(), first.slot());
        assert_ne!(second, first, "the slot must have a fresh generation");
        let new = open(&mut host, &mut sessions, second);
        assert_ne!(new, old);
        assert_eq!(
            sessions.session_mut(old).unwrap().drain_events(),
            [] as [EditorSessionEvent; 0]
        );
        assert_eq!(
            sessions.session(new).unwrap().state(),
            EditorSessionState::Attached {
                mode: AttachMode::Floating
            }
        );

        // A graceful editor close is exactly one Closed, not an abnormal
        // Terminated just because its instance is later Destroyed.
        let session = sessions.session_mut(new).unwrap();
        session
            .close(&mut L1EditorOps::new(&mut host, second))
            .unwrap();
        assert_eq!(session.drain_events(), vec![EditorSessionEvent::Closed]);
        assert_eq!(sessions.session_for_instance(second), Some(new));
        host.execute(HostCommand::Destroy { handle: second })
            .unwrap();
        assert_eq!(
            sessions.session_mut(new).unwrap().drain_events(),
            [] as [EditorSessionEvent; 0]
        );
        assert!(host.try_recv_notification().is_none());
        sessions.end_session(old).unwrap();
        sessions.end_session(new).unwrap();
    }
}

#[cfg(windows)]
mod windows {
    use std::thread;
    use std::time::{Duration, Instant};

    use ruviform_plugin_core::{GuiSize, ParentLease, wire::OpenGuiMode};
    use ruviform_plugin_host::{
        EditorSessionError, EditorSessionEvent, EditorSessionState, HostNotification, OpenOutcome,
        SessionFailCause, Support, pump_notifications,
    };

    use super::*;

    const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);

    /// The advertised path, end to end: the runner's `Hello` claims
    /// `GUI_FLOATING` only, so the negotiated gate admits every floating
    /// verb and `OpenGui`'s `Opened.capabilities` (`0x82` — `float`
    /// + `close`) becomes the session's `EditorCapabilities`.
    #[test]
    fn l1_editor_ops_drives_the_floating_session_over_the_wire() {
        let (mut host, instance) = gui_host();
        let mut sessions = PluginEditorSessions::new();
        let session = sessions.begin_session(instance).unwrap();
        let mut ops = L1EditorOps::new(&mut host, instance);

        // Pre-open: the negotiated advertisement claims the
        // mechanism — `float` + `close` — and nothing else.
        let caps = ops.capabilities(session).unwrap();
        assert_eq!(caps.float, Support::Supported);
        assert_eq!(caps.close, Support::Supported);
        assert_eq!(caps.dock, Support::Unsupported);
        assert_eq!(caps.resize, Support::Unsupported);

        // `open` rides `OpenGui{Floating}` to the child's UI thread;
        // the `Opened.capabilities` reply supersedes the
        // advertisement.
        let caps = ops
            .open(session, &lease(), SIZE, AttachMode::Floating)
            .unwrap();
        assert_eq!(caps.float, Support::Supported);
        assert_eq!(caps.close, Support::Supported);
        assert_eq!(caps.dock, Support::Unsupported);
        assert_eq!(ops.capabilities(session).unwrap(), caps);

        // The rest of the floating family round-trips to `Ok` while
        // the surface is live — each verb passed the negotiated
        // gate and the runner's surface bookkeeping.
        ops.set_size(session, SIZE).unwrap();
        ops.set_visibility(session, false).unwrap();
        ops.set_visibility(session, true).unwrap();
        ops.set_focus(session, true).unwrap();
        ops.send_key(session, key()).unwrap();

        // The wire-v8 editor verbs pass the negotiated gate and
        // reach the child — the export-side dispatch marshals them
        // onto the UI thread, where the fixture's hooks answer `Ok`
        // while the logical surface is open (the same
        // `view.is_some()` vocabulary as the bool verb). What the
        // session layer pins is the round-trip and reply
        // vocabulary — synthetic-verb-delivery: the mock is
        // window-independent, so the real OS-focus/popup effect
        // stays with the real-GUI lane.
        ops.set_focus_target(session, GuiFocusTarget::Editor)
            .unwrap();
        ops.set_focus_target(session, GuiFocusTarget::EditorElement { element: 7 })
            .unwrap();
        ops.set_focus_target(session, GuiFocusTarget::HostWindow)
            .unwrap();
        ops.set_popup(session, GuiPopupKind::ChildWindow, true)
            .unwrap();
        ops.set_popup(session, GuiPopupKind::Dialog, false).unwrap();
        ops.close(session).unwrap();

        // The runner-side surface vocabulary reaches the session
        // layer: every verb but `open` against a closed surface is
        // the defined refusal (`InvalidValue` — the settled
        // no-surface answer, generalized to the family).
        for result in [
            ops.set_size(session, SIZE),
            ops.set_visibility(session, true),
            ops.set_focus(session, true),
            ops.send_key(session, key()),
            ops.set_focus_target(session, GuiFocusTarget::Editor),
            ops.set_popup(session, GuiPopupKind::ChildWindow, true),
            ops.close(session),
        ] {
            assert_eq!(result, Err(EditorOpError::InvalidValue));
        }
    }

    /// rf#1242: a floating-only child advertises `GUI_FLOATING` but
    /// never `GUI_DOCKED`, so a docked attach is the typed
    /// capability-unsupported verdict at every layer — the composite
    /// gate refuses `OpenGuiWithMode{Docked}` before the wire, the
    /// ops layer answers `EditorOpError::Unsupported` before
    /// redeem/wire, and the session lands `Failed{Unsupported}` —
    /// never `Attached{Docked}` and never a silent floating
    /// substitution. The refused open leaves no surface behind: a
    /// following floating open succeeds on the same instance.
    #[test]
    fn l1_docked_attach_is_a_typed_fail_closed_verdict() {
        let (mut host, instance) = floating_only_worker_host();

        // The composite gate: `OpenGuiWithMode{Docked}` needs the
        // unadvertised `GUI_DOCKED` bit — refused before the wire.
        assert_eq!(
            host.execute(HostCommand::OpenGuiWithMode {
                handle: instance,
                mode: OpenGuiMode::Docked,
                parent: ParentLease::new(0, 0),
                size: GuiSize {
                    width: SIZE.width,
                    height: SIZE.height,
                },
            }),
            Err(HostError::Unsupported)
        );

        let mut sessions = PluginEditorSessions::new();
        let session = sessions.begin_session(instance).unwrap();
        let mut ops = L1EditorOps::new(&mut host, instance);

        // Pre-open capability reporting is honest: the mechanism
        // mask claims `float` and never `dock`.
        let caps = ops.capabilities(session).unwrap();
        assert_eq!(caps.float, Support::Supported);
        assert_eq!(caps.dock, Support::Unsupported);

        // Ops layer: the negotiated check precedes the redeem and
        // the wire — the defined refusal, not an `Opened` reply.
        assert_eq!(
            ops.open(session, &lease(), SIZE, AttachMode::Docked),
            Err(EditorOpError::Unsupported)
        );

        // Session layer: the same refusal converges the session to
        // `Failed{Unsupported}` — the events carry `Failed`, never
        // `Attached{Docked}`/`Degraded`.
        {
            let session_ref = sessions.session_mut(session).unwrap();
            assert_eq!(
                session_ref.open(&mut ops, &lease(), SIZE, AttachMode::Docked),
                Err(EditorSessionError::Ops(EditorOpError::Unsupported))
            );
            assert_eq!(
                session_ref.state(),
                EditorSessionState::Failed {
                    cause: SessionFailCause::Unsupported
                }
            );
            let events = session_ref.drain_events();
            assert!(events.contains(&EditorSessionEvent::Failed {
                cause: SessionFailCause::Unsupported
            }));
            assert!(!events.iter().any(|event| matches!(
                event,
                EditorSessionEvent::Attached { .. }
                    | EditorSessionEvent::Degraded { .. }
                    | EditorSessionEvent::Reattached { .. }
                    | EditorSessionEvent::Recovered { .. }
            )));
        }

        // The refused docked open spent no surface: the floating open
        // on the same instance still succeeds (a leaked docked
        // surface would make the plugin decline this second open).
        let caps = ops
            .open(session, &lease(), SIZE, AttachMode::Floating)
            .unwrap();
        assert_eq!(caps.float, Support::Supported);
        assert_eq!(caps.dock, Support::Unsupported);
        ops.close(session).unwrap();
    }

    /// rf#1242: `open_or_degrade` is the only honest fallback path —
    /// a floating-only child's refused `Docked` open retries
    /// `Floating` *explicitly* and
    /// the session reports `Degraded{Floating}` +
    /// `OpenOutcome::Degraded`, never `Attached{Docked}`. The landed
    /// capabilities still report `dock: Unsupported` — a degrade is
    /// not a requested-mode (Native Dock) pass.
    #[test]
    fn l1_docked_open_degrades_to_floating_only_explicitly() {
        let (mut host, instance) = floating_only_worker_host();
        let mut sessions = PluginEditorSessions::new();
        let session = sessions.begin_session(instance).unwrap();
        let mut ops = L1EditorOps::new(&mut host, instance);

        let outcome = sessions
            .session_mut(session)
            .unwrap()
            .open_or_degrade(
                &mut ops,
                &lease(),
                SIZE,
                AttachMode::Docked,
                AttachMode::Floating,
            )
            .unwrap();
        let OpenOutcome::Degraded { mode, capabilities } = outcome else {
            panic!("docked→floating must degrade explicitly, got {outcome:?}");
        };
        assert_eq!(mode, AttachMode::Floating);
        assert_eq!(capabilities.float, Support::Supported);
        assert_eq!(capabilities.dock, Support::Unsupported);

        let session_ref = sessions.session_mut(session).unwrap();
        assert_eq!(
            session_ref.state(),
            EditorSessionState::Attached {
                mode: AttachMode::Floating
            }
        );
        let events = session_ref.drain_events();
        assert!(events.contains(&EditorSessionEvent::Degraded {
            mode: AttachMode::Floating
        }));
        assert!(!events.contains(&EditorSessionEvent::Attached {
            mode: AttachMode::Docked
        }));

        ops.close(session).unwrap();
    }

    /// `SetGuiParent` has no wire verb — the composite refuses it
    /// `Unsupported` on an `OutOfProcess` slot without touching the
    /// child, which keeps answering afterwards.
    #[test]
    fn composite_set_gui_parent_refuses_on_l1_without_wire_traffic() {
        let (mut host, instance) = gui_host();
        assert_eq!(
            host.execute(HostCommand::SetGuiParent {
                handle: instance,
                parent: ParentLease::new(0, 0),
            }),
            Err(HostError::Unsupported)
        );
        // Not forwarded — the child still serves the GUI family
        // (its surface-less `InvalidValue` is a live reply, not a
        // gate hit).
        assert_eq!(
            host.execute(HostCommand::SetGuiVisibility {
                handle: instance,
                visible: true,
            }),
            Err(HostError::InvalidValue)
        );
    }

    struct HiddenOwner(windows_sys::Win32::Foundation::HWND);

    impl HiddenOwner {
        #[expect(unsafe_code)]
        fn new() -> Self {
            use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, WS_POPUP};
            let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
            // SAFETY: hidden predefined window on this test's thread.
            let owner = Self(unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    320,
                    240,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            });
            assert!(!owner.0.is_null());
            owner
        }

        #[expect(unsafe_code)]
        fn destroy(&mut self) {
            use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow};
            // SAFETY: the same thread that created the foreign owner destroys it.
            assert_ne!(unsafe { DestroyWindow(self.0) }, 0);
            assert_eq!(unsafe { IsWindow(self.0) }, 0);
            self.0 = std::ptr::null_mut();
        }
    }

    impl Drop for HiddenOwner {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the test owns this hidden HWND on its current thread.
                unsafe {
                    windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0);
                }
            }
        }
    }

    /// Real Windows parent liveness through the real runner/wire and session.
    /// The plugin is the runner's deterministic `GuiPlugin`, not a physical
    /// VST3/CLAP editor; there is deliberately no screen/input assertion.
    #[test]
    fn destroyed_native_owner_is_window_lost_not_success_or_child_death() {
        use ruviform_plugin_core::LifecycleState;
        for first_verb in 0..4 {
            let (mut host, instance) = gui_host();
            let mut owner = HiddenOwner::new();
            let parent = owner.0 as u64;
            let mut sessions = PluginEditorSessions::new();
            let id = sessions.begin_session(instance).unwrap();
            {
                let session = sessions.session_mut(id).unwrap();
                let mut ops = L1EditorOps::with_redeemer(
                    &mut host,
                    instance,
                    Box::new(move |_| Ok(ParentLease::new(1, parent))),
                );
                session
                    .open(&mut ops, &lease(), SIZE, AttachMode::Docked)
                    .unwrap();
                session.set_size(&mut ops, SIZE).unwrap();
            }
            owner.destroy();
            let session = sessions.session_mut(id).unwrap();
            let failure = {
                let mut ops = L1EditorOps::with_redeemer(
                    &mut host,
                    instance,
                    Box::new(move |_| Ok(ParentLease::new(1, parent))),
                );
                match first_verb {
                    0 => session.set_size(&mut ops, SIZE),
                    1 => session.set_visibility(&mut ops, false),
                    2 => session.send_key(&mut ops, key()),
                    _ => session.close(&mut ops),
                }
            };
            assert_eq!(
                failure,
                Err(EditorSessionError::Ops(EditorOpError::WindowLost))
            );
            assert_eq!(session.state(), EditorSessionState::Closed);
            assert!(session.concluded());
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
            // Wire-level stale verb is refused: the remote GUI handle was
            // retired, but the same L1 DSP instance remains alive.
            assert_eq!(
                host.execute(HostCommand::SetGuiVisibility {
                    handle: instance,
                    visible: false,
                }),
                Err(HostError::InvalidValue)
            );
            assert_eq!(
                host.lifecycle_state(instance),
                Some(LifecycleState::Initialized)
            );
            assert_eq!(pump_notifications(&mut host, &mut sessions), 0);
            sessions.end_session(id).unwrap();
            let next = sessions.begin_session(instance).unwrap();
            {
                let session = sessions.session_mut(next).unwrap();
                let mut ops = L1EditorOps::new(&mut host, instance);
                session
                    .open(&mut ops, &lease(), SIZE, AttachMode::Floating)
                    .unwrap();
                session.close(&mut ops).unwrap();
            }
            host.execute(HostCommand::Destroy { handle: instance })
                .unwrap();
        }
    }

    /// The real Windows runner/GUI-thread mechanism also binds the reader
    /// through natural session open. This is the built-in deterministic
    /// GUI plugin, not a physical VST3/CLAP editor.
    #[test]
    fn natural_real_runner_session_terminates_on_event_drain_after_child_death() {
        use ruviform_plugin_core::LifecycleState;

        let (mut host, instance) = gui_host();
        let mut sessions = PluginEditorSessions::new();
        let id = sessions.begin_session(instance).unwrap();
        let session = sessions.session_mut(id).unwrap();
        session
            .open(
                &mut L1EditorOps::new(&mut host, instance),
                &lease(),
                SIZE,
                AttachMode::Floating,
            )
            .unwrap();
        assert_eq!(
            session.drain_events(),
            vec![EditorSessionEvent::Attached {
                mode: AttachMode::Floating
            }]
        );

        host.kill_child(instance).unwrap();
        let deadline = Instant::now() + NOTIFY_TIMEOUT;
        while host.lifecycle_state(instance) != Some(LifecycleState::Failed) {
            assert!(Instant::now() < deadline, "child did not converge");
            thread::sleep(Duration::from_millis(5));
        }
        let session = sessions.session_mut(id).unwrap();
        assert_eq!(
            session.drain_events(),
            vec![EditorSessionEvent::Terminated {
                cause: SessionFailCause::HostLost,
            }]
        );
        assert_eq!(session.state(), EditorSessionState::Closed);
        assert_eq!(sessions.session_for_instance(instance), None);

        // Even when the traditional queue bridge is run afterwards, the
        // session must not emit an additional terminal event.
        let deadline = Instant::now() + NOTIFY_TIMEOUT;
        loop {
            if pump_notifications(&mut host, &mut sessions) != 0 {
                break;
            }
            assert!(Instant::now() < deadline, "missing original notification");
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            sessions.session_mut(id).unwrap().drain_events(),
            [] as [EditorSessionEvent; 0]
        );
        host.execute(HostCommand::Destroy { handle: instance })
            .unwrap();
    }

    fn arm_close_fault(host: &mut PluginHost, handle: PluginHandle, mode: u8) {
        assert_eq!(
            host.execute(HostCommand::RestoreState {
                handle,
                bytes: vec![b'R', b'F', b'C', mode, 0],
            }),
            Ok(HostReply::Ok)
        );
    }

    fn assert_close_attempts(host: &mut PluginHost, handle: PluginHandle, mode: u8, attempts: u8) {
        assert_eq!(
            host.execute(HostCommand::SaveState { handle }),
            Ok(HostReply::State {
                bytes: vec![b'R', b'F', b'C', mode, attempts]
            })
        );
    }

    fn assert_destroy_reclaims_handle(host: &mut PluginHost, handle: PluginHandle) {
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Ok(HostReply::Ok)
        );
        assert_eq!(host.lifecycle_state(handle), None);
        assert_eq!(
            host.execute(HostCommand::Destroy { handle }),
            Err(HostError::InvalidHandle)
        );
    }

    /// An ordinary close refusal keeps the L1 instance and adapter
    /// editor live; the session itself is failed until retry/recovery.
    #[test]
    fn close_failure_retry_or_recover_preserves_session_contract() {
        use ruviform_plugin_core::LifecycleState;
        let plugin_failure = EditorSessionError::Ops(EditorOpError::Plugin);
        let failure_event = EditorSessionEvent::Failed {
            cause: SessionFailCause::PluginFailed,
        };
        for (mode, recover) in [(1, false), (1, true), (2, true)] {
            let (mut host, handle) = gui_host();
            arm_close_fault(&mut host, handle, mode);
            let mut sessions = PluginEditorSessions::new();
            let id = sessions.begin_session(handle).unwrap();
            let session = sessions.session_mut(id).unwrap();
            {
                let mut ops = L1EditorOps::new(&mut host, handle);
                session
                    .open(&mut ops, &lease(), SIZE, AttachMode::Floating)
                    .unwrap();
                assert_eq!(session.close(&mut ops), Err(plugin_failure));
                assert_eq!(
                    session.state(),
                    EditorSessionState::Failed {
                        cause: SessionFailCause::PluginFailed
                    }
                );
                assert!(!session.concluded());
                assert_eq!(
                    session.drain_events(),
                    [
                        EditorSessionEvent::Attached {
                            mode: AttachMode::Floating
                        },
                        failure_event
                    ]
                );
                // The public session is Failed, not attached; the live
                // adapter can still service a size command on this fixture.
                assert_eq!(
                    session.set_size(&mut ops, SIZE),
                    Err(EditorSessionError::InvalidState)
                );
                ops.set_size(id, SIZE).unwrap();
            }
            assert_eq!(
                host.lifecycle_state(handle),
                Some(LifecycleState::Initialized)
            );
            assert_close_attempts(&mut host, handle, mode, 1);
            {
                let mut ops = L1EditorOps::new(&mut host, handle);
                match (mode, recover) {
                    (2, _) => {
                        assert_eq!(
                            session.recover(&mut ops, &lease(), SIZE, AttachMode::Floating),
                            Err(plugin_failure)
                        );
                        assert_eq!(session.drain_events(), [failure_event]);
                        assert!(matches!(session.state(), EditorSessionState::Failed { .. }));
                        // Old editor remains tracked and still responds.
                        ops.set_size(id, SIZE).unwrap();
                    }
                    (_, true) => {
                        session
                            .recover(&mut ops, &lease(), SIZE, AttachMode::Floating)
                            .unwrap();
                        assert_eq!(
                            session.state(),
                            EditorSessionState::Attached {
                                mode: AttachMode::Floating
                            }
                        );
                        assert_eq!(
                            session.drain_events(),
                            [EditorSessionEvent::Recovered {
                                mode: AttachMode::Floating
                            }]
                        );
                    }
                    _ => {
                        session.close(&mut ops).unwrap();
                        assert_eq!(session.state(), EditorSessionState::Closed);
                        assert_eq!(session.drain_events(), [EditorSessionEvent::Closed]);
                    }
                }
            }
            assert_close_attempts(&mut host, handle, mode, 2);
            if mode == 1 && recover {
                let mut ops = L1EditorOps::new(&mut host, handle);
                session.close(&mut ops).unwrap();
                assert_eq!(session.drain_events(), [EditorSessionEvent::Closed]);
            }
            assert_eq!(
                host.lifecycle_state(handle),
                Some(LifecycleState::Initialized)
            );
            assert_eq!(pump_notifications(&mut host, &mut sessions), 0);
            assert_destroy_reclaims_handle(&mut host, handle);
        }
    }

    /// A close hook that wedges during retire costs the full reply
    /// deadline; `Destroy` is local reclamation. A synchronous `CloseGui`
    /// timeout already converged the child, so a following `Destroy`
    /// does not need another graceful UI retirement.
    #[test]
    fn close_failure_wedge_destroy_and_synchronous_timeout() {
        use ruviform_plugin_core::LifecycleState;
        let command_timeout = Duration::from_secs(2);
        for destroy_first in [true, false] {
            let mut spec = OutOfProcessSpec::new(GUI_DESCRIPTOR, runner_program());
            spec.command_timeout = command_timeout;
            let mut host = PluginHost::new();
            host.register_out_of_process(spec).unwrap();
            let handle = instantiate(&mut host);
            host.execute(HostCommand::Initialize { handle }).unwrap();
            // A co-resident stays registered after the target's Destroy.
            // Its notification and diagnostics prove process-wide kill;
            // destroying the last observed slot would drop its notification.
            let sibling = instantiate(&mut host);
            host.execute(HostCommand::Initialize { handle: sibling })
                .unwrap();
            assert!(matches!(
                host.runner_sharing(handle),
                Ok(ruviform_plugin_host::RunnerSharing::Bundled { co_residents: 1 })
            ));
            arm_close_fault(&mut host, handle, 3);
            let mut sessions = PluginEditorSessions::new();
            let id = sessions.begin_session(handle).unwrap();
            {
                let mut ops = L1EditorOps::new(&mut host, handle);
                sessions
                    .session_mut(id)
                    .unwrap()
                    .open(&mut ops, &lease(), SIZE, AttachMode::Floating)
                    .unwrap();
            }
            let started = Instant::now();
            if destroy_first {
                assert_eq!(
                    host.execute(HostCommand::Destroy { handle }),
                    Ok(HostReply::Ok)
                );
            } else {
                assert_eq!(
                    host.execute(HostCommand::CloseGui { handle }),
                    Err(HostError::CommandTimeout)
                );
                assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));
            }
            let elapsed = started.elapsed();
            assert!(elapsed >= command_timeout, "early timeout: {elapsed:?}");
            assert!(elapsed < command_timeout + Duration::from_secs(10));
            assert_eq!(host.lifecycle_state(sibling), Some(LifecycleState::Failed));
            let deadline = Instant::now() + NOTIFY_TIMEOUT;
            loop {
                if let Some(HostNotification::InstanceFailed {
                    handle: failed,
                    cause,
                    exit,
                    ..
                }) = host.try_recv_notification()
                {
                    assert_eq!(cause, FailureCause::Timeout);
                    if failed == sibling {
                        assert!(exit.code.is_some_and(|code| code != 0));
                        break;
                    }
                    assert_eq!(failed, handle);
                }
                assert!(
                    Instant::now() < deadline,
                    "missing sibling failure notification"
                );
                thread::sleep(Duration::from_millis(5));
            }
            let record = host
                .diagnostics_for_handle(sibling)
                .expect("timeout diagnostics after notification");
            assert_eq!(record.cause, Some(FailureCause::Timeout));
            if !destroy_first {
                // The first timeout already initiated kill convergence.
                assert_eq!(
                    host.execute(HostCommand::Destroy { handle }),
                    Ok(HostReply::Ok)
                );
            }
            assert_eq!(host.lifecycle_state(handle), None);
            assert_eq!(
                host.execute(HostCommand::CloseGui { handle }),
                Err(HostError::InvalidHandle)
            );
            assert_destroy_reclaims_handle(&mut host, sibling);
        }
    }

    /// `pump_notifications` bridges the composite's `InstanceFailed`
    /// fan-out onto the registry's `Terminated{HostLost}` — open a
    /// floating session, kill the child, poll the pump, and the
    /// bound session converges exactly once (a second pump delivers
    /// nothing).
    #[test]
    fn pump_notifications_converges_the_session_on_child_death() {
        let (mut host, instance) = gui_host();
        let mut sessions = PluginEditorSessions::new();
        let session = sessions.begin_session(instance).unwrap();
        // A live (`Attached`) session — `Terminated` only fires on a
        // session that was open; a never-opened `Closed` one just
        // concludes silently.
        let request = sessions
            .session_mut(session)
            .unwrap()
            .begin_open(AttachMode::Floating)
            .unwrap();
        let result = {
            let mut ops = L1EditorOps::new(&mut host, instance);
            ops.open(session, &lease(), SIZE, AttachMode::Floating)
                .map(|_| ())
        };
        sessions
            .session_mut(session)
            .unwrap()
            .complete_attach(request, result)
            .unwrap();

        host.kill_child(instance).unwrap();
        let deadline = Instant::now() + NOTIFY_TIMEOUT;
        let delivered = loop {
            let delivered = pump_notifications(&mut host, &mut sessions);
            if delivered > 0 {
                break delivered;
            }
            assert!(
                Instant::now() < deadline,
                "InstanceFailed notification never arrived"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(delivered, 1);
        let session = sessions.session_mut(session).unwrap();
        assert_eq!(session.state(), EditorSessionState::Closed);
        assert!(
            session
                .drain_events()
                .contains(&EditorSessionEvent::Terminated {
                    cause: SessionFailCause::HostLost
                })
        );
        // Exactly-once: the notification was consumed by the first
        // pump.
        assert_eq!(pump_notifications(&mut host, &mut sessions), 0);
    }

    /// The notification itself carries the public handle — the
    /// pump's `handle → session` correlation is what routes
    /// `HostLost` to the right session (and only that one).
    #[test]
    fn pump_notifications_reports_the_failed_handle() {
        let (mut host, instance) = gui_host();
        host.kill_child(instance).unwrap();
        let deadline = Instant::now() + NOTIFY_TIMEOUT;
        loop {
            if let Some(HostNotification::InstanceFailed { handle, .. }) =
                host.try_recv_notification()
            {
                assert_eq!(handle, instance);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "InstanceFailed notification never arrived"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}
