//! Owner-thread side of a docked editor. Only the wire waiter and its
//! deadline cross threads. The issuer and session remain on the UI loop.

use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;

use super::{
    AttachMode, EditorCapabilities, EditorOpError, EditorSessionError, EditorSessionState,
    EditorSize, GuiSize, HostCommand, HostError, HostReply, L1EditorOps, LifecycleState,
    ParentLease, ParentSlotLease, PluginEditorSession, PluginEditorSessionId, PluginEditorSessions,
    PluginHandle, PluginHost, SessionFailCause, Support, fail_cause, map_host_error, wire,
};
use crate::composite::GuiWire;

/// The canonical issuer for one owner window. Implement on the UI thread;
/// validate the slot generation and window ownership against the live ledger.
/// Calls must not wait for the runner, pump messages or reenter the manager.
pub trait L1GuiIssuer {
    /// Issuer-local owner generation. Change this when the window is
    /// replaced, even when the OS recycles its handle and slot numbers.
    fn owner_generation(&self) -> u64;
    /// Validate and redeem this exact lease, without consuming it.
    fn redeem(&self, lease: &ParentSlotLease) -> Result<ParentLease, EditorOpError>;
    /// Revoke presentation and new redemptions, retaining the resource
    /// until the runner has detached or its loss has been established.
    /// Address only the original generation, never a recycled slot.
    fn revoke(&self, generation: u64, lease: &ParentSlotLease);
    /// Finish retirement through the issuer, never by destroying a raw handle.
    /// Report forced cleanup or loss as an error, not a successful detach.
    /// Errors retain the reservation for retry unless completion is confirmed.
    fn retire(
        &self,
        generation: u64,
        lease: &ParentSlotLease,
        reason: L1GuiRetirement,
    ) -> Result<(), EditorOpError>;

    /// Called immediately after `retire` returns an error. Without side effects,
    /// confirm only authoritative completion of this exact original retirement.
    /// Neither the error kind, a stale ACK, elapsed time, a vanished window nor
    /// a recycled slot proves completion. Confirmation preserves the error.
    fn retirement_confirmed_after_error(
        &self,
        _generation: u64,
        _lease: &ParentSlotLease,
        _reason: L1GuiRetirement,
        _error: EditorOpError,
    ) -> bool {
        false
    }
}

/// Evidence available to the issuer when releasing its resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum L1GuiRetirement {
    /// The runner acknowledged Close.
    Detached,
    /// No editor was opened.
    Unused,
    /// The runner or mint failed; no detach acknowledgement is implied.
    HostLost,
}

/// Non-RT commands on the selected docked instance.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum L1GuiOp {
    /// Attach to the bound issuer's parent.
    OpenDocked(EditorSize),
    /// Change the editor size.
    Resize(EditorSize),
    /// Request keyboard focus or release.
    Focus(bool),
    /// Change visibility.
    Visibility(bool),
    /// Close and retire the parent.
    Close,
}

/// One final verdict, never an enqueue acknowledgement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum L1GuiOutcome {
    /// Attached with these actual narrowed capabilities.
    Opened(EditorCapabilities),
    /// The runner acknowledged adapter application. Resize may negotiate
    /// constraints. Focus confirms hook delivery. Observe actual pixel
    /// extent and OS focus separately. Showing may recreate a native child.
    Applied,
    /// The caller cancelled the operation. See `L1GuiReceipt::retirement`
    /// for the issuer's separate cleanup result.
    Cancelled,
    /// The initiating wire command exceeded its deadline.
    Timeout,
    /// A typed refusal or loss.
    Failed(EditorOpError),
}

/// Terminal operation receipt. Only a confirmed close reports Detached.
#[derive(Debug)]
#[non_exhaustive]
pub struct L1GuiReceipt {
    binding: Weak<()>,
    ticket: Weak<()>,
    /// Actual selected route. Floating fallback is never implicit.
    pub mode: AttachMode,
    /// Capabilities proved by the corresponding open, when available.
    pub capabilities: Option<EditorCapabilities>,
    /// Exact public instance mint.
    pub instance: PluginHandle,
    /// Session generation.
    pub session: PluginEditorSessionId,
    /// Session-local operation sequence.
    pub request: u64,
    /// The original operation, including requested size or state.
    pub operation: L1GuiOp,
    /// Terminal operation result.
    pub outcome: L1GuiOutcome,
    /// Actual issuer result, absent if retirement was not attempted.
    /// A confirmed forced retirement still reports the original error.
    pub retirement: Option<Result<L1GuiRetirement, EditorOpError>>,
}

impl L1GuiReceipt {
    /// Compare the private host/issuer/session binding, not numeric IDs.
    #[must_use]
    pub fn belongs_to(&self, target: &L1GuiSession) -> bool {
        self.binding.ptr_eq(&Rc::downgrade(&target.key))
    }

    /// Match the original submission, including when a compensating Close
    /// settled it. A retry of the same operation has a distinct ticket.
    #[must_use]
    pub fn completes(&self, ticket: &L1GuiTicket) -> bool {
        self.ticket.ptr_eq(&Rc::downgrade(&ticket.key))
    }
}

/// Owner-local binding. Equal numeric handles on another host are not equal mints.
#[derive(Debug)]
pub struct L1GuiSession {
    id: PluginEditorSessionId,
    run: u64,
    key: Rc<()>,
}

impl L1GuiSession {
    /// For read-only session inspection.
    #[must_use]
    pub fn id(&self) -> PluginEditorSessionId {
        self.id
    }
}

/// A one-shot UI ticket. Dropping it abandons the result, not the waiter.
/// Continue calling `drive_l1_gui` on the owner until cleanup settles.
#[derive(Debug)]
#[must_use]
pub struct L1GuiTicket {
    id: PluginEditorSessionId,
    run: u64,
    key: Rc<()>,
}

struct Flight {
    op: L1GuiOp,
    request: u64,
    ticket: Weak<()>,
    wire: GuiWire,
    abort: Option<L1GuiOutcome>,
    compensating: bool,
}

pub(super) struct Binding {
    cleanup: Weak<CleanupQueue>,
    pub(super) instance: PluginHandle,
    pub(super) run: u64,
    key: Weak<()>,
    busy: Arc<AtomicBool>,
    issuer: Rc<dyn L1GuiIssuer>,
    owner_generation: u64,
    lease: ParentSlotLease,
    parent: ParentLease,
    mechanisms: EditorCapabilities,
    opened: Option<EditorCapabilities>,
    open_uncertain: bool,
    flight: Option<Flight>,
    revoked: bool,
    // Unlike a caller's explicit Close, cleanup survives a rejected or
    // unsent Close even if the session handle itself is still held.
    owner_cleanup: bool,
    retirement_due: Option<L1GuiRetirement>,
}

type CleanupQueue = RefCell<Vec<(Binding, PluginEditorSession)>>;

#[derive(Default)]
pub(crate) struct Cleanup(Rc<CleanupQueue>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        for (mut binding, _) in self.0.take() {
            let reason = binding.retirement_due.unwrap_or(L1GuiRetirement::HostLost);
            let _ = binding.retire(reason);
        }
    }
}

impl Drop for PluginEditorSessions {
    fn drop(&mut self) {
        // The manager may disappear before its host. Transfer the exact
        // waiter and issuer, not just a best-effort fire-and-forget Close.
        for (id, mut binding) in self.gui.drain() {
            binding.abort(L1GuiOutcome::Cancelled);
            if let Some(queue) = binding.cleanup.upgrade()
                && let Some(session) = self.sessions.remove(&id)
            {
                queue.borrow_mut().push((binding, session));
            } else {
                let reason = binding.retirement_due.unwrap_or(L1GuiRetirement::HostLost);
                let _ = binding.retire(reason);
            }
        }
    }
}

impl PluginHost {
    /// Drive cleanup after a GUI manager was dropped. Call on the owner
    /// thread each turn until zero reservations remain. No waiting or reaping.
    pub fn drive_abandoned_l1_gui(&mut self) -> usize {
        let mut pending = self.gui_cleanup.0.take();
        pending.retain_mut(|(binding, session)| {
            if let Some(reason) = binding.retirement_due {
                return !binding.retire_for_cleanup(reason);
            }
            if binding.flight.is_some() {
                let result = binding.step(self, session);
                return !binding.finished_retirement(&result);
            }
            if self
                .lifecycle_state(binding.instance)
                .is_none_or(|s| matches!(s, LifecycleState::Destroyed | LifecycleState::Failed))
            {
                return self.gui_exit_pending(binding.instance)
                    || !binding.retire_for_cleanup(L1GuiRetirement::HostLost);
            }
            if !binding.needs_close() {
                return !binding.retire_for_cleanup(L1GuiRetirement::Unused);
            }
            let _ = binding.submit(self, session, L1GuiOp::Close, Weak::new());
            true
        });
        let mut queue = self.gui_cleanup.0.borrow_mut();
        queue.append(&mut pending);
        queue.len()
    }
}

impl fmt::Debug for Binding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Binding")
            .field("instance", &self.instance)
            .finish_non_exhaustive()
    }
}

fn size(value: EditorSize) -> Result<GuiSize, EditorSessionError> {
    if !value.width.is_finite()
        || !value.height.is_finite()
        || value.width < 0.0
        || value.height < 0.0
    {
        return Err(EditorSessionError::InvalidValue);
    }
    Ok(GuiSize {
        width: value.width,
        height: value.height,
    })
}

impl Binding {
    fn needs_close(&self) -> bool {
        self.opened.is_some() || self.open_uncertain
    }

    fn validate(&self) -> Result<(), EditorOpError> {
        if self.revoked
            || self.issuer.owner_generation() != self.owner_generation
            || self.issuer.redeem(&self.lease)? != self.parent
        {
            return Err(EditorOpError::LeaseRejected);
        }
        Ok(())
    }

    fn revoke(&mut self) {
        if !self.revoked {
            self.revoked = true;
            self.issuer.revoke(self.owner_generation, &self.lease);
        }
    }

    fn retire(&mut self, reason: L1GuiRetirement) -> Result<L1GuiRetirement, EditorOpError> {
        self.revoke();
        self.retirement_due = Some(reason);
        let result = self
            .issuer
            .retire(self.owner_generation, &self.lease, reason);
        if result.is_ok()
            || result.is_err_and(|error| {
                self.issuer.retirement_confirmed_after_error(
                    self.owner_generation,
                    &self.lease,
                    reason,
                    error,
                )
            })
        {
            self.retirement_due = None;
        }
        result.map(|()| reason)
    }

    fn finished_retirement(&self, result: &Poll<L1GuiReceipt>) -> bool {
        self.retirement_due.is_none() && matches!(result, Poll::Ready(r) if r.retirement.is_some())
    }

    fn retire_for_cleanup(&mut self, reason: L1GuiRetirement) -> bool {
        let _ = self.retire(reason);
        self.retirement_due.is_none()
    }

    fn command(&self, op: L1GuiOp) -> Result<HostCommand, EditorSessionError> {
        let handle = self.instance;
        let caps = self.opened.unwrap_or_default();
        match op {
            L1GuiOp::OpenDocked(value) if !self.needs_close() => Ok(HostCommand::OpenGuiWithMode {
                handle,
                mode: wire::OpenGuiMode::Docked,
                parent: self.parent,
                size: size(value)?,
            }),
            L1GuiOp::OpenDocked(_) => Err(EditorSessionError::InvalidState),
            L1GuiOp::Close => Ok(HostCommand::CloseGui { handle }),
            L1GuiOp::Resize(value) if caps.resize == Support::Supported => {
                // Both adapters round to pixels. Stay inside the common
                // signed ViewRect range rather than letting casts saturate.
                if [value.width, value.height]
                    .into_iter()
                    .any(|axis| !(1.0..=f64::from(i32::MAX)).contains(&axis.round()))
                {
                    return Err(EditorSessionError::InvalidValue);
                }
                Ok(HostCommand::SetGuiSize {
                    handle,
                    size: size(value)?,
                })
            }
            L1GuiOp::Visibility(visible) if caps.hide_show == Support::Supported => {
                Ok(HostCommand::SetGuiVisibility { handle, visible })
            }
            L1GuiOp::Focus(focused) if caps.focus == Support::Supported => {
                Ok(HostCommand::SetGuiFocus { handle, focused })
            }
            _ => Err(EditorSessionError::Ops(EditorOpError::Unsupported)),
        }
    }

    fn submit(
        &mut self,
        host: &mut PluginHost,
        session: &mut PluginEditorSession,
        op: L1GuiOp,
        ticket: Weak<()>,
    ) -> Result<(), EditorSessionError> {
        if self.retirement_due.is_some() {
            return Err(EditorSessionError::SessionBusy);
        }
        if let Some(current) = &self.flight {
            if op == L1GuiOp::Close && matches!(current.op, L1GuiOp::OpenDocked(_)) {
                self.abort(L1GuiOutcome::Cancelled);
            }
            return Err(EditorSessionError::SessionBusy);
        }
        let command = self.command(op)?;
        if op != L1GuiOp::Close {
            self.validate().map_err(EditorSessionError::Ops)?;
        }
        let request = match op {
            L1GuiOp::OpenDocked(_) => session.begin_open(AttachMode::Docked)?,
            L1GuiOp::Close if session.terminated && self.needs_close() => session.next_request(),
            L1GuiOp::Close => session.begin_close()?,
            _ if matches!(
                session.state,
                EditorSessionState::Attached { .. } | EditorSessionState::Hidden { .. }
            ) =>
            {
                session.next_request()
            }
            _ => return Err(EditorSessionError::InvalidState),
        };
        let wire = host.submit_gui(&self.busy, command).map_err(|err| {
            let error = map_host_error(err);
            if session.in_flight() {
                session.mark_failed(fail_cause(error));
            }
            EditorSessionError::Ops(error)
        })?;
        if op == L1GuiOp::Close {
            self.revoke();
        }
        self.busy.store(true, Ordering::Release);
        self.flight = Some(Flight {
            op,
            request,
            ticket,
            wire,
            abort: None,
            compensating: false,
        });
        Ok(())
    }

    fn claim_cleanup(&mut self) {
        self.owner_cleanup = true;
        self.busy.store(true, Ordering::Release);
        self.revoke();
    }

    fn abort(&mut self, outcome: L1GuiOutcome) {
        self.claim_cleanup();
        if let Some(flight) = &mut self.flight {
            flight.abort.get_or_insert(outcome);
        }
    }

    pub(super) fn terminate(&mut self, cause: SessionFailCause) {
        self.abort(match cause {
            SessionFailCause::WindowLost => L1GuiOutcome::Failed(EditorOpError::WindowLost),
            SessionFailCause::Timeout => L1GuiOutcome::Timeout,
            SessionFailCause::Cancelled => L1GuiOutcome::Cancelled,
            _ => L1GuiOutcome::Failed(EditorOpError::HostLost),
        });
    }

    fn poll_flight(
        &mut self,
        host: &mut PluginHost,
        session: &PluginEditorSession,
    ) -> Option<(Flight, Result<HostReply, HostError>)> {
        if !self.revoked && self.validate().is_err() {
            self.abort(L1GuiOutcome::Failed(EditorOpError::WindowLost));
        }
        if session.terminated {
            self.abort(L1GuiOutcome::Failed(EditorOpError::HostLost));
        }
        if host.gui_exit_pending(self.instance) {
            self.revoke();
            return None;
        }
        if self.flight.as_ref()?.ticket.strong_count() == 0 || self.key.strong_count() == 0 {
            self.abort(L1GuiOutcome::Cancelled);
        }
        let result = self.flight.as_ref()?.wire.poll(host)?;
        Some((self.flight.take()?, result))
    }

    fn step(
        &mut self,
        host: &mut PluginHost,
        session: &mut PluginEditorSession,
    ) -> Poll<L1GuiReceipt> {
        let Some((mut flight, result)) = self.poll_flight(host, session) else {
            return Poll::Pending;
        };
        let alive = host
            .lifecycle_state(self.instance)
            .is_some_and(|s| !matches!(s, LifecycleState::Destroyed | LifecycleState::Failed));
        let mut retirement = None;
        let outcome = if !alive || matches!(result, Err(HostError::CommandTimeout)) {
            let timed_out = matches!(result, Err(HostError::CommandTimeout));
            session.notify_terminated(if timed_out {
                SessionFailCause::Timeout
            } else {
                SessionFailCause::HostLost
            });
            retirement = Some(self.retire(L1GuiRetirement::HostLost));
            if timed_out {
                L1GuiOutcome::Timeout
            } else {
                L1GuiOutcome::Failed(EditorOpError::HostLost)
            }
        } else if flight.compensating || flight.op == L1GuiOp::Close {
            match result {
                Ok(HostReply::Ok) => {
                    if !session.concluded {
                        if flight.compensating {
                            session.notify_terminated(abort_cause(flight.abort));
                        } else {
                            let _ = session.complete_close(flight.request);
                        }
                    }
                    retirement = Some(self.retire(L1GuiRetirement::Detached));
                    flight.abort.unwrap_or(L1GuiOutcome::Applied)
                }
                error => {
                    let error = error.err().map_or(EditorOpError::Internal, map_host_error);
                    if !session.concluded {
                        session.mark_failed(fail_cause(error));
                    }
                    L1GuiOutcome::Failed(error)
                }
            }
        } else {
            let outcome = self.apply(session, &mut flight, result);
            if let Some(abort) = flight.abort {
                if self.needs_close() {
                    self.claim_cleanup();
                    match host.submit_gui(
                        &self.busy,
                        HostCommand::CloseGui {
                            handle: self.instance,
                        },
                    ) {
                        Ok(close) => {
                            flight.compensating = true;
                            flight.wire = close;
                            self.flight = Some(flight);
                            return Poll::Pending;
                        }
                        Err(error) => {
                            let error = map_host_error(error);
                            if !session.concluded {
                                session.mark_failed(fail_cause(error));
                            }
                            L1GuiOutcome::Failed(error)
                        }
                    }
                } else {
                    session.notify_terminated(abort_cause(flight.abort));
                    retirement = Some(self.retire(L1GuiRetirement::Unused));
                    abort
                }
            } else {
                if let (L1GuiOp::OpenDocked(_), L1GuiOutcome::Failed(error)) = (flight.op, outcome)
                    && !self.needs_close()
                {
                    session.notify_terminated(fail_cause(error));
                    retirement = Some(self.retire(L1GuiRetirement::Unused));
                }
                outcome
            }
        };
        if !self.owner_cleanup {
            self.busy.store(false, Ordering::Release);
        }
        Poll::Ready(L1GuiReceipt {
            binding: self.key.clone(),
            ticket: flight.ticket,
            mode: AttachMode::Docked,
            capabilities: self.opened,
            instance: self.instance,
            session: session.id,
            request: flight.request,
            operation: flight.op,
            outcome,
            retirement,
        })
    }

    fn apply(
        &mut self,
        session: &mut PluginEditorSession,
        flight: &mut Flight,
        result: Result<HostReply, HostError>,
    ) -> L1GuiOutcome {
        match result {
            Ok(HostReply::Opened { capabilities, .. }) => {
                let caps = L1EditorOps::narrowed(capabilities, self.mechanisms);
                self.opened = Some(caps);
                if caps.dock != Support::Supported {
                    flight
                        .abort
                        .get_or_insert(L1GuiOutcome::Failed(EditorOpError::Unsupported));
                }
                if flight.abort.is_none() && session.complete_attach(flight.request, Ok(())).is_ok()
                {
                    return L1GuiOutcome::Opened(caps);
                }
                self.revoke();
                *flight.abort.get_or_insert(L1GuiOutcome::Cancelled)
            }
            Ok(HostReply::Ok) => {
                if let L1GuiOp::Visibility(visible) = flight.op
                    && flight.abort.is_none()
                {
                    session.apply_visibility(AttachMode::Docked, visible);
                }
                L1GuiOutcome::Applied
            }
            other => {
                let error = other.err().map_or(EditorOpError::Internal, map_host_error);
                if matches!(error, EditorOpError::WindowLost | EditorOpError::Io) {
                    // A failed compensating Close must not turn an ambiguous
                    // Open into an unused lease on the next cleanup tick.
                    self.open_uncertain =
                        error == EditorOpError::Io && matches!(flight.op, L1GuiOp::OpenDocked(_));
                    self.revoke();
                    flight.abort = Some(L1GuiOutcome::Failed(error));
                } else if flight.abort.is_none() && matches!(flight.op, L1GuiOp::OpenDocked(_)) {
                    let _ = session.complete_attach(flight.request, Err(error));
                }
                L1GuiOutcome::Failed(error)
            }
        }
    }
}

fn abort_cause(abort: Option<L1GuiOutcome>) -> SessionFailCause {
    match abort {
        Some(L1GuiOutcome::Failed(error)) => fail_cause(error),
        Some(L1GuiOutcome::Timeout) => SessionFailCause::Timeout,
        _ => SessionFailCause::Cancelled,
    }
}

impl PluginEditorSessions {
    /// Reserve the exact audio mint and a live, issuer-owned dock lease.
    /// Keep the owner, issuer and host alive until close or loss is drained.
    ///
    /// On the non-RT UI owner, submit [`L1GuiOp::OpenDocked`] with
    /// [`Self::submit_l1_gui`]. Return to the event loop after each
    /// [`Poll::Pending`] from [`Self::poll_l1_gui`]. Only
    /// [`L1GuiOutcome::Opened`] supplies the editor's supported operations.
    /// Keep calling [`Self::drive_l1_gui`] each turn, including during
    /// shutdown. After Close, check [`L1GuiReceipt::retirement`] separately
    /// and use [`Self::end_session`] once cleanup finishes.
    pub fn begin_l1_session(
        &mut self,
        host: &mut PluginHost,
        instance: PluginHandle,
        issuer: Rc<dyn L1GuiIssuer>,
        lease: ParentSlotLease,
    ) -> Result<L1GuiSession, EditorSessionError> {
        let mask = host
            .negotiated_gui_capabilities(instance)
            .map_err(map_host_error)
            .map_err(EditorSessionError::Ops)?;
        let mechanisms = L1EditorOps::mechanisms(mask, true).map_err(EditorSessionError::Ops)?;
        if mechanisms.dock != Support::Supported {
            return Err(EditorSessionError::Ops(EditorOpError::Unsupported));
        }
        let owner_generation = issuer.owner_generation();
        let parent = issuer.redeem(&lease).map_err(EditorSessionError::Ops)?;
        if parent.payload() == 0 {
            return Err(EditorSessionError::Ops(EditorOpError::LeaseRejected));
        }
        let busy = Arc::new(AtomicBool::new(false));
        host.reserve_gui(instance, &busy)
            .map_err(map_host_error)
            .map_err(EditorSessionError::Ops)?;
        let id = self.begin_session(instance)?;
        let run = host.gui_run();
        let key = Rc::new(());
        self.gui.insert(
            id,
            Binding {
                cleanup: Rc::downgrade(&host.gui_cleanup.0),
                instance,
                run,
                key: Rc::downgrade(&key),
                busy,
                issuer,
                owner_generation,
                lease,
                parent,
                mechanisms,
                opened: None,
                open_uncertain: false,
                flight: None,
                revoked: false,
                owner_cleanup: false,
                retirement_due: None,
            },
        );
        Ok(L1GuiSession { id, run, key })
    }

    /// Enqueue one command without waiting for its reply. Close during
    /// creation records cancellation and returns `SessionBusy`: keep polling
    /// the original ticket through compensating close, not a second waiter.
    pub fn submit_l1_gui(
        &mut self,
        host: &mut PluginHost,
        target: &L1GuiSession,
        op: L1GuiOp,
    ) -> Result<L1GuiTicket, EditorSessionError> {
        let id = target.id;
        let binding = self
            .gui
            .get_mut(&id)
            .filter(|b| b.run == host.gui_run() && b.key.ptr_eq(&Rc::downgrade(&target.key)))
            .ok_or(EditorSessionError::StaleRequest)?;
        let session = self
            .sessions
            .get_mut(&id)
            .ok_or(EditorSessionError::UnknownSession)?;
        let key = Rc::new(());
        if let Err(error) = binding.submit(host, session, op, Rc::downgrade(&key)) {
            if binding.flight.is_none()
                && binding.retirement_due.is_none()
                && !binding.needs_close()
                && (matches!(session.state, EditorSessionState::Failed { .. })
                    || binding.validate().is_err())
            {
                let cause = match session.state {
                    EditorSessionState::Failed { cause } => cause,
                    _ => SessionFailCause::LeaseInvalid,
                };
                session.notify_terminated(cause);
                let retired = binding.retire(L1GuiRetirement::Unused);
                if binding.retirement_due.is_none() {
                    self.gui.remove(&id);
                }
                retired.map_err(EditorSessionError::Ops)?;
            }
            return Err(error);
        }
        Ok(L1GuiTicket {
            id,
            run: target.run,
            key,
        })
    }

    fn ticket_binding(
        &mut self,
        host: &PluginHost,
        ticket: &L1GuiTicket,
    ) -> Result<&mut Binding, EditorSessionError> {
        self.gui
            .get_mut(&ticket.id)
            .filter(|b| {
                ticket.run == host.gui_run()
                    && b.run == ticket.run
                    && b.flight
                        .as_ref()
                        .is_some_and(|f| f.ticket.ptr_eq(&Rc::downgrade(&ticket.key)))
            })
            .ok_or(EditorSessionError::StaleRequest)
    }

    /// Revoke presentation and fence a submitted operation. A late Opened
    /// will be closed asynchronously; it can no longer attach this session.
    pub fn cancel_l1_gui(
        &mut self,
        host: &mut PluginHost,
        ticket: &L1GuiTicket,
    ) -> Result<(), EditorSessionError> {
        self.ticket_binding(host, ticket)?
            .abort(L1GuiOutcome::Cancelled);
        Ok(())
    }

    /// Poll once. A spent ticket returns `StaleRequest`. No message pumping,
    /// child wait or retry loop runs here.
    pub fn poll_l1_gui(
        &mut self,
        host: &mut PluginHost,
        ticket: &mut L1GuiTicket,
    ) -> Result<Poll<L1GuiReceipt>, EditorSessionError> {
        self.ticket_binding(host, ticket)?;
        Ok(self.step_gui(host, ticket.id))
    }

    fn step_gui(&mut self, host: &mut PluginHost, id: PluginEditorSessionId) -> Poll<L1GuiReceipt> {
        let binding = self.gui.get_mut(&id).expect("reserved GUI binding");
        let session = self.sessions.get_mut(&id).expect("reserved GUI session");
        let result = binding.step(host, session);
        if binding.finished_retirement(&result) {
            self.gui.remove(&id);
        }
        result
    }

    /// Run once each UI turn, including shutdown, to drain abandoned
    /// operations and close editors whose parent or owner has disappeared.
    pub fn drive_l1_gui(&mut self, host: &mut PluginHost) {
        host.drive_abandoned_l1_gui();
        let ids: Vec<_> = self
            .gui
            .iter()
            .filter(|(_, b)| b.run == host.gui_run())
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            let (Some(binding), Some(session)) =
                (self.gui.get_mut(&id), self.sessions.get_mut(&id))
            else {
                continue;
            };
            if let Some(reason) = binding.retirement_due {
                if binding.retire_for_cleanup(reason) {
                    self.gui.remove(&id);
                }
                continue;
            }
            if let Some(flight) = &binding.flight {
                if flight.ticket.strong_count() == 0 {
                    let _ = self.step_gui(host, id);
                }
                continue;
            }
            if host
                .lifecycle_state(binding.instance)
                .is_none_or(|s| matches!(s, LifecycleState::Destroyed | LifecycleState::Failed))
            {
                session.notify_terminated(SessionFailCause::HostLost);
                binding.revoke();
                if !host.gui_exit_pending(binding.instance)
                    && binding.retire_for_cleanup(L1GuiRetirement::HostLost)
                {
                    self.gui.remove(&id);
                }
            } else if binding.owner_cleanup
                || binding.key.strong_count() == 0
                || session.terminated
                || (!binding.revoked && binding.validate().is_err())
            {
                if binding.needs_close() {
                    binding.claim_cleanup();
                    let _ = binding.submit(host, session, L1GuiOp::Close, Weak::new());
                } else {
                    session.notify_terminated(SessionFailCause::WindowLost);
                    if binding.retire_for_cleanup(L1GuiRetirement::Unused) {
                        self.gui.remove(&id);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod gui_submission_tests {
    use super::*;
    use crate::{EditorSessionEvent, l1::L1Instance};

    struct Unsent;

    impl L1GuiIssuer for Unsent {
        fn owner_generation(&self) -> u64 {
            1
        }

        fn redeem(&self, _: &ParentSlotLease) -> Result<ParentLease, EditorOpError> {
            Ok(ParentLease::new(1, 42))
        }

        fn revoke(&self, _: u64, _: &ParentSlotLease) {}

        fn retire(
            &self,
            _: u64,
            _: &ParentSlotLease,
            reason: L1GuiRetirement,
        ) -> Result<(), EditorOpError> {
            assert_eq!(reason, L1GuiRetirement::Unused);
            Ok(())
        }
    }

    #[test]
    fn unsent_open_terminates_with_the_transport_failure() {
        // The fixture has a live mirror but no IPC driver. Enqueue fails
        // after admission, before any command can reach an editor.
        let instance = L1Instance::test_fixture(LifecycleState::Initialized, None);
        instance
            .child()
            .test_set_hello_capabilities(wire::WIRE_CAPABILITY_GUI_DOCKED);
        let mut host = PluginHost::new();
        let handle = host.mint_l1_fixture_for_test(instance);
        let mut sessions = PluginEditorSessions::new();
        let target = sessions
            .begin_l1_session(&mut host, handle, Rc::new(Unsent), ParentSlotLease::new(1))
            .unwrap();
        let open = L1GuiOp::OpenDocked(EditorSize {
            width: 320.0,
            height: 240.0,
        });
        assert!(matches!(
            sessions.submit_l1_gui(&mut host, &target, open),
            Err(EditorSessionError::Ops(EditorOpError::Io))
        ));
        let session = sessions.session_mut(target.id()).unwrap();
        assert_eq!(session.state(), EditorSessionState::Closed);
        let cause = SessionFailCause::Transport;
        assert_eq!(
            session.drain_events(),
            [
                EditorSessionEvent::Failed { cause },
                EditorSessionEvent::Terminated { cause },
            ]
        );
        sessions.end_session(target.id()).unwrap();
    }
}
