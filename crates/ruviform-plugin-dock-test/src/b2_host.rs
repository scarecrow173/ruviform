//! RF#1731 B2 async GUI-dispatch prototype — Windows backend half.
//!
//! The dispatcher mechanics live in `b2.rs`; this module is what runs
//! *inside* the dispatcher thread on Windows:
//!
//! - the `!Send` [`PluginHost`] is constructed by the factory closure
//!   inside the worker thread and never leaves it — every host-wire and
//!   editor-session operation (open/resize/focus/visibility/popup/key/
//!   close, instantiate, lifecycle, endpoint preparation, kill) executes
//!   there, so a wedged child can stall at most the dispatcher, never the
//!   host main/UI-thread stand-in;
//! - the editor-open lease redeemer reuses the parent token the
//!   orchestrator already redeemed through the real GPUI lease ledger at
//!   slot-lease time (a bounded ledger lookup, not a dangerous GUI op)
//!   and still rejects any lease payload that is not that exact live
//!   lease — the production-faithful shape where the host-side dispatcher
//!   holds its own lease handle is what B3 must build;
//! - [`Win32DangerousOp`] is the Win32 Adapter prototype: the raw
//!   `SetFocus`/`SetParent`/`ShowWindow`/`SetWindowPos` Z-order/
//!   `SetForegroundWindow`/`DestroyWindow` family routed through the same
//!   bounded queue so the lane can prove which thread executes them.
//!   [`B2Op::Win32AdapterSelfTest`] exercises the whole family against
//!   disposable windows created *on the dispatcher thread itself* —
//!   `DestroyWindow` thread-affinity is then trivially satisfied, which
//!   is exactly the architectural point.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![cfg(windows)]
#![expect(unsafe_code)]

use std::collections::BTreeMap;
use std::env;
use std::time::{Duration, Instant};

use ruviform_plugin_host::{
    AttachMode, EditorOpError, EditorSize, GuiFocusTarget, GuiKeyEvent, GuiPopupKind, HealthStatus,
    HostCommand, HostError, HostNotification, HostReply, L1EditorOps, MonitoredCommandError,
    OperationGate, OutOfProcessIsolation, OutOfProcessSpec, ParentLease, ParentSlotLease,
    PluginEditorSessionId, PluginEditorSessions, PluginEndpoint, PluginHandle, PluginHost,
    ResponsivenessPolicy, RestartPolicy, RestartRecipe, SupervisedId, SupervisionEvent, Supervisor,
};
use ruviform_ui::native_slot::SlotLease;
use serde_json::{Value, json};

use crate::b2::{Coalesce, Execute};
use crate::c2_poc::win32;

/// Factory input for the worker-thread backend.
pub(crate) struct B2BackendConfig {
    /// Out-of-process registration the worker-owned host serves. The
    /// caller selects the explicit test runner or the production generic
    /// artifact runner; this backend does not rewrite that identity.
    pub spec: OutOfProcessSpec,
    /// Bounded wire-command timeout inside the host.
    pub command_timeout: Duration,
    /// ABI selector the B0 test runner requires in its child environment.
    pub abi: &'static str,
    /// Whether the selected runner is the B0 test runner that consumes
    /// `RVF_B0_PLUGIN_ABI`; production artifact runners must not receive
    /// that test-runner-only selector.
    pub b0_abi_selector: bool,
}

/// Instantiation evidence carried back to the orchestrator.
#[derive(Debug)]
pub(crate) struct B2Instantiation {
    /// Minted instance handle.
    pub handle: PluginHandle,
    /// Newly appeared dedicated child runner process id, when exactly
    /// one appeared.
    pub child_pid: Option<u32>,
}

/// Editor-operation error detail that survives the cross-thread trip:
/// the `Unsupported` distinction drives honest verdicts, so it is a
/// structured flag, never a string match.
#[derive(Debug)]
pub(crate) struct B2EditorError {
    /// Rendered error detail.
    pub detail: String,
    /// The failure was the defined `Unsupported` refusal.
    pub unsupported: bool,
}

/// One operation submitted to the B2 dispatcher.
pub(crate) enum B2Op {
    /// Instantiate one dedicated child with spawn-env mutation scoped to
    /// the worker thread.
    Instantiate {
        /// Plugin id inside the registered descriptor.
        plugin_id: String,
        /// Runner executable file name for child-process discovery.
        runner_file: String,
        /// Environment overrides visible only during the spawn window.
        spawn_env: Vec<(String, String)>,
    },
    /// Control-plane host command passthrough (lifecycle, state, close).
    Host(HostCommand),
    /// Detached RT endpoint preparation.
    PrepareEndpoint {
        /// Instance handle.
        handle: PluginHandle,
        /// Endpoint bounds.
        bounds: ruviform_plugin_host::EndpointBounds,
    },
    /// Docked editor open beneath the pre-redeemed native parent token.
    EditorOpen {
        /// Instance handle.
        handle: PluginHandle,
        /// Live slot-lease payload the redeemer accepts — anything else
        /// is rejected as a stale or forged lease.
        lease_raw: u64,
        /// Native parent token redeemed at lease time.
        parent_token: u64,
        /// Logical width.
        width: f64,
        /// Logical height.
        height: f64,
    },
    /// Editor visibility verb.
    EditorVisibility {
        /// Instance handle.
        handle: PluginHandle,
        /// Target visibility.
        visible: bool,
    },
    /// Editor resize verb — last-write-wins, coalesced.
    EditorResize {
        /// Instance handle.
        handle: PluginHandle,
        /// Logical width.
        width: f64,
        /// Logical height.
        height: f64,
    },
    /// Editor focus verb — last-write-wins, coalesced.
    EditorFocus {
        /// Instance handle.
        handle: PluginHandle,
        /// Target focus.
        focused: bool,
    },
    /// Editor focus-target verb.
    EditorFocusTarget {
        /// Instance handle.
        handle: PluginHandle,
        /// Focus target.
        target: GuiFocusTarget,
    },
    /// Editor popup verb.
    EditorPopup {
        /// Instance handle.
        handle: PluginHandle,
        /// Popup kind.
        kind: GuiPopupKind,
        /// Open or close.
        open: bool,
    },
    /// Wire key event — the UI-stop trigger path.
    EditorKey {
        /// Instance handle.
        handle: PluginHandle,
        /// Key event payload.
        key: GuiKeyEvent,
    },
    /// Editor close + session end.
    EditorClose {
        /// Instance handle.
        handle: PluginHandle,
    },
    /// Lifecycle-state query.
    Lifecycle {
        /// Instance handle.
        handle: PluginHandle,
    },
    /// Negotiated GUI capability bits query.
    NegotiatedGuiCapabilities {
        /// Instance handle.
        handle: PluginHandle,
    },
    /// Host-owned safe child termination.
    KillChild {
        /// Instance handle.
        handle: PluginHandle,
    },
    /// Audio submit/completion counter snapshot for fault-attribution
    /// handshakes.
    AudioCounters {
        /// Instance handle.
        handle: PluginHandle,
    },
    /// Bounded worker-side failure wait — drains notifications and polls
    /// lifecycle inside the dispatcher thread so the orchestrator never
    /// loops inside the host object.
    WaitFailed {
        /// Instance handle.
        handle: PluginHandle,
        /// Bounded wait budget in milliseconds.
        timeout_ms: u64,
    },
    /// B3: register one instance with the independent supervisor and its
    /// pre-failure checkpoint. The supervisor lives on this same worker
    /// thread, so `poll` remains the host notification drain owner.
    B3Watch {
        /// Instance handle to watch.
        handle: PluginHandle,
        /// Bounded restart policy.
        restart_policy: RestartPolicy,
        /// Recovery replay declaration.
        recipe: RestartRecipe,
        /// Independent responsiveness policy.
        policy: Box<ResponsivenessPolicy>,
        /// Bounded post-detection detach/retirement window.
        detach_window: Duration,
        /// Pre-failure `SaveState` bytes.
        checkpoint: Vec<u8>,
    },
    /// Fixed fixture-only B3 command. Release the dispatcher after writing
    /// the request; the supervisor must be able to poll during the pause.
    B3StartFixturePause { id: SupervisedId },
    /// B3: retire the logical watch before deliberate teardown so an
    /// intentional destroy cannot be mistaken for an unexpected death.
    B3Unwatch {
        /// Stable supervised entry.
        id: SupervisedId,
    },
    /// B3: execute one instance command through the supervisor operation
    /// gate instead of bypassing it through `PluginHost::execute`.
    B3MonitoredHost {
        /// Stable supervised entry.
        id: SupervisedId,
        /// Instance command to admit or reject.
        command: HostCommand,
    },
    /// B3: drive caller-owned supervisor polls inside the non-RT worker.
    B3Drive {
        /// Stable supervised entry.
        id: SupervisedId,
        /// Maximum drive wall-clock budget in milliseconds.
        budget_ms: u64,
        /// Return as soon as the operation gate becomes restricted.
        stop_on_restricted: bool,
    },
    /// One raw Win32 dangerous-family operation through the adapter.
    Win32(Win32DangerousOp),
    /// Disposable-window selftest of the whole dangerous family,
    /// executed entirely on the dispatcher thread.
    Win32AdapterSelfTest,
}

/// The raw Win32 dangerous-operation family the B2 experiment routes
/// through the dispatcher. Integer-cast handles only — the same boundary
/// convention as `win32.rs`.
pub(crate) enum Win32DangerousOp {
    /// `SetForegroundWindow` activation.
    SetForeground {
        /// Target window.
        hwnd: u64,
    },
    /// `ShowWindow` visibility.
    Show {
        /// Target window.
        hwnd: u64,
        /// `SW_*` command.
        cmd: i32,
    },
    /// `SetFocus` focus mutation.
    SetFocus {
        /// Target window.
        hwnd: u64,
    },
    /// `SetParent` reparenting.
    SetParent {
        /// Child window.
        hwnd: u64,
        /// New parent (`0` detaches to no parent).
        parent: u64,
    },
    /// `SetWindowPos` placement/Z-order.
    SetWindowPos {
        /// Target window.
        hwnd: u64,
        /// Z-order anchor (`0` = top, `1` = bottom, `u64::MAX` = topmost).
        after: u64,
        /// X position.
        x: i32,
        /// Y position.
        y: i32,
        /// Width.
        cx: i32,
        /// Height.
        cy: i32,
        /// `SWP_*` flags.
        flags: u32,
    },
    /// `DestroyWindow` teardown — valid only for windows the executing
    /// thread itself created, which is the thread-affinity point.
    Destroy {
        /// Target window.
        hwnd: u64,
    },
}

/// Operation outputs that cross back to the orchestrator.
pub(crate) enum B2Output {
    /// Control-plane host reply passthrough.
    Host(Result<HostReply, HostError>),
    /// Instantiation outcome.
    Instantiate(Result<B2Instantiation, String>),
    /// Endpoint preparation outcome.
    Endpoint(Result<PluginEndpoint, HostError>),
    /// Editor verb outcome — `Ok` carries capability/status detail.
    Editor(Result<String, B2EditorError>),
    /// Lifecycle state rendered as debug text (`None` = slot gone).
    Lifecycle(Option<String>),
    /// Capability bits outcome.
    Capabilities(Result<u32, HostError>),
    /// Win32 adapter operation evidence.
    Win32(Value),
    /// Unit outcome for void verbs.
    Unit(Result<(), HostError>),
    /// Audio counter snapshot (`None` = unavailable for the handle).
    AudioCounters(Option<ruviform_plugin_host::AudioCounterSnapshot>),
    /// Failure-wait outcome in the `wait_failed_l1` evidence shape.
    WaitFailed(Value),
    /// B3 supervised-watch outcome.
    B3Watch(Result<SupervisedId, String>),
    /// B3 watch-removal outcome: the live or lingering handle now owned by the caller.
    B3Unwatch(Option<PluginHandle>),
    /// B3 operation-gated host-command outcome.
    B3MonitoredHost(Result<HostReply, MonitoredCommandError>),
    /// B3 supervisor-drive evidence.
    B3Drive(B3DriveReport),
}

/// Worker-side evidence from one bounded B3 supervision drive.
pub(crate) struct B3DriveReport {
    /// Events drained by `Supervisor::poll` in drive order.
    pub events: Vec<SupervisionEvent>,
    /// Number of poll ticks executed.
    pub polls: u32,
    /// Wall-clock drive duration.
    pub elapsed_ms: f64,
    /// Time of the worker's actual final poll, not receipt on the caller.
    pub observed_unix_ms: u64,
    /// Final operation gate.
    pub gate: Option<OperationGate>,
    /// Final typed health status.
    pub health: Option<HealthStatus>,
    /// Final current handle for the logical entry.
    pub current_handle: Option<PluginHandle>,
    /// The drive stopped because the restricted gate appeared.
    pub stopped_on_restricted: bool,
    /// The drive stopped because a finite recovery outcome appeared.
    pub stopped_on_terminal: bool,
}

fn handle_key(handle: PluginHandle) -> u64 {
    (u64::from(handle.slot()) << 16) | u64::from(handle.generation())
}

impl Coalesce for B2Op {
    fn coalesce_key(&self) -> Option<u64> {
        match self {
            Self::EditorResize { handle, .. } => Some((1_u64 << 48) | handle_key(*handle)),
            Self::EditorVisibility { handle, .. } => Some((2_u64 << 48) | handle_key(*handle)),
            Self::EditorFocus { handle, .. } => Some((3_u64 << 48) | handle_key(*handle)),
            _ => None,
        }
    }

    fn priority(&self) -> u8 {
        match self {
            Self::Instantiate { .. }
            | Self::Host(_)
            | Self::PrepareEndpoint { .. }
            | Self::Lifecycle { .. }
            | Self::NegotiatedGuiCapabilities { .. }
            | Self::KillChild { .. }
            | Self::AudioCounters { .. }
            | Self::WaitFailed { .. }
            | Self::B3StartFixturePause { .. }
            | Self::B3Watch { .. }
            | Self::B3Unwatch { .. }
            | Self::B3MonitoredHost { .. }
            | Self::B3Drive { .. } => 10,
            Self::EditorOpen { .. }
            | Self::EditorVisibility { .. }
            | Self::EditorResize { .. }
            | Self::EditorFocus { .. }
            | Self::EditorFocusTarget { .. }
            | Self::EditorPopup { .. }
            | Self::EditorKey { .. }
            | Self::EditorClose { .. }
            | Self::Win32(_)
            | Self::Win32AdapterSelfTest => 0,
        }
    }
}

/// Worker-thread backend: owns the `!Send` host object graph plus the
/// editor-session table. Constructed by the dispatcher factory inside
/// the worker thread; never crosses a thread boundary.
pub(crate) struct B2HostBackend {
    host: PluginHost,
    registration_error: Option<String>,
    sessions: PluginEditorSessions,
    sessions_by_handle: BTreeMap<(u32, u16), PluginEditorSessionId>,
    supervisor: Option<Supervisor>,
    abi: &'static str,
    b0_abi_selector: bool,
}

impl B2HostBackend {
    /// Builds the backend. Runs inside the dispatcher thread — the host
    /// object graph is born there.
    pub(crate) fn new(config: B2BackendConfig) -> Self {
        let abi = config.abi;
        let mut host = PluginHost::new();
        let mut spec = config.spec;
        spec.isolation = OutOfProcessIsolation::Dedicated;
        spec.command_timeout = config.command_timeout;
        let registration_error = host
            .register_out_of_process(spec)
            .err()
            .map(|error| format!("register_out_of_process: {error}"));
        Self {
            host,
            registration_error,
            sessions: PluginEditorSessions::new(),
            sessions_by_handle: BTreeMap::new(),
            supervisor: None,
            abi,
            b0_abi_selector: config.b0_abi_selector,
        }
    }

    fn registered(&self) -> Result<(), String> {
        match &self.registration_error {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    fn session_for(
        &mut self,
        handle: PluginHandle,
    ) -> Result<PluginEditorSessionId, B2EditorError> {
        let key = (handle.slot(), handle.generation());
        if let Some(id) = self.sessions_by_handle.get(&key)
            && self.sessions.session_mut(*id).is_some()
        {
            return Ok(*id);
        }
        let id = self
            .sessions
            .begin_session(handle)
            .map_err(|error| B2EditorError {
                detail: format!("begin_session: {error:?}"),
                unsupported: false,
            })?;
        self.sessions_by_handle.insert(key, id);
        Ok(id)
    }

    fn with_editor_session<T>(
        &mut self,
        handle: PluginHandle,
        verb: impl FnOnce(
            &mut ruviform_plugin_host::PluginEditorSession,
            &mut L1EditorOps<'_>,
        ) -> Result<T, ruviform_plugin_host::EditorSessionError>,
    ) -> Result<String, B2EditorError>
    where
        T: std::fmt::Debug,
    {
        if let Err(error) = self.registered() {
            return Err(B2EditorError {
                detail: error,
                unsupported: false,
            });
        }
        let session_id = self.session_for(handle)?;
        let host = &mut self.host;
        let sessions = &mut self.sessions;
        let Some(session) = sessions.session_mut(session_id) else {
            return Err(B2EditorError {
                detail: "editor session vanished".to_string(),
                unsupported: false,
            });
        };
        let mut ops = L1EditorOps::new(host, handle);
        verb(session, &mut ops).map_or_else(
            |error| {
                Err(B2EditorError {
                    unsupported: matches!(
                        error,
                        ruviform_plugin_host::EditorSessionError::Ops(EditorOpError::Unsupported)
                    ),
                    detail: format!("{error:?}"),
                })
            },
            |value| Ok(format!("{value:?}")),
        )
    }

    fn editor_open(
        &mut self,
        handle: PluginHandle,
        lease_raw: u64,
        parent_token: u64,
        width: f64,
        height: f64,
    ) -> Result<String, B2EditorError> {
        if let Err(error) = self.registered() {
            return Err(B2EditorError {
                detail: error,
                unsupported: false,
            });
        }
        let session_id = self.session_for(handle)?;
        let host = &mut self.host;
        let sessions = &mut self.sessions;
        let Some(session) = sessions.session_mut(session_id) else {
            return Err(B2EditorError {
                detail: "editor session vanished before open".to_string(),
                unsupported: false,
            });
        };
        // The orchestrator already redeemed this exact lease through the
        // real GPUI lease ledger at slot-lease time — a bounded ledger
        // lookup, not a dangerous GUI op. This redeemer accepts only that
        // exact live lease payload; anything else is the stale/forged
        // rejection the production seam requires.
        let redeemer = Box::new(move |session_lease: &ParentSlotLease| {
            if session_lease.raw() == lease_raw {
                Ok(ParentLease::new(
                    SlotLease::new(session_lease.raw()).seq(),
                    parent_token,
                ))
            } else {
                Err(EditorOpError::LeaseRejected)
            }
        });
        let mut ops = L1EditorOps::with_redeemer(host, handle, redeemer);
        session
            .open(
                &mut ops,
                &ParentSlotLease::new(lease_raw),
                EditorSize { width, height },
                AttachMode::Docked,
            )
            .map_or_else(
                |error| {
                    Err(B2EditorError {
                        unsupported: matches!(
                            error,
                            ruviform_plugin_host::EditorSessionError::Ops(
                                EditorOpError::Unsupported
                            )
                        ),
                        detail: format!("{error:?}"),
                    })
                },
                |capabilities| Ok(format!("{capabilities:?}")),
            )
    }

    fn editor_close(&mut self, handle: PluginHandle) -> String {
        let key = (handle.slot(), handle.generation());
        let Some(session_id) = self.sessions_by_handle.get(&key).copied() else {
            return "no-session".to_string();
        };
        let host = &mut self.host;
        let sessions = &mut self.sessions;
        let close = sessions.session_mut(session_id).map(|session| {
            let mut ops = L1EditorOps::new(host, session.instance());
            session.close(&mut ops)
        });
        let end = sessions.end_session(session_id);
        self.sessions_by_handle.remove(&key);
        json!({
            "close": close.map(|result| match result {
                Ok(()) => "ok",
                Err(_) => "error",
            }),
            "end_session": match end {
                Ok(()) => "ok".to_string(),
                Err(error) => format!("error: {error:?}"),
            },
        })
        .to_string()
    }

    fn instantiate(
        &mut self,
        plugin_id: &str,
        runner_file: &str,
        spawn_env: &[(String, String)],
    ) -> Result<B2Instantiation, String> {
        self.registered()?;
        // SAFETY-scoped env mutation: the dispatcher executes operations
        // strictly serially on this one worker thread, and no other lane
        // code mutates these variables, so the mutation window covers
        // only this synchronous spawn — the same invariant
        // `with_spawn_env` documents for the orchestrator-driven arms.
        let previous: Vec<Option<String>> = spawn_env
            .iter()
            .map(|(key, _)| env::var(key).ok())
            .collect();
        for (key, value) in spawn_env {
            unsafe { env::set_var(key, value) };
        }
        let result = (|| {
            let before = win32::fixture_runners_named(runner_file)?;
            let reply = self
                .host
                .execute(HostCommand::Instantiate {
                    plugin_id: plugin_id.to_string(),
                })
                .map_err(|e| format!("Instantiate: {e}"))?;
            let HostReply::Instantiated { handle } = reply else {
                return Err(format!("Instantiate replied {reply:?}"));
            };
            let after = win32::fixture_runners_named(runner_file)?;
            let mut new: Vec<u32> = after
                .into_iter()
                .filter(|pid| !before.contains(pid))
                .collect();
            let child_pid = if new.len() == 1 { new.pop() } else { None };
            Ok(B2Instantiation { handle, child_pid })
        })();
        for ((key, _), previous) in spawn_env.iter().zip(previous) {
            unsafe {
                if let Some(value) = previous {
                    env::set_var(key, value);
                } else {
                    env::remove_var(key);
                }
            }
        }
        result
    }

    fn b3_watch(
        &mut self,
        handle: PluginHandle,
        restart_policy: RestartPolicy,
        recipe: RestartRecipe,
        policy: ResponsivenessPolicy,
        detach_window: Duration,
        checkpoint: Vec<u8>,
    ) -> Result<SupervisedId, String> {
        self.registered()?;
        if self.supervisor.is_none() {
            self.supervisor = Some(
                Supervisor::new(restart_policy)
                    .map_err(|error| format!("Supervisor::new: {error}"))?,
            );
        }
        let supervisor = self
            .supervisor
            .as_mut()
            .expect("supervisor initialized above");
        let id = supervisor
            .watch_with_monitor_and_detach_window(
                &mut self.host,
                handle,
                recipe,
                policy,
                detach_window,
            )
            .map_err(|error| format!("watch_with_monitor_and_detach_window: {error}"))?;
        supervisor
            .set_checkpoint(id, checkpoint)
            .map_err(|error| format!("set_checkpoint: {error}"))?;
        Ok(id)
    }

    fn b3_unwatch(&mut self, id: SupervisedId) -> Option<PluginHandle> {
        self.supervisor
            .as_mut()
            .and_then(|supervisor| supervisor.unwatch(id))
    }

    fn b3_monitored_host(
        &mut self,
        id: SupervisedId,
        command: HostCommand,
    ) -> Result<HostReply, MonitoredCommandError> {
        let Some(supervisor) = self.supervisor.as_mut() else {
            return Err(MonitoredCommandError::NotWatched);
        };
        supervisor.execute_monitored(&mut self.host, id, command)
    }

    fn b3_drive(
        &mut self,
        id: SupervisedId,
        budget_ms: u64,
        stop_on_restricted: bool,
    ) -> B3DriveReport {
        let started = Instant::now();
        let deadline = started + Duration::from_millis(budget_ms);
        let mut events = Vec::new();
        let mut polls = 0_u32;
        let mut stopped_on_restricted = false;
        let mut stopped_on_terminal = false;
        loop {
            let terminal = if let Some(supervisor) = self.supervisor.as_mut() {
                polls += 1;
                // Restart replay spawns the child runner synchronously inside
                // `poll`. Only the explicit B0 test runner consumes the ABI
                // selector; production artifact runners stay free of that
                // test-runner-only variable. Fault-injection variables
                // intentionally stay absent so a reminted instance starts clean.
                let key = "RVF_B0_PLUGIN_ABI";
                let previous = self.b0_abi_selector.then(|| {
                    let previous = env::var(key).ok();
                    unsafe { env::set_var(key, self.abi) };
                    previous
                });
                let batch = supervisor.poll(&mut self.host, Instant::now());
                if let Some(previous) = previous {
                    unsafe {
                        if let Some(value) = previous {
                            env::set_var(key, value);
                        } else {
                            env::remove_var(key);
                        }
                    }
                }
                let terminal = batch.iter().any(|event| {
                    matches!(
                        event,
                        SupervisionEvent::Restarted { .. }
                            | SupervisionEvent::GaveUp { .. }
                            | SupervisionEvent::RecoveryFailed { .. }
                    )
                });
                events.extend(batch);
                terminal
            } else {
                false
            };
            let restricted = self
                .supervisor
                .as_ref()
                .and_then(|supervisor| supervisor.operation_gate(id))
                == Some(OperationGate::Restricted);
            // A poll that already reports a terminal transition cannot prove
            // that a restriction was ever observed before termination.
            if terminal {
                stopped_on_terminal = true;
                break;
            }
            if stop_on_restricted && restricted {
                stopped_on_restricted = true;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let (gate, health, current_handle) =
            self.supervisor
                .as_ref()
                .map_or((None, None, None), |supervisor| {
                    (
                        supervisor.operation_gate(id),
                        supervisor.health_status(id),
                        supervisor.current_handle(id),
                    )
                });
        B3DriveReport {
            events,
            polls,
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            observed_unix_ms: crate::b0::b3_observation_ms(),
            gate,
            health,
            current_handle,
            stopped_on_restricted,
            stopped_on_terminal,
        }
    }

    fn wait_failed(&mut self, handle: PluginHandle, timeout_ms: u64) -> Value {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let mut notifications = Vec::new();
        let target_handle = format!("{handle:?}");
        loop {
            for notification in self.drain_notifications() {
                let target = notification["handle"].as_str() == Some(target_handle.as_str());
                let is_failure = notification["kind"].as_str() == Some("InstanceFailed");
                notifications.push(json!({
                    "handle": notification["handle"],
                    "target": target && is_failure,
                    "exit": notification["exit"],
                    "cause": notification["cause"],
                }));
                if target && is_failure {
                    return json!({"failed": true, "notifications": notifications});
                }
            }
            if matches!(
                self.host.lifecycle_state(handle),
                Some(ruviform_plugin_core::LifecycleState::Failed)
            ) {
                return json!({"failed": true, "notifications": notifications, "lifecycle": "Failed"});
            }
            if Instant::now() >= deadline {
                return json!({
                    "failed": false,
                    "notifications": notifications,
                    "lifecycle": self.host.lifecycle_state(handle).map(|s| format!("{s:?}")),
                });
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn drain_notifications(&mut self) -> Vec<Value> {
        let mut out = Vec::new();
        while let Some(notification) = self.host.try_recv_notification() {
            match notification {
                HostNotification::InstanceFailed {
                    handle,
                    exit,
                    cause,
                    ..
                } => out.push(json!({
                    "kind": "InstanceFailed",
                    "handle": format!("{handle:?}"),
                    "exit": format!("{exit:?}"),
                    "cause": format!("{cause:?}"),
                })),
                other => out.push(json!({
                    "kind": format!("{other:?}"),
                })),
            }
        }
        out
    }
}

fn win32_op_evidence(op: &Win32DangerousOp) -> Value {
    let start = Instant::now();
    let tid = win32::current_thread_id();
    let detail = match op {
        Win32DangerousOp::SetForeground { hwnd } => {
            json!({"op": "SetForegroundWindow", "hwnd": hwnd, "bool": win32::set_foreground_window(*hwnd)})
        }
        Win32DangerousOp::Show { hwnd, cmd } => {
            json!({"op": "ShowWindow", "hwnd": hwnd, "cmd": cmd, "bool": win32::show_window(*hwnd, *cmd)})
        }
        Win32DangerousOp::SetFocus { hwnd } => {
            let (previous, error) = win32::set_focus(*hwnd);
            json!({"op": "SetFocus", "hwnd": hwnd, "previous_focus": previous, "last_error": error, "bool": previous != 0 || error == 0})
        }
        Win32DangerousOp::SetParent { hwnd, parent } => {
            let (previous, error) = win32::set_parent(*hwnd, *parent);
            json!({"op": "SetParent", "hwnd": hwnd, "parent": parent, "previous_parent": previous, "last_error": error, "bool": previous != 0 || error == 0})
        }
        Win32DangerousOp::SetWindowPos {
            hwnd,
            after,
            x,
            y,
            cx,
            cy,
            flags,
        } => {
            let result = win32::set_window_pos(*hwnd, *x, *y, *cx, *cy, *flags, *after);
            json!({"op": "SetWindowPos", "hwnd": hwnd, "after": after, "x": x, "y": y, "cx": cx, "cy": cy, "flags": flags, "bool": result.is_ok(), "error": result.err()})
        }
        Win32DangerousOp::Destroy { hwnd } => {
            json!({"op": "DestroyWindow", "hwnd": hwnd, "bool": win32::destroy_window(*hwnd)})
        }
    };
    json!({
        "executing_tid": tid,
        "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
        "detail": detail,
    })
}

unsafe extern "system" fn b2_selftest_wndproc(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    // SAFETY: pure passthrough for a disposable test window.
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

/// Runs the whole dangerous-operation family against disposable windows
/// created on — and therefore owned by — the dispatcher thread. This is
/// the positive adapter control: every operation that B0/B1 proved
/// dangerous on the host UI thread is executed here with trivially
/// correct thread affinity.
fn win32_adapter_selftest() -> Value {
    let worker_tid = win32::current_thread_id();
    let mut steps = Vec::new();
    let created = (|| {
        // SAFETY: `b2_selftest_wndproc` is a valid passthrough wndproc;
        // both windows are destroyed below on this same thread.
        let owner = unsafe {
            win32::DockWindow::create(
                "RvfB2AdapterOwner",
                "rvf-b2-adapter-owner",
                720,
                420,
                160,
                100,
                b2_selftest_wndproc,
            )
        }?;
        let child = unsafe {
            win32::DockWindow::create(
                "RvfB2AdapterChild",
                "rvf-b2-adapter-child",
                760,
                460,
                120,
                80,
                b2_selftest_wndproc,
            )
        }?;
        Ok::<(win32::DockWindow, win32::DockWindow), String>((owner, child))
    })();
    let (owner, child) = match created {
        Ok(pair) => pair,
        Err(error) => {
            return json!({
                "ok": false,
                "error": format!("disposable window creation: {error}"),
                "executing_tid": worker_tid,
            });
        }
    };
    win32::pump_messages();
    let owner_hwnd = owner.hwnd;
    let child_hwnd = child.hwnd;
    for op in [
        Win32DangerousOp::Show {
            hwnd: owner_hwnd,
            cmd: win32::SHOW_SHOW,
        },
        Win32DangerousOp::SetWindowPos {
            hwnd: owner_hwnd,
            after: 0,
            x: 720,
            y: 420,
            cx: 0,
            cy: 0,
            flags: win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        },
        Win32DangerousOp::SetParent {
            hwnd: child_hwnd,
            parent: owner_hwnd,
        },
        Win32DangerousOp::SetFocus { hwnd: child_hwnd },
        Win32DangerousOp::SetForeground { hwnd: owner_hwnd },
        Win32DangerousOp::SetParent {
            hwnd: child_hwnd,
            parent: 0,
        },
        Win32DangerousOp::Destroy { hwnd: child_hwnd },
    ] {
        steps.push(win32_op_evidence(&op));
        win32::pump_messages();
    }
    let child_destroyed = !win32::is_window(child_hwnd);
    let owner_destroyed_directly = win32::destroy_window(owner_hwnd);
    win32::pump_messages();
    drop((owner, child));
    json!({
        "ok": true,
        "executing_tid": worker_tid,
        "thread_affinity_rule": "every window touched here was created on this same dispatcher thread, so DestroyWindow/SetFocus/SetParent affinity is satisfied by construction — the architectural property the host main/UI thread cannot offer",
        "owner_hwnd": owner_hwnd,
        "child_hwnd": child_hwnd,
        "steps": steps,
        "child_destroyed": child_destroyed,
        "owner_destroyed": owner_destroyed_directly && !win32::is_window(owner_hwnd),
    })
}

impl Execute<B2Op> for B2HostBackend {
    type Output = B2Output;

    #[expect(clippy::too_many_lines)]
    fn execute(&mut self, op: B2Op) -> B2Output {
        match op {
            B2Op::Instantiate {
                plugin_id,
                runner_file,
                spawn_env,
            } => B2Output::Instantiate(self.instantiate(&plugin_id, &runner_file, &spawn_env)),
            // No registration gate here: a failed registration makes
            // every command fail naturally through the host's own error
            // vocabulary, which is the honest evidence shape.
            B2Op::Host(command) => B2Output::Host(self.host.execute(command)),
            B2Op::PrepareEndpoint { handle, bounds } => {
                B2Output::Endpoint(self.host.prepare_endpoint(handle, bounds))
            }
            B2Op::EditorOpen {
                handle,
                lease_raw,
                parent_token,
                width,
                height,
            } => B2Output::Editor(self.editor_open(handle, lease_raw, parent_token, width, height)),
            B2Op::EditorVisibility { handle, visible } => {
                B2Output::Editor(self.with_editor_session(handle, |session, ops| {
                    session.set_visibility(ops, visible)
                }))
            }
            B2Op::EditorResize {
                handle,
                width,
                height,
            } => B2Output::Editor(self.with_editor_session(handle, |session, ops| {
                session.set_size(ops, EditorSize { width, height })
            })),
            B2Op::EditorFocus { handle, focused } => B2Output::Editor(
                self.with_editor_session(handle, |session, ops| session.set_focus(ops, focused)),
            ),
            B2Op::EditorFocusTarget { handle, target } => {
                B2Output::Editor(self.with_editor_session(handle, |session, ops| {
                    session.set_focus_target(ops, target)
                }))
            }
            B2Op::EditorPopup { handle, kind, open } => B2Output::Editor(
                self.with_editor_session(handle, |session, ops| session.set_popup(ops, kind, open)),
            ),
            B2Op::EditorKey { handle, key } => B2Output::Editor(
                self.with_editor_session(handle, |session, ops| session.send_key(ops, key)),
            ),
            B2Op::EditorClose { handle } => B2Output::Editor(Ok(self.editor_close(handle))),
            B2Op::Lifecycle { handle } => B2Output::Lifecycle(
                self.host
                    .lifecycle_state(handle)
                    .map(|state| format!("{state:?}")),
            ),
            B2Op::NegotiatedGuiCapabilities { handle } => {
                B2Output::Capabilities(self.host.negotiated_gui_capabilities(handle))
            }
            B2Op::KillChild { handle } => B2Output::Unit(self.host.kill_child(handle)),
            B2Op::AudioCounters { handle } => {
                B2Output::AudioCounters(self.host.audio_counters(handle))
            }
            B2Op::WaitFailed { handle, timeout_ms } => {
                B2Output::WaitFailed(self.wait_failed(handle, timeout_ms))
            }
            B2Op::B3Watch {
                handle,
                restart_policy,
                recipe,
                policy,
                detach_window,
                checkpoint,
            } => B2Output::B3Watch(self.b3_watch(
                handle,
                restart_policy,
                recipe,
                *policy,
                detach_window,
                checkpoint,
            )),
            B2Op::B3StartFixturePause { id } => {
                let handle = self.supervisor.as_ref().and_then(|s| s.current_handle(id));
                let result = match handle {
                    Some(handle)
                        if self
                            .sessions_by_handle
                            .contains_key(&(handle.slot(), handle.generation())) =>
                    {
                        self.host.send_gui_key_unobserved_for_test(
                            handle,
                            crate::b0::fixture_pause_key(),
                        )
                    }
                    _ => Err(HostError::InvalidHandle),
                };
                B2Output::Unit(result)
            }
            B2Op::B3Unwatch { id } => B2Output::B3Unwatch(self.b3_unwatch(id)),
            B2Op::B3MonitoredHost { id, command } => {
                B2Output::B3MonitoredHost(self.b3_monitored_host(id, command))
            }
            B2Op::B3Drive {
                id,
                budget_ms,
                stop_on_restricted,
            } => B2Output::B3Drive(self.b3_drive(id, budget_ms, stop_on_restricted)),
            B2Op::Win32(op) => B2Output::Win32(win32_op_evidence(&op)),
            B2Op::Win32AdapterSelfTest => B2Output::Win32(win32_adapter_selftest()),
        }
    }
}
