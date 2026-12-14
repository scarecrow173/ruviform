//! The runner's child-owned floating-GUI mechanism (wire v6 — the
//! Issue #872 design, slice 2 / Issue #883; wire v8's
//! `SetGuiFocusTarget`/`SetGuiPopup` of Issue #630 ride the same
//! marshal seam): a lazily spawned UI thread owning the Win32
//! message pump and the container toplevel each instance's editor
//! attaches into, plus the marshal seam that hands GUI verbs from
//! the command thread to that UI thread.
//!
//! ## Topology
//!
//! Every GUI verb (`OpenGui`/`CloseGui`/`SetGuiSize`/
//! `SetGuiVisibility`/`SetGuiFocus`/`SendGuiKey`/
//! `SendGuiPointer`/`SetGuiFocusTarget`/`SetGuiPopup`) is
//! instance-scoped —
//! the envelope `instance` alone names the surface (≤1 surface per
//! instance, so no `GuiHandle` rides a command payload). The command
//! thread resolves the handle and the surface bookkeeping
//! (`InstanceEntry::gui_handle`), then marshals the verb here: the UI
//! thread owns every window object and every plugin GUI hook call.
//! The marshal is **asynchronous** (rf#1316): `Ui::verb` queues the
//! request and returns, so the command loop keeps serving `BlockIn`
//! doorbells — and any later command — while a plugin editor hook
//! runs (or wedges) here; the verdict returns on the serve loop's
//! channel as a deferred `Reply`. The bound on that wait is
//! unchanged — the parent's `command_timeout` → kill still converges
//! a wedged hook — but the child no longer stalls its whole command
//! loop (and with it the audio data plane) waiting for the editor.
//!
//! The container is an owned toplevel (`WS_OVERLAPPED` family),
//! **never** `SetParent`/`WS_CHILD` — the cross-process child
//! embedding Issue #115 rejected. `OpenGui.parent` carries the host
//! HWND only as an owner hint: `payload != 0` applies
//! `SetWindowLongPtrW(GWLP_HWNDPARENT)` best-effort — for an
//! overlapped window that slot *is* the owner handle — coupling
//! Z-order/minimize behavior and nothing else; it does not attach
//! the two windows' input queues (the `AttachThreadInput` coupling
//! #115 bans rides `SetParent`/`WS_CHILD`, not owned toplevels).
//! The plugin's own `open_gui` receives a runner-minted
//! [`ParentLease`] whose payload is the **container** HWND — a
//! plugin that `WS_CHILD`-attaches (the `test_editor` path) then
//! parents inside this process, never across it.
//!
//! ## `unsafe` inventory
//!
//! `unsafe` stays inside this module (`#[expect(unsafe_code)]` on the
//! `mod` declaration in lib.rs): the Win32 calls below, and the one
//! [`SendControlPtr`] handoff — see its SAFETY comment for the
//! exclusive-borrow argument.
//!
//! **RT contract:** everything here is non-RT only — the UI thread
//! serves the control plane, never the audio leg.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Once, mpsc};
use std::thread::{self, JoinHandle};

use ruviform_plugin_core::wire::{self, Command as WireCommand, Reply as WireReply};
use ruviform_plugin_core::{
    ErasedControlPlugin, GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind, GuiSize,
    HostError, ParentLease,
};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_HWNDPARENT, GetClassInfoW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, RealChildWindowFromPoint, RegisterClassW, SW_HIDE, SW_SHOW,
    SWP_NOMOVE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_USER, WNDCLASSW, WS_CLIPCHILDREN, WS_OVERLAPPED,
};

/// The `Opened.capabilities` bitfield this runner reports — `float`
/// (bit 1) + `close` (bit 7) = `0x82`, in `EditorCapabilities` field
/// declaration order (`dock`/`float`/`resize`/`hide_show`/`reparent`/
/// `ime`/`popup`/`close`/`input`/`focus`). Both bits are
/// runner-mechanism facts — an accepted open proves the child can
/// float and close — so the value is constant: `ErasedControlPlugin`
/// carries no per-plugin capability query hook (`open_gui` returns a
/// bare `GuiHandle`), and per-plugin `resize`/`hide_show`/`input`/
/// `focus` support stays unclaimed until the verb executes — the L0
/// `editor_session.rs` precedent ("accepted open is the
/// caps-discovery path"). `dock`/`reparent`/`ime`/`popup` are `0` —
/// the docked family and IME are out of the wire-v6 design scope.
const OPENED_CAPABILITIES: u32 = 0x82;

/// The thread-queue message that wakes the UI thread's pump to drain
/// the marshal channel — `WM_APP`-range (app-private, never a window
/// message).
const WM_GUI_WAKE: u32 = WM_APP + 1;

/// The command thread's handle on the lazily spawned UI thread.
///
/// `Some` on the runner means a live UI thread with a message pump;
/// `None` means no GUI verb has ever needed one — the lazy-start
/// invariant that keeps an audio-only child identical to today.
pub(crate) struct Ui {
    /// Marshal channel — every GUI verb/teardown request travels it.
    tx: mpsc::Sender<GuiRequest>,
    /// The UI thread's Win32 id — the `PostThreadMessageW` wake
    /// target, handed back at spawn after its message queue exists.
    tid: u32,
    /// The thread handle `shutdown` joins.
    join: JoinHandle<()>,
}

impl Ui {
    #[cfg(test)]
    pub(crate) fn disconnected() -> Self {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        Self {
            tx,
            tid: 0,
            join: thread::spawn(|| {}),
        }
    }

    /// Spawns the UI thread and waits for its message queue to exist —
    /// a `PostThreadMessageW` before the queue exists is dropped, so
    /// the thread reports its id only after `PeekMessageW` forced the
    /// queue into being. `loop_tx` is the serve loop's inbound channel —
    /// the thread posts `LoopMsg::UiDied` on it if the pump exits
    /// without a `Shutdown` request (or dies by panic), and
    /// `LoopMsg::RetireDone` when a `RetireControl` teardown completes,
    /// so the command loop can converge fail-closed and gate destroy
    /// replies on the UI half of teardown finishing (rf#1316 rounds
    /// 6–7). `Err(Ipc)` on a spawn/startup failure — the same
    /// child-side OS-resource vocabulary as shm attach.
    pub(crate) fn spawn(loop_tx: mpsc::Sender<crate::LoopMsg>) -> Result<Self, HostError> {
        let (tx, rx) = mpsc::channel::<GuiRequest>();
        let (ready_tx, ready_rx) = mpsc::channel::<u32>();
        let join = thread::Builder::new()
            .name("rvf-l1-gui".into())
            .spawn(move || ui_thread_main(rx, ready_tx, loop_tx))
            .map_err(|_| HostError::Ipc)?;
        let tid = ready_rx.recv().map_err(|_| HostError::Ipc)?;
        Ok(Self { tx, tid, join })
    }

    /// Marshals one GUI verb onto the UI thread **without parking** —
    /// rf#1316: the command loop must keep serving `BlockIn` doorbells
    /// while a plugin editor hook runs (or wedges) on the UI thread,
    /// so the verb's verdict returns asynchronously as a
    /// `LoopMsg::ControlReply` on `reply`, correlated by `reply_id`.
    /// The bound on the wait is unchanged — the parent's
    /// `command_timeout` → kill still converges a wedged hook; what
    /// changed is that the child no longer stalls its whole command
    /// loop waiting for it. `Err(Ipc)` only when the marshal transport
    /// itself is gone (dead UI thread — the send fails before any
    /// request queues).
    pub(crate) fn verb(
        &self,
        instance: u32,
        plugin: *mut dyn ErasedControlPlugin,
        command: WireCommand,
        reply_id: u64,
        reply: mpsc::Sender<crate::LoopMsg>,
    ) -> Result<(), HostError> {
        self.tx
            .send(GuiRequest::Verb {
                instance,
                plugin: SendControlPtr(plugin),
                command,
                reply_id,
                reply,
            })
            .map_err(|_| HostError::Ipc)?;
        wake_ui_thread(self.tid);
        Ok(())
    }

    /// Marshals one non-GUI control command (initialize/activate/
    /// state/capture/parameter/notices) onto the UI thread — the same
    /// asynchronous contract as [`Ui::verb`], producing a
    /// `ControlResult` the command loop finishes into a `Reply`.
    /// `plugin` is the instance's [`ErasedControlPlugin`] face address —
    /// the runner's stored raw pointer, borrowed for this request only;
    /// the audio face never crosses.
    pub(crate) fn control(
        &self,
        plugin: *mut dyn ErasedControlPlugin,
        request: crate::OwnerRequest,
        reply_id: u64,
        reply: mpsc::Sender<crate::LoopMsg>,
    ) -> Result<(), HostError> {
        self.tx
            .send(GuiRequest::Control {
                plugin: SendControlPtr(plugin),
                request,
                reply_id,
                reply,
            })
            .map_err(|_| HostError::Ipc)?;
        wake_ui_thread(self.tid);
        Ok(())
    }

    /// Hands `instance`'s control face to the UI thread for teardown —
    /// `deactivate_control` (when the instance had activated), the
    /// best-effort `close_gui` + container fold, then the face's own
    /// `Drop`, all on the thread that owns it. The request queues
    /// behind every earlier marshal for the instance, so the FIFO
    /// drain guarantees no outstanding `SendControlPtr` borrow
    /// outlives the face — teardown/drop is impossible while
    /// UI-thread use is outstanding by construction, never a
    /// use-after-free. A wedged earlier marshal holds this request
    /// (and the face) forever, which the wedge contract accepts: the
    /// process stays and the parent's `command_timeout` → kill
    /// converges it.
    ///
    /// `retire_id` is the caller's unique token for *this* retire —
    /// echoed back in `LoopMsg::RetireDone` so a stale ack for an
    /// earlier retire of a reused instance id can never release the
    /// wrong destroy replies (rf#1316 round 7).
    ///
    /// Returns `true` when the request queued — the UI thread will
    /// post `LoopMsg::RetireDone` once the face's teardown observably
    /// completes, which is the acknowledgement a deferred
    /// `DestroyInstance` reply waits on (rf#1316 round 7). `false`
    /// means no ack is coming: the send failed (the UI thread is
    /// already dead — its `UiDied` is inbound) and the face was
    /// leaked rather than dropped on the wrong thread.
    pub(crate) fn retire_control(
        &self,
        instance: u32,
        plugin: Box<dyn ErasedControlPlugin>,
        deactivate_control: bool,
        retire_id: u64,
    ) -> bool {
        match self.tx.send(GuiRequest::RetireControl {
            instance,
            plugin,
            deactivate_control,
            retire_id,
        }) {
            Ok(()) => {
                wake_ui_thread(self.tid);
                true
            }
            Err(send_error) => {
                // The UI thread is gone — its pump already posted
                // `LoopMsg::UiDied`, so the serve loop is converging
                // fail-closed and this leaked face dies with the
                // process. Dropping the face here would run its `Drop`
                // (which may tear down UI-owned objects) on the wrong
                // thread, violating the owning-thread contract, so the
                // failed send's request — and its boxed control face —
                // is leaked instead: a defined, process-bounded leak is
                // strictly safer than a wrong-thread teardown (rf#1316
                // round 6).
                std::mem::forget(send_error.0);
                false
            }
        }
    }

    /// Drains the UI thread — every remaining container is destroyed —
    /// then joins it. Called once from the serve loop's
    /// `shutdown_gui` on every exit path, *after* the ready replies
    /// are flushed so this unbounded wait can never hold generated
    /// replies unwritten (rf#1316 round 7); a wedged UI thread never
    /// returns from this (the wedged-join specification: the child
    /// stays put for the parent to kill).
    pub(crate) fn shutdown(self) {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(GuiRequest::Shutdown { reply: reply_tx })
            .is_ok()
        {
            wake_ui_thread(self.tid);
            let _ = reply_rx.recv();
        }
        let _ = self.join.join();
    }
}

/// Posts the wake message to the UI thread's queue. A failed post is
/// harmless: it means the thread is gone, and the queued request's
/// reply sender drops with the dead `Receiver`, ending the caller's
/// wait as a defined `Err(Ipc)` — so the post result is unchecked.
fn wake_ui_thread(tid: u32) {
    // SAFETY: `PostThreadMessageW` accepts any thread id, live or
    // dead — failure is reported through the return code only.
    unsafe {
        PostThreadMessageW(tid, WM_GUI_WAKE, 0, 0);
    }
}

/// One marshal request from the command thread to the UI thread.
enum GuiRequest {
    /// A GUI verb to run against `instance`'s surface — or to open
    /// one (`OpenGui`). Carries the control-face pointer for the hook
    /// calls.
    Verb {
        /// The wire envelope `instance` — the surfaces map key.
        instance: u32,
        /// The instance's control face, hand-borrowed for this
        /// request — dereferenced only here on the UI thread.
        plugin: SendControlPtr,
        /// The GUI `wire::Command` variant verbatim.
        command: WireCommand,
        /// Correlates the deferred reply with the command loop's
        /// pending map — echoed back inside `LoopMsg::ControlReply`.
        reply_id: u64,
        /// The serve loop's inbound channel — the deferred verdict
        /// rides it back as `LoopMsg::ControlReply` so the command
        /// loop (the single stdout writer) emits the `Reply` itself.
        reply: mpsc::Sender<crate::LoopMsg>,
    },
    /// A non-GUI control command to run against the instance's control
    /// face — the same deferred-reply contract as [`GuiRequest::Verb`],
    /// producing a [`crate::ControlResult`] instead of a bare wire
    /// reply so the command loop can finish the op's bookkeeping. No
    /// `instance` key: control ops never touch the surfaces map, so
    /// the face pointer alone names the target.
    Control {
        /// The instance's control face, hand-borrowed for this
        /// request — dereferenced only here on the UI thread.
        plugin: SendControlPtr,
        /// The control request — the wire command plus any
        /// runner-minted capture context.
        request: crate::OwnerRequest,
        /// Correlates the deferred reply with the command loop's
        /// pending map — echoed back inside `LoopMsg::ControlReply`.
        reply_id: u64,
        /// The serve loop's inbound channel — the deferred verdict
        /// rides it back as `LoopMsg::ControlReply`.
        reply: mpsc::Sender<crate::LoopMsg>,
    },
    /// Teardown of `instance`'s control face — runs `deactivate_control`
    /// (when the instance had activated), the best-effort `close_gui`
    /// + container fold, then drops the face **on this thread**.
    ///
    /// The face arrives by value: ownership moved here at marshal time,
    /// so every earlier `SendControlPtr` borrow is guaranteed drained
    /// (FIFO) before the `Drop` runs — no outstanding UI-thread use can
    /// ever outlive the object.
    RetireControl {
        /// The wire envelope `instance` — the surfaces map key.
        instance: u32,
        /// The instance's control face, owned — dropped at the end of
        /// this request's handling.
        plugin: Box<dyn ErasedControlPlugin>,
        /// `true` when the instance had activated — run the control
        /// half of `deactivate` before the fold.
        deactivate_control: bool,
        /// The caller's unique token for this retire — echoed back in
        /// `LoopMsg::RetireDone` so the command loop releases exactly
        /// the destroy replies this ack covers, never a stale or
        /// reused-instance-id one (rf#1316 round 7).
        retire_id: u64,
    },
    /// Process teardown — destroy every remaining container and end
    /// the pump so `shutdown`'s join returns.
    Shutdown {
        /// Oneshot signaling the drain finished.
        reply: mpsc::Sender<()>,
    },
}

/// A `*mut dyn ErasedControlPlugin` handoff between the command thread
/// and the UI thread. `ErasedControlPlugin` is `Send` (the concrete
/// face is movable), but the runner keeps the boxed face as opaque
/// command-side storage and only ever dereferences it here — so the
/// marshal copies the face's stored raw address per request rather
/// than moving ownership or reborrowing a reference. `thread::scope`
/// cannot cover a persistent thread.
#[derive(Copy, Clone)]
struct SendControlPtr(*mut dyn ErasedControlPlugin);

// SAFETY: the two-domain split (rf#1316) is what makes this borrow
// sound, and the stored-pointer handoff is what keeps it exclusive.
// The command thread captures the face's `*mut` **once** at instance
// create — while no marshal is in flight — and thereafter only ever
// *copies* that raw address into each `SendControlPtr`; it never forms
// a `&mut` or `&` to the face again, so no command-side reference can
// alias a live UI-thread borrow. On the UI thread the face is
// dereferenced **only** here — every GUI verb and every non-audio
// control command reaches it through this marshal — and the pump
// services requests strictly one at a time, so the `&mut *plugin`
// formed in `run_verb`/`run_control_on_face`/`retire_control` is
// exclusive: at most one such borrow is ever live. The command
// thread's `process_host`/`BlockIn` work runs on the *audio* face — a
// different object — so the wedged-editor-hook case that motivated
// rf#1316 can never alias the control face at all. The pointer can
// never dangle: the owning `InstanceEntry` outlives every in-flight
// marshal because teardown never drops the face command-side — it
// hands the `Box` to [`GuiRequest::RetireControl`], which the FIFO
// drain runs only after every earlier borrow completes. A wedged
// earlier marshal holds the retire request (and the face) forever —
// the defined leak the wedge contract accepts, converged by the
// parent's `command_timeout` → kill.
unsafe impl Send for SendControlPtr {}

/// The UI thread body: the instance → container bookkeeping and the
/// pump that serves both Win32 messages and the marshal channel.
/// `rx`/`ready`/`loop_tx` are owned — the `move`d spawn closure
/// transfers them; channel ops borrow `&self` so nothing here
/// "consumes" them by value-shape, hence the scoped permit.
///
/// rf#1316 round 7 — the pump runs under a panic boundary. ANY unwind
/// inside it — a plugin control-face `Drop` panicking in
/// `retire_control`, a Win32 wrapper bug, anything — is a UI-thread
/// death just as `GetMessageW` returning `WM_QUIT`/error is: the
/// marshal seam is gone, so the death is *reported* (`UiDied` → the
/// serve loop converges fail-closed) instead of killing the thread
/// silently and leaving every later `retire_control` send-failure to
/// leak a face. The panic is then resumed so the thread still dies by
/// it and the default hook reports the payload.
#[expect(clippy::needless_pass_by_value)]
fn ui_thread_main(
    rx: mpsc::Receiver<GuiRequest>,
    ready: mpsc::Sender<u32>,
    loop_tx: mpsc::Sender<crate::LoopMsg>,
) {
    // Force the thread's message queue into existence before
    // reporting readiness — `PostThreadMessageW` against a thread
    // with no queue is silently dropped.
    let mut msg = MSG::default();
    // SAFETY: `msg` is a valid out-pointer; the NULL hwnd and the
    // NOREMOVE flag make this a pure queue-creation probe.
    unsafe {
        PeekMessageW(&raw mut msg, ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
    }
    // SAFETY: called on the thread whose id is being read.
    let tid = unsafe { GetCurrentThreadId() };
    let _ = ready.send(tid);

    let mut surfaces: HashMap<u32, GuiSurface> = HashMap::new();
    // The pump loop returns `true` only on a clean `Shutdown` request —
    // every other exit (a `GetMessageW` `WM_QUIT`/error, or a caught
    // panic) is a death the serve loop must hear about.
    let pump = catch_unwind(AssertUnwindSafe(|| -> bool {
        loop {
            // SAFETY: `msg` is a valid out-pointer; NULL hwnd receives
            // this thread's window and thread-queue messages.
            let got = unsafe { GetMessageW(&raw mut msg, ptr::null_mut(), 0, 0) };
            if got <= 0 {
                // WM_QUIT (0) or an error (-1) — no normal path posts
                // either; leave the loop for the death report below.
                break;
            }
            // SAFETY: `msg` holds the message `GetMessageW` just
            // delivered; both calls are the standard pump shape.
            unsafe {
                TranslateMessage(&raw const msg);
                DispatchMessageW(&raw const msg);
            }
            // Any message — the wake post included — is a drain point:
            // every queued marshal request is serviced, oldest first.
            while let Ok(request) = rx.try_recv() {
                match request {
                    GuiRequest::Verb {
                        instance,
                        plugin,
                        command,
                        reply_id,
                        reply,
                    } => {
                        let result = run_verb(&mut surfaces, instance, plugin, command);
                        // The deferred verdict rides the serve loop's
                        // channel — the command loop (single stdout
                        // writer) emits the `Reply` itself, so a wedged
                        // verb stalls only its own reply, never the loop.
                        let _ = reply.send(crate::LoopMsg::ControlReply {
                            reply_id,
                            result: Ok(crate::ControlResult::Reply(result)),
                        });
                    }
                    GuiRequest::Control {
                        plugin,
                        request,
                        reply_id,
                        reply,
                        ..
                    } => {
                        // SAFETY: same `SendControlPtr` contract as
                        // `run_verb` — the control face is dereferenced
                        // only here; the request is consumed by this call.
                        let control = unsafe { &mut *plugin.0 };
                        let result = match request {
                            crate::OwnerRequest::Wire(command) => {
                                crate::run_control_on_face(control, &command)
                            }
                            crate::OwnerRequest::Service => {
                                crate::run_service(control).map(crate::ControlResult::Serviced)
                            }
                        };
                        let _ = reply.send(crate::LoopMsg::ControlReply { reply_id, result });
                    }
                    GuiRequest::RetireControl {
                        instance,
                        plugin,
                        deactivate_control,
                        retire_id,
                    } => {
                        retire_control(&mut surfaces, instance, plugin, deactivate_control);
                        // The UI half of instance teardown observably
                        // finished — acknowledge so a deferred
                        // `DestroyInstance` reply can land (rf#1316
                        // round 7). `retire_id` pins the ack to *this*
                        // retire so a reused instance id's stale ack
                        // can never release the wrong replies.
                        // Best-effort: if the serve loop is already
                        // gone the child is exiting and the ack is moot.
                        let _ = loop_tx.send(crate::LoopMsg::RetireDone { retire_id });
                    }
                    GuiRequest::Shutdown { reply } => {
                        destroy_all(&mut surfaces);
                        let _ = reply.send(());
                        return true;
                    }
                }
            }
        }
        false
    }));
    if let Ok(true) = pump {
        // A clean `Shutdown` drained the pump — normal process exit,
        // no death to report.
    } else {
        // The pump exited without a `Shutdown` request — `GetMessageW`
        // returned `WM_QUIT` or an error — OR it died by panic. Either
        // way the marshal seam is dead: best-effort container cleanup,
        // then tell the serve loop so the child converges fail-closed
        // rather than keep running audio while each create/destroy
        // cycle leaks another control face (rf#1316 rounds 6–7). The
        // send is best-effort — if the loop is already gone the child
        // is exiting anyway and the death is moot.
        // `destroy_all` drops control faces whose `Drop` may itself
        // panic — the very death being reported can originate there
        // — so cleanup runs under its own boundary: a second panic
        // must never swallow the `UiDied` that follows.
        let _ = catch_unwind(AssertUnwindSafe(|| destroy_all(&mut surfaces)));
        let _ = loop_tx.send(crate::LoopMsg::UiDied);
    }
    // A caught panic still kills the thread — resume it so the default
    // hook reports the payload and the join observes the death. The
    // `UiDied` above was already sent, so the serve loop converges
    // regardless of how the unwind propagates.
    if let Err(payload) = pump {
        resume_unwind(payload);
    }
}

/// Runs one GUI verb on the UI thread and produces its wire reply.
/// `plugin` is the exclusive borrow the marshal handoff supplies —
/// valid only for this call. `command` is by value (the verb is
/// consumed semantics) though every payload field is `Copy`, hence
/// the scoped permit.
#[expect(clippy::needless_pass_by_value)]
fn run_verb(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    plugin: SendControlPtr,
    command: WireCommand,
) -> Result<WireReply, HostError> {
    // SAFETY: the `SendControlPtr` contract licenses this borrow — the
    // control face is dereferenced only on this UI thread, so the
    // `&mut` is exclusive for the call's duration and never stored.
    let plugin = unsafe { &mut *plugin.0 };
    // rf#1242: `OpenGui{Docked}` is refused on the command thread
    // before marshal — keep the identical defined verdict here as a
    // totality backstop if the dispatch order ever changes. The
    // cross-process `WS_CHILD`/`SetParent` topology Issue #115
    // banned is never attempted, and no floating surface is
    // substituted.
    if matches!(
        &command,
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Docked,
            ..
        }
    ) {
        return Err(HostError::Unsupported);
    }
    match command {
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent,
            size,
        } => open_floating(surfaces, instance, plugin, parent, size),
        WireCommand::CloseGui => {
            // The command thread only marshals a close with a live
            // surface; a missing map entry is the same defined
            // no-surface vocabulary.
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, ErasedControlPlugin::close_gui).and_then(|inner| inner)?;
            if let Some(surface) = surfaces.remove(&instance) {
                destroy_container(surface.hwnd);
            }
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiSize { size } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, |plugin| plugin.set_gui_size(size)).and_then(|inner| inner)?;
            // The container follows the negotiated size — a plugin
            // whose constraint hook adjusted the rect carries the
            // final geometry on its own view, so the runner sizes
            // the container to the requested logical size (the same
            // unit≈pixel deviation the attach path documents).
            if let Some(surface) = surfaces.get(&instance) {
                resize_container(surface.hwnd, size);
            }
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiVisibility { visible } => {
            // Container show/hide only — the plugin's
            // `set_gui_visibility` hook is deliberately not called:
            // `Hidden`/`Shown` is a container state, not a view
            // detach (D-verbs).
            let Some(surface) = surfaces.get(&instance) else {
                return Err(HostError::InvalidValue);
            };
            set_container_visible(surface.hwnd, visible != 0);
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiFocus { focused } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, |plugin| plugin.set_gui_focus(focused != 0))
                .and_then(|inner| inner)?;
            Ok(WireReply::Ok)
        }
        WireCommand::SendGuiKey { event } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, |plugin| plugin.send_gui_key(event)).and_then(|inner| inner)?;
            Ok(WireReply::Ok)
        }
        WireCommand::SendGuiPointer { event } => {
            let Some(surface) = surfaces.get_mut(&instance) else {
                return Err(HostError::InvalidValue);
            };
            deliver_pointer(surface, event);
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiFocusTarget { target } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            // Verbatim forward — `HostWindow` included: the
            // container HWND already reached the plugin as
            // `open_gui`'s runner-minted `ParentLease` payload, so
            // the hook carries the same delivery-is-a-focus-intent
            // contract `EditorElement` documents, never an OS-focus
            // claim the runner would have to fake (Issue #630).
            crate::guarded(plugin, |plugin| plugin.set_gui_focus_target(target))
                .and_then(|inner| inner)?;
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiPopup { kind, open } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, |plugin| plugin.set_gui_popup(kind, open != 0))
                .and_then(|inner| inner)?;
            Ok(WireReply::Ok)
        }
        // Unreachable — the command thread only marshals the GUI
        // family — kept so `run_verb` is total.
        _ => Err(HostError::Unsupported),
    }
}

/// `OpenGui` with `mode = Floating`: the child-owned container
/// toplevel, the `SetOwner` owner hint, then `plugin.open_gui` under
/// a runner-minted [`ParentLease`] carrying the **container** HWND —
/// the reading that keeps a `WS_CHILD`-attaching plugin (e.g.
/// `test_editor`) inside this process (#115's banned cross-process
/// `SetParent`/`WS_CHILD` never happens). The wire `parent` is
/// consumed only as the owner hint and never reaches the plugin.
fn open_floating(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    plugin: &mut (dyn ErasedControlPlugin + 'static),
    parent: ParentLease,
    size: GuiSize,
) -> Result<WireReply, HostError> {
    if let Some(surface) = surfaces.get(&instance) {
        let surface_hwnd = surface.hwnd;
        // A second `OpenGui` on a live surface gets the plugin's own
        // decline — the ≤1-surface rule lives in the hook contract
        // (the VST3 `view.is_some()` → `PluginFailed` precedent),
        // never in a runner-side gate. The hook is still called; a
        // floating surface supplies its live container lease.
        let payload = surface_hwnd as u64;
        return crate::guarded(plugin, |plugin| {
            plugin.open_gui(ParentLease::new(parent.generation(), payload))
        })
        .and_then(|inner| inner)
        .map(|gui| WireReply::Opened {
            gui,
            capabilities: OPENED_CAPABILITIES,
        });
    }
    let Some(hwnd) = create_container(size) else {
        // Child-side OS resource failure — the `Ipc` vocabulary the
        // shm attach precedent established. The open fails defined
        // and the child/UI thread stay alive.
        return Err(HostError::Ipc);
    };
    if parent.payload() != 0 {
        // Best-effort owner hint — a failed association still leaves
        // a valid open (design Risks: strict owner validation is a
        // Deferred concern).
        set_owner(hwnd, parent.payload());
    }
    match crate::guarded(plugin, |plugin| {
        plugin.open_gui(ParentLease::new(parent.generation(), hwnd as u64))
    })
    .and_then(|inner| inner)
    {
        Ok(gui) => {
            surfaces.insert(
                instance,
                GuiSurface {
                    hwnd,
                    buttons_down: 0,
                },
            );
            Ok(WireReply::Opened {
                gui,
                capabilities: OPENED_CAPABILITIES,
            })
        }
        Err(error) => {
            // The hook declined — fold the container back so no
            // bookkeeping or window is left behind.
            destroy_container(hwnd);
            Err(error)
        }
    }
}

/// `RetireControl` workhorse — the instance's control-face teardown,
/// all best-effort and all on this (owning) thread: the control half
/// of `deactivate` when the instance had activated, the plugin's
/// `close_gui` plus the container fold when a surface exists, then the
/// face's own `Drop`. Because the request carried the `Box` by value
/// and the channel is FIFO, every earlier `SendControlPtr` borrow for
/// this instance has already completed — the `Drop` here is the only
/// drop the face ever gets, on the thread its thread-affine objects
/// were created for.
fn retire_control(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    mut plugin: Box<dyn ErasedControlPlugin>,
    deactivate_control: bool,
) {
    if deactivate_control {
        let _ = crate::guarded(&mut *plugin, ErasedControlPlugin::deactivate_control);
    }
    if surfaces.contains_key(&instance) {
        let _ = crate::guarded(&mut *plugin, ErasedControlPlugin::close_gui);
        if let Some(surface) = surfaces.remove(&instance) {
            destroy_container(surface.hwnd);
        }
    }
    drop(plugin);
}

/// Destroys every live container — `Shutdown`/abnormal pump exit.
/// Plugin hooks are never called here: they only ever run inside a
/// request that hand-carries the plugin pointer.
fn destroy_all(surfaces: &mut HashMap<u32, GuiSurface>) {
    for (_instance, surface) in surfaces.drain() {
        destroy_container(surface.hwnd);
    }
}

// --- pointer delivery (wire v17, rf#1242 Phase 3) -------------------------
//
// `SendGuiPointer` is HWND-message-level: the formats this boundary
// serves expose no pointer verbs on their editor API (VST3 `IPlugView`
// carries key verbs and `onWheel` only), so the wire vocabulary's
// message-shaped kinds map onto the `WM_*` mouse messages a plugin's
// own window procedure consumes. Delivery hit-tests *inside* the
// container — `RealChildWindowFromPoint` sees only this surface's
// descendants, never the desktop z-order — which is exactly what lets
// a concealed (dock-occluded) surface still receive pointer events the
// OS hit-test would deny a physical cursor.

/// One instance's live GUI surface — the container HWND plus the
/// synthesized pointer-button state `SendGuiPointer` maintains so
/// `WM_MOUSEMOVE`/button/wheel `wParam`s carry the same `MK_*`
/// held-button bits a real OS stream implies.
struct GuiSurface {
    /// The child-owned container toplevel.
    hwnd: HWND,
    /// Held-button bitmask for `MK_*` wParam synthesis — bit `0x1`
    /// left, `0x2` right, `0x4` middle; set on `ButtonDown`/
    /// `DoubleClick`, cleared on `ButtonUp`. Scoped to this surface:
    /// the OS-global button state a physical stream implies,
    /// reproduced per surface because delivery is synthesized.
    buttons_down: u8,
}

/// `buttons_down` bit for the primary (left) button.
const POINTER_BIT_LEFT: u8 = 0x1;
/// `buttons_down` bit for the secondary (right) button.
const POINTER_BIT_RIGHT: u8 = 0x2;
/// `buttons_down` bit for the middle button.
const POINTER_BIT_MIDDLE: u8 = 0x4;

// `MK_*` wParam bits — the winuser.h ABI constants windows-sys does
// not export; the dock-test lane's `VK_*` precedent applies (stable
// OS values, kept local so no feature edge is added for four ints).
/// `MK_LBUTTON` — the left button is held.
const MK_LBUTTON_W: u32 = 0x0001;
/// `MK_RBUTTON` — the right button is held.
const MK_RBUTTON_W: u32 = 0x0002;
/// `MK_SHIFT` — Shift is held.
const MK_SHIFT_W: u32 = 0x0004;
/// `MK_CONTROL` — Ctrl is held.
const MK_CONTROL_W: u32 = 0x0008;
/// `MK_MBUTTON` — the middle button is held.
const MK_MBUTTON_W: u32 = 0x0010;

/// The `buttons_down` bit one [`GuiPointerButton`] maps to — `0`
/// for a `#[non_exhaustive]` button this revision does not map:
/// conservative, the event still posts and only the `MK_*` mirror
/// stays unaware of the unknown button.
fn pointer_button_bit(button: GuiPointerButton) -> u8 {
    match button {
        GuiPointerButton::Left => POINTER_BIT_LEFT,
        GuiPointerButton::Right => POINTER_BIT_RIGHT,
        GuiPointerButton::Middle => POINTER_BIT_MIDDLE,
        _ => 0,
    }
}

/// The `WM_*` mouse message one [`GuiPointerKind`] maps to — the
/// Win32 leg of the message-shaped pointer vocabulary, or `None`
/// for a `#[non_exhaustive]` kind/button this revision has no
/// delivery for (the wire version carrying it would bump past what
/// this runner decodes anyway, so `None` is unreachable in
/// practice). `Wheel` maps to `WM_MOUSEWHEEL` here for totality;
/// `deliver_pointer` handles the wheel leg separately because its
/// `lParam` is screen-space.
fn pointer_message(kind: GuiPointerKind) -> Option<u32> {
    Some(match kind {
        GuiPointerKind::Move => WM_MOUSEMOVE,
        GuiPointerKind::ButtonDown(button) => match button {
            GuiPointerButton::Left => WM_LBUTTONDOWN,
            GuiPointerButton::Right => WM_RBUTTONDOWN,
            GuiPointerButton::Middle => WM_MBUTTONDOWN,
            _ => return None,
        },
        GuiPointerKind::ButtonUp(button) => match button {
            GuiPointerButton::Left => WM_LBUTTONUP,
            GuiPointerButton::Right => WM_RBUTTONUP,
            GuiPointerButton::Middle => WM_MBUTTONUP,
            _ => return None,
        },
        GuiPointerKind::DoubleClick(button) => match button {
            GuiPointerButton::Left => WM_LBUTTONDBLCLK,
            GuiPointerButton::Right => WM_RBUTTONDBLCLK,
            GuiPointerButton::Middle => WM_MBUTTONDBLCLK,
            _ => return None,
        },
        GuiPointerKind::Wheel { .. } => WM_MOUSEWHEEL,
        _ => return None,
    })
}

/// The `wParam` modifier/button bits one synthesized mouse message
/// carries — `MK_*` held-button state from `buttons_down` plus the
/// [`GuiModifiers`] bits the Win32 `MK_*` vocabulary can represent:
/// `SHIFT`→`MK_SHIFT`, `CONTROL`/`COMMAND`→`MK_CONTROL` (on Windows
/// the command modifier *is* Control — `GuiModifiers`' own doc), and
/// `ALTERNATE`, which has no `MK_*` slot and drops — the documented
/// lossy leg.
fn pointer_wparam(buttons_down: u8, modifiers: GuiModifiers) -> u32 {
    let mut bits = 0u32;
    if buttons_down & POINTER_BIT_LEFT != 0 {
        bits |= MK_LBUTTON_W;
    }
    if buttons_down & POINTER_BIT_RIGHT != 0 {
        bits |= MK_RBUTTON_W;
    }
    if buttons_down & POINTER_BIT_MIDDLE != 0 {
        bits |= MK_MBUTTON_W;
    }
    if modifiers.contains(GuiModifiers::SHIFT) {
        bits |= MK_SHIFT_W;
    }
    if modifiers.contains(GuiModifiers::CONTROL) || modifiers.contains(GuiModifiers::COMMAND) {
        bits |= MK_CONTROL_W;
    }
    bits
}

/// The low 16 bits of `v` zero-extended — one `MAKELPARAM` field.
/// Truncation is the macro's semantics: client coords outside
/// `[-32768, 32767]` wrap into the signed field exactly as the OS
/// packs them.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn param_field(v: i32) -> u32 {
    u32::from(v as u16)
}

/// `MAKELPARAM(x, y)` — client coordinates packed LOWORD/HIWORD with
/// sign-extended 16-bit fields, the layout `WM_*` mouse messages
/// carry.
fn mouse_lparam(x: i32, y: i32) -> isize {
    ((param_field(x) | (param_field(y) << 16)).cast_signed()) as isize
}

/// `SendGuiPointer` delivery: synthesizes the platform's pointer
/// messages into the plugin GUI surface. `x`/`y` arrive in
/// container-client logical units (the `GuiSize` convention — mapped
/// 1:1 onto device pixels, but through [`gui_coord`], not the
/// size-flooring [`gui_len`]: `0` and negatives stay meaningful
/// coordinates); the hit-test finds the
/// deepest visible descendant under the point and the message lands
/// there carrying that child's client coordinates — exactly where a
/// physical click at the same spot would land were this surface
/// topmost. A point resolving to no descendant — outside the
/// container's client bounds, or over chrome no child covers — is a
/// defined drop: an uncaptured surface receives no out-of-bounds
/// pointer messages, and the reply still reports `Ok`.
fn deliver_pointer(surface: &mut GuiSurface, event: GuiPointerEvent) {
    // Button state transitions first — the OS updates its button
    // state before dispatching the message, so the event's own
    // button is already reflected in the wParam it carries (a
    // `ButtonUp` wParam excludes the released button; a `Move`
    // during a drag carries `MK_LBUTTON`).
    match event.kind {
        GuiPointerKind::ButtonDown(button) | GuiPointerKind::DoubleClick(button) => {
            surface.buttons_down |= pointer_button_bit(button);
        }
        GuiPointerKind::ButtonUp(button) => {
            surface.buttons_down &= !pointer_button_bit(button);
        }
        // `Move`, `Wheel` and any `#[non_exhaustive]` kind this
        // revision does not name carry no button transition.
        _ => {}
    }
    let (Some(x), Some(y)) = (gui_coord(event.x), gui_coord(event.y)) else {
        return;
    };
    // SAFETY: `pt` is a valid POINT on the stack; `RealChildWindowFromPoint`
    // takes the parent's client coordinates and searches only this
    // window's own descendant tree — never the desktop z-order.
    let target = unsafe { RealChildWindowFromPoint(surface.hwnd, POINT { x, y }) };
    if target.is_null() {
        return;
    }
    let wparam = pointer_wparam(surface.buttons_down, event.modifiers);
    if let GuiPointerKind::Wheel { delta } = event.kind {
        // `WM_MOUSEWHEEL`'s lParam is *screen* coordinates — the
        // cursor position the message describes, not client space.
        let mut screen = POINT { x, y };
        // SAFETY: `screen` is a valid in/out POINT; `surface.hwnd` is
        // a live container this module created on this thread.
        unsafe {
            ClientToScreen(surface.hwnd, &raw mut screen);
        }
        // SAFETY: `target` is a live descendant (or the container
        // itself) of a window this module owns; `PostMessageW` is
        // async-safe and queues to the owning thread — this thread.
        unsafe {
            PostMessageW(
                target,
                WM_MOUSEWHEEL,
                ((delta.cast_unsigned() << 16) | wparam) as usize,
                mouse_lparam(screen.x, screen.y),
            );
        }
        return;
    }
    let Some(message) = pointer_message(event.kind) else {
        return;
    };
    // Map the container-client point into the target's own client
    // space — the coordinate frame its window procedure reads —
    // through the screen-space pivot (`ClientToScreen` on the
    // container, `ScreenToClient` on the target), the same transform
    // `MapWindowPoints` performs without needing that export.
    let mut pt = POINT { x, y };
    // SAFETY: `pt` is a valid in/out POINT; both handles are live
    // windows on this thread.
    unsafe {
        ClientToScreen(surface.hwnd, &raw mut pt);
        ScreenToClient(target, &raw mut pt);
    }
    // SAFETY: same live-handle contract as the wheel leg.
    unsafe {
        PostMessageW(target, message, wparam as usize, mouse_lparam(pt.x, pt.y));
    }
}

// --- container toplevel -------------------------------------------------

/// The wide container class name — `"RuviformL1GuiContainer"`.
fn class_name() -> Vec<u16> {
    "RuviformL1GuiContainer"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// This module's `HINSTANCE`, captured at registration — the
/// `hInstance` argument `CreateWindowExW` reuses. `UNCHANGED_REFCOUNT`
/// keeps the lookup free of refcount side effects; `FROM_ADDRESS`
/// anchors the lookup inside this binary rather than
/// `GetModuleHandleW(NULL)` (which would report a host EXE's module
/// if this code were ever statically linked into one — it is a
/// `.exe` runner, but the cheap precision costs nothing).
///
/// # Safety
/// `class_name` is a function in this module, so its address is a
/// valid `FROM_ADDRESS` anchor.
fn module_instance() -> HINSTANCE {
    let mut module: HINSTANCE = ptr::null_mut();
    // SAFETY: `class_name`'s code address lies inside this module;
    // `module` is a valid out-pointer.
    unsafe {
        let found = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            class_name as *const u16,
            &raw mut module,
        );
        if found == 0 { ptr::null_mut() } else { module }
    }
}

/// Set once the container class registration succeeded (or was found
/// already registered — a second copy of this module in one process
/// cannot exist, but `RegisterClassW` failure is still checked
/// through `GetClassInfoW` like the `test_editor` precedent).
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Registers the container class once per process. The class's
/// `lpfnWndProc` is `DefWindowProcW` — the container is a
/// message-receiving toplevel that needs no custom behavior, and a
/// `DefWindowProcW` class can never dangle a proc pointer the way a
/// module-local `wnd_proc` could if this code were ever moved into
/// an unloadable module (the `test_editor` rationale, kept).
fn ensure_container_class() -> bool {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let name = class_name();
        // SAFETY: `name`/`class` outlive the calls (Windows copies
        // neither `lpszClassName` nor the struct — the name is kept
        // alive by `mem::forget` below); `hInstance` is this module's
        // own. `hbrBackground` stays NULL — the container is always
        // hidden or covered by the plugin child, so it needs no
        // brush.
        unsafe {
            let hinstance = module_instance();
            let class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: ptr::null_mut(),
                hCursor: ptr::null_mut(),
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: name.as_ptr(),
            };
            if RegisterClassW(&raw const class) != 0 {
                CLASS_REGISTERED.store(true, Ordering::Release);
            } else {
                let mut existing: WNDCLASSW = std::mem::zeroed();
                let exists = GetClassInfoW(hinstance, name.as_ptr(), &raw mut existing) != 0;
                CLASS_REGISTERED.store(exists, Ordering::Release);
            }
        }
        std::mem::forget(name);
    });
    CLASS_REGISTERED.load(Ordering::Acquire)
}

/// Creates one invisible container toplevel for `instance`'s editor.
/// `WS_OVERLAPPED | WS_CLIPCHILDREN`, born hidden — `SetGuiVisibility`
/// owns show/hide; `CLIPCHILDREN` keeps the (no-op) container paint
/// out of the plugin child's area. `size` `{0,0}` defers to a
/// default extent (the plugin-preferred-size vocabulary — the
/// container itself is resizable later by `SetGuiSize`).
/// `None` on any Win32 failure — the caller maps it to
/// `Err(HostError::Ipc)`.
fn create_container(size: GuiSize) -> Option<HWND> {
    if !ensure_container_class() {
        return None;
    }
    let name = class_name();
    let (width, height) = container_dimensions(size);
    // SAFETY: the class is registered, `name` outlives the
    // synchronous call (the system does not retain the pointer), and
    // the returned HWND is owned by the caller until
    // `destroy_container`. An overlapped toplevel with no parent,
    // no menu.
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            name.as_ptr(),
            ptr::null(),
            WS_OVERLAPPED | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            0,
            width,
            height,
            ptr::null_mut(),
            ptr::null_mut(),
            module_instance(),
            ptr::null(),
        )
    };
    if hwnd.is_null() { None } else { Some(hwnd) }
}

/// The window dimensions for `size` — `{0,0}` (the
/// plugin-preferred-size marker) maps to `CW_USEDEFAULT`; a nonzero
/// logical size maps 1:1 onto device pixels, the same unit≈pixel
/// deviation the `GuiSize` → `ViewRect` mapping already documents.
fn container_dimensions(size: GuiSize) -> (i32, i32) {
    if size.width > 0.0 && size.height > 0.0 {
        (gui_len(size.width), gui_len(size.height))
    } else {
        (CW_USEDEFAULT, 0)
    }
}

/// Logical-unit → device-pixel conversion with a sane floor — a
/// non-finite or out-of-range size clamps rather than panics (the
/// wire `GuiSize` carries `f64`s whose decode only bounds finiteness
/// through the codec's own checks).
fn gui_len(logical: f64) -> i32 {
    #[expect(clippy::cast_possible_truncation)]
    {
        if logical.is_finite() {
            logical.round().clamp(1.0, f64::from(i32::MAX)) as i32
        } else {
            1
        }
    }
}

/// Logical-unit → device-pixel conversion for pointer *positions* —
/// deliberately NOT [`gui_len`]: a size floors at 1 device pixel, but
/// a position's `0` and negatives are meaningful client coordinates
/// (the surface's own origin and its out-of-bounds drop region). Only
/// non-finite or out-of-`i32` values have no representation and drop;
/// the wire codec already rejects non-finite, so `None` here is the
/// runner's own defensive bound for a directly-constructed event.
fn gui_coord(logical: f64) -> Option<i32> {
    if !logical.is_finite() {
        return None;
    }
    let rounded = logical.round();
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&rounded) {
        return None;
    }
    #[expect(clippy::cast_possible_truncation)]
    Some(rounded as i32)
}

/// `SetWindowLongPtrW(GWLP_HWNDPARENT)` — the owner association the
/// floating `parent` hint carries. `GWLP_HWNDPARENT` couples Z-order and
/// minimize/restore behavior **only**: it never attaches the two
/// windows' input queues — the `AttachThreadInput` coupling Issue
/// #115 bans rides `SetParent`/`WS_CHILD`, not owned toplevels
/// (design, Verification Notes — reconfirmed against the Win32
/// docs). Best-effort: the return (the previous owner) is unchecked
/// and a failed association leaves the open valid.
fn set_owner(hwnd: HWND, owner_payload: u64) {
    // SAFETY: `hwnd` is a live container this module created; the
    // owner value is an opaque handle token — Windows validates it.
    unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_HWNDPARENT,
            isize::try_from(owner_payload).unwrap_or(isize::MAX),
        );
    }
}

/// `ShowWindow(SW_SHOW/SW_HIDE)` — the container visibility the
/// `SetGuiVisibility` verb owns (the plugin view itself survives
/// either way).
fn set_container_visible(hwnd: HWND, visible: bool) {
    // SAFETY: `hwnd` is a live container this module created.
    unsafe {
        ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
}

/// `SetWindowPos` size-only — keeps position and Z-order.
fn resize_container(hwnd: HWND, size: GuiSize) {
    // SAFETY: `hwnd` is a live container this module created;
    // `SetWindowPos` on an already-dead handle is a defined no-op
    // error.
    unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            0,
            0,
            gui_len(size.width),
            gui_len(size.height),
            SWP_NOMOVE | SWP_NOZORDER,
        );
    }
}

/// `DestroyWindow` — must run on the UI thread that owns the HWND
/// (which is exactly where every caller of this sits).
fn destroy_container(hwnd: HWND) {
    // SAFETY: `hwnd` is a container this module created on this
    // thread; calling on the owning thread is the `DestroyWindow`
    // contract.
    unsafe {
        DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `GWLP_HWNDPARENT` round-trip — the headless-checkable bound of the
    /// `SetOwner` non-coupling contract: the association write reads
    /// back verbatim through `GetWindowLongPtrW`, pinning that what
    /// was applied is the owner association and only that (input-
    /// queue coupling would need `SetParent`/`AttachThreadInput`,
    /// which this code never calls). A session-0 window station that
    /// cannot create the containers is an honest environment skip,
    /// not a failure — interactive re-verification stays with the
    /// lane work (#886).
    #[test]
    fn gwlp_owner_association_reads_back() {
        let default = GuiSize {
            width: 0.0,
            height: 0.0,
        };
        let Some(owner) = create_container(default) else {
            eprintln!(
                "gui tests: container creation unavailable in this session — GWLP_HWNDPARENT read-back not run"
            );
            return;
        };
        let Some(hwnd) = create_container(default) else {
            destroy_container(owner);
            eprintln!(
                "gui tests: second container unavailable — GWLP_HWNDPARENT read-back not run"
            );
            return;
        };
        let owner_isize = isize::try_from(owner as u64).expect("HWND fits isize");
        set_owner(hwnd, owner as u64);
        // SAFETY: `hwnd` is a live container created above.
        let read_back = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT)
        };
        assert_eq!(
            read_back, owner_isize,
            "GWLP_HWNDPARENT must read back the association verbatim"
        );
        destroy_container(hwnd);
        destroy_container(owner);
    }
}
