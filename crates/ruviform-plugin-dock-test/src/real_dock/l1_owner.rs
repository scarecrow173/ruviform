//! Opt-in real Windows tests. The GPUI app owns the host.
//!
//! Build the matching test plugin with `l1-runner`, then run each ignored
//! `real_dock::l1_owner` case by exact name in a separate process with
//! `--features real-dock --lib`. Set `RVF_TEST_EDITOR_HOLD_OPEN=1` only
//! for `*_held_open`. For `*_stateful_owner`, run the test executable in
//! the matching profile directory built by `mise run test-l1-c3-c5-fixtures`
//! so it resolves that runner and its sibling fixture.

use std::cell::Cell;
use std::rc::Rc;
use std::task::Poll;

use ruviform_plugin_core::ParameterEnumerationStatus;
use ruviform_plugin_host::{
    L1GuiIssuer, L1GuiOp, L1GuiOutcome, L1GuiRetirement, L1GuiSession, L1GuiTicket,
    ProcessOutcomeProvenance,
};
use ruviform_ui::native_slot::{SlotError, SlotEvent};
use ruviform_ui::{DriverEvent, WindowDriver};
use ruviform_ui_gpui::{DEFAULT_RETIREMENT_TIMEOUT, SharedSurface};

use super::*;

fn unique_editor_child<'a>(
    mut matches: impl Iterator<Item = &'a ChildWindowFacts>,
) -> Option<&'a ChildWindowFacts> {
    let child = matches.next()?;
    assert!(
        matches.next().is_none(),
        "ambiguous editor child: multiple matches for runner PID, class and parent"
    );
    Some(child)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct EditorChild {
    hwnd: u64,
    thread_id: u32,
    generation: u32,
}

impl EditorChild {
    fn from_observation(child: &ChildWindowFacts) -> Option<Self> {
        if child.hwnd == 0 || child.thread_id == 0 {
            return None;
        }
        let stamp = child.title.strip_prefix(EDITOR_TITLE_PREFIX)?;
        let generation = stamp.split('|').next()?;
        if generation.is_empty() || !generation.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(Self {
            hwnd: child.hwnd,
            thread_id: child.thread_id,
            generation: generation.parse().ok()?,
        })
    }
}

struct Issuer {
    surface: SharedSurface,
    lease: SlotLease,
    retiring: Cell<Option<LeaseRetirement>>,
    confirmed_failure: Cell<Option<(LeaseRetirement, EditorOpError)>>,
    attempts: Cell<usize>,
}

impl L1GuiIssuer for Issuer {
    fn owner_generation(&self) -> u64 {
        self.lease.raw()
    }
    fn redeem(&self, slot: &ParentSlotLease) -> Result<ParentLease, EditorOpError> {
        if slot.raw() != self.lease.raw() {
            return Err(EditorOpError::LeaseRejected);
        }
        self.surface
            .redeem(slot.raw())
            .map(|token| ParentLease::new(self.lease.seq(), token))
            .map_err(|_| EditorOpError::LeaseRejected)
    }

    fn revoke(&self, generation: u64, slot: &ParentSlotLease) {
        assert_eq!(generation, self.owner_generation());
        assert_eq!(slot.raw(), self.lease.raw());
        match self.surface.begin_lease_retirement(self.lease) {
            Ok(retirement) => {
                assert!(self.retiring.replace(Some(retirement)).is_none());
                assert!(self.surface.redeem(slot.raw()).is_err());
            }
            Err(SlotError::LeaseRevoked) => {
                assert!(self.retiring.get().is_none());
                assert!(self.confirmed_failure.get().is_none());
                assert!(self.surface.lease_retirement(self.lease).unwrap().is_none());
                assert_eq!(
                    self.surface.redeem(slot.raw()).unwrap_err(),
                    SlotError::LeaseRevoked
                );
            }
            Err(error) => panic!("begin_lease_retirement failed unexpectedly: {error:?}"),
        }
    }

    fn retire(
        &self,
        generation: u64,
        slot: &ParentSlotLease,
        reason: L1GuiRetirement,
    ) -> Result<(), EditorOpError> {
        self.attempts.set(self.attempts.get() + 1);
        if generation != self.owner_generation()
            || slot.raw() != self.lease.raw()
            || reason != L1GuiRetirement::Detached
        {
            return Err(EditorOpError::LeaseRejected);
        }
        let retirement = self.retiring.get().ok_or(EditorOpError::LeaseRejected)?;
        if let Some((token, error)) = self.confirmed_failure.get()
            && token == retirement
        {
            return Err(error);
        }
        match self
            .surface
            .complete_lease_retirement(retirement, LeaseRetirementOutcome::Detached)
        {
            Ok(actual) => {
                eprintln!("retirement={actual:?}");
                assert_eq!(actual.retirement, retirement);
                assert_eq!(actual.outcome, LeaseRetirementOutcome::Detached);
                assert_eq!(actual.resource, LeaseResourceResult::Destroyed);
                self.retiring.set(None);
                Ok(())
            }
            Err(SlotError::StaleRetirement) => {
                // This test owns the entire single-slot surface event queue.
                let events = self.surface.drain_events().map_err(|_| EditorOpError::Io)?;
                let error = match finished_outcome_for(&events, retirement) {
                    Some(LeaseRetirementOutcome::Timeout) => EditorOpError::Timeout,
                    Some(LeaseRetirementOutcome::ResourceLost) => EditorOpError::WindowLost,
                    _ => return Err(EditorOpError::LeaseRejected),
                };
                eprintln!("StaleRetirement: finished {retirement:?} as {error:?}");
                self.confirmed_failure.set(Some((retirement, error)));
                Err(error)
            }
            Err(_) => Err(EditorOpError::Io),
        }
    }

    fn retirement_confirmed_after_error(
        &self,
        generation: u64,
        slot: &ParentSlotLease,
        reason: L1GuiRetirement,
        error: EditorOpError,
    ) -> bool {
        generation == self.owner_generation()
            && slot.raw() == self.lease.raw()
            && reason == L1GuiRetirement::Detached
            && self.confirmed_failure.get().is_some_and(|(token, saved)| {
                token.lease() == self.lease && Some(token) == self.retiring.get() && saved == error
            })
    }
}

/// The outcome of a stale retirement ACK's drain, only when the queue
/// holds exactly one `LeaseRetirementFinished` in total and it names
/// exactly this retirement — a duplicate, a missing completion, or a
/// completion for a different retirement is no evidence at all.
fn finished_outcome_for(
    events: &[SlotEvent],
    retirement: LeaseRetirement,
) -> Option<LeaseRetirementOutcome> {
    let mut finished = events.iter().filter_map(|event| match event {
        SlotEvent::LeaseRetirementFinished {
            retirement: completed,
            outcome,
        } => Some((*completed, *outcome)),
        _ => None,
    });
    match (finished.next(), finished.next()) {
        (Some((completed, outcome)), None) if completed == retirement => Some(outcome),
        _ => None,
    }
}

struct Audio {
    observed: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    stopped: mpsc::Receiver<()>,
}

impl Audio {
    fn start(mut endpoint: PluginEndpoint, mark_vst3: bool) -> Self {
        let observed = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (done, stopped) = mpsc::channel();
        let blocks = observed.clone();
        let halt = stop.clone();
        std::thread::spawn(move || {
            let input = [&[0.25f32; 512][..], &[-0.25f32; 512][..]];
            let view = PlanarBufferView::new(&input).unwrap();
            // C3 stores the plain Fault value. 0.5 is in its inert range.
            let marker = [PluginEvent::new(
                0,
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(0),
                    value: ParamValue::new(0.5 / 9.0).unwrap(),
                }),
            )];
            let events = if mark_vst3 {
                EventList::new(&marker, 512).unwrap()
            } else {
                EventList::empty(512)
            };
            while !halt.load(Ordering::Relaxed) {
                let (mut left, mut right) = ([0f32; 512], [0f32; 512]);
                let mut channels = [&mut left[..], &mut right[..]];
                let mut out = PlanarBufferViewMut::new(&mut channels).unwrap();
                let block = endpoint
                    .process_with_provenance(
                        &[HostInput(&view)],
                        &mut [HostOutput(&mut out)],
                        events,
                        None,
                    )
                    .unwrap();
                if block.provenance == ProcessOutcomeProvenance::Observed {
                    assert_eq!(left, [0.25; 512]);
                    assert_eq!(right, [-0.25; 512]);
                    blocks.fetch_add(1, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(11));
            }
            drop(endpoint);
            let _ = done.send(());
        });
        Self {
            observed,
            stop,
            stopped,
        }
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

const EXTENTS: [(i32, i32); 2] = [(601, 347), (537, 311)];

fn operation(index: usize) -> Option<L1GuiOp> {
    const PRESENTATION: [L1GuiOp; 4] = [
        L1GuiOp::Focus(true),
        L1GuiOp::Focus(false),
        L1GuiOp::Visibility(false),
        L1GuiOp::Visibility(true),
    ];
    if let Some(&(width, height)) = EXTENTS.get(index) {
        return Some(L1GuiOp::Resize(EditorSize {
            width: width.into(),
            height: height.into(),
        }));
    }
    PRESENTATION.get(index - EXTENTS.len()).copied()
}

#[derive(Clone, Copy)]
enum Scenario {
    Normal,
    HeldOpen,
    Stateful,
    CancelAfterTimeout,
    ContainerLossBeforeClosePoll,
}

enum Phase {
    Warm,
    Cancel(L1GuiTicket, Option<CancelStart>),
    Opening(L1GuiTicket, Instant, u64, u64),
    Settling {
        child: EditorChild,
        pcm: u64,
        completed: usize,
        request: u64,
    },
    Operating {
        ticket: L1GuiTicket,
        child: EditorChild,
        index: usize,
        request: u64,
        tick: u64,
        pcm: u64,
    },
    Closing(L1GuiTicket, u64),
    CloseLossAwait {
        ticket: L1GuiTicket,
        child: u64,
        owner: u64,
        retirement: LeaseRetirement,
        request: u64,
        at: Instant,
    },
    CloseLossPoll {
        ticket: L1GuiTicket,
        child: u64,
        retirement: LeaseRetirement,
        request: u64,
    },
    Closed(u64),
    Shutdown,
}

struct CancelStart {
    child: u64,
    at: Instant,
    tick: u64,
    pcm: u64,
}

struct PendingSample {
    ui: u64,
    pcm: u64,
    progressed: bool,
}

struct Owner {
    scenario: Scenario,
    baseline: (ParameterEnumerationStatus, Option<Vec<u8>>),
    host: PluginHost,
    handle: PluginHandle,
    sessions: PluginEditorSessions,
    target: L1GuiSession,
    issuer: Rc<Issuer>,
    runner: u32,
    parent: u64,
    format: PluginFormat,
    audio: Audio,
    phase: Phase,
    tick: u64,
    pending_sample: Option<PendingSample>,
    _library: PluginLibrary,
}

impl Owner {
    fn snapshot(
        host: &mut PluginHost,
        handle: PluginHandle,
    ) -> (ParameterEnumerationStatus, Option<Vec<u8>>) {
        let HostReply::ParameterSnapshot { status } = host
            .execute(HostCommand::GetParameterSnapshot { handle })
            .unwrap()
        else {
            panic!("missing registry")
        };
        let state = match host.execute(HostCommand::SaveState { handle }) {
            Ok(HostReply::State { bytes }) => Some(bytes),
            Err(HostError::Unsupported) => None,
            _ => panic!("unexpected state reply"),
        };
        eprintln!(
            "mint={handle:?} registry={status:?} SaveState={:?}",
            state.as_ref().map(Vec::len).ok_or(HostError::Unsupported)
        );
        (status, state)
    }

    fn new(
        format: PluginFormat,
        surface: SharedSurface,
        lease: SlotLease,
        scenario: Scenario,
    ) -> Self {
        let program = l1_runner_program(format).expect("build the dedicated stock runner");
        let fixture = PathBuf::from(&program)
            .parent()
            .unwrap()
            .join(format.fixture_lib_name());
        let library = PluginLibrary::load(format, &fixture).unwrap();
        let descriptor = library
            .descriptors()
            .iter()
            .find(|d| d.name == "test_editor")
            .copied()
            .unwrap();
        let mut host = PluginHost::new();
        let mut spec = OutOfProcessSpec::new(descriptor, program.clone());
        spec.isolation = OutOfProcessIsolation::Dedicated;
        host.register_out_of_process(spec).unwrap();
        let before = ospres::runner_children(&program).unwrap();
        let handle = oos_instantiate(&mut host, descriptor.id).unwrap();
        let runner = new_runner_pid(&before, &ospres::runner_children(&program).unwrap()).unwrap();
        let mut steps = Vec::new();
        assert!(
            oos_drive_to_processing(&mut host, handle, &mut steps, &mut None),
            "{steps:?}"
        );
        let mask = host.negotiated_gui_capabilities(handle).unwrap();
        assert_ne!(mask & wire::WIRE_CAPABILITY_GUI_DOCKED, 0);
        let baseline = Self::snapshot(&mut host, handle);
        if matches!(scenario, Scenario::Stateful) {
            assert!(baseline.1.is_some(), "build c3-fixture / c5-fixture");
            if format == PluginFormat::Clap {
                Self::restore(&mut host, handle, BOOKMARK);
            }
        }
        let endpoint = host
            .prepare_endpoint(
                handle,
                EndpointBounds {
                    max_frames: 512,
                    channels: 2,
                },
            )
            .unwrap();
        let parent = surface.redeem(lease.raw()).unwrap();
        let observation = oschild::observe(parent);
        let owner = observation.caller_thread;
        assert_eq!(owner, observation.container_thread);
        assert!(observation.children.is_empty());
        let issuer = Rc::new(Issuer {
            surface,
            lease,
            retiring: Cell::new(None),
            confirmed_failure: Cell::new(None),
            attempts: Cell::new(0),
        });
        let mut sessions = PluginEditorSessions::new();
        let target = sessions
            .begin_l1_session(
                &mut host,
                handle,
                issuer.clone(),
                ParentSlotLease::new(lease.raw()),
            )
            .unwrap();
        eprintln!(
            "owner={owner} runner={runner} parent={parent} lease={lease:?} mint={handle:?} session={:?} descriptor={} caps={mask:#x} fixture={}",
            target.id(),
            descriptor.id,
            fixture.display()
        );
        Self {
            scenario,
            baseline,
            host,
            handle,
            sessions,
            target,
            issuer,
            runner,
            parent,
            format,
            audio: Audio::start(
                endpoint,
                matches!(scenario, Scenario::Stateful) && format == PluginFormat::Vst3,
            ),
            phase: Phase::Warm,
            tick: 0,
            pending_sample: None,
            _library: library,
        }
    }

    fn child(&self, expected: Option<(i32, i32)>) -> EditorChild {
        assert_eq!(
            self.issuer.surface.redeem(self.issuer.lease.raw()).unwrap(),
            self.parent
        );
        let child = Self::visible_child(self.parent, self.runner, self.format, expected)
            .expect("expected a visible stock editor child after Open");
        EditorChild::from_observation(&child).expect("invalid stock editor identity after Open")
    }

    fn visible_child(
        parent: u64,
        runner: u32,
        format: PluginFormat,
        expected: Option<(i32, i32)>,
    ) -> Option<ChildWindowFacts> {
        let obs = oschild::observe(parent);
        eprintln!("children={obs:?}");
        let child = unique_editor_child(obs.children.iter().filter(|child| {
            let inv = oschild::inventory(child.hwnd);
            eprintln!("inventory={inv:?}");
            inv.process_id == Some(runner)
                && inv.class_name.as_deref() == Ok(format.editor_hwnd_class())
                && inv.parent == Some(parent)
        }))?;
        if let Some(extent) = expected {
            assert_eq!((child.width, child.height), extent);
        }
        (child.attach.alive && child.attach.visible && child.width > 0 && child.height > 0)
            .then(|| child.clone())
    }

    fn restore(host: &mut PluginHost, handle: PluginHandle, bytes: &[u8]) {
        assert!(matches!(
            host.execute(HostCommand::RestoreState {
                handle,
                bytes: bytes.to_vec(),
            }),
            Ok(HostReply::Ok)
        ));
    }

    fn finish(&mut self) {
        let handle = self.handle;
        if matches!(self.scenario, Scenario::Stateful) {
            let (registry, saved) = Self::snapshot(&mut self.host, handle);
            assert_eq!(registry, self.baseline.0);
            let saved = saved.unwrap();
            let original = self.baseline.1.as_ref().unwrap();
            assert_ne!(&saved, original);
            match self.format {
                PluginFormat::Clap => assert_eq!(saved, BOOKMARK),
                PluginFormat::Vst3 => {
                    assert_eq!(saved.len(), 48);
                    assert_eq!(&saved[12..20], &0.5f64.to_le_bytes());
                }
            }
            Self::restore(&mut self.host, handle, original);
        }
        assert_eq!(Self::snapshot(&mut self.host, handle), self.baseline);
        self.sessions.end_session(self.target.id()).unwrap();
        for command in [
            HostCommand::StopProcessing { handle },
            HostCommand::Deactivate { handle },
            HostCommand::Destroy { handle },
        ] {
            assert!(matches!(self.host.execute(command), Ok(HostReply::Ok)));
        }
        assert!(self.host.lifecycle_state(handle).is_none());
        eprintln!("StopProcessing -> Deactivate -> Destroy confirmed");
    }

    fn pixels(format: PluginFormat, hwnd: u64) {
        let pixels = ospix::capture_window_dc(hwnd).unwrap();
        let (matched, total) =
            editor_color_stats(&pixels.rgba, |r, g, b| format.is_editor_color(r, g, b));
        assert!(matched > 0);
        eprintln!(
            "window-DC diagnostic {matched}/{total} {}",
            rgba_sha256(&pixels.rgba)
        );
    }

    /// Identity evidence required before the Close of a container-loss
    /// scenario: the leased container and its owner window with their
    /// HWNDs, test-process PID and shared UI thread, container class,
    /// the exact live lease ledger, and the unique expected stock
    /// editor child. Returns the owner HWND and exact slot the caller
    /// must pin across the loss.
    fn verify_pre_close(&self, child: &EditorChild) -> (u64, SurfaceSlotId) {
        let container = self.parent;
        assert_ne!(container, 0);
        let facts = oschild::inventory(container);
        let owner = facts.parent.expect("container has no owner before close");
        assert_ne!(owner, 0);
        assert_ne!(owner, container);
        let owner_facts = oschild::inventory(owner);
        assert!(facts.alive && owner_facts.alive);
        assert_eq!(
            facts.class_name.as_deref().unwrap(),
            "RuviformSlotContainer"
        );
        let observation = oschild::observe(container);
        assert_ne!(observation.caller_thread, 0);
        assert_eq!(observation.caller_thread, observation.container_thread);
        for item in [&facts, &owner_facts] {
            assert_eq!(item.process_id, Some(std::process::id()));
            assert_eq!(item.thread_id, Some(observation.caller_thread));
        }
        let info = self
            .issuer
            .surface
            .validate_lease(self.issuer.lease)
            .unwrap();
        assert_eq!(info.seq, self.issuer.lease.seq());
        assert_eq!(self.child(None), *child);
        (owner, info.slot)
    }

    fn after_layout(&mut self, child: EditorChild, completed: usize, request: u64, pcm: u64) {
        if operation(completed) != Some(L1GuiOp::Visibility(true)) {
            assert!(matches!(
                self.sessions.session(self.target.id()).unwrap().state(),
                EditorSessionState::Attached {
                    mode: AttachMode::Docked
                }
            ));
            let expected = completed
                .checked_sub(1)
                .and_then(|i| EXTENTS.get(i))
                .copied();
            assert_eq!(self.child(expected), child);
            Self::pixels(self.format, child.hwnd);
        }
        if let Some(op) = operation(completed) {
            let ticket = self
                .sessions
                .submit_l1_gui(&mut self.host, &self.target, op)
                .expect("live dock operation");
            assert!(matches!(
                self.sessions
                    .submit_l1_gui(&mut self.host, &self.target, op),
                Err(EditorSessionError::SessionBusy)
            ));
            eprintln!("submit {op:?} tick={} pcm={pcm}", self.tick);
            self.phase = Phase::Operating {
                ticket,
                child,
                index: completed,
                request,
                tick: self.tick,
                pcm,
            };
        } else if matches!(self.scenario, Scenario::ContainerLossBeforeClosePoll) {
            let (owner, slot) = self.verify_pre_close(&child);
            let at = Instant::now();
            let ticket = self
                .sessions
                .submit_l1_gui(&mut self.host, &self.target, L1GuiOp::Close)
                .unwrap();
            let retirement = self
                .issuer
                .retiring
                .get()
                .expect("the Close send must begin the exact retirement");
            assert_eq!(retirement.slot(), slot);
            assert_eq!(retirement.lease(), self.issuer.lease);
            self.phase = Phase::CloseLossAwait {
                ticket,
                child: child.hwnd,
                owner,
                retirement,
                request,
                at,
            };
        } else {
            let ticket = self
                .sessions
                .submit_l1_gui(&mut self.host, &self.target, L1GuiOp::Close)
                .unwrap();
            self.phase = Phase::Closing(ticket, child.hwnd);
        }
    }

    fn poll_operation(&mut self, pcm: u64) {
        let Phase::Operating {
            ticket,
            child,
            index,
            request,
            tick: t0,
            pcm: p0,
        } = &mut self.phase
        else {
            unreachable!()
        };
        let tick = self.tick;
        let Poll::Ready(receipt) = self.sessions.poll_l1_gui(&mut self.host, ticket).unwrap()
        else {
            eprintln!("pending index={index} tick={tick} pcm={pcm}");
            return;
        };
        eprintln!("ack tick={tick} pcm={pcm} {receipt:?}");
        assert!(receipt.completes(ticket));
        assert!(receipt.belongs_to(&self.target));
        assert_eq!(receipt.session, self.target.id());
        assert_eq!(receipt.instance, self.handle);
        assert_eq!(Some(receipt.operation), operation(*index));
        assert!(receipt.request > *request);
        assert_eq!(receipt.outcome, L1GuiOutcome::Applied);
        assert!(self.sessions.poll_l1_gui(&mut self.host, ticket).is_err());
        assert!(tick > *t0 && pcm > *p0);
        let child = *child;
        let completed = *index + 1;
        let child = self.observe_operation(child, receipt.operation);
        self.phase = Phase::Settling {
            child,
            completed,
            request: receipt.request,
            pcm,
        };
    }

    fn observe_operation(&self, child: EditorChild, op: L1GuiOp) -> EditorChild {
        match op {
            L1GuiOp::Focus(focused) => {
                let facts =
                    Self::visible_child(self.parent, self.runner, self.format, None).unwrap();
                assert_eq!(EditorChild::from_observation(&facts), Some(child));
                assert!(facts.title.ends_with(if focused { "f:1" } else { "f:0" }));
                if focused {
                    let focus = osoccl::gui_thread_input_state(child.hwnd).focus;
                    eprintln!("OS focus={focus:?} editor={}", child.hwnd);
                    assert_eq!(focus, Some(child.hwnd));
                }
            }
            L1GuiOp::Visibility(false) => {
                assert_eq!(
                    self.sessions.session(self.target.id()).unwrap().state(),
                    EditorSessionState::Hidden {
                        mode: AttachMode::Docked
                    }
                );
                let obs = oschild::observe(self.parent);
                match self.format {
                    PluginFormat::Vst3 => {
                        assert!(obs.children.is_empty());
                        assert!(!oschild::inventory(child.hwnd).alive);
                    }
                    PluginFormat::Clap => {
                        let hidden = unique_editor_child(
                            obs.children.iter().filter(|c| c.hwnd == child.hwnd),
                        )
                        .unwrap();
                        assert_eq!(EditorChild::from_observation(hidden), Some(child));
                        assert!(hidden.attach.alive && !hidden.attach.visible);
                    }
                }
            }
            L1GuiOp::Visibility(true) => {
                let shown = self.child(None);
                match self.format {
                    PluginFormat::Vst3 => {
                        assert_eq!(shown.thread_id, child.thread_id);
                        assert_eq!(shown.generation, child.generation + 1);
                    }
                    PluginFormat::Clap => assert_eq!(shown, child),
                }
                return shown;
            }
            L1GuiOp::Resize(_) => {}
            _ => unreachable!(),
        }
        child
    }

    fn submit_open(&mut self, tick: u64, pcm: u64) {
        let start = Instant::now();
        let ticket = self
            .sessions
            .submit_l1_gui(
                &mut self.host,
                &self.target,
                L1GuiOp::OpenDocked(editor_size()),
            )
            .unwrap();
        eprintln!("submit {:?} tick={tick} pcm={pcm}", start.elapsed());
        self.phase = match self.scenario {
            Scenario::Normal
            | Scenario::HeldOpen
            | Scenario::Stateful
            | Scenario::ContainerLossBeforeClosePoll => Phase::Opening(ticket, start, tick, pcm),
            Scenario::CancelAfterTimeout => Phase::Cancel(ticket, None),
        };
    }

    fn poll_open(&mut self, state: EditorSessionState, pcm: u64, heartbeats: u64) {
        let Phase::Opening(ticket, start, t0, p0) = &mut self.phase else {
            unreachable!()
        };
        let EditorSessionState::Creating { request } = state else {
            panic!("unexpected state before Open completion: {state:?}")
        };
        let tick = self.tick;
        let Poll::Ready(receipt) = self.sessions.poll_l1_gui(&mut self.host, ticket).unwrap()
        else {
            assert_eq!(
                self.sessions.session(self.target.id()).unwrap().state(),
                state
            );
            if matches!(self.scenario, Scenario::HeldOpen) {
                let first = self.pending_sample.get_or_insert(PendingSample {
                    ui: heartbeats,
                    pcm,
                    progressed: false,
                });
                first.progressed |= heartbeats > first.ui && pcm > first.pcm;
            }
            eprintln!("pending {state:?} tick={tick} pcm={pcm} ui={heartbeats}");
            return;
        };
        if matches!(self.scenario, Scenario::HeldOpen) {
            assert!(start.elapsed() >= Duration::from_millis(1500));
            let observed =
                Self::visible_child(self.parent, self.runner, self.format, None).unwrap();
            assert!(
                observed.title.ends_with("|held"),
                "missing fixture hold marker"
            );
            assert!(
                self.pending_sample
                    .as_ref()
                    .is_some_and(|sample| sample.progressed),
                "no UI command and PCM progress between Pending polls"
            );
        }
        eprintln!(
            "open {:?} tick={tick} pcm={pcm} {receipt:?}",
            start.elapsed()
        );
        assert!(receipt.completes(ticket));
        assert!(receipt.belongs_to(&self.target));
        assert_eq!(receipt.instance, self.handle);
        assert_eq!(receipt.session, self.target.id());
        assert_eq!(receipt.request, request);
        assert_eq!(receipt.operation, L1GuiOp::OpenDocked(editor_size()));
        assert_eq!(receipt.mode, AttachMode::Docked);
        let L1GuiOutcome::Opened(caps) = receipt.outcome else {
            panic!("open failed")
        };
        assert_eq!(receipt.capabilities, Some(caps));
        assert_eq!(caps.dock, ruviform_plugin_host::Support::Supported);
        assert_eq!(caps.resize, ruviform_plugin_host::Support::Supported);
        assert_eq!(caps.focus, ruviform_plugin_host::Support::Supported);
        assert_eq!(caps.hide_show, ruviform_plugin_host::Support::Supported);
        assert!(tick > *t0 && pcm > *p0);
        assert!(self.sessions.poll_l1_gui(&mut self.host, ticket).is_err());
        self.phase = Phase::Settling {
            child: self.child(None),
            pcm,
            completed: 0,
            request,
        };
    }

    fn advance_cancel(&mut self, state: EditorSessionState, pcm: u64) {
        let tick = self.tick;
        let Phase::Cancel(ticket, started) = &mut self.phase else {
            unreachable!()
        };
        let Some(cancel) = started else {
            assert!(matches!(state, EditorSessionState::Creating { .. }));
            let Some(child) = Self::visible_child(self.parent, self.runner, self.format, None)
            else {
                return;
            };
            let child = child.hwnd;
            self.sessions.cancel_l1_gui(&mut self.host, ticket).unwrap();
            *started = Some(CancelStart {
                child,
                at: Instant::now(),
                tick,
                pcm,
            });
            assert!(
                self.sessions
                    .poll_l1_gui(&mut self.host, ticket)
                    .unwrap()
                    .is_pending()
            );
            eprintln!("cancel pending child={child} tick={tick} pcm={pcm}");
            return;
        };
        assert!(!matches!(state, EditorSessionState::Attached { .. }));
        if cancel.at.elapsed() < DEFAULT_RETIREMENT_TIMEOUT + Duration::from_millis(200) {
            return;
        }
        assert!(tick > cancel.tick && pcm > cancel.pcm);
        let Poll::Ready(receipt) = self.sessions.poll_l1_gui(&mut self.host, ticket).unwrap()
        else {
            return;
        };
        eprintln!(
            "cancel {:?} tick={tick} pcm={pcm} {receipt:?}",
            cancel.at.elapsed()
        );
        assert!(receipt.completes(ticket));
        assert!(receipt.belongs_to(&self.target));
        assert_eq!(receipt.instance, self.handle);
        assert_eq!(receipt.session, self.target.id());
        assert_eq!(receipt.request, 1);
        assert_eq!(receipt.operation, L1GuiOp::OpenDocked(editor_size()));
        assert_eq!(receipt.outcome, L1GuiOutcome::Cancelled);
        assert_eq!(receipt.retirement, Some(Err(EditorOpError::Timeout)));
        assert!(matches!(
            self.sessions.poll_l1_gui(&mut self.host, ticket),
            Err(EditorSessionError::StaleRequest)
        ));
        assert!(matches!(
            self.sessions.cancel_l1_gui(&mut self.host, ticket),
            Err(EditorSessionError::StaleRequest)
        ));
        let session = self.sessions.session_mut(self.target.id()).unwrap();
        assert_eq!(session.state(), EditorSessionState::Closed);
        assert_eq!(
            session.drain_events(),
            [EditorSessionEvent::Terminated {
                cause: SessionFailCause::Cancelled
            }]
        );
        self.sessions.drive_l1_gui(&mut self.host);
        assert_eq!(self.issuer.attempts.get(), 1);
        assert!(!oschild::inventory(cancel.child).alive);
        assert!(!oschild::inventory(self.parent).alive);
        self.phase = Phase::Closed(pcm);
    }

    /// Holds the owner-side Close poll while the runner retires its
    /// editor on its own: every tick only observes until the original
    /// plugin child is naturally gone and the test-owned container is
    /// empty, then re-verifies the pinned owner/retirement and every
    /// safety condition before the one deliberate destruction — any
    /// mismatch, reuse suspicion, or timeout fails without destroying.
    fn advance_close_loss_await(&mut self, pcm: u64) {
        let tick = self.tick;
        let waiting = {
            let Phase::CloseLossAwait { child, at, .. } = &self.phase else {
                unreachable!()
            };
            let observation = oschild::observe(self.parent);
            let waiting = oschild::inventory(*child).alive || !observation.children.is_empty();
            if waiting {
                assert!(
                    at.elapsed() < DEFAULT_RETIREMENT_TIMEOUT,
                    "plugin child did not exit naturally inside the existing retirement budget;                      no destruction performed"
                );
                eprintln!("close-loss awaiting child exit tick={tick} pcm={pcm}");
            }
            waiting
        };
        if waiting {
            return;
        }
        let Phase::CloseLossAwait {
            ticket,
            child,
            owner,
            retirement,
            request,
            at,
        } = std::mem::replace(&mut self.phase, Phase::Shutdown)
        else {
            unreachable!()
        };
        assert!(
            at.elapsed() < DEFAULT_RETIREMENT_TIMEOUT,
            "close-loss evidence gathering exceeded the existing retirement budget;              no destruction performed"
        );
        let container = self.parent;
        let observation = oschild::observe(container);
        assert!(observation.supported && observation.children.is_empty());
        assert_eq!(
            self.issuer.retiring.get(),
            Some(retirement),
            "issuer ledger no longer holds the pinned retirement; not destroying"
        );
        assert_eq!(
            self.issuer
                .surface
                .lease_retirement(self.issuer.lease)
                .unwrap(),
            Some(retirement),
            "surface ledger no longer holds the pinned retirement; not destroying"
        );
        let facts = oschild::inventory(container);
        assert_eq!(
            facts.parent,
            Some(owner),
            "container owner changed since the pre-close evidence; not destroying"
        );
        let owner_facts = oschild::inventory(owner);
        assert!(facts.alive && owner_facts.alive);
        assert_eq!(
            facts.class_name.as_deref().unwrap(),
            "RuviformSlotContainer"
        );
        assert_ne!(observation.caller_thread, 0);
        assert_eq!(observation.caller_thread, observation.container_thread);
        for item in [&facts, &owner_facts] {
            assert_eq!(item.process_id, Some(std::process::id()));
            assert_eq!(item.thread_id, Some(observation.caller_thread));
        }
        eprintln!(
            "close-loss destroying empty container tick={tick} pcm={pcm} token={retirement:?}"
        );
        destroy_test_container(owner, container);
        self.phase = Phase::CloseLossPoll {
            ticket,
            child,
            retirement,
            request,
        };
    }

    /// After the one deliberate destruction the owner-side poll proceeds
    /// normally — the events are never drained ahead of it.
    fn advance_close_loss_poll(&mut self, pcm: u64) {
        let tick = self.tick;
        let Phase::CloseLossPoll {
            ticket,
            child,
            retirement,
            request,
        } = &mut self.phase
        else {
            unreachable!()
        };
        let (child, retirement, prior) = (*child, *retirement, *request);
        let Poll::Ready(receipt) = self.sessions.poll_l1_gui(&mut self.host, ticket).unwrap()
        else {
            eprintln!("close-loss poll pending tick={tick} pcm={pcm}");
            return;
        };
        eprintln!("close-loss tick={tick} pcm={pcm} {receipt:?}");
        assert!(receipt.completes(ticket));
        assert!(receipt.belongs_to(&self.target));
        assert_eq!(receipt.instance, self.handle);
        assert_eq!(receipt.session, self.target.id());
        assert_eq!(receipt.operation, L1GuiOp::Close);
        assert!(receipt.request > prior);
        assert_eq!(receipt.outcome, L1GuiOutcome::Applied);
        assert_eq!(
            receipt.retirement,
            Some(Err(EditorOpError::WindowLost)),
            "the pre-collection container loss must surface as WindowLost, never as Detached"
        );
        assert_eq!(
            self.issuer.confirmed_failure.get(),
            Some((retirement, EditorOpError::WindowLost)),
            "the confirmed failure must name the pinned retirement exactly"
        );
        assert_eq!(self.issuer.attempts.get(), 1);
        self.sessions.drive_l1_gui(&mut self.host);
        assert_eq!(
            self.issuer.attempts.get(),
            1,
            "a released reservation must not retry"
        );
        assert!(!oschild::inventory(child).alive);
        assert!(!oschild::inventory(self.parent).alive);
        self.phase = Phase::Closed(pcm);
    }

    fn advance(&mut self, heartbeats: u64) -> bool {
        self.tick += 1;
        let tick = self.tick;
        let pcm = self.audio.observed.load(Ordering::Relaxed);
        let handle = self.handle;
        assert_eq!(
            self.host.lifecycle_state(handle),
            Some(LifecycleState::Processing)
        );
        let state = self.sessions.session(self.target.id()).unwrap().state();
        match &mut self.phase {
            Phase::Warm if pcm >= 10 => self.submit_open(tick, pcm),
            Phase::Cancel(..) => self.advance_cancel(state, pcm),
            Phase::Opening(..) => self.poll_open(state, pcm, heartbeats),
            Phase::Settling {
                child,
                pcm: opened,
                completed,
                request,
            } if pcm >= *opened + 20 => {
                let (child, completed, request) = (*child, *completed, *request);
                self.after_layout(child, completed, request, pcm);
            }
            Phase::Operating { .. } => self.poll_operation(pcm),
            Phase::CloseLossAwait { .. } => self.advance_close_loss_await(pcm),
            Phase::CloseLossPoll { .. } => self.advance_close_loss_poll(pcm),
            Phase::Closing(ticket, hwnd) => {
                if let Poll::Ready(receipt) =
                    self.sessions.poll_l1_gui(&mut self.host, ticket).unwrap()
                {
                    eprintln!("close tick={tick} pcm={pcm} {receipt:?}");
                    assert!(receipt.completes(ticket));
                    assert_eq!(receipt.outcome, L1GuiOutcome::Applied);
                    assert!(receipt.belongs_to(&self.target));
                    assert_eq!(receipt.retirement, Some(Ok(L1GuiRetirement::Detached)));
                    assert!(!oschild::inventory(*hwnd).alive);
                    assert!(!oschild::inventory(self.parent).alive);
                    self.phase = Phase::Closed(pcm);
                }
            }
            Phase::Closed(closed) if pcm >= *closed + 20 => {
                assert_eq!(state, EditorSessionState::Closed);
                self.audio.stop.store(true, Ordering::Relaxed);
                eprintln!("after close mint={handle:?} tick={tick} pcm={pcm} Processing");
                self.phase = Phase::Shutdown;
            }
            Phase::Shutdown if self.audio.stopped.try_recv().is_ok() => {
                self.finish();
                return true;
            }
            _ => {}
        }
        false
    }
}

const BOOKMARK: &[u8] = b"RCE1\x10\x32\x54\x76\xef\xcd\xab\x89";

fn run(format: PluginFormat, scenario: Scenario) {
    let view = ViewInstanceId::new(631).unwrap();
    let (tx, rx) = mpsc::channel();
    let (done, wait) = mpsc::channel();
    let responses = Arc::new(AtomicU64::new(0));
    let heartbeats = responses.clone();
    RealOsGuiTest::run_with_app(
        RealWindowOptions::default(),
        move |driver| {
            let mut vh = ViewHost::new(view, AttachEpochAllocator::new().mint());
            vh.mount(plugin_dock_view_spec()).unwrap();
            vh.drain_events();
            driver.create_view_window(
                &WindowSpec::default(),
                ViewMount {
                    host: vh,
                    theme: None,
                },
            )?;
            let surface = driver.surface();
            let mut owner = None;
            let mut finished = false;
            Ok(move |ev: DriverEvent, _: &mut dyn WindowDriver| {
                if finished || !matches!(ev, DriverEvent::Tick) {
                    return;
                }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if let Ok(lease) = rx.try_recv() {
                        owner = Some(Owner::new(format, surface.clone(), lease, scenario));
                    }
                    owner
                        .as_mut()
                        .is_some_and(|owner| owner.advance(heartbeats.load(Ordering::Acquire)))
                }));
                if !matches!(result, Ok(false)) {
                    finished = true;
                    let _ = done.send(result);
                }
            })
        },
        |gui, windows| {
            let (slot, lease) = lease_real_slot(gui, windows[0], view, &mut Vec::new()).unwrap();
            tx.send(lease).unwrap();
            let start = Instant::now();
            let result = loop {
                match wait.recv_timeout(Duration::from_millis(50)) {
                    Ok(result) => break result,
                    Err(mpsc::RecvTimeoutError::Timeout)
                        if start.elapsed() < Duration::from_secs(35) =>
                    {
                        if matches!(scenario, Scenario::HeldOpen) {
                            gui.window_geometry(windows[0]).unwrap();
                            responses.fetch_add(1, Ordering::Release);
                        }
                    }
                    Err(error) => panic!("owner did not finish: {error}"),
                }
            };
            if let Err(panic) = result {
                std::panic::resume_unwind(panic);
            }
            assert!(gui.redeem_native_lease(lease.raw()).is_err());
            assert!(gui.native_lease_retirement(lease).unwrap().is_none());
            gui.unbind_native_slot(windows[0], slot_key()).unwrap();
            gui.release_native_slot(slot).unwrap();
        },
    )
    .unwrap();
}

fn child_record(hwnd: u64, visible: bool) -> ChildWindowFacts {
    ChildWindowFacts {
        hwnd,
        thread_id: 1,
        width: 601,
        height: 347,
        title: format!("{EDITOR_TITLE_PREFIX}1"),
        attach: ChildAttachFacts {
            parent_matches: true,
            visible,
            alive: true,
        },
        destroyed: false,
    }
}

#[test]
fn editor_child_detects_generation_change_with_same_hwnd() {
    let mut child = child_record(1, true);
    let original = EditorChild::from_observation(&child).unwrap();
    child.title = format!("{EDITOR_TITLE_PREFIX}2");
    assert_ne!(EditorChild::from_observation(&child).unwrap(), original);
}

#[test]
fn editor_child_detects_thread_change_with_same_hwnd() {
    let mut child = child_record(1, true);
    let original = EditorChild::from_observation(&child).unwrap();
    child.thread_id = 2;
    assert_ne!(EditorChild::from_observation(&child).unwrap(), original);
}

#[test]
fn editor_child_ignores_verb_log_after_generation_wrap() {
    let mut child = child_record(1, true);
    child.title = format!("{EDITOR_TITLE_PREFIX}0");
    let original = EditorChild::from_observation(&child).unwrap();
    assert_eq!(original.generation, 0);
    child.title.push_str("|f:1|f:0");
    assert_eq!(EditorChild::from_observation(&child), Some(original));
}

#[test]
fn editor_child_rejects_invalid_stamp() {
    let mut child = child_record(1, true);
    for title in ["", "1", "other-1"] {
        title.clone_into(&mut child.title);
        assert_eq!(EditorChild::from_observation(&child), None);
    }
    for stamp in ["", "|f:1", "+1", "-1", "1x", "1 ", "4294967296"] {
        child.title = format!("{EDITOR_TITLE_PREFIX}{stamp}");
        assert_eq!(EditorChild::from_observation(&child), None, "{stamp:?}");
    }
}

#[test]
fn editor_child_rejects_zero_hwnd_or_thread() {
    assert_eq!(EditorChild::from_observation(&child_record(0, true)), None);
    let mut child = child_record(1, true);
    child.thread_id = 0;
    assert_eq!(EditorChild::from_observation(&child), None);
}

#[test]
fn unique_editor_child_no_match() {
    assert!(unique_editor_child(std::iter::empty()).is_none());
}

#[test]
fn unique_editor_child_single_match() {
    let child = child_record(1, true);
    let found = unique_editor_child(std::iter::once(&child)).unwrap();
    assert_eq!(found.hwnd, child.hwnd);
}

#[test]
#[should_panic(
    expected = "ambiguous editor child: multiple matches for runner PID, class and parent"
)]
fn unique_editor_child_rejects_hidden_duplicate() {
    let children = [child_record(1, true), child_record(2, false)];
    let _ = unique_editor_child(children.iter());
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock VST3 l1-runner"]
fn vst3_owner() {
    run(PluginFormat::Vst3, Scenario::Normal);
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock CLAP l1-runner"]
fn clap_owner() {
    run(PluginFormat::Clap, Scenario::Normal);
}

#[test]
#[ignore = "requires RVF_TEST_EDITOR_HOLD_OPEN=1, isolated Windows desktop and VST3 l1-runner"]
fn vst3_held_open() {
    run(PluginFormat::Vst3, Scenario::HeldOpen);
}

#[test]
#[ignore = "requires RVF_TEST_EDITOR_HOLD_OPEN=1, isolated Windows desktop and CLAP l1-runner"]
fn clap_held_open() {
    run(PluginFormat::Clap, Scenario::HeldOpen);
}

#[test]
#[ignore = "requires an isolated Windows desktop and VST3 c3-fixture"]
fn vst3_stateful_owner() {
    run(PluginFormat::Vst3, Scenario::Stateful);
}

#[test]
#[ignore = "requires an isolated Windows desktop and CLAP c5-fixture"]
fn clap_stateful_owner() {
    run(PluginFormat::Clap, Scenario::Stateful);
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock VST3 l1-runner"]
fn vst3_cancel_after_timeout() {
    run(PluginFormat::Vst3, Scenario::CancelAfterTimeout);
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock CLAP l1-runner"]
fn clap_cancel_after_timeout() {
    run(PluginFormat::Clap, Scenario::CancelAfterTimeout);
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock VST3 l1-runner"]
fn vst3_container_loss_before_close_poll() {
    run(PluginFormat::Vst3, Scenario::ContainerLossBeforeClosePoll);
}

#[test]
#[ignore = "requires an isolated Windows desktop and stock CLAP l1-runner"]
fn clap_container_loss_before_close_poll() {
    run(PluginFormat::Clap, Scenario::ContainerLossBeforeClosePoll);
}

/// Shared harness for the single-slot real-window owner cases: creates
/// one real GPUI window, leases its slot, runs the owner/container
/// identity verification on the UI thread, then hands the verified
/// state to the case-specific scenario. Harness-side cleanup (lease
/// check, unbind, release) runs however the scenario ends, and a
/// scenario panic is resumed on the harness thread only after cleanup.
fn real_slot_scenario(
    view: ViewInstanceId,
    scenario: impl FnOnce(&SharedSurface, &Issuer, SurfaceSlotId, u64, u64) + Send + 'static,
) {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let (tx, rx) = mpsc::channel::<(WindowId, SurfaceSlotId, SlotLease, u64)>();
    let (done, wait) = mpsc::channel();
    let panic = RealOsGuiTest::run_with_app(
        RealWindowOptions::default(),
        move |driver| {
            let mut vh = ViewHost::new(view, AttachEpochAllocator::new().mint());
            vh.mount(plugin_dock_view_spec()).unwrap();
            vh.drain_events();
            driver.create_view_window(
                &WindowSpec::default(),
                ViewMount {
                    host: vh,
                    theme: None,
                },
            )?;
            let surface = driver.surface();
            let mut scenario = Some(scenario);
            Ok(move |ev: DriverEvent, _: &mut dyn WindowDriver| {
                if !matches!(ev, DriverEvent::Tick) {
                    return;
                }
                let Ok((window, slot, lease, token)) = rx.try_recv() else {
                    return;
                };
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let issuer = Issuer {
                        surface: surface.clone(),
                        lease,
                        retiring: Cell::new(None),
                        confirmed_failure: Cell::new(None),
                        attempts: Cell::new(0),
                    };
                    let parent = verify_owner_and_container(
                        &surface, &issuer, window, slot, lease, token, view,
                    );
                    (scenario.take().unwrap())(&surface, &issuer, slot, token, parent);
                }));
                let _ = done.send(result);
            })
        },
        |gui, windows| {
            let window = windows[0];
            let (slot, lease) = lease_real_slot(gui, window, view, &mut Vec::new()).unwrap();
            let token = gui.native_container_token(slot).unwrap().unwrap();
            assert_eq!(gui.redeem_native_lease(lease.raw()).unwrap(), token);
            tx.send((window, slot, lease, token)).unwrap();
            let result = wait.recv_timeout(Duration::from_secs(35)).unwrap();
            if gui.validate_native_lease(lease).is_ok() {
                gui.release_native_lease(lease).unwrap();
            }
            assert!(gui.redeem_native_lease(lease.raw()).is_err());
            assert!(gui.native_lease_retirement(lease).unwrap().is_none());
            gui.unbind_native_slot(window, slot_key()).unwrap();
            gui.release_native_slot(slot).unwrap();
            result
        },
    )
    .unwrap();
    panic.unwrap_or_else(|p| std::panic::resume_unwind(p));
}

/// Identity verification for the freshly leased, childless test
/// container and its owner window — the facts every real-window owner
/// case relies on before touching the container. Returns the owner
/// (parent) window token.
fn verify_owner_and_container(
    surface: &SharedSurface,
    issuer: &Issuer,
    window: WindowId,
    slot: SurfaceSlotId,
    lease: SlotLease,
    token: u64,
    view: ViewInstanceId,
) -> u64 {
    let key = ParentSlotLease::new(lease.raw());
    let generation = issuer.owner_generation();
    let info = surface.validate_lease(lease).unwrap();
    assert_eq!((info.slot, info.seq), (slot, lease.seq()));
    let spec = surface.spec(slot).unwrap().unwrap();
    assert_eq!((spec.window, spec.view), (window, view));
    assert_eq!(generation, lease.raw());
    assert_ne!(token, 0);
    assert_eq!(surface.container_token(slot).unwrap(), Some(token));
    assert_eq!(
        issuer.redeem(&key).unwrap(),
        ParentLease::new(lease.seq(), token)
    );
    assert!(surface.lease_retirement(lease).unwrap().is_none());
    surface.drain_events().unwrap();
    let facts = oschild::inventory(token);
    let parent = facts.parent.unwrap();
    let owner = oschild::inventory(parent);
    let seen = oschild::observe(token);
    assert!(facts.supported && facts.alive && owner.supported && owner.alive);
    assert_ne!(token, parent);
    assert_eq!(
        facts.class_name.as_deref().unwrap(),
        "RuviformSlotContainer"
    );
    assert!(seen.supported && seen.children.is_empty());
    assert_ne!(seen.caller_thread, 0);
    assert_eq!(seen.container_thread, seen.caller_thread);
    for item in [&facts, &owner] {
        assert_eq!(item.process_id, Some(std::process::id()));
        assert_eq!(item.thread_id, Some(seen.caller_thread));
    }
    assert_eq!(surface.redeem(lease.raw()).unwrap(), token);
    parent
}

/// Destroys only the verified test container — never the owner — and
/// confirms the container is gone while the owner survives.
#[expect(unsafe_code)]
fn destroy_test_container(parent: u64, token: u64) {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyWindow, GW_CHILD, GetWindow, IsChild,
    };
    // SAFETY: this UI thread owns the newly leased, childless container.
    unsafe {
        assert_ne!(IsChild(parent as HWND, token as HWND), 0);
        assert!(GetWindow(token as HWND, GW_CHILD).is_null());
        assert_ne!(DestroyWindow(token as HWND), 0);
    }
    assert!(!oschild::inventory(token).alive);
    assert!(oschild::inventory(parent).alive);
}

#[test]
#[ignore = "requires an isolated Windows desktop with a real GPUI slot"]
fn preswept_container_revoke() {
    real_slot_scenario(
        ViewInstanceId::new(631).unwrap(),
        |surface, issuer, slot, token, parent| {
            let key = ParentSlotLease::new(issuer.lease.raw());
            let generation = issuer.owner_generation();
            destroy_test_container(parent, token);
            let events = surface.drain_events().unwrap();
            assert_eq!(events, vec![SlotEvent::LeaseRevoked { slot }]);
            assert_eq!(
                surface.redeem(issuer.lease.raw()).unwrap_err(),
                SlotError::LeaseRevoked
            );
            assert!(matches!(
                issuer.redeem(&key),
                Err(EditorOpError::LeaseRejected)
            ));
            assert!(surface.lease_retirement(issuer.lease).unwrap().is_none());
            assert!(issuer.retiring.get().is_none());
            assert!(surface.container_token(slot).unwrap().is_none());
            issuer.revoke(generation, &key);
            assert_eq!(surface.drain_events().unwrap(), [] as [SlotEvent; 0]);
            assert!(surface.lease_retirement(issuer.lease).unwrap().is_none());
            assert!(issuer.retiring.get().is_none() && issuer.confirmed_failure.get().is_none());
            assert_eq!(issuer.attempts.get(), 0);
            assert!(oschild::inventory(parent).alive);
            let error = issuer
                .retire(generation, &key, L1GuiRetirement::Detached)
                .unwrap_err();
            assert_eq!(error, EditorOpError::LeaseRejected);
            for error in [error, EditorOpError::Timeout, EditorOpError::WindowLost] {
                assert!(!issuer.retirement_confirmed_after_error(
                    generation,
                    &key,
                    L1GuiRetirement::Detached,
                    error,
                ));
            }
            assert_eq!(issuer.attempts.get(), 1);
        },
    );
}

#[test]
#[ignore = "requires an isolated Windows desktop with a real GPUI slot"]
fn retiring_container_loss() {
    real_slot_scenario(
        ViewInstanceId::new(641).unwrap(),
        |surface, issuer, slot, token, parent| {
            let key = ParentSlotLease::new(issuer.lease.raw());
            let generation = issuer.owner_generation();
            issuer.revoke(generation, &key);
            assert_eq!(issuer.attempts.get(), 0);
            let retiring = issuer.retiring.get().unwrap();
            assert_eq!(
                surface.lease_retirement(issuer.lease).unwrap(),
                Some(retiring)
            );
            assert_eq!(retiring.slot(), slot);
            assert_eq!(retiring.lease(), issuer.lease);
            assert!(oschild::inventory(token).alive);
            assert!(oschild::inventory(parent).alive);
            let begin_events = surface.drain_events().unwrap();
            assert_eq!(
                begin_events,
                vec![
                    SlotEvent::LeaseRevoked { slot },
                    SlotEvent::LeaseRetirementStarted {
                        retirement: retiring
                    },
                ]
            );
            assert!(surface.lease_retirement(issuer.lease).unwrap().is_some());
            destroy_test_container(parent, token);
            let error = issuer
                .retire(generation, &key, L1GuiRetirement::Detached)
                .unwrap_err();
            assert_eq!(error, EditorOpError::WindowLost);
            assert_eq!(issuer.attempts.get(), 1);
            assert!(issuer.retirement_confirmed_after_error(
                generation,
                &key,
                L1GuiRetirement::Detached,
                error,
            ));
            assert!(!issuer.retirement_confirmed_after_error(
                generation,
                &key,
                L1GuiRetirement::Detached,
                EditorOpError::Timeout,
            ));
            assert!(!issuer.retirement_confirmed_after_error(
                generation.wrapping_add(1),
                &key,
                L1GuiRetirement::Detached,
                error,
            ));
            assert!(!issuer.retirement_confirmed_after_error(
                generation,
                &key,
                L1GuiRetirement::HostLost,
                error,
            ));
            let retry = issuer
                .retire(generation, &key, L1GuiRetirement::Detached)
                .unwrap_err();
            assert_eq!(retry, error);
            assert_eq!(issuer.attempts.get(), 2);
            let after = surface.drain_events().unwrap();
            assert!(
                after
                    .iter()
                    .all(|event| !matches!(event, SlotEvent::LeaseRetirementFinished { .. }))
            );
            assert!(surface.lease_retirement(issuer.lease).unwrap().is_none());
            assert!(oschild::inventory(parent).alive);
        },
    );
}

fn synthetic_retirement(request: u64) -> LeaseRetirement {
    LeaseRetirement::new(SurfaceSlotId::new(0, 0), SlotLease::new(1), request)
}

#[test]
fn finished_outcome_for_matches_exactly_one_exact_completion() {
    let target = synthetic_retirement(7);
    for outcome in [
        LeaseRetirementOutcome::Timeout,
        LeaseRetirementOutcome::ResourceLost,
    ] {
        let events = vec![
            SlotEvent::LeaseRevoked {
                slot: SurfaceSlotId::new(0, 0),
            },
            SlotEvent::LeaseRetirementStarted { retirement: target },
            SlotEvent::LeaseRetirementFinished {
                retirement: target,
                outcome,
            },
        ];
        assert_eq!(finished_outcome_for(&events, target), Some(outcome));
    }
}

#[test]
fn finished_outcome_for_rejects_inexact_evidence() {
    let target = synthetic_retirement(7);
    let other = synthetic_retirement(8);
    assert_eq!(finished_outcome_for(&[], target), None);
    let unrelated = vec![
        SlotEvent::LeaseRevoked {
            slot: SurfaceSlotId::new(0, 0),
        },
        SlotEvent::LeaseRetirementStarted { retirement: target },
    ];
    assert_eq!(finished_outcome_for(&unrelated, target), None);
    let wrong_token = vec![SlotEvent::LeaseRetirementFinished {
        retirement: other,
        outcome: LeaseRetirementOutcome::ResourceLost,
    }];
    assert_eq!(finished_outcome_for(&wrong_token, target), None);
    let duplicate = vec![
        SlotEvent::LeaseRetirementFinished {
            retirement: target,
            outcome: LeaseRetirementOutcome::ResourceLost,
        },
        SlotEvent::LeaseRetirementFinished {
            retirement: target,
            outcome: LeaseRetirementOutcome::ResourceLost,
        },
    ];
    assert_eq!(finished_outcome_for(&duplicate, target), None);
    let mixed = vec![
        SlotEvent::LeaseRetirementFinished {
            retirement: target,
            outcome: LeaseRetirementOutcome::ResourceLost,
        },
        SlotEvent::LeaseRetirementFinished {
            retirement: other,
            outcome: LeaseRetirementOutcome::Timeout,
        },
    ];
    assert_eq!(finished_outcome_for(&mixed, target), None);
}
