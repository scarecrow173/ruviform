//! The runner's floating-GUI mechanism (wire v6 — the Issue #872
//! design, slice 2 / Issue #883; wire v8's
//! `SetGuiFocusTarget`/`SetGuiPopup` of Issue #630 ride the same
//! marshal seam) plus the production direct-docked mechanism of
//! rf#1735: a lazily spawned UI thread owns the Win32 message pump,
//! every child-owned floating container, and every plugin GUI hook
//! call. Docked attach borrows the host-redeemed parent only for the
//! plugin hook; the host keeps ownership of that window.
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
//! (`InstanceEntry::gui_state`), then marshals the verb here: the UI
//! thread owns every window object and every plugin GUI hook call.
//! The marshal is **asynchronous** (rf#1316): `Ui::verb` queues the
//! request and returns, so the command loop keeps serving `BlockIn`
//! doorbells — and any later command — while a plugin editor hook
//! runs (or wedges) here; the verdict returns on the serve loop's
//! channel as a deferred `Reply`. The bound on that wait is
//! unchanged — the parent's `command_timeout` → kill still converges
//! a wedged hook — but the child no longer stalls its whole command
//! loop (and with it the audio data plane) waiting for the editor.
//! The UI FIFO is still shared by all instances in this child: even a
//! healthy but slow hook delays subsequently queued sibling editor verbs.
//!
//! A floating container is an unowned top-level on the runner's UI
//! thread. A cross-thread owner/owned relationship, even within one
//! process, can implicitly attach the Windows input queues just like a
//! parent/child relationship. An owner HWND from the host is not safe
//! metadata. Floating therefore refuses a nonzero parent payload;
//! callers that require ownership receive `Unsupported`, not a
//! misleading open. See
//! <https://devblogs.microsoft.com/oldnewthing/20130412-00/?p=4683>.
//! The rf#1727 Windows contrast observed that implicit edge:
//! `AttachThreadInput(FALSE)` succeeded for the reconstructed foreign-owner
//! arm and failed for the ownerless control. Posted window messages did
//! not reproduce a host stall, so physical-input/OS-focus behavior and
//! third-party popup/modal isolation remain residual risks rather than
//! disproven outcomes.
//!
//! Floating open gives the plugin hook a runner-minted [`ParentLease`]
//! carrying the child-owned container HWND. Docked open instead forwards
//! the host-redeemed lease payload verbatim: the host-side issuer has
//! already validated its opaque slot lease and narrowed it to this one
//! parent token. The token never becomes public ruviform vocabulary and
//! the runner never destroys, resizes, hides, or otherwise owns the
//! foreign parent. The parent/child edge is the verified Windows
//! cross-process mechanism rf#1735 integrates; it is not the banned
//! child-created owner/owned floating topology.
//!
//! Docked open also creates one runner-owned hidden input-owner window on
//! this UI thread. Windows was measured to materialize the thread's IMM32/TSF
//! IME objects only once that thread owns a non-child window; a child editor
//! alone does not trigger that materialization. This is an observed OS
//! implementation behavior, not a documented public contract, so the runner
//! keeps it isolated here and exposes no dependency on it in the wire or
//! plugin-facing vocabulary. The input owner is thread-scoped rather than
//! surface-scoped: every docked instance on the runner shares it, and it
//! stays alive across close/reopen until UI-thread teardown. It has no
//! parent or owner, uses its own window class so floating-container discovery
//! cannot confuse it with a surface, and is created regardless of the IME
//! layout active at open time because users can switch input locale while an
//! editor is already open.
//!
//! UX inventory for the ownerless topology: there is no OS-supplied host
//! Z-order follow, minimize/restore follow, activation coupling, or close
//! propagation from a host window. Visibility, size, and focus use the
//! explicit editor verbs; close is the explicit `CloseGui`/instance and
//! process lifecycle path. Destroying the runner-local container still
//! destroys plugin child windows under it because that parent/child edge is
//! local to the runner thread. This topology does not prove third-party
//! popup or modal isolation.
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

#[path = "gui/apartment.rs"]
mod apartment;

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
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetCapture;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClassInfoW, GetClientRect, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, IsChild, IsWindow, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW,
    PostThreadMessageW, RealChildWindowFromPoint, RegisterClassW, SW_HIDE, SW_SHOW, SWP_NOMOVE,
    SWP_NOZORDER, SetWindowPos, ShowWindow, TranslateMessage, WM_APP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    WS_CLIPCHILDREN, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

/// The `Opened.capabilities` bitfields this runner reports, in
/// `EditorCapabilities` field declaration order
/// (`dock`/`float`/`resize`/`hide_show`/`reparent`/`ime`/`popup`/
/// `close`/`input`/`focus`). An accepted floating open proves `float`
/// (bit 1) + `close` (bit 7) = `0x82`; an accepted docked open proves
/// `dock` (bit 0) + `close` = `0x81`. Both are runner-mechanism facts
/// about the surface just opened. Only a live docked editor can add
/// resize, hide/show and focus through adapter queries. These bits are not
/// the `Hello.capabilities` mechanism bits: `WIRE_CAPABILITY_GUI_DOCKED`
/// is bit 4 there, while bit 4 here means `reparent`.
const OPENED_FLOATING_CAPABILITIES: u32 = 0x82;
const OPENED_DOCKED_CAPABILITIES: u32 = 0x81;
const OPENED_RESIZE: u32 = 1 << 2;
const OPENED_HIDE_SHOW: u32 = 1 << 3;
const OPENED_FOCUS: u32 = 1 << 9;

/// The thread-queue message that wakes the UI thread's pump to drain
/// the marshal channel — `WM_APP`-range (app-private, never a window
/// message).
const WM_GUI_WAKE: u32 = WM_APP + 1;

/// Opt-in child-side thread/apartment evidence (`rf#1736`). Unset means
/// the observation path is inert; when set to a file, every owner-thread
/// milestone appends one bounded key/value line. The path is deliberately
/// evidence-only: it changes no wire, lifecycle, or GUI decision.
const OWNER_AFFINITY_LOG_ENV: &str = "RUVIFORM_OWNER_AFFINITY_LOG";
static OWNER_AFFINITY_LOG_PATH: std::sync::OnceLock<Option<std::path::PathBuf>> =
    std::sync::OnceLock::new();
static OWNER_AFFINITY_LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Records one owner-thread observation when `RUVIFORM_OWNER_AFFINITY_LOG`
/// names a file. Every call is non-RT control/UI-plane work by construction;
/// scan, loader, and audio `process` paths never call this. The COM values
/// are direct `CoGetApartmentType` observations, not cached assumptions.
fn observe_owner(event: &'static str, instance: Option<u32>) {
    let Some(path) = OWNER_AFFINITY_LOG_PATH
        .get_or_init(|| std::env::var_os(OWNER_AFFINITY_LOG_ENV).map(std::path::PathBuf::from))
        .as_ref()
    else {
        return;
    };
    let mut apartment = -1;
    let mut qualifier = -1;
    // SAFETY: both out-pointers are valid stack slots; the call is
    // thread-local and may be made whether or not COM is initialized.
    let hresult = unsafe {
        windows_sys::Win32::System::Com::CoGetApartmentType(&raw mut apartment, &raw mut qualifier)
    };
    // SAFETY: called only to read the current thread's Win32 id.
    let tid = unsafe { GetCurrentThreadId() };
    let pid = std::process::id();
    let instance = instance.map_or_else(|| "-".to_owned(), |id| id.to_string());
    let _guard = OWNER_AFFINITY_LOG_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        use std::io::Write as _;
        let _ = writeln!(
            file,
            "rvf-owner-affinity-v1 event={event} instance={instance} pid={pid} tid={tid} apartment={apartment} qualifier={qualifier} apt_hresult=0x{:08x}",
            hresult.cast_unsigned()
        );
    }
}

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
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("rvf-l1-gui".into())
            .spawn(move || ui_thread_main(rx, ready_tx, loop_tx))
            .map_err(|_| HostError::Ipc)?;
        let tid = match ready_rx.recv() {
            Ok(Ok(tid)) => tid,
            Ok(Err(reason)) => {
                // No control request was submitted before readiness. Preserve
                // the wire's child startup error, not a plugin-hook refusal.
                eprintln!("ruviform-plugin-export: UI STA refused: {reason:?}");
                let _ = join.join();
                return Err(HostError::Ipc);
            }
            Err(_) => {
                let _ = join.join();
                return Err(HostError::Ipc);
            }
        };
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
        instance: u32,
        plugin: *mut dyn ErasedControlPlugin,
        request: crate::OwnerRequest,
        reply_id: u64,
        reply: mpsc::Sender<crate::LoopMsg>,
    ) -> Result<(), HostError> {
        self.tx
            .send(GuiRequest::Control {
                instance,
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
        /// The wire envelope `instance` — evidence only; control ops
        /// never touch the surfaces map.
        instance: u32,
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
fn ui_thread_main(
    rx: mpsc::Receiver<GuiRequest>,
    ready: mpsc::Sender<Result<u32, apartment::Refusal>>,
    loop_tx: mpsc::Sender<crate::LoopMsg>,
) {
    ui_thread_main_with_com(rx, ready, loop_tx, apartment::OwnerApartment::enter);
}

/// Test-injectable startup half of [`ui_thread_main`]. Production uses
/// exactly [`apartment::OwnerApartment::enter`]; tests can refuse startup
/// without trying to pre-initialize another thread's apartment.
#[expect(clippy::needless_pass_by_value)]
fn ui_thread_main_with_com(
    rx: mpsc::Receiver<GuiRequest>,
    ready: mpsc::Sender<Result<u32, apartment::Refusal>>,
    loop_tx: mpsc::Sender<crate::LoopMsg>,
    enter_apartment: impl FnOnce() -> Result<apartment::OwnerApartment, apartment::Refusal>,
) {
    // First acquired / last released, including caught-and-resumed unwinds.
    // UI hooks, surface destruction and retired control faces all run during
    // its lifetime. Scan-only, descriptor and audio callbacks never enter it.
    let _owner_apartment = match enter_apartment() {
        Ok(owner) => owner,
        Err(reason) => {
            observe_owner("owner.com_refused", None);
            let _ = ready.send(Err(reason));
            return;
        }
    };
    // Pending RetireControl requests own plugin faces. On every exit drop
    // the receiver and all queued faces before uninitializing its apartment;
    // function parameters would otherwise drop after this local guard.
    let requests = rx;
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
    if ready.send(Ok(tid)).is_err() {
        return;
    }
    observe_owner("owner.ready", None);

    let mut surfaces: HashMap<u32, GuiSurface> = HashMap::new();
    // Thread-scoped IME input owner. It is populated lazily by the first
    // docked open and intentionally survives every surface close/reopen;
    // the single teardown at the end of this function is its only destroy
    // point, so multiple instances can share it without reference-count
    // ordering coupling to plugin hooks.
    let mut input_owner: Option<InputOwner> = None;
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
            while let Ok(request) = requests.try_recv() {
                match request {
                    GuiRequest::Verb {
                        instance,
                        plugin,
                        command,
                        reply_id,
                        reply,
                    } => {
                        let result =
                            run_verb(&mut surfaces, &mut input_owner, instance, plugin, command);
                        let state = surfaces
                            .get(&instance)
                            .map_or(crate::GuiState::Closed, GuiSurface::admission);
                        // The deferred verdict rides the serve loop's
                        // channel — the command loop (single stdout
                        // writer) emits the `Reply` itself, so a slow or
                        // wedged verb stalls the UI FIFO, not the loop.
                        let _ = reply.send(crate::LoopMsg::ControlReply {
                            reply_id,
                            result: Ok(crate::ControlResult::Gui(result, state)),
                        });
                    }
                    GuiRequest::Control {
                        instance,
                        plugin,
                        request,
                        reply_id,
                        reply,
                    } => {
                        observe_owner(control_event_name(&request), Some(instance));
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
    // Drop the receiver and every queued face before the final owner
    // observation and before apartment teardown. Body-local drop order
    // already has the same shape; making the boundary explicit keeps the
    // evidence ordered after last-resort teardown without catching or
    // relabeling a teardown panic.
    drop(requests);
    // Retire every plugin face before removing the thread-wide input owner.
    // The owner is infrastructural, never a surface, so surface close/open
    // cycles never reach this teardown.
    drop(surfaces);
    drop(input_owner);
    observe_owner("owner.exit", None);
    // A caught panic still kills the thread — resume it so the default
    // hook reports the payload and the join observes the death. The
    // `UiDied` above was already sent, so the serve loop converges
    // regardless of how the unwind propagates.
    if let Err(payload) = pump {
        resume_unwind(payload);
    }
}

/// Evidence label for one owner-thread control request. Unsupported or
/// runner-level variants that should never marshal collapse into
/// `control.unsupported`; the labels name the externally visible verb,
/// never adapter internals.
fn control_event_name(request: &crate::OwnerRequest) -> &'static str {
    match request {
        crate::OwnerRequest::Service => "control.service",
        crate::OwnerRequest::Wire(request) => match &request.command {
            WireCommand::Initialize => "control.initialize",
            WireCommand::Activate { .. } => "control.activate",
            WireCommand::Deactivate => "control.deactivate",
            WireCommand::SaveState => "control.save_state",
            WireCommand::RestoreState { .. } => "control.restore_state",
            WireCommand::BeginStateCapture => "control.begin_state_capture",
            WireCommand::CaptureState { .. } => "control.capture_state",
            WireCommand::ReenumerateParameters => "control.reenumerate_parameters",
            WireCommand::DrainDirtyNotices => "control.drain_dirty_notices",
            WireCommand::DrainParamNotices => "control.drain_param_notices",
            _ => "control.unsupported",
        },
    }
}

/// Runs one GUI verb on the UI thread and produces its wire reply.
/// `plugin` is the exclusive borrow the marshal handoff supplies —
/// valid only for this call. `command` is by value (the verb is
/// consumed semantics) though every payload field is `Copy`, hence
/// the scoped permit.
#[expect(clippy::needless_pass_by_value)]
#[expect(clippy::too_many_lines)]
fn run_verb(
    surfaces: &mut HashMap<u32, GuiSurface>,
    input_owner: &mut Option<InputOwner>,
    instance: u32,
    plugin: SendControlPtr,
    command: WireCommand,
) -> Result<WireReply, HostError> {
    let event = match &command {
        WireCommand::OpenGui { .. } => "gui.open",
        WireCommand::CloseGui => "gui.close",
        WireCommand::SetGuiSize { .. } => "gui.size",
        WireCommand::SetGuiVisibility { .. } => "gui.visibility",
        WireCommand::SetGuiFocus { .. } => "gui.focus",
        WireCommand::SendGuiKey { .. } => "gui.key",
        WireCommand::SendGuiPointer { .. } => "gui.pointer",
        WireCommand::SetGuiFocusTarget { .. } => "gui.focus_target",
        WireCommand::SetGuiPopup { .. } => "gui.popup",
        _ => "gui.unsupported",
    };
    observe_owner(event, Some(instance));
    // SAFETY: the `SendControlPtr` contract licenses this borrow — the
    // control face is dereferenced only on this UI thread, so the
    // `&mut` is exclusive for the call's duration and never stored.
    let plugin = unsafe { &mut *plugin.0 };
    // Commands already queued before the loss reply must obey the same fence.
    if let Some(SurfaceOwner::LostDock(cleanup)) = surfaces.get(&instance).map(|s| s.owner) {
        if !matches!(command, WireCommand::CloseGui) {
            return Err(HostError::InvalidValue);
        }
        if matches!(cleanup, LostDock::Owed) {
            crate::guarded(plugin, ErasedControlPlugin::close_gui)??;
        }
        surfaces.remove(&instance);
        return Ok(WireReply::Ok);
    }
    let opened_dock = surfaces
        .get(&instance)
        .is_some_and(GuiSurface::attached_dock);
    // HWNDs can disappear despite a live child process. Guard every
    // verb (including direct wire calls) on the UI thread, before a
    // plugin sees a known-dead parent. Check again after the hook to
    // catch losses occurring during synchronous message dispatch.
    if retire_lost_surface(surfaces, instance, plugin, opened_dock) {
        return Err(HostError::WindowLost);
    }
    // Close itself may synchronously lose the parent. Keep its actual verdict
    // instead of calling the hook again in the generic post-check.
    if opened_dock && matches!(command, WireCommand::CloseGui) {
        let closed = crate::guarded(plugin, ErasedControlPlugin::close_gui).and_then(|r| r);
        let surface = surfaces.get_mut(&instance).ok_or(HostError::InvalidValue)?;
        if matches!(closed, Err(HostError::WindowLost)) || !surface.is_live() {
            surface.record_loss(closed.is_ok());
            return Err(HostError::WindowLost);
        }
        closed?;
        surfaces.remove(&instance);
        return Ok(WireReply::Ok);
    }
    let opening = matches!(command, WireCommand::OpenGui { .. });
    let result = (|| match command {
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Floating,
            parent,
            size,
        } => open_floating(surfaces, instance, plugin, parent, size),
        WireCommand::OpenGui {
            mode: wire::OpenGuiMode::Docked,
            parent,
            size,
        } => open_docked(surfaces, input_owner, instance, plugin, parent, size),
        WireCommand::CloseGui => {
            // The command thread only marshals a close with a live
            // surface; a missing map entry is the same defined
            // no-surface vocabulary.
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            crate::guarded(plugin, ErasedControlPlugin::close_gui).and_then(|inner| inner)?;
            if let Some(surface) = surfaces.remove(&instance) {
                if !surface.is_live() {
                    return Err(HostError::WindowLost);
                }
                if surface.owns_container {
                    destroy_container(surface.hwnd);
                }
            }
            Ok(WireReply::Ok)
        }
        WireCommand::SetGuiSize { size } => {
            if !surfaces.contains_key(&instance) {
                return Err(HostError::InvalidValue);
            }
            // A floating container follows the editor's CLIENT extent.
            // Refuse impossible dimensions before calling the plugin.
            // The host owns the docked parent: never resize it here.
            if let Some(surface) = surfaces.get(&instance)
                && surface.owns_container
            {
                let extent = client_dimensions(size)?;
                let old_client = current_client_extent(surface.hwnd)?;
                resize_container(surface.hwnd, extent)?;
                if let Err(error) = crate::guarded(plugin, |plugin| plugin.set_gui_size(size))
                    .and_then(|inner| inner)
                {
                    // Restore the parent extent after ordinary plugin resize refusal.
                    // Failure to restore is an OS error, not a successful resize.
                    resize_container(surface.hwnd, old_client)?;
                    return Err(error);
                }
            } else {
                crate::guarded(plugin, |plugin| plugin.set_gui_size(size))
                    .and_then(|inner| inner)?;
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
            if surface.owns_container {
                set_container_visible(surface.hwnd, visible != 0);
                Ok(WireReply::Ok)
            } else {
                // The host-owned dock container remains under the host's
                // visibility control; the plugin-owned child is hidden or
                // shown through the standard plugin hook.
                crate::guarded(plugin, |plugin| plugin.set_gui_visibility(visible != 0))
                    .and_then(|inner| inner)?;
                Ok(WireReply::Ok)
            }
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
    })();
    // A failed Open can refer to a different parent. Only the original
    // surface's own identity check below can establish its loss in that case.
    if opened_dock && !opening && matches!(result, Err(HostError::WindowLost)) {
        if let Some(surface) = surfaces.get_mut(&instance) {
            surface.record_loss(false);
        }
        return result;
    }
    let retain = opened_dock && !matches!(result, Ok(WireReply::Opened { .. }));
    if retire_lost_surface(surfaces, instance, plugin, retain) {
        Err(HostError::WindowLost)
    } else {
        result
    }
}

/// `OpenGui` with `mode = Docked`: pass the host-redeemed parent lease
/// directly to the plugin's standard embedded attach API. No child-owned
/// container is created, no owner-hint rewrite occurs, and the host remains
/// the owner of the parent HWND. The runner records the parent only as the
/// coordinate/delivery root for later wire input verbs.
///
/// Before the plugin hook creates its child editor, ensure this UI thread has
/// its one hidden input owner. Creating it first keeps the ordering simple:
/// when window creation fails the open reports the child-side OS-resource
/// `Ipc` vocabulary and no half-attached editor has to be rolled back. The
/// owner is thread-wide, so a second docked instance reuses it rather than
/// taking a per-surface reference.
fn open_docked(
    surfaces: &mut HashMap<u32, GuiSurface>,
    input_owner: &mut Option<InputOwner>,
    instance: u32,
    plugin: &mut (dyn ErasedControlPlugin + 'static),
    parent: ParentLease,
    _size: GuiSize,
) -> Result<WireReply, HostError> {
    if parent.payload() == 0 {
        return Err(HostError::InvalidValue);
    }
    let surface = GuiSurface::new(parent.payload() as HWND, false)?;
    if !ensure_input_owner(input_owner) {
        return Err(HostError::Ipc);
    }
    // A second open on a live surface receives the plugin's own defined
    // decline, the same policy `open_floating` implements.
    let result = crate::guarded(plugin, |plugin| plugin.open_gui(parent)).and_then(|inner| inner);
    result.map(|gui| {
        let surface = surfaces.entry(instance).insert_entry(surface);
        // The editor is already live. An unavailable or panicking query
        // must preserve the successful Open and its normal Close path.
        let mut capabilities = OPENED_DOCKED_CAPABILITIES;
        if surface.get().is_live() {
            if crate::guarded(plugin, ErasedControlPlugin::can_resize_docked_gui).unwrap_or(false) {
                capabilities |= OPENED_RESIZE;
            }
            if crate::guarded(plugin, ErasedControlPlugin::can_toggle_docked_gui).unwrap_or(false) {
                capabilities |= OPENED_HIDE_SHOW;
            }
            if crate::guarded(plugin, ErasedControlPlugin::can_focus_docked_gui).unwrap_or(false) {
                capabilities |= OPENED_FOCUS;
            }
        }
        WireReply::Opened { gui, capabilities }
    })
}

/// `OpenGui` with `mode = Floating`: an independent, unowned runner
/// container. The hook receives the local container HWND with the request's
/// generation; a host HWND is never interpreted or forwarded.
fn open_floating(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    plugin: &mut (dyn ErasedControlPlugin + 'static),
    parent: ParentLease,
    size: GuiSize,
) -> Result<WireReply, HostError> {
    if parent.payload() != 0 {
        return Err(HostError::Unsupported);
    }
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
            capabilities: OPENED_FLOATING_CAPABILITIES,
        });
    }
    let preferred = size.width == 0.0 && size.height == 0.0;
    if !preferred {
        client_dimensions(size)?;
    }
    let Some(hwnd) = create_container(size) else {
        // Child-side OS resource failure — the `Ipc` vocabulary the
        // shm attach precedent established. The open fails defined
        // and the child/UI thread stay alive.
        return Err(HostError::Ipc);
    };
    let surface = match GuiSurface::new(hwnd, true) {
        Ok(surface) => surface,
        Err(error) => {
            destroy_container(hwnd);
            return Err(error);
        }
    };
    match crate::guarded(plugin, |plugin| {
        plugin.open_gui(ParentLease::new(parent.generation(), hwnd as u64))
    })
    .and_then(|inner| inner)
    {
        Ok(gui) => {
            if !surface.is_live() {
                surfaces.insert(instance, surface);
                return Err(HostError::WindowLost);
            }
            // OpenGui's explicit size is an editor request as well as a
            // container request. The plugin-preferred marker must not
            // introduce a resize call on a fixed-size editor.
            if !preferred
                && let Err(error) = crate::guarded(plugin, |plugin| plugin.set_gui_size(size))
                    .and_then(|inner| inner)
            {
                if !surface.is_live() {
                    surfaces.insert(instance, surface);
                    return Err(HostError::WindowLost);
                }
                let cleanup =
                    crate::guarded(plugin, ErasedControlPlugin::close_gui).and_then(|inner| inner);
                if surface.is_live() {
                    destroy_container(hwnd);
                }
                return Err(cleanup.err().unwrap_or(error));
            }
            surfaces.insert(instance, surface);
            Ok(WireReply::Opened {
                gui,
                capabilities: OPENED_FLOATING_CAPABILITIES,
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
    observe_owner("retire.control", Some(instance));
    if deactivate_control {
        let _ = crate::guarded(&mut *plugin, ErasedControlPlugin::deactivate_control);
    }
    if let Some(surface) = surfaces.remove(&instance) {
        if !matches!(surface.owner, SurfaceOwner::LostDock(LostDock::Closed)) {
            let _ = crate::guarded(&mut *plugin, ErasedControlPlugin::close_gui);
        }
        if surface.owns_container && surface.is_live() {
            destroy_container(surface.hwnd);
        }
    }
    drop(plugin);
    observe_owner("retire.drop", Some(instance));
}

/// Destroys every live container — `Shutdown`/abnormal pump exit.
/// Plugin hooks are never called here: they only ever run inside a
/// request that hand-carries the plugin pointer.
fn destroy_all(surfaces: &mut HashMap<u32, GuiSurface>) {
    for (_instance, surface) in surfaces.drain() {
        if surface.owns_container && surface.is_live() {
            destroy_container(surface.hwnd);
        }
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

#[derive(Clone, Copy)]
enum LostDock {
    Closed,
    Owed,
}

#[derive(Clone, Copy)]
enum SurfaceOwner {
    Attached((u32, u32)),
    LostDock(LostDock),
    Retiring,
}

/// One instance's GUI surface — the container HWND plus the
/// synthesized pointer-button state `SendGuiPointer` maintains so
/// `WM_MOUSEMOVE`/button/wheel `wParam`s carry the same `MK_*`
/// held-button bits a real OS stream implies.
struct GuiSurface {
    /// The child-owned floating container toplevel, or the host-owned
    /// direct-dock parent HWND.
    hwnd: HWND,
    /// `true` only for the runner-owned floating container. A docked
    /// surface borrows its parent from the host: the runner never destroys,
    /// resizes, or hides that foreign window.
    owns_container: bool,
    /// Window thread/process identity observed when the lease was attached.
    /// A recycled handle with a different owner is not the same surface.
    owner: SurfaceOwner,
    /// Held-button bitmask for `MK_*` wParam synthesis — bit `0x1`
    /// left, `0x2` right, `0x4` middle; set on `ButtonDown`/
    /// `DoubleClick`, cleared on `ButtonUp`. Scoped to this surface:
    /// the OS-global button state a physical stream implies,
    /// reproduced per surface because delivery is synthesized.
    buttons_down: u8,
}

impl GuiSurface {
    fn new(hwnd: HWND, owns_container: bool) -> Result<Self, HostError> {
        let owner = window_identity(hwnd).ok_or(HostError::WindowLost)?;
        Ok(Self {
            hwnd,
            owns_container,
            owner: SurfaceOwner::Attached(owner),
            buttons_down: 0,
        })
    }

    fn admission(&self) -> crate::GuiState {
        match self.owner {
            SurfaceOwner::Attached(_) => crate::GuiState::Open,
            SurfaceOwner::LostDock(_) => crate::GuiState::LostDocked,
            SurfaceOwner::Retiring => crate::GuiState::Closed,
        }
    }

    fn attached_dock(&self) -> bool {
        !self.owns_container && matches!(self.owner, SurfaceOwner::Attached(_))
    }

    fn record_loss(&mut self, closed: bool) {
        self.owner = SurfaceOwner::LostDock(if closed {
            LostDock::Closed
        } else {
            LostDock::Owed
        });
    }

    fn is_live(&self) -> bool {
        matches!(self.owner, SurfaceOwner::Attached(id) if window_identity(self.hwnd) == Some(id))
    }
}

fn window_identity(hwnd: HWND) -> Option<(u32, u32)> {
    let mut pid = 0;
    // SAFETY: Win32 validates the opaque handle and pid is an out slot.
    // These observations are neither a cross-process lease lock nor a proof
    // against arbitrary same-thread HWND recycling. The owner must still
    // serialize lifetime via its issued parent lease; this rejects known
    // loss at both ends of each verb without touching a foreign window.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    (tid != 0 && pid != 0 && unsafe { IsWindow(hwnd) } != 0).then_some((tid, pid))
}

/// Retire a definitively lost surface on its control thread. The plugin's
/// logical GUI object still needs teardown even when Win32 already destroyed
/// its HWND. Never claim close succeeded; report `WindowLost` to the caller.
/// If the hook refuses, leave a tombstone for instance retirement rather
/// than allowing a second live view to be claimed.
fn retire_lost_surface(
    surfaces: &mut HashMap<u32, GuiSurface>,
    instance: u32,
    plugin: &mut (dyn ErasedControlPlugin + 'static),
    opened_dock: bool,
) -> bool {
    let Some(surface) = surfaces.get_mut(&instance) else {
        return false;
    };
    if surface.is_live() {
        return false;
    }
    // Mark before attempting cleanup; no delayed or recycled HWND can make
    // this surface live again.
    surface.owner = SurfaceOwner::Retiring;
    let closed = crate::guarded(plugin, ErasedControlPlugin::close_gui)
        .and_then(|inner| inner)
        .is_ok();
    if opened_dock {
        surface.record_loss(closed);
    } else if closed {
        surfaces.remove(&instance);
    }
    true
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
/// size validation in [`client_dimensions`]: `0` and negatives stay meaningful
/// coordinates); the hit-test finds the
/// deepest visible descendant under the point. A capture owner inside
/// this surface supersedes that hit-test answer for mouse delivery,
/// matching Win32 capture routing; foreign capture owners and the
/// no-capture case keep hit-test/drop behavior. The message lands on the
/// selected target carrying that child's client coordinates — exactly
/// where a physical click at the same spot would land were this surface
/// topmost. A point resolving to no descendant and no in-surface capture —
/// outside the container's client bounds, or over chrome no child covers — is a
/// defined drop: an uncaptured surface receives no out-of-bounds pointer
/// messages, and the reply still reports `Ok`.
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
    let hit = unsafe { RealChildWindowFromPoint(surface.hwnd, POINT { x, y }) };
    // SAFETY: `GetCapture` queries only this UI thread's capture state.
    // The editor plugin creates its HWND on this same runner UI thread, so
    // this is the editor-side capture owner rather than the dispatcher's
    // or orchestrator's queue state.
    let capture = unsafe { GetCapture() };
    // SAFETY: `IsChild` is a read-only ancestry query over Win32 handles;
    // both handles are live for this surface delivery or the answer is
    // merely false for a stale/foreign handle.
    let capture_in_surface = !capture.is_null()
        && (capture == surface.hwnd || unsafe { IsChild(surface.hwnd, capture) } != 0);
    let target = if capture_in_surface { capture } else { hit };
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

// --- hidden input owner --------------------------------------------------

/// The runner UI thread's one hidden non-child input-owner window. It is not
/// a surface and never receives plugin input directly: its only role is to
/// make the thread eligible for the per-thread IMM32/TSF window objects that
/// Windows was observed to materialize for a non-child-window owner. That
/// materialization is an OS implementation behavior rather than a documented
/// contract, which is why this type stays private to the runner and no wire
/// capability is upgraded from its presence.
struct InputOwner {
    hwnd: HWND,
}

impl InputOwner {
    /// Creates the hidden owner. `WS_EX_TOOLWINDOW` keeps it out of shell
    /// task switching and `WS_EX_NOACTIVATE` bars activation even if the OS
    /// ever shows it; it is born hidden, untitled, unowned, unparented, and
    /// one pixel large. `EnumWindows` can still enumerate any top-level
    /// window, so discovery separation is carried by the dedicated class name
    /// rather than by pretending the window is invisible to the OS.
    fn create() -> Option<Self> {
        if !ensure_input_owner_class() {
            return None;
        }
        let name = input_owner_class_name();
        // SAFETY: the class is registered, `name` outlives the synchronous
        // call, and the returned HWND is owned by this thread until `Drop`.
        // Both parent and owner are null; passing an owner would create the
        // cross-thread owner/owned edge this window deliberately avoids.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                name.as_ptr(),
                ptr::null(),
                WS_OVERLAPPED,
                0,
                0,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                module_instance(),
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            None
        } else {
            Some(Self { hwnd })
        }
    }
}

impl Drop for InputOwner {
    fn drop(&mut self) {
        // SAFETY: `InputOwner` never leaves the UI thread that created the
        // HWND, so this is the owning-thread `DestroyWindow` contract.
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

/// Lazily creates or reuses the UI thread's input owner. Reuse is the core
/// design point: default IME infrastructure is per-thread, not per editor
/// surface, so simultaneous docked instances share one owner and close/reopen
/// does not destroy it out from under another instance or force IME objects
/// to be materialized again.
fn ensure_input_owner(input_owner: &mut Option<InputOwner>) -> bool {
    if input_owner.is_none() {
        *input_owner = InputOwner::create();
    }
    input_owner.is_some()
}

// --- container toplevel -------------------------------------------------

/// The wide container class name — `"RuviformL1GuiContainer"`.
fn class_name() -> Vec<u16> {
    "RuviformL1GuiContainer"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect()
}

/// The wide hidden-input-owner class name —
/// `"RuviformL1GuiInputOwner"`. The distinct class is the discovery boundary:
/// floating-container lookup keys on `RuviformL1GuiContainer`, so this window
/// can never be mistaken for a surface even though `EnumWindows` may still
/// enumerate it as a hidden top-level.
fn input_owner_class_name() -> Vec<u16> {
    "RuviformL1GuiInputOwner"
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
static CONTAINER_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
/// Same registration fact for the distinct hidden-input-owner class.
static INPUT_OWNER_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Registers one `DefWindowProcW` class. These windows need no custom
/// behavior, and a `DefWindowProcW` class can never dangle a proc pointer
/// the way a module-local `wnd_proc` could if this code were ever moved
/// into an unloadable module (the `test_editor` rationale, kept).
fn register_defwindow_class(name: Vec<u16>, registered: &AtomicBool) {
    // SAFETY: `name`/`class` outlive the calls (Windows copies neither
    // `lpszClassName` nor the struct — the name is kept alive by
    // `mem::forget` below); `hInstance` is this module's own.
    // `hbrBackground` stays NULL — neither class paints content of its own.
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
            registered.store(true, Ordering::Release);
        } else {
            let mut existing: WNDCLASSW = std::mem::zeroed();
            let exists = GetClassInfoW(hinstance, name.as_ptr(), &raw mut existing) != 0;
            registered.store(exists, Ordering::Release);
        }
    }
    std::mem::forget(name);
}

/// Registers the floating container class once per process.
fn ensure_container_class() -> bool {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| register_defwindow_class(class_name(), &CONTAINER_CLASS_REGISTERED));
    CONTAINER_CLASS_REGISTERED.load(Ordering::Acquire)
}

/// Registers the hidden input owner class once per process.
fn ensure_input_owner_class() -> bool {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        register_defwindow_class(input_owner_class_name(), &INPUT_OWNER_CLASS_REGISTERED);
    });
    INPUT_OWNER_CLASS_REGISTERED.load(Ordering::Acquire)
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
            CW_USEDEFAULT,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            module_instance(),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return None;
    }
    if (size.width != 0.0 || size.height != 0.0)
        && client_dimensions(size)
            .and_then(|extent| resize_container(hwnd, extent))
            .is_err()
    {
        destroy_container(hwnd);
        return None;
    }
    Some(hwnd)
}

/// Map the existing GuiSize-to-pixel convention without saturating an
/// unrepresentable extent into an apparently successful request.
fn client_dimensions(size: GuiSize) -> Result<(i32, i32), HostError> {
    fn component(value: f64) -> Result<i32, HostError> {
        let rounded = value.round();
        if !rounded.is_finite() || !(1.0..=f64::from(i32::MAX)).contains(&rounded) {
            return Err(HostError::InvalidValue);
        }
        #[expect(clippy::cast_possible_truncation)]
        Ok(rounded as i32)
    }
    Ok((component(size.width)?, component(size.height)?))
}

fn rect_extent(rect: RECT) -> Result<(i32, i32), HostError> {
    let width = rect.right.checked_sub(rect.left).ok_or(HostError::Ipc)?;
    let height = rect.bottom.checked_sub(rect.top).ok_or(HostError::Ipc)?;
    Ok((width, height))
}

fn current_client_extent(hwnd: HWND) -> Result<(i32, i32), HostError> {
    let mut rect = RECT::default();
    // SAFETY: rect is a writable stack slot; failure is checked.
    if unsafe { GetClientRect(hwnd, &raw mut rect) } == 0 {
        return Err(HostError::Ipc);
    }
    rect_extent(rect)
}

fn outer_for_client(
    current_outer: (i32, i32),
    current_client: (i32, i32),
    target_client: (i32, i32),
) -> Result<(i32, i32), HostError> {
    let adjust = |outer: i32, client: i32, target: i32| {
        let border = outer
            .checked_sub(client)
            .filter(|n| *n >= 0)
            .ok_or(HostError::Ipc)?;
        target.checked_add(border).ok_or(HostError::InvalidValue)
    };
    Ok((
        adjust(current_outer.0, current_client.0, target_client.0)?,
        adjust(current_outer.1, current_client.1, target_client.1)?,
    ))
}

/// Logical-unit → device-pixel conversion for pointer *positions* —
/// unlike [`client_dimensions`],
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

/// `ShowWindow(SW_SHOW/SW_HIDE)` — the container visibility the
/// `SetGuiVisibility` verb owns (the plugin view itself survives
/// either way).
fn set_container_visible(hwnd: HWND, visible: bool) {
    // SAFETY: `hwnd` is a live container this module created.
    unsafe {
        ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
    }
}

/// Set the CLIENT extent, not the frame. Read the actual outer/client
/// difference on the window's owner thread, in its current native coordinate
/// context. Do not hard-code a Windows theme/chrome/DPI deduction. Check the
/// result so OS constraints cannot be silently reported as success.
fn resize_container(hwnd: HWND, extent: (i32, i32)) -> Result<(), HostError> {
    let mut rect = RECT::default();
    // SAFETY: rect is a writable stack slot; failure is checked.
    if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
        return Err(HostError::Ipc);
    }
    let (width, height) =
        outer_for_client(rect_extent(rect)?, current_client_extent(hwnd)?, extent)?;
    // SAFETY: the caller owns this floating container on the current UI
    // thread; width and height are checked native frame dimensions.
    if unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            0,
            0,
            width,
            height,
            SWP_NOMOVE | SWP_NOZORDER,
        )
    } == 0
        || current_client_extent(hwnd)? != extent
    {
        return Err(HostError::Ipc);
    }
    Ok(())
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
mod webview2_probe_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// `Reply::Opened.capabilities` uses the editor-capability field
    /// layout, not the distinct `Hello.capabilities` mechanism-bit
    /// layout. In particular `WIRE_CAPABILITY_GUI_DOCKED` is bit 4 in
    /// `Hello`, while bit 4 in an `Opened` reply means `reparent`.
    #[test]
    fn opened_capabilities_use_the_editor_reply_layout() {
        assert_eq!(OPENED_FLOATING_CAPABILITIES, 0x82);
        assert_eq!(OPENED_DOCKED_CAPABILITIES, 0x81);
        assert_eq!(OPENED_DOCKED_CAPABILITIES & 0x1, 0x1, "dock bit");
        assert_eq!(OPENED_DOCKED_CAPABILITIES & 0x80, 0x80, "close bit");
        assert_eq!(
            OPENED_DOCKED_CAPABILITIES & wire::WIRE_CAPABILITY_GUI_DOCKED,
            0,
            "the Hello docked mechanism bit must not be copied into Opened capabilities"
        );
    }

    /// Startup readiness is fail-closed for every typed COM refusal:
    /// the refused thread exits before queue creation/readiness and
    /// reports no loop death (it never became the marshal owner).
    #[test]
    fn com_startup_refusal_never_reports_ready() {
        for refusal in [
            apartment::Refusal::ChangedMode,
            apartment::Refusal::Initialize(windows_sys::Win32::Foundation::E_FAIL),
            apartment::Refusal::Observe(windows_sys::Win32::Foundation::E_FAIL),
            apartment::Refusal::UnexpectedApartment(windows_sys::Win32::System::Com::APTTYPE_MTA),
        ] {
            let (_request_tx, request_rx) = mpsc::channel();
            let (ready_tx, ready_rx) = mpsc::channel();
            let (loop_tx, loop_rx) = mpsc::channel();
            let thread = thread::spawn(move || {
                ui_thread_main_with_com(request_rx, ready_tx, loop_tx, || Err(refusal));
            });
            let observed = ready_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .expect("COM refusal must be reported before the thread exits");
            assert_eq!(observed, Err(refusal));
            thread
                .join()
                .expect("a startup-refused UI thread must exit cleanly");
            assert!(
                matches!(
                    loop_rx.try_recv(),
                    Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected)
                ),
                "a thread that never became ready must not report UiDied"
            );
        }
    }

    #[test]
    fn floating_client_frame_math_includes_current_chrome_and_rejects_overflow() {
        assert_eq!(
            outer_for_client((320, 240), (304, 201), (500, 400)),
            Ok((516, 439))
        );
        assert_eq!(
            outer_for_client((100, 100), (100, 100), (213, 117)),
            Ok((213, 117))
        );
        assert_eq!(
            outer_for_client((100, 100), (90, 90), (i32::MAX, 1)),
            Err(HostError::InvalidValue)
        );
        assert_eq!(
            outer_for_client((90, 100), (100, 90), (100, 100)),
            Err(HostError::Ipc)
        );
        for width in [f64::NAN, -1.0, 0.0, f64::from(i32::MAX) + 1.0] {
            assert_eq!(
                client_dimensions(GuiSize {
                    width,
                    height: 240.0
                }),
                Err(HostError::InvalidValue)
            );
        }
    }

    // This is hidden same-thread HWND geometry, not a screen/pointer or
    // physical desktop claim. An OS runner can execute it without activation.
    #[test]
    fn hidden_floating_container_open_and_resize_preserve_exact_client_extent() {
        let hwnd = create_container(GuiSize {
            width: 320.0,
            height: 240.0,
        })
        .expect("create exact hidden client extent");
        let observed = (|| {
            assert_eq!(current_client_extent(hwnd)?, (320, 240));
            for extent in [(500, 400), (213, 117), (320, 240)] {
                resize_container(hwnd, extent)?;
                assert_eq!(current_client_extent(hwnd)?, extent);
            }
            Ok::<_, HostError>(())
        })();
        destroy_container(hwnd);
        observed.unwrap();
    }

    #[test]
    fn hidden_surface_identity_rejects_destroyed_native_owner() {
        let hwnd = create_container(GuiSize {
            width: 320.0,
            height: 240.0,
        })
        .expect("create live HWND");
        let surface = GuiSurface::new(hwnd, false).unwrap();
        assert!(surface.is_live());
        destroy_container(hwnd);
        assert!(!surface.is_live());
        assert!(matches!(
            GuiSurface::new(hwnd, false),
            Err(HostError::WindowLost)
        ));
    }

    /// The input owner uses a separate discovery key from the floating
    /// surface container. This pure check is the regression gate for the
    /// class-collision failure the rf#1797 diagnosis prototype carried.
    #[test]
    fn input_owner_class_is_not_the_floating_container_class() {
        let name = input_owner_class_name();
        assert_ne!(class_name(), name);
        assert_eq!(name.last(), Some(&0));
        assert_eq!(
            String::from_utf16_lossy(&name[..name.len() - 1]),
            "RuviformL1GuiInputOwner"
        );
    }

    // Hidden-owner topology/style readback. This is an OS facts check only:
    // IME materialization itself remains an implementation behavior and is
    // verified through the real production lane, not inferred from styles.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn input_owner_is_hidden_unowned_and_nonactivating() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetForegroundWindow, GetWindow,
            GetWindowLongPtrW, IsWindowVisible,
        };
        let owner =
            InputOwner::create().expect("interactive Windows should create the input owner");
        let mut class = [0u16; 128];
        // SAFETY: all queries are read-only against the live HWND this test
        // thread owns; `class` is a valid writable buffer of the passed len.
        let class_capacity = i32::try_from(class.len()).unwrap_or(i32::MAX);
        let (window_owner, exstyle, visible, foreground, class_len) = unsafe {
            (
                GetWindow(owner.hwnd, GW_OWNER),
                GetWindowLongPtrW(owner.hwnd, GWL_EXSTYLE),
                IsWindowVisible(owner.hwnd),
                GetForegroundWindow(),
                GetClassNameW(owner.hwnd, class.as_mut_ptr(), class_capacity),
            )
        };
        assert!(window_owner.is_null(), "input owner must have no owner");
        assert_eq!(visible, 0, "input owner must stay hidden");
        assert_ne!(foreground, owner.hwnd, "input owner must not activate");
        let exstyle = exstyle.cast_unsigned();
        let toolwindow = usize::try_from(WS_EX_TOOLWINDOW).unwrap_or_default();
        let noactivate = usize::try_from(WS_EX_NOACTIVATE).unwrap_or_default();
        assert_ne!(
            exstyle & toolwindow,
            0,
            "toolwindow style keeps shell/task-switcher exposure minimal"
        );
        assert_ne!(
            exstyle & noactivate,
            0,
            "noactivate style prevents OS focus theft"
        );
        assert!(class_len > 0);
        let class_len = usize::try_from(class_len).unwrap_or(0);
        assert_eq!(
            String::from_utf16_lossy(&class[..class_len]),
            "RuviformL1GuiInputOwner"
        );
    }

    // Ownership readback is a topology check, not evidence of input-queue,
    // focus, or hang isolation. Requires an interactive Windows desktop.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn floating_container_is_unowned() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GW_OWNER, GetWindow, GetWindowThreadProcessId,
        };
        let hwnd = create_container(GuiSize {
            width: 200.0,
            height: 120.0,
        })
        .expect("interactive Windows should create the runner container");
        // SAFETY: the current test thread owns this live container; both
        // queries are read-only; the HWND is destroyed before assertions.
        let (owner, tid, pid, current_tid) = unsafe {
            let mut pid = 0;
            let owner = GetWindow(hwnd, GW_OWNER);
            let tid = GetWindowThreadProcessId(hwnd, &raw mut pid);
            (owner, tid, pid, GetCurrentThreadId())
        };
        destroy_container(hwnd);
        assert!(
            owner.is_null(),
            "floating container must not have a window owner"
        );
        assert_eq!(tid, current_tid);
        assert_eq!(pid, std::process::id());
    }
}
