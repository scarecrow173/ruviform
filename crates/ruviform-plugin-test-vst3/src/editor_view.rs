//! The `test_editor` plugin-side `IPlugView`: a real native editor
//! surface — the plugin-fixture half of Issue #630 AC-4 ("Native
//! Editor が実 child HWND を生成できる").
//!
//! ## Contract (what the production host's `open_gui` requires)
//!
//! `Vst3Plugin::open_gui` (Issue #389 substrate, unchanged) calls, in
//! order: `createView("editor")` on the paired controller →
//! `isPlatformTypeSupported("HWND")` which must answer `kResultTrue`
//! (not `kResultOk`) → `setFrame(BridgePlugFrame)` →
//! `attached(parent, "HWND")`. `close_view` calls `removed()`
//! (debug-asserted `kResultOk`) then `setFrame(null)`. Every other
//! platform type, a null/invalid parent, and non-Windows builds are
//! honest `kResultFalse` rejections — success is never faked, so a
//! fake-lane lease payload (an opaque `u64`, not a real HWND) fails
//! the `IsWindow` gate instead of passing.
//!
//! ## Windows child window
//!
//! On Windows, `attached` creates a real `WS_CHILD | WS_VISIBLE |
//! WS_CLIPSIBLINGS` HWND under the host-supplied parent — a solid
//! fill painted through the class background brush. The class is
//! registered once per module with `lpfnWndProc = DefWindowProcW`
//! deliberately: a cdylib-registered window class **outlives the
//! module** (Windows does not unregister DLL classes on unload), so
//! any `lpfnWndProc` pointing into this binary would dangle after
//! `FreeLibrary` and crash the host on the next message dispatch —
//! including on reload, where `GetClassInfoW` would happily adopt
//! the stale class. `DefWindowProcW` lives in `user32`, which never
//! unloads, so the persisted class stays fully functional across
//! module unload/reload; the one-time brush leak is a GDI object,
//! not module code. Registration still follows the
//! `ruviform-poc-native-dock` probe precedent (once-per-module,
//! `GetClassInfoW` confirmation) and there is **no message pump or
//! thread of our own** (the host calls `attached` on the thread
//! that owns the parent HWND — the #389 D1 thread-affinity
//! contract). Win32 calls are confined to the
//! `#[cfg(target_os = "windows")]` `win32` module behind
//! `#[expect(unsafe_code)]` + SAFETY comments; off Windows the same
//! `win32` shim answers `None`/no-op so `attached` converges to the
//! defined `kResultFalse` rejection and the cdylib still builds.
//!
//! ## Private seam (`IRvfEditorOps`)
//!
//! Beside `IPlugView`, the view answers one ruviform-private IID
//! (`crate::editor_ops::IRvfEditorOps`, `"RVFEDITOROPS0001"`) — the
//! K1 fixture-private extension seam from
//! `f0fccbd03243:docs/designs/issue-630-editor-verbs.md`, carrying the editor
//! verbs `IPlugView` has no surface for: element-focus delivery
//! (`apply_focus` → `fe:{element}:{state}` token) and plugin-owned
//! popup drive (`popup` → `po:`/`pc:` for `Dialog`,
//! `co:`/`cc:` for `ChildWindow`). The event tokens land in the same
//! title-channel log the `f:`/`kd:` verbs already use.
//!
//! ## Lifecycle fault injection (RF#1242 C3 `PoC`, test-only)
//!
//! Two opt-in env hooks exist solely for the lifecycle/isolation
//! measurement lane — unset means zero behavior change:
//!
//! * `RVF_TEST_EDITOR_ATTACH_FAIL` (non-empty) — `attached` declines
//!   with `kResultFalse`, the fixture's defined editor-open failure
//!   (C3.4). Read once per process.
//! * `RVF_TEST_EDITOR_HANG_ON_KEYDOWN` — a `key_code` (decimal or
//!   `0x` hex) whose `onKeyDown` spins forever on the calling
//!   (editor/UI) thread — the C3.3 editor-thread-hang injection.
//!   The hang lives inside the plugin hook on the UI thread only;
//!   the audio path is untouched code-wise (whether the runner
//!   isolates it is exactly what the lane measures).
//!
//! [`TestEditorView`] is created only through
//! `IEditController::createView("editor")` — it is not a factory
//! class. Interior mutability follows the `controller.rs`
//! `AtomicU64`-style pattern: trait methods take `&self`, so state
//! lives in a `RefCell` guarded by `try_borrow_mut` (re-entrant calls
//! reject with `kResultFalse`, the same policy `component.rs`
//! applies to `ComponentState`).

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::OnceLock;

use vst3::Steinberg::{
    FIDString, IPlugFrame, IPlugView, IPlugViewTrait, TBool, ViewRect, kInvalidArgument,
    kResultFalse, kResultOk, kResultTrue, tresult,
};
use vst3::{Class, ComPtr, ComRef};

use crate::editor_ops::{
    IRvfEditorOps, IRvfEditorOpsTrait, POPUP_KIND_CHILD_WINDOW, POPUP_KIND_DIALOG,
};
use crate::strings::cstring_eq;

/// The editor's preferred size — the deterministic fixed rect
/// `getSize` reports until `onSize` updates it.
const DEFAULT_WIDTH: i32 = 640;
const DEFAULT_HEIGHT: i32 = 480;

/// Interior-mutable view state — every `IPlugViewTrait` method takes
/// `&self`, so the fields live behind `RefCell`.
struct ViewState {
    /// The attached child HWND as a `usize` (`None` = detached).
    /// Only ever `Some` on Windows — the non-Windows `win32` shim
    /// never produces one.
    hwnd: Option<usize>,
    /// The `IPlugFrame` the host supplied via `setFrame` — stored as
    /// an owned `ComPtr` (addRef'd on store, released on replace or
    /// drop). The host keeps its own reference; `setFrame(null)`
    /// releases ours.
    frame: Option<ComPtr<IPlugFrame>>,
    /// The last reported size — `getSize` echoes it, `onSize`
    /// replaces it.
    size: ViewRect,
    /// Attach generation — stamped into the child HWND's window text
    /// (`rvf-test-editor-attach-{n}`) so an observer can prove a
    /// detach/`removed` + `attached` cycle really recreated the
    /// surface (an HWND value alone can be reused by Windows).
    attach_seq: u32,
    /// The recorded `onFocus`/`onKeyDown`/`onKeyUp` tokens —
    /// `f:{state}`, `kd:{key:04x}:{key_code:04x}:{modifiers:04x}`,
    /// `ku:{…}` — appended to the window title so an observer can
    /// prove the input/focus verbs reached the editor through the
    /// same `GetWindowTextW` channel the attach generation uses
    /// (the fixture has no other observable output).
    events: Vec<String>,
    /// The plugin-owned popup window as a `usize` (`None` = no live
    /// surface). This field is HWND-handle only — `Some` only when
    /// this build actually produced a window, so it is never `Some`
    /// off Windows and stays `None` after a `CreateWindowExW`
    /// failure. The open/closed oracle for `popup_toggle` is
    /// `popup_open`, not this field.
    /// `test_editor` ships no host-visible popup verb — `IPlugView`
    /// has none — so the fixture opens its own transient window the
    /// way a real plugin opens a context menu: on user input. The
    /// designated key is `key_code == 0x50` (`VK_P`) in `onKeyDown`.
    popup: Option<usize>,
    /// The logical popup open state — `popup_toggle`'s open/close
    /// oracle. `true` after an open verb and `false` after a close
    /// verb or `removed`, whether or not `popup` holds a real HWND.
    /// On Windows it always matches `popup.is_some()`; off Windows
    /// it still toggles so the `po:`/`pc:` verbs are recorded on
    /// every OS.
    popup_open: bool,
    /// Popup generation — stamped into the popup HWND's window text
    /// (`rvf-test-editor-popup-{n}`) so an observer can prove a
    /// close/open cycle really recreated the surface.
    popup_seq: u32,
    /// The plugin-owned `ChildWindow` surface as a `usize` (`None` =
    /// no live window) — a `WS_CHILD` HWND nested under the editor's
    /// own child (`hwnd`), driven by the `IRvfEditorOps::popup` seam
    /// rather than the key-toggle path `popup` serves. Same
    /// handle-only contract: `Some` only when this build produced a
    /// window.
    child: Option<usize>,
    /// The logical `ChildWindow` open state — the seam's open/close
    /// oracle, mirroring `popup_open`: `true`/`false` after the verb
    /// regardless of whether `child` holds a real HWND (off Windows
    /// the flag still toggles so `co:`/`cc:` tokens record).
    child_open: bool,
    /// `ChildWindow` generation — stamped into the child HWND's
    /// window text (`rvf-test-editor-child-{n}`) so the
    /// `EnumChildWindows` oracle can prove recreation.
    child_seq: u32,
}

/// The `key_code` that toggles the plugin-owned popup — `VK_P`
/// (`0x50`). A real plugin opens its popup/menu on user input; the
/// fixture's only input verb is `onKeyDown`, so the designated key
/// stands in for the menu gesture.
const POPUP_VK: i16 = 0x50;

/// `RVF_TEST_EDITOR_ATTACH_FAIL` — non-empty means `attached`
/// declines with `kResultFalse` (the C3.4 open-failure injection).
/// Resolved once: the env var is fixed at process spawn.
static ATTACH_FAIL: OnceLock<bool> = OnceLock::new();

/// `RVF_TEST_EDITOR_HANG_ON_KEYDOWN` — the `key_code` whose
/// `onKeyDown` hangs the calling (editor/UI) thread forever (the
/// C3.3 editor-thread-hang injection). `None` disables.
static HANG_ON_KEYDOWN: OnceLock<Option<i16>> = OnceLock::new();

/// Test-only C3.8. Never fire in an in-process host or on initial sizing.
/// The command-specific exit code proves the runner reached this callback,
/// not merely that an unrelated process happened to exit during our probe.
#[cfg(all(windows, feature = "c3-fixture"))]
fn exit_during_callback(stage: &str, code: i32) {
    if std::env::var("RVF_C3_EXIT_DURING").as_deref() == Ok(stage)
        && std::env::current_exe().is_ok_and(|exe| {
            matches!(exe.file_stem(), Some(stem) if stem == std::ffi::OsStr::new("ruviform-plugin-test-vst3-l1-runner") || stem == std::ffi::OsStr::new("ruviform-plugin-vst3-artifact-runner"))
        })
    {
        std::process::exit(code);
    }
}

/// Whether the attach-failure injection is armed.
fn attach_fail_armed() -> bool {
    *ATTACH_FAIL
        .get_or_init(|| std::env::var("RVF_TEST_EDITOR_ATTACH_FAIL").is_ok_and(|v| !v.is_empty()))
}

/// The hang-trigger `key_code`, or `None` when unset/empty/
/// unparseable. Accepts decimal or `0x`-prefixed hex.
fn hang_on_keydown() -> Option<i16> {
    *HANG_ON_KEYDOWN.get_or_init(|| {
        let raw = std::env::var("RVF_TEST_EDITOR_HANG_ON_KEYDOWN").ok()?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let digits = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"));
        let parsed = match digits {
            Some(hex) => i64::from_str_radix(hex, 16).ok(),
            None => trimmed.parse::<i64>().ok(),
        };
        parsed
            .and_then(|v| i16::try_from(v).ok())
            .filter(|&vk| vk > 0)
    })
}

/// `test_editor`'s plug view — one instance per
/// `createView("editor")` call; the host owns the returned COM
/// pointer and drives the whole attach/remove lifecycle.
pub(crate) struct TestEditorView {
    state: RefCell<ViewState>,
}

impl Class for TestEditorView {
    type Interfaces = (IPlugView, IRvfEditorOps);
}

impl TestEditorView {
    /// A fresh detached view reporting the default 640x480 size.
    pub(crate) fn new() -> Self {
        Self {
            state: RefCell::new(ViewState {
                hwnd: None,
                frame: None,
                size: ViewRect {
                    left: 0,
                    top: 0,
                    right: DEFAULT_WIDTH,
                    bottom: DEFAULT_HEIGHT,
                },
                attach_seq: 0,
                events: Vec::new(),
                popup: None,
                popup_open: false,
                popup_seq: 0,
                child: None,
                child_open: false,
                child_seq: 0,
            }),
        }
    }

    /// Records one input/focus token and restamps the child HWND's
    /// window text — the OS-observable effect the real-window lane's
    /// `effect_confirmed` oracle reads through `GetWindowTextW`. A
    /// re-entrant call rejects `kResultFalse` like every other state
    /// mutation here.
    fn record(&self, token: String) -> tresult {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        // The 30-minute key arm generates 72,000 title updates. Don't
        // turn fixture diagnostics into a growing allocation/workload.
        #[cfg(feature = "c3-fixture")]
        if state.events.len() >= 64 {
            state.events.drain(..32);
        }
        state.events.push(token);
        if let Some(hwnd) = state.hwnd {
            win32::set_title(hwnd, &state.window_title());
        }
        kResultOk
    }

    /// Toggles the plugin-owned `Dialog` popup — the `VK_P` key
    /// gesture expressed through the same explicit-state worker the
    /// seam's `Dialog` verb drives (`po:{seq}`/`pc:{seq}` tokens).
    fn popup_toggle(&self) -> tresult {
        let Ok(state) = self.state.try_borrow() else {
            return kResultFalse;
        };
        let open = !state.popup_open;
        drop(state);
        self.set_dialog_open(open)
    }

    /// The `GuiPopupKind::Dialog` verb — explicit-state form of
    /// `popup_toggle`: open tries to create a real `WS_POPUP` HWND
    /// titled `rvf-test-editor-popup-{seq}` owned by the editor's
    /// root ancestor when one exists; close destroys it when one
    /// exists. The `po:{seq}`/`pc:{seq}` tokens land in the same
    /// event log the `kd:` tokens use — the verb dispatch is
    /// recorded whether or not this build can create HWNDs (off
    /// Windows the `win32` shim answers `None` and the log still
    /// shows the verb ran, the same split `attached` uses). The
    /// open/close oracle is the logical `popup_open` flag, never the
    /// HWND slot: `state.popup` only carries a live handle, so an
    /// HWND-based oracle would leave the close branch — and `pc:` —
    /// unreachable wherever `win32::popup` answers `None` (Issue
    /// #855). Idempotent: a request matching the current state is
    /// `kResultOk` and records no token.
    fn set_dialog_open(&self, open: bool) -> tresult {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        if open == state.popup_open {
            return kResultOk;
        }
        if open {
            state.popup_seq = state.popup_seq.wrapping_add(1);
            let seq = state.popup_seq;
            state.popup = win32::popup(state.hwnd, &format!("rvf-test-editor-popup-{seq}"));
            state.popup_open = true;
            state.events.push(format!("po:{seq}"));
        } else {
            state.popup_open = false;
            if let Some(popup) = state.popup.take() {
                win32::destroy(popup);
            }
            let seq = state.popup_seq;
            state.events.push(format!("pc:{seq}"));
        }
        if let Some(hwnd) = state.hwnd {
            win32::set_title(hwnd, &state.window_title());
        }
        kResultOk
    }

    /// The `GuiPopupKind::ChildWindow` verb — opens or closes the
    /// plugin-owned auxiliary `WS_CHILD` surface titled
    /// `rvf-test-editor-child-{seq}` nested under the editor's own
    /// child HWND. `co:{seq}`/`cc:{seq}` tokens land in the same
    /// event log; the HWND-side oracle is `EnumChildWindows` over the
    /// editor child (title token + `WS_CHILD` style + parent match).
    /// Same logical/HWND oracle split as `set_dialog_open`: the
    /// `child_open` flag is the verb oracle, `state.child` only ever
    /// carries a live handle, and a no-op request is `kResultOk`
    /// with no token.
    fn set_child_open(&self, open: bool) -> tresult {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        if open == state.child_open {
            return kResultOk;
        }
        if open {
            state.child_seq = state.child_seq.wrapping_add(1);
            let seq = state.child_seq;
            state.child = win32::child_window(state.hwnd, &format!("rvf-test-editor-child-{seq}"));
            state.child_open = true;
            state.events.push(format!("co:{seq}"));
        } else {
            state.child_open = false;
            if let Some(child) = state.child.take() {
                win32::destroy(child);
            }
            let seq = state.child_seq;
            state.events.push(format!("cc:{seq}"));
        }
        if let Some(hwnd) = state.hwnd {
            win32::set_title(hwnd, &state.window_title());
        }
        kResultOk
    }
}

impl ViewState {
    /// The window text stamped onto the child HWND: the attach
    /// generation tag plus the recorded input/focus log —
    /// `rvf-test-editor-attach-{n}[|{ev},{ev},…]`.
    fn window_title(&self) -> String {
        let mut title = format!("rvf-test-editor-attach-{}", self.attach_seq);
        if !self.events.is_empty() {
            title.push('|');
            title.push_str(&self.events.join(","));
        }
        title
    }
}

impl IPlugViewTrait for TestEditorView {
    /// Only the Windows HWND platform is supported — the fixture's
    /// editor is a real child window. Every other platform string is
    /// an honest `kResultFalse`.
    ///
    /// The host's `open_gui` requires exactly `kResultTrue` here —
    /// `kResultOk` would be misread as unsupported.
    #[expect(unsafe_code)]
    unsafe fn isPlatformTypeSupported(&self, r#type: FIDString) -> tresult {
        // SAFETY: `type` is a VST3 `FIDString` — a valid
        // NUL-terminated `char8` string or null per contract.
        if unsafe { cstring_eq(r#type, "HWND") } {
            kResultTrue
        } else {
            kResultFalse
        }
    }

    /// Attaches the view under `parent`: on Windows this creates the
    /// real `WS_CHILD` HWND; everywhere else — and for null, non-HWND,
    /// already-attached, or window-creation-failure inputs — it is a
    /// defined `kResultFalse` rejection, never a faked success.
    #[expect(unsafe_code)]
    unsafe fn attached(&self, parent: *mut c_void, r#type: FIDString) -> tresult {
        #[cfg(windows)]
        crate::owner_sta::record("vst.attached");
        // SAFETY: `type` is a valid `FIDString` per contract.
        if !unsafe { cstring_eq(r#type, "HWND") } {
            return kResultFalse;
        }
        // C3.4 injection — the defined open refusal, before any
        // state is touched.
        if attach_fail_armed() {
            return kResultFalse;
        }
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        if state.hwnd.is_some() {
            // Already attached — a second `attached` without an
            // intervening `removed` is a protocol violation.
            return kResultFalse;
        }
        state.attach_seq = state.attach_seq.wrapping_add(1);
        let hold = state.attach_seq == 1
            && std::env::var("RVF_TEST_EDITOR_HOLD_OPEN").as_deref() == Ok("1");
        if hold {
            state.events.push("held".into());
        }
        let title = state.window_title();
        match win32::attach(parent, &title) {
            Some(hwnd) => {
                state.hwnd = Some(hwnd);
                // Keep the real Open outstanding after creating the first child.
                if hold {
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }

    /// Detaches the view: destroys the child HWND and any open
    /// popup/child surface, resets both logical open states (a
    /// re-attach must not inherit a stale `pc:`/`cc:` cycle), and
    /// always reports `kResultOk` — the host debug-asserts this
    /// result, so declining would turn a benign double-`removed`
    /// into a failure.
    #[expect(unsafe_code)]
    unsafe fn removed(&self) -> tresult {
        #[cfg(windows)]
        crate::owner_sta::record("vst.removed");
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        #[cfg(all(windows, feature = "c3-fixture"))]
        if state.hwnd.is_some()
            && state
                .events
                .iter()
                .any(|event| event.starts_with("kd:0071:0051:"))
        {
            exit_during_callback("removed", 81);
        }
        if let Some(popup) = state.popup.take() {
            win32::destroy(popup);
        }
        state.popup_open = false;
        if let Some(child) = state.child.take() {
            win32::destroy(child);
        }
        state.child_open = false;
        if let Some(hwnd) = state.hwnd.take() {
            win32::destroy(hwnd);
        }
        kResultOk
    }

    /// Acknowledges wheel input — the fixture has no input surface;
    /// the notification is accepted and ignored.
    #[expect(unsafe_code)]
    unsafe fn onWheel(&self, _distance: f32) -> tresult {
        kResultOk
    }

    /// Records the key-down — the token lands in the event log the
    /// child HWND's window text carries (`kd:{key}:{key_code}:{mods}`
    /// as four-digit hex), making the delivery OS-observable. The
    /// designated popup key (`VK_P`) additionally toggles the
    /// plugin-owned popup window and logs `po:{seq}`/`pc:{seq}`.
    #[expect(unsafe_code)]
    unsafe fn onKeyDown(&self, key: u16, key_code: i16, modifiers: i16) -> tresult {
        // C3.3 injection — hang the calling (editor/UI) thread
        // inside the plugin hook. Never returns; the runner's
        // documented wedge convergence (parent `command_timeout` →
        // kill) is what the lane measures.
        if key_code == 0x58
            && std::env::var_os("RVF_B3_BOUNDED_FIXTURE_PAUSE").as_deref()
                == Some(std::ffi::OsStr::new("1"))
        {
            // B3 exercises only this isolated fixture's UI callback. Bounded
            // self-recovery matters even if there is no monitoring process.
            std::thread::sleep(std::time::Duration::from_millis(1_800));
        } else if hang_on_keydown() == Some(key_code) {
            loop {
                std::hint::spin_loop();
            }
        }
        let result = self.record(format!("kd:{key:04x}:{key_code:04x}:{modifiers:04x}"));
        #[cfg(all(windows, feature = "c3-fixture"))]
        if result == kResultOk
            && let Ok(state) = self.state.try_borrow()
            && let Some(window) = state.hwnd
        {
            display_marker::wire_key(window);
        }
        if result == kResultOk && key_code == POPUP_VK {
            self.popup_toggle()
        } else {
            result
        }
    }

    /// Records the key-up — same log shape as `onKeyDown`.
    #[expect(unsafe_code)]
    unsafe fn onKeyUp(&self, key: u16, key_code: i16, modifiers: i16) -> tresult {
        self.record(format!("ku:{key:04x}:{key_code:04x}:{modifiers:04x}"))
    }

    /// Reports the current size — the default 640x480 rect until
    /// `onSize` updates it.
    #[expect(unsafe_code)]
    unsafe fn getSize(&self, size: *mut ViewRect) -> tresult {
        if size.is_null() {
            return kInvalidArgument;
        }
        let Ok(state) = self.state.try_borrow() else {
            return kResultFalse;
        };
        // SAFETY: out-param checked non-null; `ViewRect` is a POD the
        // caller owns for the call.
        unsafe { *size = state.size };
        kResultOk
    }

    /// Records the container-reported size — `getSize` echoes it
    /// afterwards.
    #[expect(unsafe_code)]
    unsafe fn onSize(&self, new_size: *mut ViewRect) -> tresult {
        if new_size.is_null() {
            return kInvalidArgument;
        }
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        // SAFETY: in-param — read the caller's rect once.
        let rect = unsafe { *new_size };
        #[cfg(all(windows, feature = "c3-fixture"))]
        if state.hwnd.is_some()
            && (
                rect.right.checked_sub(rect.left),
                rect.bottom.checked_sub(rect.top),
            ) == (Some(671), Some(487))
        {
            exit_during_callback("onSize", 82);
        }
        state.size = rect;
        // The fixture's child HWND fills the reported size — the
        // observable effect a real-window lane can verify through
        // `GetWindowRect` (the plugin owns its window; the host only
        // reports the size).
        if let Some(hwnd) = state.hwnd {
            win32::resize(hwnd, rect.right - rect.left, rect.bottom - rect.top);
        }
        kResultOk
    }

    /// Records the focus change — `f:{state}` lands in the event log
    /// the child HWND's window text carries. `TBool` is `uint8` in
    /// the bindings. On a `1` the fixture additionally moves real OS
    /// focus to its child HWND — the same `SetFocus` a real plugin
    /// performs after `onFocus(true)`, which gives the host's
    /// `GetFocus()==child` oracle something honest to observe. `0`
    /// records only: where focus goes on release is the host's call
    /// (`GuiFocusTarget::HostWindow` does `SetFocus(container)`
    /// adapter-side).
    #[expect(unsafe_code)]
    unsafe fn onFocus(&self, state: u8) -> tresult {
        let result = self.record(format!("f:{state}"));
        if result == kResultOk && state != 0 {
            let Ok(view_state) = self.state.try_borrow() else {
                return kResultFalse;
            };
            if let Some(hwnd) = view_state.hwnd {
                win32::focus(hwnd);
            }
        }
        result
    }

    /// Retains the host's `IPlugFrame` (or releases ours on null) —
    /// the caller keeps its own reference either way.
    #[expect(unsafe_code)]
    unsafe fn setFrame(&self, frame: *mut IPlugFrame) -> tresult {
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return kResultFalse;
        };
        if frame.is_null() {
            // Drops the stored `ComPtr` → releases our reference.
            state.frame = None;
            return kResultOk;
        }
        // SAFETY: `frame` is a valid `IPlugFrame` pointer per the
        // `setFrame` contract (non-null here). `ComRef` borrows it
        // without touching the refcount; `to_com_ptr` addRefs so our
        // stored `ComPtr` owns exactly one reference.
        let Some(frame) = (unsafe { ComRef::from_raw(frame) }) else {
            return kResultFalse;
        };
        state.frame = Some(frame.to_com_ptr());
        kResultOk
    }

    /// The fixture's editor genuinely resizes — `onSize` moves the
    /// child HWND to the reported rect, so the honest answer is
    /// `kResultTrue`. (Plugin-initiated `resizeView` on the host's
    /// `IPlugFrame` still declines — container geometry belongs to
    /// the slot — but that is the opposite direction.)
    #[expect(unsafe_code)]
    unsafe fn canResize(&self) -> tresult {
        kResultTrue
    }

    /// Accepts the proposed rect unchanged — the fixture has no size
    /// constraints to enforce.
    #[expect(unsafe_code)]
    unsafe fn checkSizeConstraint(&self, rect: *mut ViewRect) -> tresult {
        if rect.is_null() {
            return kInvalidArgument;
        }
        kResultOk
    }
}

impl IRvfEditorOpsTrait for TestEditorView {
    /// `apply_focus` — element-focus *delivery*: records
    /// `fe:{element}:{focused}` in the same event log the `f:` tokens
    /// use. Delivery semantics only — `element` is a logical id, not
    /// an HWND, and no OS focus is claimed or moved here (unlike
    /// `onFocus(1)`, which does `SetFocus(child)`).
    #[expect(unsafe_code)]
    unsafe fn apply_focus(&self, element: u32, focused: TBool) -> tresult {
        self.record(format!("fe:{element}:{focused}"))
    }

    /// `popup` — the seam's popup drive: `kind` selects the surface
    /// family (`Dialog` shares the `po:`/`pc:` path with the `VK_P`
    /// toggle; `ChildWindow` drives the `co:`/`cc:` `WS_CHILD`
    /// helper), `open` the transition. Unknown kinds are
    /// `kInvalidArgument` — the defined rejection the adapter maps
    /// to `PluginFailed`, never a silent accept.
    #[expect(unsafe_code)]
    unsafe fn popup(&self, kind: u32, open: TBool) -> tresult {
        match kind {
            POPUP_KIND_CHILD_WINDOW => self.set_child_open(open != 0),
            POPUP_KIND_DIALOG => self.set_dialog_open(open != 0),
            _ => kInvalidArgument,
        }
    }
}

#[cfg(all(windows, feature = "c3-fixture"))]
#[expect(unsafe_code)]
#[path = "display_marker.rs"]
mod display_marker;
#[cfg(all(feature = "c3-fixture", any(windows, test)))]
#[path = "display_token.rs"]
mod display_token;

/// Windows child-window management — the only Win32 surface in this
/// crate. The window class deliberately registers
/// `lpfnWndProc = DefWindowProcW` (not a function inside this cdylib):
/// classes registered by a DLL persist after the module unloads, and
/// a module-local `wnd_proc` would dangle — crashing the host on the
/// next dispatched message, including after a reload that adopts the
/// stale class via `GetClassInfoW`. `DefWindowProcW` fills
/// `WM_ERASEBKGND` with the class `hbrBackground`, which produces the
/// observable solid fill with zero module-owned code in the class.
#[cfg(target_os = "windows")]
#[expect(unsafe_code)]
mod win32 {
    use std::ffi::c_void;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::ptr;
    use std::sync::Once;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use windows_sys::Win32::Foundation::{HINSTANCE, HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::CreateSolidBrush;
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetCapture, ReleaseCapture, SetCapture, SetFocus,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT,
        GWLP_USERDATA, GWLP_WNDPROC, GetAncestor, GetClassInfoW, GetClientRect, GetWindowLongPtrW,
        IsWindow, RegisterClassW, SWP_NOMOVE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        SetWindowTextW, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_POPUP, WS_VISIBLE,
    };

    /// WNDPROC signature shared by `DefWindowProcW`, the class proc,
    /// and the input recorder's forward target.
    type WndProc = unsafe extern "system" fn(HWND, u32, usize, isize) -> isize;

    /// Solid-fill color — green, distinct from the `PoC` probe's red so
    /// a `test_editor` surface is visually identifiable.
    const EDITOR_COLOR: u32 = 0x00_00_FF_00;

    /// This module's `HINSTANCE`, captured at registration — reused
    /// as the `hInstance` argument for `CreateWindowExW` so window
    /// creation is consistent with the class registration.
    static MODULE_H: AtomicIsize = AtomicIsize::new(0);

    /// Set once class registration succeeded (or the class was found
    /// already registered — including a stale copy left behind by a
    /// previous load of this module, which is safe precisely because
    /// the class's `wnd_proc` is `DefWindowProcW`).
    static REGISTERED: AtomicBool = AtomicBool::new(false);

    /// The wide class name — `"RuviformTestEditor"`, distinct from the
    /// `PoC` probe's `"RvfProbeEditor"`.
    fn class_name() -> Vec<u16> {
        "RuviformTestEditor"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    /// This module's own `HINSTANCE` — resolved from an address
    /// inside this binary (`class_name`), never `GetModuleHandleW(NULL)`
    /// (which would report the host EXE). `UNCHANGED_REFCOUNT` keeps
    /// the lookup free of refcount side effects.
    ///
    /// # Safety
    /// `class_name` is a function in this module, so its address is a
    /// valid `FROM_ADDRESS` anchor for `GetModuleHandleExW`.
    fn module_instance() -> HINSTANCE {
        let mut module: HINSTANCE = ptr::null_mut();
        // SAFETY: `class_name`'s code address lies inside this
        // module; `module` is a valid out-pointer.
        unsafe {
            let found = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
                    | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                class_name as *const u16,
                &raw mut module,
            );
            if found == 0 { ptr::null_mut() } else { module }
        }
    }

    /// Registers the editor window class once per module. A second
    /// copy of this module in the same process — or a stale class
    /// left by an unloaded copy — hits `ERROR_CLASS_ALREADY_EXISTS`
    /// on `RegisterClassW`; the class is still usable because its
    /// `wnd_proc` is `DefWindowProcW`, confirmed via `GetClassInfoW`
    /// before being accepted.
    fn ensure_registered() -> bool {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let name = class_name();
            // SAFETY: the class name outlives the registration via
            // `mem::forget` (Windows does not copy `lpszClassName`);
            // the brush intentionally leaks — it must outlive every
            // editor window the class creates, including windows that
            // outlive this module.
            unsafe {
                let brush = CreateSolidBrush(EDITOR_COLOR);
                let hinstance = module_instance();
                MODULE_H.store(hinstance as isize, Ordering::Relaxed);
                let class = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    // `DefWindowProcW` — never a pointer into this
                    // cdylib (see module docs: the class outlives us).
                    lpfnWndProc: Some(DefWindowProcW),
                    cbClsExtra: 0,
                    cbWndExtra: 0,
                    hInstance: hinstance,
                    hIcon: ptr::null_mut(),
                    hCursor: ptr::null_mut(),
                    hbrBackground: brush,
                    lpszMenuName: ptr::null(),
                    lpszClassName: name.as_ptr(),
                };
                if RegisterClassW(&raw const class) != 0 {
                    REGISTERED.store(true, Ordering::Release);
                } else {
                    // Possibly already registered by this or another
                    // copy of this module — verify the class really
                    // exists before accepting it.
                    let mut existing: WNDCLASSW = std::mem::zeroed();
                    let exists = GetClassInfoW(hinstance, name.as_ptr(), &raw mut existing) != 0;
                    REGISTERED.store(exists, Ordering::Release);
                }
            }
            std::mem::forget(name);
        });
        REGISTERED.load(Ordering::Acquire)
    }

    /// Env var naming a JSONL file that receives raw window-message
    /// records for plugin-owned HWNDs — the RF#1242 Phase 2
    /// real-OS-input observation seam. Opt-in: unset (or empty)
    /// means zero behavior change for every other lane.
    const INPUT_LOG_ENV: &str = "RVF_TEST_EDITOR_INPUT_LOG";

    /// Per-process record cap — bounds the file on message floods
    /// (`WM_MOUSEMOVE` during a drag).
    const INPUT_LOG_MAX: u64 = 16_384;

    /// Monotonic record sequence — one counter shared by every
    /// subclassed HWND in this process so interleaving stays ordered.
    /// The number is taken before the write, so a failed write leaves
    /// a visible gap instead of renumbering later records.
    static INPUT_LOG_SEQ: AtomicU64 = AtomicU64::new(0);

    /// The active capture-test attempt id — stamped onto every record
    /// so the orchestrator can reject foreign contamination inside the
    /// measurement interval. Zero means no test section is open.
    static INPUT_LOG_ATTEMPT: AtomicU64 = AtomicU64::new(0);

    // One incarnation per instrumented fixture window, even when a recycled
    // HWND reappears on this thread. The journal does not borrow any host ID.
    static NEXT_CAPTURE_GENERATION: AtomicU64 = AtomicU64::new(1);
    std::thread_local! {
        static CAPTURE_GENERATIONS: std::cell::RefCell<std::collections::BTreeMap<usize, u64>> =
            const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    }

    fn capture_identity(hwnd: HWND, attempt: u64) -> String {
        if attempt == 0 {
            return String::new();
        }
        let pid = std::process::id();
        // SAFETY: returns the identity of the actual calling fixture thread.
        let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        let generation = CAPTURE_GENERATIONS.with_borrow(|ids| ids.get(&(hwnd as usize)).copied());
        format!(
            ",\"capture_pid\":{pid},\"capture_tid\":{tid},\"capture_generation\":{}",
            generation.unwrap_or(0)
        )
    }

    /// Sticky journal fault: once a write fails or the record cap
    /// overflows, every later record carries the flag and the
    /// measurement is inconclusive — degraded journals never silently
    /// pass as complete ones.
    static INPUT_LOG_FAULT: AtomicBool = AtomicBool::new(false);

    /// Capture-test protocol messages (`WM_APP` range), posted by the
    /// orchestrator with the attempt id in `wParam`. The subclass proc
    /// answers them with start/end journal records written on the
    /// editor thread itself — proof the thread pumped the message —
    /// carrying the thread's `GetCapture` observation at that instant.
    const CAPTURE_TEST_START_MSG: u32 = 0x8040;
    const CAPTURE_TEST_END_MSG: u32 = 0x8041;

    /// Test-only IMM32 composition drive trigger (`WM_APP` range),
    /// posted by the orchestrator (RF#1794). The subclass proc performs
    /// the drive on the editor thread itself — the only thread where
    /// IMM32 composition for this HWND is legal — so the resulting
    /// `WM_IME_*`/`WM_CHAR` traffic is the real OS composition pipeline
    /// rather than injected window messages, and the journal records
    /// both the API outcomes and the delivered messages.
    const IME_DRIVE_MSG: u32 = 0x8042;

    /// Test-only TSF focus-context probe trigger (`WM_APP` range),
    /// posted by the orchestrator (RF#1803). The probe runs on the
    /// editor thread because TSF activation and focus state are
    /// thread-affined; it observes whether a focus document manager and
    /// context already exist and never creates or associates one.
    const TSF_PROBE_MSG: u32 = 0x8043;

    /// Log path resolved once — the env var is set before the runner
    /// spawns this module and never changes afterwards.
    static INPUT_LOG_PATH: OnceLock<Option<String>> = OnceLock::new();

    /// The resolved log path, or `None` when the recorder is off.
    fn input_log_path() -> Option<&'static str> {
        INPUT_LOG_PATH
            .get_or_init(|| {
                std::env::var(INPUT_LOG_ENV)
                    .ok()
                    .filter(|path| !path.is_empty())
            })
            .as_deref()
    }

    /// The recorded message set — input-relevant messages only.
    /// Self-generated traffic (`WM_SETTEXT` title stamps, geometry
    /// and style churn) is deliberately absent so the file carries
    /// only what an OS input path could deliver.
    fn message_name(msg: u32) -> Option<&'static str> {
        Some(match msg {
            0x0006 => "WM_ACTIVATE",
            0x0007 => "WM_SETFOCUS",
            0x0008 => "WM_KILLFOCUS",
            0x001C => "WM_ACTIVATEAPP",
            0x0020 => "WM_SETCURSOR",
            0x0084 => "WM_NCHITTEST",
            0x0087 => "WM_GETDLGCODE",
            0x0100 => "WM_KEYDOWN",
            0x0101 => "WM_KEYUP",
            0x0102 => "WM_CHAR",
            0x0103 => "WM_DEADCHAR",
            0x0104 => "WM_SYSKEYDOWN",
            0x0105 => "WM_SYSKEYUP",
            0x0106 => "WM_SYSCHAR",
            0x0107 => "WM_SYSDEADCHAR",
            0x010D => "WM_IME_STARTCOMPOSITION",
            0x010E => "WM_IME_ENDCOMPOSITION",
            0x010F => "WM_IME_COMPOSITION",
            0x0281 => "WM_IME_SETCONTEXT",
            0x0282 => "WM_IME_NOTIFY",
            0x0283 => "WM_IME_CONTROL",
            0x0284 => "WM_IME_COMPOSITIONFULL",
            0x0285 => "WM_IME_SELECT",
            0x0286 => "WM_IME_CHAR",
            0x0288 => "WM_IME_REQUEST",
            0x0290 => "WM_IME_KEYDOWN",
            0x0291 => "WM_IME_KEYUP",
            0x0200 => "WM_MOUSEMOVE",
            0x0201 => "WM_LBUTTONDOWN",
            0x0202 => "WM_LBUTTONUP",
            0x0203 => "WM_LBUTTONDBLCLK",
            0x0204 => "WM_RBUTTONDOWN",
            0x0205 => "WM_RBUTTONUP",
            0x0206 => "WM_RBUTTONDBLCLK",
            0x0207 => "WM_MBUTTONDOWN",
            0x0208 => "WM_MBUTTONUP",
            0x0209 => "WM_MBUTTONDBLCLK",
            0x020A => "WM_MOUSEWHEEL",
            0x020E => "WM_MOUSEHWHEEL",
            0x0215 => "WM_CAPTURECHANGED",
            _ => return None,
        })
    }

    #[cfg(feature = "c3-fixture")]
    #[path = "editor_native_popups.rs"]
    mod native_popups;

    /// Subclass wndproc installed by [`maybe_install_recorder`]:
    /// appends one JSONL record per observed message, then forwards
    /// to the proc it replaced (stored in `GWLP_USERDATA` at install
    /// time — `DefWindowProcW` for every window this module creates).
    ///
    /// # Safety
    /// `system` ABI wndproc signature; `hwnd`/`msg`/`wparam`/
    /// `lparam` are the dispatch parameters Windows passes.
    unsafe extern "system" fn recorder_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_NCDESTROY {
            CAPTURE_GENERATIONS.with_borrow_mut(|ids| ids.remove(&(hwnd as usize)));
        }
        if on_capture_test_message(hwnd, msg, wparam) {
            return 0;
        }
        if msg == IME_DRIVE_MSG {
            drive_imm32_composition(hwnd);
            return 0;
        }
        if msg == TSF_PROBE_MSG {
            probe_tsf_context(hwnd, if lparam == 0 { hwnd } else { lparam as HWND });
            return 0;
        }
        record_input_message(hwnd, msg, wparam, lparam);
        #[cfg(feature = "c3-fixture")]
        if let Some(value) = native_popups::on_editor_message(hwnd, msg, lparam) {
            return value;
        }
        // SAFETY: `GWLP_USERDATA` holds the WNDPROC
        // `maybe_install_recorder` stashed — a valid procedure for
        // this window's lifetime because the subclass dies with the
        // HWND (`DestroyWindow` in `destroy`/parent teardown).
        let prev = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        let forward: WndProc = if prev != 0 {
            // SAFETY: `prev` is the wndproc pointer stored at
            // install time; `isize` and fn pointers share the
            // pointer width on every supported target.
            unsafe { std::mem::transmute::<isize, WndProc>(prev) }
        } else {
            DefWindowProcW
        };
        // SAFETY: `forward` is `DefWindowProcW` or the recorded
        // previous proc; arguments pass through unchanged.
        let result = unsafe { forward(hwnd, msg, wparam, lparam) };
        // Plugin-owned mouse capture, the same pattern a real editor
        // uses to keep a drag alive outside its client bounds: capture
        // on left button down, release on up. The journal records the
        // transition and every pointer record carries this thread's
        // `GetCapture` observation, so a missing out-of-bounds delivery
        // with capture held proves the delivery path is capture-blind
        // rather than proving that nobody captured.
        if msg == 0x0201 {
            // SAFETY: `hwnd` is this thread's own live editor window.
            unsafe { SetCapture(hwnd) };
            record_capture_transition(hwnd, "set");
        } else if msg == 0x0202 {
            // SAFETY: releasing this thread's own capture is always safe.
            unsafe { ReleaseCapture() };
            record_capture_transition(hwnd, "release");
        }
        #[cfg(feature = "c3-fixture")]
        super::display_marker::message(hwnd, msg, wparam, lparam);
        result
    }

    /// Appends one JSONL line for `msg` when it belongs to the
    /// recorded set. One open/write/close per record keeps the file
    /// consistent for a concurrent reader and survives a crash
    /// mid-lane; the message volume in this lane is bounded by the
    /// [`INPUT_LOG_MAX`] cap.
    fn record_input_message(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) {
        let Some(name) = message_name(msg) else {
            return;
        };
        let seq = INPUT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq >= INPUT_LOG_MAX {
            // Overflow is sticky exactly once: the first dropped record
            // writes the overflow marker (consuming this sequence
            // number, so the file stays gapless up to it) and every
            // later measurement sees the fault.
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
            if seq == INPUT_LOG_MAX {
                write_journal_line(seq, hwnd, "overflow", 0, 0);
            }
            return;
        }
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // `lparam` is emitted as its low 32 bits — the same width the
        // dock-side journal records (`lp=0x%08x`).
        let lp32 = u32::try_from(lparam.cast_unsigned() & 0xFFFF_FFFF).unwrap_or_default();
        #[cfg(feature = "c3-fixture")]
        let direct = direct_mouse_receipt(hwnd, msg);
        #[cfg(not(feature = "c3-fixture"))]
        let direct = String::new();
        // `GetCapture` is meaningful only on the thread that owns the
        // capture — exactly this thread — so the per-record value is the
        // honest capture owner at the moment the message was dispatched.
        let capture = if (0x0200..=0x0215).contains(&msg) {
            // SAFETY: no arguments; queries this thread's capture state.
            unsafe { GetCapture() as usize }
        } else {
            0
        };
        let attempt = INPUT_LOG_ATTEMPT.load(Ordering::Relaxed);
        let fault = INPUT_LOG_FAULT.load(Ordering::Relaxed);
        let identity = capture_identity(hwnd, attempt);
        let line = format!(
            "{{\"seq\":{seq},\"hwnd\":{},\"attempt\":{attempt},\"msg\":\"{name}\",\"msg_id\":\"0x{msg:04x}\",\"wp\":\"0x{wparam:08x}\",\"lp\":\"0x{lp32:08x}\",\"t_ms\":{t_ms},\"capture\":{capture},\"journal_fault\":{fault}{identity}{direct}}}\n",
            hwnd as usize,
        );
        write_line(&line);
    }

    /// One open/write/close of the journal file; a failed write raises
    /// the sticky fault so later records — including the capture-test
    /// end marker — evidence the degradation.
    fn write_line(line: &str) {
        let Some(path) = input_log_path() else {
            return;
        };
        let written = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        if written.is_err() {
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
        }
    }

    /// Writes one capture-test protocol record (start/end/overflow) in
    /// journal order on the calling thread — for start/end that is the
    /// editor thread inside the subclass proc, which is exactly the
    /// "the editor thread pumped this marker" proof.
    fn write_journal_line(seq: u64, hwnd: HWND, phase: &str, capture: usize, attempt: u64) {
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let fault = INPUT_LOG_FAULT.load(Ordering::Relaxed);
        let identity = capture_identity(hwnd, attempt);
        let line = format!(
            "{{\"seq\":{seq},\"hwnd\":{},\"attempt\":{attempt},\"capture_test\":\"{phase}\",\"capture\":{capture},\"t_ms\":{t_ms},\"journal_fault\":{fault}{identity}}}\n",
            hwnd as usize,
        );
        write_line(&line);
    }

    /// Probes the TSF focus state of this editor window on its owning
    /// thread. The shared test-input crate owns the unsafe COM details;
    /// this fixture only writes the facts in journal order. Win32 focus
    /// is set inside the shared probe only to reproduce the
    /// physical-input prestate and is restored before the record is
    /// written.
    fn probe_tsf_context(hwnd: HWND, target: HWND) {
        let facts = ruviform_plugin_test_input::probe_window_context(target as u64);
        let facts_json = facts.to_string();
        let seq = INPUT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq >= INPUT_LOG_MAX {
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
            return;
        }
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let attempt = INPUT_LOG_ATTEMPT.load(Ordering::Relaxed);
        let fault = INPUT_LOG_FAULT.load(Ordering::Relaxed);
        let identity = capture_identity(hwnd, attempt);
        let line = format!(
            "{{\"seq\":{seq},\"hwnd\":{},\"attempt\":{attempt},\"tsf_probe\":\"complete\",\"target_hwnd\":{},\"tsf\":{facts_json},\"t_ms\":{t_ms},\"journal_fault\":{fault}{identity}}}\n",
            hwnd as usize, target as usize,
        );
        write_line(&line);
    }

    /// Drives one bounded IMM32 composition (`かな`) on this editor
    /// thread for `hwnd` — the fixture half of the RF#1794 IME oracle.
    /// Every API outcome is journaled in one `ime_drive` marker record;
    /// the composition/commit messages the OS generates are ordinary
    /// journal records on the same thread, so the orchestrator can
    /// correlate drive success with actual delivery. No composition
    /// state is faked: `ImmSetCompositionStringW` either convinces the
    /// real active IME/IMM32 layer or fails honestly into the record.
    /// The drive mirrors the in-process `os_ime` baseline exactly:
    /// `SetFocus` first — composition delivery targets the focused
    /// window, so skipping it would measure an artifact — then the
    /// open/set/complete sequence. Focus and foreground facts land in
    /// the record so the orchestrator can attribute a non-delivery
    /// instead of guessing.
    fn drive_imm32_composition(hwnd: HWND) {
        use windows_sys::Win32::UI::Input::Ime::{
            CPS_COMPLETE, GCS_COMPSTR, ImmGetContext, ImmNotifyIME, ImmReleaseContext,
            ImmSetCompositionStringW, ImmSetOpenStatus, NI_COMPOSITIONSTR, SCS_SETSTR,
        };
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };
        // SAFETY: every call targets this thread's own editor HWND from
        // inside its own message procedure — exactly the thread-affinity
        // contract IMM32 composition requires. `SetFocus`/`GetFocus`
        // target the same own-thread window; the foreground queries are
        // pure observations. `wide` outlives the call and its byte
        // length follows the `SCS_SETSTR|GCS_COMPSTR` contract; the
        // context is released exactly once.
        let (
            focus_before,
            focus_after,
            foreground,
            foreground_pid,
            context,
            opened,
            composition,
            notified,
            observability,
        ) = unsafe {
            let previous_focus = GetFocus();
            let focus_before = previous_focus == hwnd;
            SetFocus(hwnd);
            let focus_after = GetFocus() == hwnd;
            let foreground = GetForegroundWindow() as usize;
            let mut foreground_pid = 0u32;
            if foreground != 0 {
                GetWindowThreadProcessId(foreground as HWND, &raw mut foreground_pid);
            }
            let himc = ImmGetContext(hwnd);
            if himc.is_null() {
                if focus_after && !focus_before && !previous_focus.is_null() {
                    SetFocus(previous_focus);
                }
                (
                    focus_before,
                    focus_after,
                    foreground,
                    foreground_pid,
                    false,
                    false,
                    false,
                    false,
                    ruviform_plugin_test_input::measure_imm32_observability(hwnd as usize as u64),
                )
            } else {
                let opened = ImmSetOpenStatus(himc, 1) != 0;
                let wide: Vec<u16> = "かな".encode_utf16().collect();
                let len = u32::try_from(wide.len() * 2).unwrap_or(u32::MAX);
                let composition = ImmSetCompositionStringW(
                    himc,
                    SCS_SETSTR | GCS_COMPSTR,
                    wide.as_ptr().cast(),
                    len,
                    ptr::null(),
                    0,
                ) != 0;
                let observability =
                    ruviform_plugin_test_input::measure_imm32_observability(hwnd as usize as u64);
                let notified = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_COMPLETE, 0) != 0;
                ImmReleaseContext(hwnd, himc);
                // Posted composition/commit records are already
                // addressed to this HWND — delivery no longer depends
                // on focus — so the stolen focus returns to its
                // previous owner now rather than at editor teardown,
                // where the late reactivation churn would land on the
                // host window just before the lane session ends.
                if focus_after && !focus_before && !previous_focus.is_null() {
                    SetFocus(previous_focus);
                }
                (
                    focus_before,
                    focus_after,
                    foreground,
                    foreground_pid,
                    true,
                    opened,
                    composition,
                    notified,
                    observability,
                )
            }
        };
        let observability_json = observability.to_string();
        let seq = INPUT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq >= INPUT_LOG_MAX {
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
            return;
        }
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let attempt = INPUT_LOG_ATTEMPT.load(Ordering::Relaxed);
        let fault = INPUT_LOG_FAULT.load(Ordering::Relaxed);
        let identity = capture_identity(hwnd, attempt);
        let line = format!(
            "{{\"seq\":{seq},\"hwnd\":{},\"attempt\":{attempt},\"ime_drive\":\"complete\",\"focus_before\":{focus_before},\"focus_after\":{focus_after},\"foreground_hwnd\":{foreground},\"foreground_pid\":{foreground_pid},\"imm_context\":{context},\"open_set\":{opened},\"composition_set\":{composition},\"complete_notified\":{notified},\"ime_observability\":{observability_json},\"t_ms\":{t_ms},\"journal_fault\":{fault}{identity}}}\n",
            hwnd as usize,
        );
        write_line(&line);
    }

    /// Handles one capture-test protocol message inside the subclass
    /// proc: start opens the attempt (its id lands in `wParam`), end
    /// closes it, and both journal the thread's `GetCapture` at
    /// processing time. Returns true when the message belonged to the
    /// protocol and is fully consumed.
    fn on_capture_test_message(hwnd: HWND, msg: u32, wparam: usize) -> bool {
        let phase = match msg {
            CAPTURE_TEST_START_MSG => "start",
            CAPTURE_TEST_END_MSG => "end",
            _ => return false,
        };
        if msg == CAPTURE_TEST_START_MSG {
            INPUT_LOG_ATTEMPT.store(wparam as u64, Ordering::Relaxed);
        }
        let attempt = INPUT_LOG_ATTEMPT.load(Ordering::Relaxed);
        let seq = INPUT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq < INPUT_LOG_MAX {
            // SAFETY: no arguments; queries this thread's capture state.
            let capture = unsafe { GetCapture() as usize };
            write_journal_line(seq, hwnd, phase, capture, attempt);
        } else {
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
        }
        true
    }

    /// Appends one capture-transition marker line in the same journal so
    /// the orchestrator can sequence `SetCapture`/`ReleaseCapture`
    /// against the wire-injected message stream.
    fn record_capture_transition(hwnd: HWND, event: &str) {
        let seq = INPUT_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
        if seq >= INPUT_LOG_MAX {
            INPUT_LOG_FAULT.store(true, Ordering::Relaxed);
            return;
        }
        let t_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // SAFETY: no arguments; queries this thread's capture state.
        let capture = unsafe { GetCapture() as usize };
        let attempt = INPUT_LOG_ATTEMPT.load(Ordering::Relaxed);
        let fault = INPUT_LOG_FAULT.load(Ordering::Relaxed);
        let identity = capture_identity(hwnd, attempt);
        let line = format!(
            "{{\"seq\":{seq},\"hwnd\":{},\"attempt\":{attempt},\"msg\":\"fixture_capture\",\"event\":\"{event}\",\"capture\":{capture},\"t_ms\":{t_ms},\"journal_fault\":{fault}{identity}}}\n",
            hwnd as usize,
        );
        write_line(&line);
    }

    #[cfg(feature = "c3-fixture")]
    fn direct_mouse_receipt(hwnd: HWND, msg: u32) -> String {
        use windows_sys::Win32::UI::{
            Input::{GetCurrentInputMessageSource, IMDT_MOUSE, IMO_HARDWARE, INPUT_MESSAGE_SOURCE},
            WindowsAndMessaging::GetForegroundWindow,
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryPerformanceCounter(ticks: *mut i64) -> i32;
        }
        static ENABLED: OnceLock<bool> = OnceLock::new();
        if !matches!(msg, 0x0200..=0x0202)
            || !*ENABLED.get_or_init(|| {
                std::env::var("RVF_TEST_EDITOR_DIRECT").as_deref() == Ok("1")
                    && std::env::current_exe().is_ok_and(|file| {
                        matches!(file.file_stem(), Some(stem) if stem == std::ffi::OsStr::new("ruviform-plugin-test-vst3-l1-runner") || stem == std::ffi::OsStr::new("ruviform-plugin-vst3-artifact-runner"))
                    })
            })
        {
            return String::new();
        }
        let mut source = INPUT_MESSAGE_SOURCE::default();
        let mut ticks = 0i64;
        // SAFETY: local outputs; this dedicated fixture owns the HWND and
        // observes the input source only during its own window notification.
        let (hardware, foreground, root) = unsafe {
            let queried = GetCurrentInputMessageSource(&raw mut source) != 0;
            let hardware =
                queried && source.originId == IMO_HARDWARE && source.deviceType == IMDT_MOUSE;
            if QueryPerformanceCounter(&raw mut ticks) == 0 {
                ticks = 0;
            }
            (
                hardware,
                GetForegroundWindow() as usize,
                GetAncestor(hwnd, GA_ROOT) as usize,
            )
        };
        format!(
            ",\"hardware\":{hardware},\"origin_id\":{},\"device_type\":{},\"qpc\":{ticks},\"foreground\":{foreground},\"root\":{root}",
            source.originId, source.deviceType
        )
    }

    /// Installs [`recorder_wndproc`] on `hwnd` when
    /// `RVF_TEST_EDITOR_INPUT_LOG` names a file. The previous wndproc
    /// (`DefWindowProcW`, the class proc every window here uses) moves
    /// to `GWLP_USERDATA` so the subclass forwards to it — window
    /// behavior is unchanged apart from the appended record. The
    /// subclass pointer lives only in this HWND's `GWLP_WNDPROC`, so
    /// the cdylib-lifetime rule that keeps the *class* proc on
    /// `DefWindowProcW` is untouched: nothing module-owned outlives
    /// the window.
    fn maybe_install_recorder(hwnd: HWND) {
        install_observer(hwnd, false);
    }

    // C4 uses the same forwarding lifetime but needs no input log.
    fn install_observer(hwnd: HWND, optical: bool) {
        if !optical && input_log_path().is_none() {
            return;
        }
        // SAFETY: `hwnd` is a window this module just created on the
        // calling thread; `recorder_wndproc` is module code valid for
        // the window's lifetime (the HWND is destroyed before any
        // module unload in every defined flow).
        unsafe {
            let proc: WndProc = recorder_wndproc;
            let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, (proc as usize).cast_signed());
            if prev != 0 {
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, prev);
                if input_log_path().is_some()
                    && let Ok(generation) = NEXT_CAPTURE_GENERATION.try_update(
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                        |value| value.checked_add(1),
                    )
                {
                    CAPTURE_GENERATIONS
                        .with_borrow_mut(|ids| ids.insert(hwnd as usize, generation));
                }
            }
        }
    }

    /// Creates the editor child HWND under `parent`, filling the
    /// parent's client area. `parent` must be a live window handle on
    /// the calling thread (the `open_gui` thread-affinity contract);
    /// null, dead, or non-window handles are rejected before any
    /// Win32 mutation. `title` becomes the window text — the
    /// attach-generation tag an observer reads back through
    /// `GetWindowTextW`.
    ///
    /// # Returns
    /// `Some` child HWND handle (`usize`) on success, `None` on any
    /// defined rejection — the caller maps `None` to `kResultFalse`.
    pub(super) fn attach(parent: *mut c_void, title: &str) -> Option<usize> {
        // SAFETY: `IsWindow` is a pure handle-validity query — safe on
        // any pointer value including null.
        if parent.is_null() || unsafe { IsWindow(parent) } == 0 {
            return None;
        }
        if !ensure_registered() {
            return None;
        }
        let class = class_name();
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `parent` passed the `IsWindow` gate; the class and
        // title outlive the synchronous call; the returned HWND is
        // owned by this view until `destroy`.
        let child = unsafe {
            let mut rc = RECT::default();
            GetClientRect(parent, &raw mut rc);
            CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                rc.right - rc.left,
                rc.bottom - rc.top,
                parent,
                ptr::null_mut(),
                MODULE_H.load(Ordering::Relaxed) as HINSTANCE,
                ptr::null(),
            )
        };
        if child.is_null() {
            None
        } else {
            #[cfg(feature = "c3-fixture")]
            let optical = super::display_marker::install(child);
            #[cfg(not(feature = "c3-fixture"))]
            let optical = false;
            install_observer(child, optical);
            Some(child as usize)
        }
    }

    /// Resizes the child HWND to `width`×`height` device pixels,
    /// keeping its position and z-order — the observable effect of
    /// the plugin's `onSize` hook. Best-effort: a dead handle is a
    /// harmless `SetWindowPos` error.
    pub(super) fn resize(hwnd: usize, width: i32, height: i32) {
        // SAFETY: `hwnd` is the child this module created; `SetWindowPos`
        // on an already-dead handle is a defined no-op error.
        unsafe {
            SetWindowPos(
                hwnd as HWND,
                ptr::null_mut(),
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOZORDER,
            );
        }
    }

    /// Restamps the child HWND's window text — the event-log half of
    /// the title an observer reads back through `GetWindowTextW`.
    /// Best-effort: a dead handle is a harmless `SetWindowTextW`
    /// error.
    pub(super) fn set_title(hwnd: usize, title: &str) {
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `hwnd` is the child this module created; on a dead
        // handle the call is a defined no-op error.
        unsafe {
            SetWindowTextW(hwnd as HWND, title_w.as_ptr());
        }
    }

    /// Destroys the child HWND — `DestroyWindow` on an already-dead
    /// handle is a harmless error, so this is idempotent-safe.
    pub(super) fn destroy(hwnd: usize) {
        // SAFETY: `hwnd` is the child this module created; destroying
        // an already-dead handle is a defined no-op error.
        unsafe {
            DestroyWindow(hwnd as HWND);
        }
    }

    /// Creates the plugin-owned popup window — a `WS_POPUP` HWND
    /// titled `rvf-test-editor-popup-{seq}`. `anchor` is the editor's
    /// child HWND when attached: the popup is owned by that window's
    /// root ancestor so it stays above the editor's top-level window
    /// and dies with it; an unattached view creates an unowned popup
    /// (still a real HWND the observer can find). Returns `None` on
    /// any defined failure — the caller still logs the verb.
    pub(super) fn popup(anchor: Option<usize>, title: &str) -> Option<usize> {
        if !ensure_registered() {
            return None;
        }
        // SAFETY: `IsWindow`/`GetAncestor` are pure handle queries —
        // safe on any value including a dead or bogus anchor.
        let owner = anchor
            .filter(|hwnd| unsafe { IsWindow(*hwnd as HWND) } != 0)
            .map(|hwnd| unsafe { GetAncestor(hwnd as HWND, GA_ROOT) });
        let class = class_name();
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: the class and title outlive the synchronous call;
        // `owner` is a live window or null (unowned popup). The
        // returned HWND is owned by this view until `destroy`.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                WS_POPUP | WS_VISIBLE | WS_CLIPSIBLINGS,
                0,
                0,
                200,
                100,
                owner.unwrap_or(ptr::null_mut()),
                ptr::null_mut(),
                MODULE_H.load(Ordering::Relaxed) as HINSTANCE,
                ptr::null(),
            )
        };
        if window.is_null() {
            None
        } else {
            maybe_install_recorder(window);
            Some(window as usize)
        }
    }

    /// Creates the plugin-owned `ChildWindow` surface — a `WS_CHILD |
    /// WS_VISIBLE` HWND titled `rvf-test-editor-child-{seq}` nested
    /// under the editor's own child (`parent`). The `EnumChildWindows`
    /// oracle verifies the title token, the `WS_CHILD` style and the
    /// parent match — distinct from `popup`, which is a top-level
    /// `WS_POPUP` surface the top-level inventory observes. Returns
    /// `None` on any defined failure (dead parent, registration or
    /// creation failure) — the caller still logs the verb, the same
    /// logical/HWND split `popup` carries.
    pub(super) fn child_window(parent: Option<usize>, title: &str) -> Option<usize> {
        // SAFETY: `IsWindow` is a pure handle-validity query — safe
        // on any pointer value including a dead handle.
        let parent = parent.filter(|hwnd| unsafe { IsWindow(*hwnd as HWND) } != 0)?;
        if !ensure_registered() {
            return None;
        }
        let class = class_name();
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `parent` passed the `IsWindow` gate; the class and
        // title outlive the synchronous call; the returned HWND is a
        // `WS_CHILD` descendant of `parent` and owned by this view
        // until `destroy` (a parent destroy takes it down first).
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title_w.as_ptr(),
                WS_CHILD | WS_VISIBLE,
                0,
                0,
                200,
                100,
                parent as HWND,
                ptr::null_mut(),
                MODULE_H.load(Ordering::Relaxed) as HINSTANCE,
                ptr::null(),
            )
        };
        if window.is_null() {
            None
        } else {
            maybe_install_recorder(window);
            Some(window as usize)
        }
    }

    /// Moves keyboard focus to `hwnd` — the real-OS half of an
    /// `onFocus(1)` delivery a real plugin performs itself. The
    /// same-thread contract the whole `win32` module runs under:
    /// `SetFocus` can only target windows the calling thread owns.
    /// Best-effort — a dead handle is a defined `SetFocus` no-op.
    pub(super) fn focus(hwnd: usize) {
        // SAFETY: `hwnd` is the child this module created on the
        // caller's UI thread; on a dead handle the call is a defined
        // no-op error.
        unsafe {
            SetFocus(hwnd as HWND);
        }
    }

    /// Whether `hwnd` currently names a live window — the test-side
    /// existence check for popup/editor surfaces.
    #[cfg(test)]
    pub(super) fn is_window(hwnd: usize) -> bool {
        // SAFETY: `IsWindow` is a pure handle-validity query — safe
        // on any value.
        unsafe { IsWindow(hwnd as HWND) != 0 }
    }
}

/// Non-Windows shim — no HWND surface exists off Windows, so
/// `attach`/`popup` always answer `None` (`attach` becomes the
/// caller's defined rejection; `popup` still logs `po:`/`pc:` via
/// the logical `popup_open` oracle) and `destroy` is unreachable
/// but defined.
#[cfg(not(target_os = "windows"))]
mod win32 {
    use std::ffi::c_void;

    pub(super) fn attach(_parent: *mut c_void, _title: &str) -> Option<usize> {
        None
    }

    pub(super) fn resize(_hwnd: usize, _width: i32, _height: i32) {}

    pub(super) fn set_title(_hwnd: usize, _title: &str) {}

    pub(super) fn destroy(_hwnd: usize) {}

    pub(super) fn popup(_anchor: Option<usize>, _title: &str) -> Option<usize> {
        None
    }

    pub(super) fn child_window(_parent: Option<usize>, _title: &str) -> Option<usize> {
        None
    }

    pub(super) fn focus(_hwnd: usize) {}

    #[cfg(test)]
    pub(super) fn is_window(_hwnd: usize) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;
    use vst3::Steinberg::Vst::ViewType;
    use vst3::{ComPtr, ComWrapper};

    #[cfg(feature = "c3-fixture")]
    #[test]
    fn key_soak_keeps_recent_tokens_without_unbounded_title_growth() {
        let view = TestEditorView::new();
        for n in 0..72_000 {
            assert_eq!(view.record(format!("k:{n}")), kResultOk);
            assert!(view.state.borrow().events.len() <= 64);
        }
        assert!(view.state.borrow().window_title().ends_with("k:71999"));
    }

    /// `createView`-equivalent: a fresh view behind its real COM
    /// pointer, driven through the vtbl — the same dispatch a host
    /// performs.
    fn view_ptr() -> ComPtr<IPlugView> {
        let wrapper = ComWrapper::new(TestEditorView::new());
        wrapper
            .to_com_ptr::<IPlugView>()
            .expect("IPlugView is implemented")
    }

    /// `isPlatformTypeSupported` answers `kResultTrue` only for
    /// `"HWND"` — the exact value `open_gui` requires — and
    /// `kResultFalse` for every other type including null.
    #[expect(unsafe_code)]
    #[test]
    fn platform_support_is_hwnd_only() {
        let view = view_ptr();
        // SAFETY: `view` is a live COM pointer; the FIDString args are
        // the SDK's own NUL-terminated constants or null.
        unsafe {
            assert_eq!(
                view.isPlatformTypeSupported(vst3::Steinberg::kPlatformTypeHWND),
                kResultTrue
            );
            assert_eq!(
                view.isPlatformTypeSupported(vst3::Steinberg::kPlatformTypeNSView),
                kResultFalse
            );
            assert_eq!(
                view.isPlatformTypeSupported(vst3::Steinberg::kPlatformTypeX11EmbedWindowID),
                kResultFalse
            );
            assert_eq!(
                view.isPlatformTypeSupported(vst3::Steinberg::kPlatformTypeUIView),
                kResultFalse
            );
            assert_eq!(view.isPlatformTypeSupported(ptr::null()), kResultFalse);
        }
    }

    /// `getSize` reports the deterministic default rect; `onSize`
    /// replaces it; null out-params are `kInvalidArgument`.
    #[expect(unsafe_code)]
    #[test]
    fn size_round_trips_through_on_size() {
        let view = view_ptr();
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `rect` is a valid out-param.
        unsafe {
            assert_eq!(view.getSize(&raw mut rect), kResultOk);
            assert_eq!(rect.right, DEFAULT_WIDTH);
            assert_eq!(rect.bottom, DEFAULT_HEIGHT);

            let mut bigger = ViewRect {
                left: 0,
                top: 0,
                right: 800,
                bottom: 600,
            };
            assert_eq!(view.onSize(&raw mut bigger), kResultOk);
            assert_eq!(view.getSize(&raw mut rect), kResultOk);
            assert_eq!(rect.right, 800);
            assert_eq!(rect.bottom, 600);

            assert_eq!(view.getSize(ptr::null_mut()), kInvalidArgument);
            assert_eq!(view.onSize(ptr::null_mut()), kInvalidArgument);
        }
    }

    /// The designated popup key (`VK_P` on `key_code`) toggles the
    /// plugin-owned popup: `po:{seq}`/`pc:{seq}` tokens land in the
    /// event log and, on Windows, a real `WS_POPUP` HWND exists
    /// between them. Every other key only records `kd:`.
    #[expect(unsafe_code)]
    #[test]
    fn popup_key_toggles_plugin_owned_window() {
        let view = TestEditorView::new();
        // SAFETY: trait methods on a live view instance; the args
        // are plain scalar values.
        unsafe {
            // A non-popup key — records `kd:` only.
            view.onKeyDown(0x41, 0x41, 0);
            assert_eq!(view.state.borrow().events, ["kd:0041:0041:0000"]);

            // Popup open — token plus, on Windows, a live HWND.
            view.onKeyDown(0x50, POPUP_VK, 0);
            {
                let state = view.state.borrow();
                assert!(state.events.contains(&"po:1".to_string()));
                assert_eq!(state.popup.is_some(), cfg!(windows));
                if let Some(popup) = state.popup {
                    assert!(win32::is_window(popup));
                }
            }
            // Popup close — token, HWND destroyed.
            view.onKeyDown(0x50, POPUP_VK, 0);
            {
                let state = view.state.borrow();
                assert!(state.events.contains(&"pc:1".to_string()));
                assert!(state.popup.is_none());
            }
            // Re-open advances the generation.
            view.onKeyDown(0x50, POPUP_VK, 0);
            assert!(view.state.borrow().events.contains(&"po:2".to_string()));
            // `removed` tears the open popup down.
            view.removed();
            assert!(view.state.borrow().popup.is_none());
        }
    }

    /// The `po:`/`pc:` verb tokens are recorded even when the popup
    /// HWND never materialized — the toggle's open/close oracle is
    /// the logical open state, not `state.popup` (Issue #855: an
    /// HWND-based oracle left `pc:` unreachable wherever
    /// `win32::popup` answers `None` — every non-Windows build, and
    /// any `CreateWindowExW` failure on Windows). Here the missing
    /// surface is simulated by taking and destroying the real HWND
    /// so `state.popup` is `None`, the same state the non-Windows
    /// stub produces.
    #[expect(unsafe_code)]
    #[test]
    fn popup_verbs_are_recorded_without_popup_hwnd() {
        let view = TestEditorView::new();
        // SAFETY: trait methods on a live view instance; the args
        // are plain scalar values.
        unsafe {
            for _ in 0..2 {
                // Open — `po:{seq}`; then drop the surface so the
                // next press sees `popup == None`, exactly what a
                // non-Windows build sees.
                view.onKeyDown(0x50, POPUP_VK, 0);
                if let Some(popup) = view.state.borrow_mut().popup.take() {
                    win32::destroy(popup);
                }
                // Close — `pc:{seq}` must be recorded even though no
                // HWND existed at toggle time.
                view.onKeyDown(0x50, POPUP_VK, 0);
            }
            let state = view.state.borrow();
            let popup_tokens: Vec<&str> = state
                .events
                .iter()
                .map(String::as_str)
                .filter(|token| token.starts_with('p'))
                .collect();
            assert_eq!(popup_tokens, ["po:1", "pc:1", "po:2", "pc:2"]);
        }
    }

    /// `removed` tears the popup down and resets the logical open
    /// state, so the next popup key starts a fresh `po:{seq}` cycle —
    /// a stale open flag would mis-record it as `pc:`.
    #[expect(unsafe_code)]
    #[test]
    fn removed_resets_popup_open_state() {
        let view = TestEditorView::new();
        // SAFETY: trait methods on a live view instance; the args
        // are plain scalar values.
        unsafe {
            view.onKeyDown(0x50, POPUP_VK, 0);
            view.removed();
            view.onKeyDown(0x50, POPUP_VK, 0);
            let state = view.state.borrow();
            let popup_tokens: Vec<&str> = state
                .events
                .iter()
                .map(String::as_str)
                .filter(|token| token.starts_with('p'))
                .collect();
            assert_eq!(popup_tokens, ["po:1", "po:2"]);
        }
    }

    /// The `IRvfEditorOps` seam is reachable through `queryInterface`
    /// on the live `IPlugView` — the same `cast` the adapter's
    /// `EditorElement`/`popup` arms take — and `apply_focus` records
    /// `fe:{element}:{focused}`: delivery semantics, recorded in the
    /// shared event log with no OS-focus claim.
    #[expect(unsafe_code)]
    #[test]
    fn seam_element_focus_records_fe_token() {
        let wrapper = ComWrapper::new(TestEditorView::new());
        let view = wrapper
            .to_com_ptr::<IPlugView>()
            .expect("IPlugView is implemented");
        let ops = view
            .cast::<IRvfEditorOps>()
            .expect("IRvfEditorOps answers QI on this view");
        // SAFETY: `ops` is a live seam pointer QI'd from `view`; the
        // args are plain scalar values.
        unsafe {
            assert_eq!(ops.apply_focus(9, 1), kResultOk);
            assert_eq!(ops.apply_focus(3, 0), kResultOk);
        }
        assert_eq!(wrapper.state.borrow().events, ["fe:9:1", "fe:3:0"]);
    }

    /// `popup(Dialog, …)` drives the same `po:`/`pc:` surface the
    /// `VK_P` toggle owns — explicit-state and idempotent: a
    /// repeated open records no second `po:`.
    #[expect(unsafe_code)]
    #[test]
    fn seam_dialog_popup_records_po_pc_tokens() {
        let wrapper = ComWrapper::new(TestEditorView::new());
        let view = wrapper
            .to_com_ptr::<IPlugView>()
            .expect("IPlugView is implemented");
        let ops = view
            .cast::<IRvfEditorOps>()
            .expect("IRvfEditorOps answers QI on this view");
        // SAFETY: `ops` is a live seam pointer; args are scalars.
        unsafe {
            assert_eq!(ops.popup(POPUP_KIND_DIALOG, 1), kResultOk);
            assert!(wrapper.state.borrow().popup_open);
            // Idempotent open — accepted, no transition, no token.
            assert_eq!(ops.popup(POPUP_KIND_DIALOG, 1), kResultOk);
            assert_eq!(ops.popup(POPUP_KIND_DIALOG, 0), kResultOk);
            assert!(!wrapper.state.borrow().popup_open);
        }
        assert_eq!(wrapper.state.borrow().events, ["po:1", "pc:1"]);
    }

    /// `popup(ChildWindow, …)` drives the `WS_CHILD` auxiliary
    /// surface — `co:`/`cc:` tokens and the `child_open` oracle,
    /// HWND-side `child` present only where this build creates real
    /// windows.
    #[expect(unsafe_code)]
    #[test]
    fn seam_child_popup_records_co_cc_tokens() {
        let wrapper = ComWrapper::new(TestEditorView::new());
        let view = wrapper
            .to_com_ptr::<IPlugView>()
            .expect("IPlugView is implemented");
        let ops = view
            .cast::<IRvfEditorOps>()
            .expect("IRvfEditorOps answers QI on this view");
        // SAFETY: `ops` is a live seam pointer; args are scalars.
        unsafe {
            assert_eq!(ops.popup(POPUP_KIND_CHILD_WINDOW, 1), kResultOk);
            {
                let state = wrapper.state.borrow();
                assert!(state.child_open);
                // No editor child HWND exists while detached — the
                // logical oracle toggles, `child` stays handle-only.
                assert!(state.child.is_none());
            }
            // Idempotent close path: open once more is a no-op.
            assert_eq!(ops.popup(POPUP_KIND_CHILD_WINDOW, 1), kResultOk);
            assert_eq!(ops.popup(POPUP_KIND_CHILD_WINDOW, 0), kResultOk);
            assert!(!wrapper.state.borrow().child_open);
        }
        assert_eq!(wrapper.state.borrow().events, ["co:1", "cc:1"]);
    }

    /// An unknown `kind` is the defined `kInvalidArgument` rejection
    /// — the adapter maps the non-`kResultOk` to `PluginFailed`.
    #[expect(unsafe_code)]
    #[test]
    fn seam_popup_unknown_kind_is_invalid_argument() {
        let view = TestEditorView::new();
        // SAFETY: trait method on a live view; scalar args.
        unsafe {
            assert_eq!(view.popup(0xFFFF_FFFF, 1), kInvalidArgument);
        }
        assert_eq!(view.state.borrow().events, Vec::<String>::new());
    }

    /// `removed` tears the `ChildWindow` surface down beside the
    /// `Dialog` popup and resets `child_open` — a re-attach starts a
    /// fresh `co:` cycle.
    #[expect(unsafe_code)]
    #[test]
    fn removed_tears_down_child_surface() {
        let view = TestEditorView::new();
        // SAFETY: trait methods on a live view; scalar args.
        unsafe {
            assert_eq!(view.popup(POPUP_KIND_CHILD_WINDOW, 1), kResultOk);
            assert_eq!(view.popup(POPUP_KIND_DIALOG, 1), kResultOk);
            assert_eq!(view.removed(), kResultOk);
            {
                let state = view.state.borrow();
                assert!(state.child.is_none());
                assert!(!state.child_open);
                assert!(!state.popup_open);
            }
            // A fresh open after `removed` mints a new generation.
            assert_eq!(view.popup(POPUP_KIND_CHILD_WINDOW, 1), kResultOk);
        }
        assert_eq!(view.state.borrow().events, ["co:1", "po:1", "co:2"]);
    }

    /// `canResize` honestly accepts (the fixture's `onSize` resizes
    /// the child HWND); `checkSizeConstraint` accepts a valid rect
    /// and rejects null.
    #[expect(unsafe_code)]
    #[test]
    fn resize_verbs_are_honest() {
        let view = view_ptr();
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        };
        // SAFETY: `rect` is a valid in/out-param.
        unsafe {
            assert_eq!(view.canResize(), kResultTrue);
            assert_eq!(view.checkSizeConstraint(&raw mut rect), kResultOk);
            assert_eq!(view.checkSizeConstraint(ptr::null_mut()), kInvalidArgument);
        }
    }

    /// Notification verbs acknowledge with `kResultOk`.
    #[expect(unsafe_code)]
    #[test]
    fn notification_verbs_acknowledge() {
        let view = view_ptr();
        // SAFETY: no pointers involved.
        unsafe {
            assert_eq!(view.onWheel(1.0), kResultOk);
            assert_eq!(view.onKeyDown('a' as u16, 0, 0), kResultOk);
            assert_eq!(view.onKeyUp('a' as u16, 0, 0), kResultOk);
            assert_eq!(view.onFocus(1), kResultOk);
        }
    }

    /// `onFocus`/`onKeyDown`/`onKeyUp` append compact tokens to the
    /// event log in call order — the same order a `GetWindowTextW`
    /// observer reads them off the child HWND's title (detached here,
    /// so the log is the evidence).
    #[expect(unsafe_code)]
    #[test]
    fn input_focus_verbs_record_event_tokens_in_order() {
        let view = TestEditorView::new();
        // SAFETY: `IPlugViewTrait` methods take `&self` — driving the
        // view directly is the same dispatch the COM vtbl performs.
        unsafe {
            assert_eq!(view.onFocus(1), kResultOk);
            assert_eq!(view.onKeyDown(0x0061, 0x41, 0x0001), kResultOk);
            assert_eq!(view.onKeyUp(0x0061, 0x41, 0x0000), kResultOk);
            assert_eq!(view.onFocus(0), kResultOk);
        }
        let state = view.state.borrow();
        assert_eq!(
            state.events.as_slice(),
            &["f:1", "kd:0061:0041:0001", "ku:0061:0041:0000", "f:0"]
        );
        assert_eq!(
            state.window_title(),
            "rvf-test-editor-attach-0|f:1,kd:0061:0041:0001,ku:0061:0041:0000,f:0"
        );
    }

    /// `attached` is an honest gate: wrong platform type, null parent,
    /// and a non-window payload all reject with `kResultFalse` — on
    /// every OS. `removed` is idempotent `kResultOk`.
    #[expect(unsafe_code)]
    #[test]
    fn attach_rejects_invalid_parents_honestly() {
        let view = view_ptr();
        let hwnd_type = vst3::Steinberg::kPlatformTypeHWND;
        // SAFETY: `view` is live; the FIDString args are the SDK's own
        // NUL-terminated constants; the bogus parent is never
        // dereferenced — `IsWindow` is a pure handle query.
        unsafe {
            // Wrong platform type — rejected on the type gate before
            // any window work, regardless of the parent value.
            assert_eq!(
                view.attached(ptr::null_mut(), vst3::Steinberg::kPlatformTypeNSView),
                kResultFalse
            );
            assert_eq!(
                view.attached(
                    0xDEAD_BEEF_usize as *mut c_void,
                    vst3::Steinberg::kPlatformTypeNSView
                ),
                kResultFalse
            );
            // HWND type but null parent.
            assert_eq!(view.attached(ptr::null_mut(), hwnd_type), kResultFalse);
            // HWND type but a payload that is not a live window —
            // `IsWindow` rejects it on Windows; the non-Windows shim
            // rejects unconditionally.
            assert_eq!(
                view.attached(0xDEAD_BEEF_usize as *mut c_void, hwnd_type),
                kResultFalse
            );
            // `removed` on a never-attached view is still `kResultOk`.
            assert_eq!(view.removed(), kResultOk);
            assert_eq!(view.removed(), kResultOk);
        }
    }

    /// `setFrame` accepts null (releasing any stored frame) and a
    /// real `IPlugFrame` — both `kResultOk`.
    #[expect(unsafe_code)]
    #[test]
    fn set_frame_accepts_null_and_real_frame() {
        struct TestFrame;
        impl Class for TestFrame {
            type Interfaces = (IPlugFrame,);
        }
        impl vst3::Steinberg::IPlugFrameTrait for TestFrame {
            #[expect(unsafe_code)]
            unsafe fn resizeView(
                &self,
                _view: *mut IPlugView,
                _new_size: *mut ViewRect,
            ) -> tresult {
                kResultFalse
            }
        }

        let view = view_ptr();
        let frame_wrapper = ComWrapper::new(TestFrame);
        let frame = frame_wrapper
            .to_com_ptr::<IPlugFrame>()
            .expect("IPlugFrame is implemented");
        // SAFETY: `frame.as_ptr()` is a live COM pointer; the view is
        // live. `setFrame` addRefs — `frame` keeps its own reference.
        unsafe {
            assert_eq!(view.setFrame(ptr::null_mut()), kResultOk);
            assert_eq!(view.setFrame(frame.as_ptr()), kResultOk);
            assert_eq!(view.setFrame(ptr::null_mut()), kResultOk);
        }
    }

    /// The view-type constant the host passes to `createView` is the
    /// `"editor"` char8 string — the same bytes `cstring_eq` compares.
    #[expect(unsafe_code)]
    #[test]
    fn editor_view_type_constant_is_editor() {
        // SAFETY: `ViewType::kEditor` is a static NUL-terminated
        // char8 literal per the binding.
        unsafe {
            assert!(cstring_eq(ViewType::kEditor, "editor"));
            assert!(!cstring_eq(ViewType::kEditor, "other"));
        }
    }

    /// Windows-only: `attached` against a real parent HWND creates a
    /// real child window — the opt-in evidence path the #631
    /// real-dock lane formalizes. `#[ignore]` keeps it out of the
    /// default lane (it needs a window station); run explicitly with
    /// `cargo test -p ruviform-plugin-test-vst3 -- --ignored`.
    #[cfg(target_os = "windows")]
    #[ignore = "requires a Windows window station — #631 real-dock lane owns the formal evidence"]
    #[expect(unsafe_code)]
    #[test]
    fn attached_creates_real_child_hwnd() {
        use windows_sys::Win32::Foundation::HWND;
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GW_CHILD, GetParent, GetWindow, IsWindow, WS_OVERLAPPED,
        };

        // The built-in STATIC class needs no registration — the
        // parent exists only to own the child.
        let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
        // A hidden top-level parent — no message pump needed for
        // attach verification.
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                WS_OVERLAPPED,
                0,
                0,
                320,
                240,
                ptr::null_mut(),
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        assert!(!parent.is_null(), "cannot create a parent HWND");

        let view = view_ptr();
        let hwnd_type = vst3::Steinberg::kPlatformTypeHWND;
        // SAFETY: `parent` is a live HWND owned by this thread;
        // `view` is live.
        unsafe {
            assert_eq!(view.attached(parent, hwnd_type), kResultOk);
            // The child is observable through Win32 directly: the
            // parent must now have exactly one child, parented
            // correctly and alive.
            let child: HWND = GetWindow(parent, GW_CHILD);
            assert!(!child.is_null(), "attached must create a child HWND");
            assert_eq!(GetParent(child), parent, "child must be parented");
            assert_ne!(IsWindow(child), 0, "child must be a live window");
            // A second `attached` without `removed` is a defined
            // rejection, not a second window.
            assert_eq!(view.attached(parent, hwnd_type), kResultFalse);
            assert_eq!(view.removed(), kResultOk);
            assert_eq!(IsWindow(child), 0, "removed must destroy the child");
            let _ = DestroyWindow(parent);
        }
    }

    /// Windows-only: the seam verbs against a real attached editor —
    /// `popup(ChildWindow)` produces a real `WS_CHILD` HWND
    /// discoverable through `EnumChildWindows` (title token +
    /// style + parent match), `onFocus(1)` moves real OS focus onto
    /// the editor child, and `popup(Dialog)` produces the `WS_POPUP`
    /// top-level surface. `#[ignore]` for the same window-station
    /// requirement as `attached_creates_real_child_hwnd`.
    #[cfg(target_os = "windows")]
    #[ignore = "requires a Windows window station — real HWND verification lane"]
    #[expect(unsafe_code)]
    #[test]
    fn seam_verbs_drive_real_windows() {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, EnumChildWindows, GW_CHILD, GWL_STYLE, GetParent,
            GetWindow, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsWindow, WS_CHILD,
            WS_OVERLAPPED, WS_POPUP,
        };

        /// `EnumChildWindows` callback — records the first HWND whose
        /// title carries the `rvf-test-editor-child-` token.
        unsafe extern "system" fn find_titled(hwnd: HWND, lparam: LPARAM) -> i32 {
            let out = lparam as *mut HWND;
            let mut buf = [0u16; 64];
            // SAFETY: `hwnd` is a live window during enumeration;
            // `buf` is a valid writable buffer; `out` points at the
            // caller's `found_child` slot for the callback duration.
            let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), 64) };
            if len > 0
                && String::from_utf16_lossy(&buf[..usize::try_from(len).unwrap_or(0)])
                    .starts_with("rvf-test-editor-child-")
            {
                unsafe { *out = hwnd };
                return 0;
            }
            1
        }

        let class: Vec<u16> = "STATIC".encode_utf16().chain(std::iter::once(0)).collect();
        let parent = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                ptr::null(),
                WS_OVERLAPPED,
                0,
                0,
                320,
                240,
                ptr::null_mut(),
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        assert!(!parent.is_null(), "cannot create a parent HWND");

        let wrapper = ComWrapper::new(TestEditorView::new());
        let view = wrapper
            .to_com_ptr::<IPlugView>()
            .expect("IPlugView is implemented");
        let ops = view
            .cast::<IRvfEditorOps>()
            .expect("IRvfEditorOps answers QI on this view");
        let hwnd_type = vst3::Steinberg::kPlatformTypeHWND;
        // SAFETY: `parent` is a live HWND this thread owns; `view`/
        // `ops` are live COM pointers driven on that same thread.
        unsafe {
            assert_eq!(view.attached(parent, hwnd_type), kResultOk);
            let editor_child: HWND = GetWindow(parent, GW_CHILD);
            assert!(!editor_child.is_null(), "attached must create a child");

            // `popup(ChildWindow)` — a real WS_CHILD under the editor
            // child, enumerable with the title token.
            assert_eq!(ops.popup(POPUP_KIND_CHILD_WINDOW, 1), kResultOk);
            let mut found_child: HWND = ptr::null_mut();
            let _ = EnumChildWindows(
                editor_child,
                Some(find_titled),
                &raw mut found_child as LPARAM,
            );
            assert!(
                !found_child.is_null(),
                "EnumChildWindows must find rvf-test-editor-child-1"
            );
            assert_eq!(GetParent(found_child), editor_child);
            assert_ne!(
                GetWindowLongW(found_child, GWL_STYLE) & WS_CHILD.cast_signed(),
                0
            );

            // `onFocus(1)` — the fixture's real SetFocus lands on the
            // editor child; the host's GetFocus oracle can see it.
            assert_eq!(view.onFocus(1), kResultOk);
            assert_eq!(GetFocus(), editor_child, "f:1 must move real focus");

            // `popup(Dialog)` — the WS_POPUP top-level surface.
            assert_eq!(ops.popup(POPUP_KIND_DIALOG, 1), kResultOk);
            let popup = wrapper.state.borrow().popup.expect("popup HWND recorded");
            let popup = popup as HWND;
            assert_ne!(IsWindow(popup), 0);
            assert_eq!(
                GetWindowLongW(popup, GWL_STYLE) & (WS_CHILD | WS_POPUP).cast_signed(),
                WS_POPUP.cast_signed(),
                "dialog surface must be WS_POPUP and not WS_CHILD"
            );

            // Close both, then `removed` — the child title carries the
            // full verb chain in the shared event log.
            assert_eq!(ops.popup(POPUP_KIND_CHILD_WINDOW, 0), kResultOk);
            assert_eq!(ops.popup(POPUP_KIND_DIALOG, 0), kResultOk);
            let title_len = GetWindowTextLengthW(editor_child);
            let mut title = vec![0u16; usize::try_from(title_len).unwrap_or(0) + 1];
            let read = GetWindowTextW(
                editor_child,
                title.as_mut_ptr(),
                i32::try_from(title.len()).unwrap_or(i32::MAX),
            );
            let title = String::from_utf16_lossy(&title[..usize::try_from(read).unwrap_or(0)]);
            for token in ["co:1", "f:1", "po:1", "cc:1", "pc:1"] {
                assert!(title.contains(token), "missing {token} in {title}");
            }
            assert_eq!(view.removed(), kResultOk);
            let _ = DestroyWindow(parent);
        }
    }
}
