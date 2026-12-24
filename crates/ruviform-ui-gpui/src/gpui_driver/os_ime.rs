//! OS-level IME composition drive + delivered-message observation for
//! real-window verification (Issue #389 — `ScenarioCapability::Ime`).
//!
//! Mirrors [`os_input`]'s contract in the IME family:
//!
//! - [`supported`] reports *backend presence* (Win32 IMM32). The claim
//!   is presence-only — an IME-absent or IME-disabled session is
//!   diagnosed per-op as [`OsImeOutcome::EnvironmentBlocked`], never
//!   silently passed.
//! - [`preflight`] probes whether an IME is installed/enabled for the
//!   target's thread — `effective == false` means the case maps to the
//!   honest `environment_blocked`, exactly the `os_input` convention.
//! - [`drive_composition`] performs the accepted-or-refused IMM32
//!   drive: `SetFocus` → `ImmGetContext` → `ImmSetOpenStatus` →
//!   `ImmSetCompositionStringW` (`SCS_SETSTR|GCS_COMPSTR`) →
//!   `ImmNotifyIME` (`CPS_COMPLETE`) → `ImmReleaseContext`. Acceptance
//!   is *not* evidence — it only means the OS took the call. The
//!   programmatic drive proves commits only: TSF-based IMEs (MS-IME on
//!   Windows 10/11) never surface a programmatic composition as a
//!   visible session — measured on Windows 11 MS-IME, no `GCS_COMPSTR`
//!   `WM_IME_COMPOSITION` ever reaches the window, so no marked-text
//!   phase exists to observe.
//! - [`drive_typed_composition_observed`] is the composition-phase
//!   lane: roman-letter keystrokes into the native-mode IME committed
//!   by Enter — the shape a real user produces, and the only one with
//!   an observable composition session on TSF-based IMEs.
//! - [`collect_ime_messages`] is the independent oracle: a temporary
//!   `GWLP_WNDPROC` subclass on the *target window* (installed by the
//!   calling thread, removed before return — the proc lives in this
//!   binary which never unloads, and the original proc is restored on
//!   every exit path) plus a bounded same-thread `PeekMessage`/
//!   `DispatchMessage` pump. It records which `WM_IME_*`/`WM_CHAR`
//!   messages the OS actually delivered to the window — the same
//!   evidence a real IME-aware plugin editor would consume.
//! - [`drive_composition_observed`] is the lane's composed entry
//!   point — the tap is installed *before* the drive runs because the
//!   `WM_IME_*` envelope messages are delivered **synchronously** into
//!   the window's `WndProc` during the IMM32 calls (observed on this
//!   host: only the generated `WM_CHAR` flow stays queued long enough
//!   to be pumped afterwards — a tap installed post-drive misses the
//!   whole envelope).
//!
//! The drive targets a *child HWND owned by the calling thread* — the
//! real-dock lane's documented D1 thread-affinity deviation puts the
//! plugin editor child on the scenario caller thread, so its queue is
//! pumpable here. A foreign-thread target reports `NotRun` honestly
//! rather than pumping the wrong queue.
//!
//! **RT contract:** non-RT only — test/verification path. This module
//! never fabricates a composition effect: `Injected` means "the IMM32
//! calls were accepted", and only [`ImeDelivery::commit_confirmed`]
//! (OS-delivered `WM_IME_STARTCOMPOSITION` → `WM_IME_COMPOSITION`
//! carrying `GCS_RESULTSTR` → `WM_IME_ENDCOMPOSITION`, with committed
//! text observed) is pass-grade evidence.

use std::time::Duration;

use super::os_input::{PreflightCheck, PreflightReport};

/// `NI_COMPOSITIONSTR` sub-op — commit the composition (mirrors
/// `CPS_COMPLETE` in `winuser.h`/`imm.h`); kept local so the probe
/// trait stays free of OS types.
const CPS_COMPLETE_OP: u32 = 0x0001;
/// `NI_COMPOSITIONSTR` sub-op — cancel the composition
/// (`CPS_CANCEL`).
const CPS_CANCEL_OP: u32 = 0x0004;

/// `WM_IME_*`/`WM_CHAR` ids observed by the lane tap — `winuser.h`
/// values, defined locally so analysis compiles identically on every
/// target (the constants are protocol values, not backend calls).
const WM_CHAR_ID: u32 = 0x0102;
const WM_IME_STARTCOMPOSITION_ID: u32 = 0x010D;
const WM_IME_ENDCOMPOSITION_ID: u32 = 0x010E;
const WM_IME_COMPOSITION_ID: u32 = 0x010F;
const WM_IME_SETCONTEXT_ID: u32 = 0x0281;
const WM_IME_NOTIFY_ID: u32 = 0x0282;
const WM_IME_CONTROL_ID: u32 = 0x0283;
const WM_IME_COMPOSITIONFULL_ID: u32 = 0x0284;
const WM_IME_SELECT_ID: u32 = 0x0285;
const WM_IME_CHAR_ID: u32 = 0x0286;
const WM_IME_REQUEST_ID: u32 = 0x0288;
const WM_IME_KEYDOWN_ID: u32 = 0x0290;
const WM_IME_KEYUP_ID: u32 = 0x0291;
/// `GCS_RESULTSTR` bit inside a `WM_IME_COMPOSITION` `lParam` — the
/// OS signalling a committed result string exists (`imm.h`).
/// Only the Windows delivery path and the tests consume the folding
/// helpers — keep them out of non-Windows non-test builds (dead code).
#[cfg(any(windows, test))]
const GCS_RESULTSTR_BIT: isize = 0x0800;
/// `GCS_COMPSTR` bit inside a `WM_IME_COMPOSITION` `lParam` — the OS
/// signalling an in-progress composition string exists (`imm.h`).
/// Only the Windows tap pump consumes it (the tests use no composition
/// bits), so it is Windows-only — unlike `GCS_RESULTSTR_BIT`, which the
/// cross-platform analysis folds.
#[cfg(windows)]
const GCS_COMPSTR_BIT: isize = 0x0008;

/// Reports whether this platform has an OS-level IME composition
/// backend.
///
/// `true` only means the IMM32 machinery exists (Windows); it says
/// nothing about an IME being installed or enabled on the session —
/// that is what [`preflight`] diagnoses. `false` means
/// [`drive_composition`] returns [`OsImeOutcome::Unsupported`]
/// without attempting anything.
#[must_use]
pub fn supported() -> bool {
    cfg!(windows)
}

/// The honest result of one OS-level IME composition drive (Issue
/// #389 — `Ime` capability).
///
/// The variants deliberately mirror [`super::os_input::OsInputOutcome`]
/// (and thus the lane verdict vocabulary `pass`/`unsupported`/
/// `environment_blocked`/`not_run`) so a caller never has to invent a
/// verdict that hides the real cause:
///
/// - [`OsImeOutcome::Injected`] — `ImmSetCompositionStringW` and
///   `ImmNotifyIME(CPS_COMPLETE)` were both *accepted* by the OS.
///   Acceptance proves nothing about delivery — only the
///   [`ImeDelivery`] oracle can confirm the `WM_IME_*` sequence
///   reached the target window.
/// - [`OsImeOutcome::Unsupported`] — no IMM32 backend on this OS; no
///   drive was attempted.
/// - [`OsImeOutcome::EnvironmentBlocked`] — the session cannot
///   deliver a composition (no IME on the layout, no input context,
///   focus refused, or the IME rejected the programmatic
///   composition). An environment diagnosis, never a GUI failure.
/// - [`OsImeOutcome::NotRun`] — a run precondition was not met (dead
///   HWND, foreign-thread target, empty text); the lane may retry
///   after fixing the precondition.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub enum OsImeOutcome {
    /// `ImmSetCompositionStringW` + `ImmNotifyIME(CPS_COMPLETE)` both
    /// accepted — the composition/commit drive went through at API
    /// level. Delivery is *not* implied: only the delivered-message
    /// log can confirm it.
    Injected {
        /// Short action tag — `"ime-compose-commit"`.
        action: &'static str,
        /// Human-readable detail (target HWND, driven text).
        detail: String,
    },
    /// No IMM32 backend on this OS.
    Unsupported {
        /// Why the drive is unsupported here.
        reason: String,
    },
    /// The session cannot deliver a composition — an IME is absent,
    /// disabled, or refused the programmatic drive. Record
    /// `environment_blocked`, never a GUI `fail`.
    EnvironmentBlocked {
        /// The blocking stage's evidence.
        detail: String,
    },
    /// A run precondition was not met — `not_run` evidence.
    NotRun {
        /// Which precondition failed.
        reason: String,
    },
}

/// One window message the lane tap observed being dispatched into the
/// target window's `WndProc` — the delivery record, never synthesized.
/// `comp_str`/`result_str` are only populated on `WM_IME_COMPOSITION`
/// where the tap performs the *app-side* `ImmGetCompositionStringW`
/// read a real IME-aware window would do.
#[derive(Debug, Clone, PartialEq)]
pub struct ImeDeliveredMessage {
    /// The window-message id (`WM_IME_*` or `WM_CHAR`).
    pub message: u32,
    /// `wParam` as delivered.
    pub wparam: usize,
    /// `lParam` as delivered — `GCS_*` bit flags on
    /// `WM_IME_COMPOSITION`.
    pub lparam: isize,
    /// Decoded committed character for `WM_IME_CHAR`/`WM_CHAR`
    /// (`wParam` as UTF-16 code point) — evidence garnish.
    pub text: Option<char>,
    /// `GCS_COMPSTR` read inside the dispatch — the live composition
    /// string the app would see.
    pub comp_str: Option<String>,
    /// `GCS_RESULTSTR` read inside the dispatch — the committed text
    /// the app would consume.
    pub result_str: Option<String>,
}

/// What [`collect_ime_messages`] observed: the tap result plus the
/// analysed delivery flags a verdict reads. The four flags are
/// independent observations (tap ran / start seen / result-flagged
/// composition seen / end seen), not a state machine —
/// `struct_excessive_bools` is expected here.
#[expect(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
pub struct ImeDelivery {
    /// `true` when the subclass tap was installed and the caller
    /// thread's queue was actually pumped. `false` means the oracle
    /// machinery itself could not run (dead HWND, foreign-thread
    /// target, no platform backend) — distinct from "pumped and saw
    /// nothing".
    pub observed: bool,
    /// Every logged `WM_IME_*`/`WM_CHAR` in delivery order.
    pub messages: Vec<ImeDeliveredMessage>,
    /// `WM_IME_STARTCOMPOSITION` was delivered.
    pub start_composition: bool,
    /// A `WM_IME_COMPOSITION` carrying `GCS_RESULTSTR` was delivered —
    /// the OS told the window a committed result string exists.
    pub result_composition: bool,
    /// `WM_IME_ENDCOMPOSITION` was delivered.
    pub end_composition: bool,
    /// Count of `WM_IME_CHAR`/`WM_CHAR` deliveries — the committed
    /// text flow a real editor's `WndProc` would consume.
    pub committed_chars: usize,
    /// Committed text assembled from the delivered char messages —
    /// conversion-dependent evidence, never a verdict input alone.
    pub committed_text: Option<String>,
    /// First non-empty `GCS_RESULTSTR` app-side read — the strongest
    /// commit evidence.
    pub result_text: Option<String>,
    /// First non-empty `GCS_COMPSTR` app-side read — the live
    /// composition evidence.
    pub composition_text: Option<String>,
}

impl ImeDelivery {
    /// The delivery contract the `Ime` claim rests on: the OS told
    /// the window a composition started, delivered a result-flagged
    /// `WM_IME_COMPOSITION`, ended the composition — *and* committed
    /// text actually flowed (char deliveries or a non-empty app-side
    /// result read). An accepted drive without this sequence is not
    /// a pass-grade effect.
    #[must_use]
    pub fn commit_confirmed(&self) -> bool {
        self.start_composition
            && self.result_composition
            && self.end_composition
            && (self.committed_chars > 0
                || self
                    .result_text
                    .as_deref()
                    .is_some_and(|text| !text.is_empty()))
    }
}

/// Stable display name for evidence rows — `""` for unknown ids (the
/// row still records the numeric value, so nothing is hidden).
#[must_use]
pub fn message_name(message: u32) -> &'static str {
    match message {
        WM_CHAR_ID => "WM_CHAR",
        WM_IME_STARTCOMPOSITION_ID => "WM_IME_STARTCOMPOSITION",
        WM_IME_ENDCOMPOSITION_ID => "WM_IME_ENDCOMPOSITION",
        WM_IME_COMPOSITION_ID => "WM_IME_COMPOSITION",
        WM_IME_SETCONTEXT_ID => "WM_IME_SETCONTEXT",
        WM_IME_NOTIFY_ID => "WM_IME_NOTIFY",
        WM_IME_CONTROL_ID => "WM_IME_CONTROL",
        WM_IME_COMPOSITIONFULL_ID => "WM_IME_COMPOSITIONFULL",
        WM_IME_SELECT_ID => "WM_IME_SELECT",
        WM_IME_CHAR_ID => "WM_IME_CHAR",
        WM_IME_REQUEST_ID => "WM_IME_REQUEST",
        WM_IME_KEYDOWN_ID => "WM_IME_KEYDOWN",
        WM_IME_KEYUP_ID => "WM_IME_KEYUP",
        _ => "",
    }
}

/// Active input locale observed from one native layout query. The
/// low word is the language identifier; the remaining bits identify
/// the layout. An IME association alone does not establish a language.
#[derive(Clone, Copy)]
struct InputLocale {
    hkl: usize,
    is_ime: bool,
}

impl InputLocale {
    fn language_id(self) -> u16 {
        u16::try_from(self.hkl & usize::from(u16::MAX)).expect("masked LANGID")
    }
}

#[derive(Clone, Copy)]
enum ProfileRequirement {
    AnyIme,
    JapaneseRomaji,
}

/// The OS seam the drive + preflight algorithms run against — the
/// IMM32 calls plus the thread/focus queries they depend on. The
/// Windows backend implements it with Win32; unit tests substitute a
/// scripted mock so the blocked/refused/precondition branches are
/// verifiable without touching a real IME.
trait ImeProbe {
    /// `GetCurrentThreadId` — the caller's thread id.
    fn current_thread(&self) -> u32;
    /// `GetWindowThreadProcessId(hwnd)` — the target's owning thread
    /// (`0` for a dead handle).
    fn owner_thread(&self, hwnd: u64) -> u32;
    /// `SetFocus(hwnd)` then `GetFocus() == hwnd` — whether the
    /// target really took keyboard focus (the `WM_IME_*` routing
    /// precondition).
    fn focused(&self, hwnd: u64) -> bool;
    /// `ImmGetContext(hwnd)` — an opaque context token (`u64` view of
    /// `HIMC`), or `None` when the window has no input context.
    fn context(&self, hwnd: u64) -> Option<u64>;
    /// `ImmReleaseContext(hwnd, ctx)`.
    fn release_context(&self, hwnd: u64, ctx: u64);
    /// `ImmGetOpenStatus(ctx)` — the IME conversion window is open.
    fn open_status(&self, ctx: u64) -> bool;
    /// `ImmSetOpenStatus(ctx, open)` — accepted or refused.
    fn set_open_status(&self, ctx: u64, open: bool) -> bool;
    /// `ImmSetCompositionStringW(ctx, SCS_SETSTR|GCS_COMPSTR, text)` —
    /// accepted or refused.
    fn set_composition(&self, ctx: u64, text: &str) -> bool;
    /// `ImmGetConversionStatus(ctx)` — current conversion/sentence
    /// modes. Only the keystroke drive consumes the conversion/key
    /// methods — they share its `any(windows, test)` gate so
    /// non-Windows non-test builds carry no dead surface.
    #[cfg(any(windows, test))]
    fn conversion_status(&self, ctx: u64) -> (u32, u32);
    /// `ImmSetConversionStatus(ctx, conversion, sentence)` — accepted
    /// or refused.
    #[cfg(any(windows, test))]
    fn set_conversion_status(&self, ctx: u64, conversion: u32, sentence: u32) -> bool;
    /// One `SendInput` key down+up pair for a virtual-key code —
    /// `true` when the OS accepted both events. Acceptance is not
    /// effectiveness; the delivery oracle is the evidence.
    #[cfg(any(windows, test))]
    fn press_key(&self, vk: u16) -> bool;
    /// `ImmNotifyIME(ctx, NI_COMPOSITIONSTR, op)` — accepted or
    /// refused. `op` is `CPS_COMPLETE_OP`/`CPS_CANCEL_OP`.
    fn notify(&self, ctx: u64, op: u32) -> bool;
    /// `GetKeyboardLayout(tid)` and `ImmIsIME(hkl)` for that exact
    /// layout on the caller's thread. Keep both the input language and
    /// IME association; neither an input context nor an IME association
    /// establishes a particular language profile.
    fn input_locale(&self) -> Option<InputLocale>;
    /// `ImmGetDefaultIMEWnd(hwnd) != 0` — an IME UI window exists for
    /// the target's thread.
    fn default_ime_window(&self, hwnd: u64) -> bool;
}

/// Drives a real IME composition + commit into `hwnd`'s input
/// context. `text` becomes the composition string
/// (`SCS_SETSTR|GCS_COMPSTR`); `NI_COMPOSITIONSTR`/`CPS_COMPLETE`
/// commits it. Accepted calls are *not* proof of effect — pair with
/// [`collect_ime_messages`] for the delivery oracle.
///
/// Preconditions honestly reported (never silently skipped):
/// `hwnd` must be a live window owned by the **calling thread** — its
/// `WM_IME_*` queue is only pumpable there — and must be able to take
/// keyboard focus (the OS routes `WM_IME_*` to the focused window).
#[must_use]
pub fn drive_composition(hwnd: u64, text: &str) -> OsImeOutcome {
    if !supported() {
        return OsImeOutcome::Unsupported {
            reason: "OS-level IME composition drive is implemented for \
                 Windows (IMM32) only"
                .to_string(),
        };
    }
    drive_inner(&imp::OsIme, hwnd, text)
}

fn drive_inner(probe: &dyn ImeProbe, hwnd: u64, text: &str) -> OsImeOutcome {
    if text.is_empty() {
        return OsImeOutcome::NotRun {
            reason: "empty composition text — nothing to drive".to_string(),
        };
    }
    let prepared = match prepare_context(probe, hwnd, ProfileRequirement::AnyIme) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    let outcome = if !probe.set_composition(prepared.ctx, text) {
        OsImeOutcome::EnvironmentBlocked {
            detail: format!(
                "ImmSetCompositionStringW refused {text:?} — the active IME \
                 does not accept a programmatic composition"
            ),
        }
    } else if !probe.notify(prepared.ctx, CPS_COMPLETE_OP) {
        // Never leave a half-driven composition behind — best-effort
        // cancel before reporting the block.
        probe.notify(prepared.ctx, CPS_CANCEL_OP);
        OsImeOutcome::EnvironmentBlocked {
            detail: "composition accepted but ImmNotifyIME(CPS_COMPLETE) \
                 refused — the commit could not be driven"
                .to_string(),
        }
    } else {
        OsImeOutcome::Injected {
            action: "ime-compose-commit",
            detail: format!(
                "composition {text:?} set + CPS_COMPLETE accepted on HWND \
                 {hwnd:#x} — acceptance is not delivery; the WM_IME_* log \
                 is the oracle"
            ),
        }
    };
    release_prepared(probe, &prepared);
    outcome
}

/// An acquired input context mid-drive — owns the obligations to
/// restore the IME open status and release the context, both of which
/// [`release_prepared`] performs.
struct PreparedContext {
    hwnd: u64,
    ctx: u64,
    was_open: bool,
}

/// The shared preconditions of every IME drive: live caller-owned
/// `hwnd` → focus → input context → open conversion window (opened
/// here when closed, restored by [`release_prepared`]).
fn prepare_context(
    probe: &dyn ImeProbe,
    hwnd: u64,
    requirement: ProfileRequirement,
) -> Result<PreparedContext, OsImeOutcome> {
    let owner = probe.owner_thread(hwnd);
    let caller = probe.current_thread();
    if owner == 0 {
        return Err(OsImeOutcome::NotRun {
            reason: format!("target HWND {hwnd:#x} is not a live window"),
        });
    }
    if owner != caller {
        return Err(OsImeOutcome::NotRun {
            reason: format!(
                "target HWND {hwnd:#x} is owned by thread {owner}, not the \
                 caller thread {caller} — its IME message queue cannot be \
                 driven or pumped from here"
            ),
        });
    }
    // Reject a mismatched typed-input profile before changing focus,
    // opening a context or injecting keys. Check again after focus:
    // Windows can change the active input profile on a focus change.
    require_typed_profile(probe, requirement)?;
    if !probe.focused(hwnd) {
        return Err(OsImeOutcome::EnvironmentBlocked {
            detail: "SetFocus did not leave the target focused — WM_IME_* \
                 messages would route to a different window"
                .to_string(),
        });
    }
    require_typed_profile(probe, requirement)?;
    let Some(ctx) = probe.context(hwnd) else {
        return Err(OsImeOutcome::EnvironmentBlocked {
            detail: "ImmGetContext returned no input context — the thread \
                 has no IME association"
                .to_string(),
        });
    };
    // A closed IME may ignore composition input — open it for the
    // drive and restore the status afterwards (the caller thread's
    // HIMC is lane-owned, but leaving state flipped is still sloppy).
    let was_open = probe.open_status(ctx);
    if !was_open {
        probe.set_open_status(ctx, true);
    }
    Ok(PreparedContext {
        hwnd,
        ctx,
        was_open,
    })
}

fn require_typed_profile(
    probe: &dyn ImeProbe,
    requirement: ProfileRequirement,
) -> Result<(), OsImeOutcome> {
    if let ProfileRequirement::JapaneseRomaji = requirement {
        let check = japanese_romaji_profile(probe.input_locale());
        if !check.effective {
            return Err(OsImeOutcome::EnvironmentBlocked {
                detail: check.detail,
            });
        }
    }
    Ok(())
}

/// Restores the open status [`prepare_context`] saved and releases
/// the input context.
fn release_prepared(probe: &dyn ImeProbe, prepared: &PreparedContext) {
    if !prepared.was_open {
        probe.set_open_status(prepared.ctx, prepared.was_open);
    }
    probe.release_context(prepared.hwnd, prepared.ctx);
}

/// `IME_CMODE_NATIVE | IME_CMODE_FULLSHAPE | IME_CMODE_ROMAN` — the
/// hiragana + romaji-input conversion mode a Japanese user types in.
/// Forced for the keystroke drive so roman letters compose into
/// hiragana regardless of the mode the session was left in, then
/// restored afterwards. Only the Windows delivery path and the
/// tests consume the keystroke drive — keep it out of non-Windows
/// non-test builds (dead code).
#[cfg(any(windows, test))]
const NATIVE_ROMAJI_CONVERSION: u32 = 0x19;
/// `VK_RETURN` — the keystroke that commits an active composition.
#[cfg(any(windows, test))]
const VK_RETURN_KEY: u16 = 0x0D;

/// Where the typed drive is when it hands control to the caller's
/// pump — the pump differs per point (composition wait vs. final
/// drain), and only the Windows oracle knows how.
#[cfg(any(windows, test))]
enum TypedPumpPoint {
    /// Romaji keys are injected; the composition session should
    /// appear — pump until a `GCS_COMPSTR` delivery or a bounded
    /// timeout.
    Composition,
    /// Enter is injected; drain everything the commit produced.
    Commit,
}

/// Drives a composition the way a real user produces one: roman-letter
/// keystrokes into a native-mode IME, committed by Enter. This exists
/// because TSF-based IMEs (MS-IME on Windows 10/11) never surface a
/// programmatic `ImmSetCompositionStringW` string as a visible
/// composition session — no `GCS_COMPSTR` `WM_IME_COMPOSITION` ever
/// reaches an IMM-only window, so the composition phase is only
/// observable through real key input.
///
/// `romaji` must be lowercase ASCII letters (`"ka"` → composition
/// `か`). This drive specifically requires the active Japanese IME
/// profile; an IME associated with a different language is not a
/// valid prerequisite. The committed text is whatever the IME
/// produces for the unconverted composition. `pump` runs after the romaji keys and
/// again after Enter — keystroke input is queued, and the drive
/// typically executes on the target's own UI thread, so the thread
/// must pump for the input to be processed at all.
#[cfg(any(windows, test))]
fn typed_drive_inner(
    probe: &dyn ImeProbe,
    hwnd: u64,
    romaji: &str,
    pump: &mut dyn FnMut(TypedPumpPoint),
) -> OsImeOutcome {
    if romaji.is_empty() || !romaji.bytes().all(|b| b.is_ascii_lowercase()) {
        return OsImeOutcome::NotRun {
            reason: format!(
                "romaji {romaji:?} is not lowercase ASCII letters — the keystroke \
                 drive cannot type it"
            ),
        };
    }
    let prepared = match prepare_context(probe, hwnd, ProfileRequirement::JapaneseRomaji) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    let ctx = prepared.ctx;
    let (saved_conversion, saved_sentence) = probe.conversion_status(ctx);
    let outcome = if probe.set_conversion_status(ctx, NATIVE_ROMAJI_CONVERSION, saved_sentence) {
        let mut failed_key = None;
        for byte in romaji.bytes() {
            let vk = u16::from(byte) - u16::from(b'a') + 0x41;
            if !probe.press_key(vk) {
                failed_key = Some(byte as char);
                break;
            }
        }
        if let Some(key) = failed_key {
            OsImeOutcome::EnvironmentBlocked {
                detail: format!(
                    "SendInput did not accept the {key:?} keystroke — the host \
                     is not delivering injected input"
                ),
            }
        } else {
            pump(TypedPumpPoint::Composition);
            if probe.press_key(VK_RETURN_KEY) {
                pump(TypedPumpPoint::Commit);
                OsImeOutcome::Injected {
                    action: "ime-typed-compose-commit",
                    detail: format!(
                        "romaji {romaji:?} typed + Enter accepted on HWND {hwnd:#x} \
                         — acceptance is not delivery; the WM_IME_* log is the oracle"
                    ),
                }
            } else {
                OsImeOutcome::EnvironmentBlocked {
                    detail: "SendInput did not accept the Enter keystroke — the \
                         composition cannot be committed"
                        .to_string(),
                }
            }
        }
    } else {
        OsImeOutcome::EnvironmentBlocked {
            detail: "ImmSetConversionStatus refused hiragana/romaji mode — \
                 keystrokes would not compose"
                .to_string(),
        }
    };
    probe.set_conversion_status(ctx, saved_conversion, saved_sentence);
    release_prepared(probe, &prepared);
    outcome
}

/// The keystroke-composition counterpart of
/// [`drive_composition_observed`]: same tap-wrapped drive+oracle
/// shape, but the composition is produced by real roman-letter
/// keystrokes committed with Enter — the only way TSF-based IMEs
/// expose a composition session (with `GCS_COMPSTR` marked-text
/// updates) to an IMM-only window. See [`typed_drive_inner`].
///
/// `romaji` must be lowercase ASCII letters. When the tap cannot be
/// installed the drive still runs (its keystrokes stay queued in
/// order and are processed when the UI thread next pumps) while the
/// delivery honestly reports `observed: false`.
#[must_use]
pub fn drive_typed_composition_observed(
    hwnd: u64,
    romaji: &str,
    budget: Duration,
    limit: usize,
) -> (OsImeOutcome, ImeDelivery) {
    if !supported() {
        return (
            OsImeOutcome::Unsupported {
                reason: "OS-level IME composition drive is implemented for \
                     Windows (IMM32) only"
                    .to_string(),
            },
            ImeDelivery::default(),
        );
    }
    imp::observed_typed_drive(hwnd, romaji, budget, limit)
}

/// Probes whether an IME is installed/enabled for `hwnd`'s thread —
/// the `os_input::preflight` convention: `effective == false` means
/// the environment cannot deliver IME composition and the case must
/// record `environment_blocked`, never run the drive and guess.
///
/// Checks (family `"ime_*"`):
///
/// - `ime_layout` — `ImmIsIME(GetKeyboardLayout(caller))`: the active
///   layout is an IME. A non-IME layout still produces input contexts
///   — without this check a silent no-op drive would look plausible.
/// - `ime_context` — `ImmGetContext(hwnd)` yields an input context.
/// - `ime_ui` — `ImmGetDefaultIMEWnd(hwnd)` exists: the IME is
///   enabled for the target's thread (its UI window exists).
///
/// **RT contract:** non-RT only — test/verification path.
#[must_use]
pub fn preflight(hwnd: u64) -> PreflightReport {
    if !supported() {
        return PreflightReport {
            effective: false,
            checks: vec![PreflightCheck {
                family: "ime_backend",
                effective: false,
                detail: "IMM32 IME backend exists on Windows only".to_string(),
            }],
        };
    }
    preflight_inner(&imp::OsIme, hwnd, ProfileRequirement::AnyIme)
}

/// Preflight for the Japanese hiragana/romaji keystroke drive only.
/// The active native input locale must explicitly identify Japanese
/// (`LANGID` 0x0411) and have an IME association in addition to the
/// general context/UI checks. A transient or unknown `LANGID` cannot
/// establish the requested profile. No layout is installed or selected
/// by this check. This is a prerequisite, not evidence of composition.
///
/// **RT contract:** non-RT only — test/verification path.
#[must_use]
pub fn preflight_typed_romaji(hwnd: u64) -> PreflightReport {
    if !supported() {
        return preflight(hwnd);
    }
    preflight_inner(&imp::OsIme, hwnd, ProfileRequirement::JapaneseRomaji)
}

fn japanese_romaji_profile(locale: Option<InputLocale>) -> PreflightCheck {
    let (effective, detail) = match locale {
        Some(locale) => {
            let language = locale.language_id();
            let effective = language == 0x0411 && locale.is_ime;
            let qualifier = if matches!(language, 0x2000 | 0x2400 | 0) {
                " (unknown/transient input language)"
            } else {
                ""
            };
            (
                effective,
                format!(
                    "Japanese romaji requires active LANGID 0x0411 (ja-JP) with an IME; \
                     observed HKL {:#x}, LANGID {language:#06x}, ImmIsIME={}{}",
                    locale.hkl, locale.is_ime, qualifier
                ),
            )
        }
        None => (
            false,
            "Japanese romaji requires active LANGID 0x0411 (ja-JP) with an IME; \
             no active input locale could be observed"
                .to_string(),
        ),
    };
    PreflightCheck {
        family: "ime_japanese_romaji",
        effective,
        detail,
    }
}

fn preflight_inner(
    probe: &dyn ImeProbe,
    hwnd: u64,
    requirement: ProfileRequirement,
) -> PreflightReport {
    let mut checks = Vec::new();
    let locale = probe.input_locale();
    let is_ime = locale.is_some_and(|locale| locale.is_ime);
    checks.push(PreflightCheck {
        family: "ime_layout",
        effective: is_ime,
        detail: if is_ime {
            "caller thread's keyboard layout is an IME (ImmIsIME)".to_string()
        } else {
            "caller thread's keyboard layout is not an IME — a composition \
             would be a silent no-op"
                .to_string()
        },
    });
    if let ProfileRequirement::JapaneseRomaji = requirement {
        checks.push(japanese_romaji_profile(locale));
    }
    let (has_ctx, ctx_detail) = match probe.context(hwnd) {
        Some(ctx) => {
            probe.release_context(hwnd, ctx);
            (true, "ImmGetContext returned an input context".to_string())
        }
        None => (false, "ImmGetContext returned no input context".to_string()),
    };
    checks.push(PreflightCheck {
        family: "ime_context",
        effective: has_ctx,
        detail: ctx_detail,
    });
    checks.push(PreflightCheck {
        family: "ime_ui",
        effective: probe.default_ime_window(hwnd),
        detail: if probe.default_ime_window(hwnd) {
            "default IME window exists — IME enabled for this thread".to_string()
        } else {
            "no default IME window — IME not enabled for this thread".to_string()
        },
    });
    let effective = checks.iter().all(|check| check.effective);
    PreflightReport { effective, checks }
}

/// Folds a raw delivery log into the [`ImeDelivery`] flags — pure and
/// platform-independent so the verdict-relevant analysis is unit
/// tested everywhere. Consumed by the Windows delivery path and the
/// tests; gated out of non-Windows non-test builds (dead code).
#[cfg(any(windows, test))]
fn analyze(messages: Vec<ImeDeliveredMessage>, observed: bool) -> ImeDelivery {
    let mut delivery = ImeDelivery {
        observed,
        start_composition: messages
            .iter()
            .any(|msg| msg.message == WM_IME_STARTCOMPOSITION_ID),
        result_composition: messages.iter().any(|msg| {
            msg.message == WM_IME_COMPOSITION_ID && (msg.lparam & GCS_RESULTSTR_BIT) != 0
        }),
        end_composition: messages
            .iter()
            .any(|msg| msg.message == WM_IME_ENDCOMPOSITION_ID),
        committed_chars: messages
            .iter()
            .filter(|msg| matches!(msg.message, WM_IME_CHAR_ID | WM_CHAR_ID))
            .count(),
        ..ImeDelivery::default()
    };
    delivery.committed_text = {
        let text: String = messages
            .iter()
            .filter(|msg| matches!(msg.message, WM_IME_CHAR_ID | WM_CHAR_ID))
            .filter_map(|msg| msg.text)
            .collect();
        (!text.is_empty()).then_some(text)
    };
    delivery.result_text = messages
        .iter()
        .filter_map(|msg| msg.result_str.clone())
        .find(|text| !text.is_empty());
    delivery.composition_text = messages
        .iter()
        .filter_map(|msg| msg.comp_str.clone())
        .find(|text| !text.is_empty());
    delivery.messages = messages;
    delivery
}

/// Installs the lane tap on `hwnd`, pumps the caller thread's queue
/// for up to `budget`, restores the original `WndProc`, and returns
/// the analysed delivery. `limit` caps the retained log so a
/// pathological flood stays bounded.
///
/// The tap is a `GWLP_WNDPROC` subclass owned by the *calling
/// thread* — legal because the lane's editor child HWNDs are
/// caller-thread-owned (the D1 deviation). It delegates every message
/// to the previous `WndProc` after recording; the original proc is
/// restored before return on every path, and the tap function lives
/// in this binary so nothing can dangle after a DLL unload.
///
/// Returns `ImeDelivery{observed: false}` when the oracle machinery
/// cannot run (dead HWND / foreign-thread target / no backend) — the
/// caller must not treat that as "no messages were posted".
#[must_use]
pub fn collect_ime_messages(hwnd: u64, budget: Duration, limit: usize) -> ImeDelivery {
    imp::collect(hwnd, budget, limit)
}

/// The composed drive+oracle the lane consumes: installs the lane
/// tap on `hwnd`, runs [`drive_composition`] while it is live (the
/// `WM_IME_*` envelope is delivered synchronously into the target's
/// `WndProc` during the IMM32 calls — a post-drive tap would miss
/// it), drains the caller thread's queue for up to `budget`,
/// restores the original `WndProc`, and returns the drive outcome
/// plus the analysed [`ImeDelivery`].
///
/// When the tap cannot be installed the drive still runs — its own
/// outcome reports truthfully while the delivery reports
/// `observed: false` (accepted-but-unverifiable, never "nothing was
/// delivered").
#[must_use]
pub fn drive_composition_observed(
    hwnd: u64,
    text: &str,
    budget: Duration,
    limit: usize,
) -> (OsImeOutcome, ImeDelivery) {
    if !supported() {
        return (
            OsImeOutcome::Unsupported {
                reason: "OS-level IME composition drive is implemented for \
                     Windows (IMM32) only"
                    .to_string(),
            },
            ImeDelivery::default(),
        );
    }
    imp::observed_drive(hwnd, text, budget, limit)
}

#[cfg(windows)]
mod imp {
    use std::mem::size_of;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        GetLastError, HWND, LPARAM, LRESULT, SetLastError, WPARAM,
    };
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::Ime::{
        GCS_COMPSTR, GCS_RESULTSTR, ImmGetCompositionStringW, ImmGetContext,
        ImmGetConversionStatus, ImmGetDefaultIMEWnd, ImmGetOpenStatus, ImmIsIME, ImmNotifyIME,
        ImmReleaseContext, ImmSetCompositionStringW, ImmSetConversionStatus, ImmSetOpenStatus,
        NI_COMPOSITIONSTR, SCS_SETSTR,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetFocus, GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        SendInput, SetFocus,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, DispatchMessageW, GWLP_WNDPROC, GetWindowThreadProcessId,
        IsWindow, MSG, PM_REMOVE, PeekMessageW, SetWindowLongPtrW, TranslateMessage, WNDPROC,
    };

    use super::{
        GCS_COMPSTR_BIT, ImeDeliveredMessage, ImeDelivery, ImeProbe, InputLocale, OsImeOutcome,
        WM_CHAR_ID, WM_IME_CHAR_ID, WM_IME_COMPOSITION_ID, WM_IME_ENDCOMPOSITION_ID,
        WM_IME_KEYUP_ID, WM_IME_SETCONTEXT_ID, WM_IME_STARTCOMPOSITION_ID, analyze,
    };

    /// The real IMM32/Win32 probe.
    pub(super) struct OsIme;

    #[expect(unsafe_code)]
    impl ImeProbe for OsIme {
        fn current_thread(&self) -> u32 {
            // SAFETY: query-only thread-id read.
            unsafe { GetCurrentThreadId() }
        }

        fn owner_thread(&self, hwnd: u64) -> u32 {
            // SAFETY: query-only; accepts any HWND value.
            unsafe {
                let mut pid = 0u32;
                GetWindowThreadProcessId(hwnd as HWND, &raw mut pid)
            }
        }

        fn focused(&self, hwnd: u64) -> bool {
            // SAFETY: `SetFocus`/`GetFocus` on a caller-owned window.
            unsafe {
                SetFocus(hwnd as HWND);
                GetFocus() == hwnd as HWND
            }
        }

        fn context(&self, hwnd: u64) -> Option<u64> {
            // SAFETY: query-only; the caller releases via
            // `release_context` below.
            unsafe {
                let himc = ImmGetContext(hwnd as HWND);
                (!himc.is_null()).then_some(himc as usize as u64)
            }
        }

        fn release_context(&self, hwnd: u64, ctx: u64) {
            // SAFETY: `ctx` is a context `context` returned, released
            // exactly once by contract.
            unsafe {
                ImmReleaseContext(hwnd as HWND, ctx as _);
            }
        }

        fn open_status(&self, ctx: u64) -> bool {
            // SAFETY: query-only on a live context token.
            unsafe { ImmGetOpenStatus(ctx as _) != 0 }
        }

        fn set_open_status(&self, ctx: u64, open: bool) -> bool {
            // SAFETY: `ctx` is a live context token.
            unsafe { ImmSetOpenStatus(ctx as _, i32::from(open)) != 0 }
        }

        fn set_composition(&self, ctx: u64, text: &str) -> bool {
            // SAFETY: `wide` outlives the call; `lpComp`/`dwCompLen`
            // follow the `SCS_SETSTR|GCS_COMPSTR` contract (byte
            // length of a UTF-16 buffer).
            unsafe {
                let wide: Vec<u16> = text.encode_utf16().collect();
                let len = u32::try_from(wide.len() * 2).unwrap_or(u32::MAX);
                ImmSetCompositionStringW(
                    ctx as _,
                    SCS_SETSTR | GCS_COMPSTR,
                    wide.as_ptr().cast(),
                    len,
                    core::ptr::null(),
                    0,
                ) != 0
            }
        }

        fn conversion_status(&self, ctx: u64) -> (u32, u32) {
            // SAFETY: query-only on a live context token.
            unsafe {
                let mut conversion = 0u32;
                let mut sentence = 0u32;
                ImmGetConversionStatus(ctx as _, &raw mut conversion, &raw mut sentence);
                (conversion, sentence)
            }
        }

        fn set_conversion_status(&self, ctx: u64, conversion: u32, sentence: u32) -> bool {
            // SAFETY: `ctx` is a live context token.
            unsafe { ImmSetConversionStatus(ctx as _, conversion, sentence) != 0 }
        }

        fn press_key(&self, vk: u16) -> bool {
            // SAFETY: `inputs` is fully initialized and outlives the
            // call; `SendInput` reads exactly `cinputs * cbSize` bytes
            // and does not retain the pointer.
            unsafe {
                let key = |up: bool| INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: vk,
                            wScan: 0,
                            dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                let inputs = [key(false), key(true)];
                SendInput(
                    2,
                    inputs.as_ptr(),
                    i32::try_from(size_of::<INPUT>()).unwrap_or(i32::MAX),
                ) == 2
            }
        }

        fn notify(&self, ctx: u64, op: u32) -> bool {
            // SAFETY: `ctx` is a live context token.
            unsafe { ImmNotifyIME(ctx as _, NI_COMPOSITIONSTR, op, 0) != 0 }
        }

        fn input_locale(&self) -> Option<InputLocale> {
            // SAFETY: query-only layout/IME check on the calling thread,
            // using the same native handle for language and association.
            unsafe {
                let hkl = GetKeyboardLayout(0);
                if hkl.is_null() {
                    None
                } else {
                    Some(InputLocale {
                        hkl: hkl as usize,
                        is_ime: ImmIsIME(hkl) != 0,
                    })
                }
            }
        }

        fn default_ime_window(&self, hwnd: u64) -> bool {
            // SAFETY: query-only.
            unsafe { !ImmGetDefaultIMEWnd(hwnd as HWND).is_null() }
        }
    }

    /// One tap's recorded state — a single shared slot is enough: the
    /// lane drives IME on one window at a time, and the subclass proc
    /// only ever runs on the owning (calling) thread.
    struct TapState {
        /// The previous `GWLP_WNDPROC` value — restored on tap drop.
        old_proc: isize,
        /// The recorded delivery log.
        log: Vec<ImeDeliveredMessage>,
    }

    static TAP: Mutex<TapState> = Mutex::new(TapState {
        old_proc: 0,
        log: Vec::new(),
    });

    /// Bound on the retained log — a pathological flood stays finite.
    const TAP_LOG_LIMIT: usize = 512;

    /// Messages worth recording — the `WM_IME_*` families plus
    /// `WM_CHAR` (`DefWindowProc`'s committed-text translation).
    fn loggable(message: u32) -> bool {
        message == WM_CHAR_ID
            || (WM_IME_STARTCOMPOSITION_ID..=WM_IME_COMPOSITION_ID).contains(&message)
            || (WM_IME_SETCONTEXT_ID..=WM_IME_KEYUP_ID).contains(&message)
    }

    /// `GCS_*` string read inside a `WM_IME_COMPOSITION` dispatch —
    /// the same `ImmGetCompositionStringW` sequence an IME-aware
    /// window performs. Query-only.
    #[expect(unsafe_code)]
    fn read_gcs(hwnd: HWND, index: u32) -> Option<String> {
        // SAFETY: query-only composition-string read on the window's
        // own input context, released before return.
        unsafe {
            let himc = ImmGetContext(hwnd);
            if himc.is_null() {
                return None;
            }
            let needed = ImmGetCompositionStringW(himc, index, core::ptr::null_mut(), 0);
            let text = if needed > 0 {
                let mut buf = vec![0u16; usize::try_from(needed).unwrap_or(0) / 2];
                let got = ImmGetCompositionStringW(
                    himc,
                    index,
                    buf.as_mut_ptr().cast(),
                    u32::try_from(needed).unwrap_or(0),
                );
                (got > 0).then(|| {
                    String::from_utf16_lossy(&buf[..usize::try_from(got).unwrap_or(0) / 2])
                })
            } else {
                None
            };
            ImmReleaseContext(hwnd, himc);
            text
        }
    }

    /// The tap `WndProc` — records `WM_IME_*`/`WM_CHAR` into the
    /// shared log, then delegates to the previous `WndProc`. The
    /// lock is never held across `CallWindowProcW`: the delegate may
    /// synchronously generate further deliveries into this proc
    /// (`DefWindowProc` emits `WM_IME_CHAR` while handling
    /// `WM_IME_COMPOSITION`), and a held non-reentrant lock would
    /// deadlock the re-entry.
    #[expect(unsafe_code)]
    unsafe extern "system" fn tap_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe {
            let prev = {
                let mut guard = match TAP.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let prev = guard.old_proc;
                if loggable(msg) && guard.log.len() < TAP_LOG_LIMIT {
                    let (comp_str, result_str) = if msg == WM_IME_COMPOSITION_ID {
                        (read_gcs(hwnd, GCS_COMPSTR), read_gcs(hwnd, GCS_RESULTSTR))
                    } else {
                        (None, None)
                    };
                    let text = if matches!(msg, WM_IME_CHAR_ID | WM_CHAR_ID) {
                        u32::try_from(w).ok().and_then(char::from_u32)
                    } else {
                        None
                    };
                    guard.log.push(ImeDeliveredMessage {
                        message: msg,
                        wparam: w,
                        lparam: l,
                        text,
                        comp_str,
                        result_str,
                    });
                }
                prev
            };
            // SAFETY: `prev` is the WndProc value `SetWindowLongPtrW`
            // returned for this same HWND — a valid WNDPROC while the
            // window lives; `DefWindowProcW` is the defined fallback.
            match core::mem::transmute::<isize, WNDPROC>(prev) {
                Some(prev_fn) => CallWindowProcW(Some(prev_fn), hwnd, msg, w, l),
                None => DefWindowProcW(hwnd, msg, w, l),
            }
        }
    }

    /// The installed lane tap — owns the obligation to restore the
    /// original `WndProc` and take the recorded log via [`Tap::finish`].
    /// Install before driving, pump after: the `WM_IME_*` envelope is
    /// delivered synchronously into the `WndProc` during the IMM32
    /// calls, so the tap must already be live.
    struct Tap {
        target: HWND,
    }

    impl Tap {
        /// Installs the tap on a live caller-owned `hwnd` — `None`
        /// when the oracle machinery cannot run (dead HWND,
        /// foreign-thread target, refused `SetWindowLongPtrW`).
        #[expect(unsafe_code)]
        fn install(hwnd: u64) -> Option<Tap> {
            // SAFETY: `target` is only ever queried/messaged, never
            // destroyed, while the caller holds the lease.
            unsafe {
                let target = usize::try_from(hwnd).unwrap_or(0) as HWND;
                if IsWindow(target) == 0 {
                    return None;
                }
                let mut pid = 0u32;
                if GetWindowThreadProcessId(target, &raw mut pid) != GetCurrentThreadId() {
                    // Another thread's queue is not pumpable here.
                    return None;
                }
                // `SetWindowLongPtrW` returns the previous WndProc
                // (the restore value) with the `SetLastError`
                // disambiguation for a legitimately-0 one.
                let mut guard = match TAP.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                guard.log.clear();
                SetLastError(0);
                guard.old_proc =
                    SetWindowLongPtrW(target, GWLP_WNDPROC, tap_proc as *const () as isize);
                if guard.old_proc == 0 && GetLastError() != 0 {
                    guard.old_proc = 0;
                    return None;
                }
                Some(Tap { target })
            }
        }

        /// Bounded pump: retrieve+dispatch every queued message for
        /// the target so the OS's posted `WM_IME_*` and any
        /// `DefWindowProc`-generated `WM_IME_CHAR`/`WM_CHAR` all flow
        /// through the tap. Ends when the composition terminator
        /// drained plus a short grace, the deadline passes, or the
        /// log cap is hit — never an unbounded wait.
        #[expect(unsafe_code)]
        fn pump(&self, budget: Duration, limit: usize) {
            // SAFETY: `self.target` is the tap-installed HWND; pump is
            // query-and-dispatch on the caller thread's own queue.
            unsafe {
                let deadline = Instant::now() + budget;
                let grace = Duration::from_millis(60);
                let mut end_seen_at: Option<Instant> = None;
                loop {
                    let mut msg = MSG::default();
                    if PeekMessageW(&raw mut msg, self.target, 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&raw const msg);
                        DispatchMessageW(&raw const msg);
                        if msg.message == WM_IME_ENDCOMPOSITION_ID {
                            end_seen_at = Some(Instant::now());
                        }
                        let logged = TAP.lock().map_or(0, |tap| tap.log.len());
                        if logged >= limit.min(TAP_LOG_LIMIT) {
                            break;
                        }
                        continue;
                    }
                    let now = Instant::now();
                    if end_seen_at.is_some_and(|seen| now >= seen + grace) || now >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }

        /// Bounded pump that ends as soon as a composition-carrying
        /// `WM_IME_COMPOSITION` (`GCS_COMPSTR`) has been dispatched
        /// through the tap — the mid-drive drain that lets the
        /// marked-text update reach the application *before*
        /// `CPS_COMPLETE` retires the composition. Expires at the
        /// deadline when the IME never posts one.
        #[expect(unsafe_code)]
        fn pump_until_composition(&self, budget: Duration) {
            // SAFETY: `self.target` is the tap-installed HWND; pump is
            // query-and-dispatch on the caller thread's own queue.
            unsafe {
                let deadline = Instant::now() + budget;
                loop {
                    let mut msg = MSG::default();
                    if PeekMessageW(&raw mut msg, self.target, 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&raw const msg);
                        DispatchMessageW(&raw const msg);
                        continue;
                    }
                    let composition_seen = TAP.lock().is_ok_and(|tap| {
                        tap.log.iter().any(|entry| {
                            entry.message == WM_IME_COMPOSITION_ID
                                && (entry.lparam & GCS_COMPSTR_BIT) != 0
                        })
                    });
                    if composition_seen || Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }

        /// Restores the original `WndProc` (when the window still
        /// lives) and takes the recorded log — the tap never outlives
        /// the observation window.
        #[expect(unsafe_code)]
        fn finish(self) -> Vec<ImeDeliveredMessage> {
            // SAFETY: restore writes back the value `install`
            // received; `IsWindow` guards a concurrently-destroyed
            // HWND.
            unsafe {
                let mut guard = match TAP.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if IsWindow(self.target) != 0 {
                    SetWindowLongPtrW(self.target, GWLP_WNDPROC, guard.old_proc);
                }
                guard.old_proc = 0;
                std::mem::take(&mut guard.log)
            }
        }
    }

    /// Subclass + bounded pump + restore + analysis — see
    /// [`super::collect_ime_messages`]. Query-and-dispatch only:
    /// nothing is created, destroyed, or left subclassed.
    pub(super) fn collect(hwnd: u64, budget: Duration, limit: usize) -> ImeDelivery {
        let Some(tap) = Tap::install(hwnd) else {
            return ImeDelivery::default();
        };
        tap.pump(budget, limit);
        analyze(tap.finish(), true)
    }

    /// Tap-wrapped drive — see [`super::drive_composition_observed`].
    /// The tap is installed *before* the drive runs so the
    /// synchronously-delivered `WM_IME_*` envelope lands in the log.
    /// Between `ImmSetCompositionStringW` and `CPS_COMPLETE` the lane
    /// pumps the queue once: the composition-string update is posted,
    /// not sent, so completing immediately would retire the
    /// composition before the marked-text update ever reached the
    /// window — the final drain then picks up the commit and whatever
    /// `DefWindowProc` posted.
    pub(super) fn observed_drive(
        hwnd: u64,
        text: &str,
        budget: Duration,
        limit: usize,
    ) -> (OsImeOutcome, ImeDelivery) {
        let Some(tap) = Tap::install(hwnd) else {
            // Oracle machinery cannot run — the drive still runs so
            // its own outcome reports truthfully (NotRun for a dead/
            // foreign HWND, EnvironmentBlocked, …) while the delivery
            // honestly reports `observed: false`.
            return (
                super::drive_inner(&OsIme, hwnd, text),
                ImeDelivery::default(),
            );
        };
        let outcome = super::drive_inner(&OsIme, hwnd, text);
        tap.pump(budget, limit);
        (outcome, analyze(tap.finish(), true))
    }

    /// Tap-wrapped keystroke drive — see
    /// [`super::drive_typed_composition_observed`]. The pump is not
    /// optional here: the drive runs on the target's own UI thread,
    /// so the injected keystrokes are only processed when the tap
    /// pumps the queue mid-drive.
    pub(super) fn observed_typed_drive(
        hwnd: u64,
        romaji: &str,
        budget: Duration,
        limit: usize,
    ) -> (OsImeOutcome, ImeDelivery) {
        let Some(tap) = Tap::install(hwnd) else {
            // Oracle machinery cannot run — the drive still runs (the
            // keystrokes stay queued in order and are processed when
            // the UI thread next pumps) while the delivery honestly
            // reports `observed: false`.
            return (
                super::typed_drive_inner(&OsIme, hwnd, romaji, &mut |_| {}),
                ImeDelivery::default(),
            );
        };
        let outcome = super::typed_drive_inner(&OsIme, hwnd, romaji, &mut |point| match point {
            super::TypedPumpPoint::Composition => {
                tap.pump_until_composition(Duration::from_millis(1200));
            }
            super::TypedPumpPoint::Commit => tap.pump(budget, limit),
        });
        tap.pump(budget, limit);
        (outcome, analyze(tap.finish(), true))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::Duration;

    use super::{ImeDelivery, ImeProbe, InputLocale, OsImeOutcome};

    /// Non-Windows stub — `supported()` is false here so the public
    /// entry points never reach this probe's dishonest-looking zeros;
    /// it exists so the module compiles on every target.
    pub(super) struct OsIme;

    impl ImeProbe for OsIme {
        fn current_thread(&self) -> u32 {
            0
        }
        fn owner_thread(&self, _hwnd: u64) -> u32 {
            0
        }
        fn focused(&self, _hwnd: u64) -> bool {
            false
        }
        fn context(&self, _hwnd: u64) -> Option<u64> {
            None
        }
        fn release_context(&self, _hwnd: u64, _ctx: u64) {}
        fn open_status(&self, _ctx: u64) -> bool {
            false
        }
        fn set_open_status(&self, _ctx: u64, _open: bool) -> bool {
            false
        }
        fn set_composition(&self, _ctx: u64, _text: &str) -> bool {
            false
        }
        #[cfg(any(windows, test))]
        fn conversion_status(&self, _ctx: u64) -> (u32, u32) {
            (0, 0)
        }
        #[cfg(any(windows, test))]
        fn set_conversion_status(&self, _ctx: u64, _conversion: u32, _sentence: u32) -> bool {
            false
        }
        #[cfg(any(windows, test))]
        fn press_key(&self, _vk: u16) -> bool {
            false
        }
        fn notify(&self, _ctx: u64, _op: u32) -> bool {
            false
        }
        fn input_locale(&self) -> Option<InputLocale> {
            None
        }
        fn default_ime_window(&self, _hwnd: u64) -> bool {
            false
        }
    }

    /// No IMM32 backend — the oracle honestly reports it could not
    /// run (`observed == false`), never an empty "no messages" claim.
    pub(super) fn collect(_hwnd: u64, _budget: Duration, _limit: usize) -> ImeDelivery {
        ImeDelivery::default()
    }

    /// No IMM32 backend — unreachable in practice (the public entry
    /// gates on `supported()`), honest `Unsupported` + unobserved
    /// delivery if ever reached.
    pub(super) fn observed_drive(
        _hwnd: u64,
        _text: &str,
        _budget: Duration,
        _limit: usize,
    ) -> (OsImeOutcome, ImeDelivery) {
        (
            OsImeOutcome::Unsupported {
                reason: "OS-level IME composition drive is implemented for \
                     Windows (IMM32) only"
                    .to_string(),
            },
            ImeDelivery::default(),
        )
    }

    /// No IMM32 backend — same honest `Unsupported` shape as
    /// [`observed_drive`].
    pub(super) fn observed_typed_drive(
        _hwnd: u64,
        _romaji: &str,
        _budget: Duration,
        _limit: usize,
    ) -> (OsImeOutcome, ImeDelivery) {
        (
            OsImeOutcome::Unsupported {
                reason: "OS-level IME composition drive is implemented for \
                     Windows (IMM32) only"
                    .to_string(),
            },
            ImeDelivery::default(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    /// Scripted [`ImeProbe`] — records calls, plays back configured
    /// results so the drive's blocked/refused/precondition branches
    /// are verifiable without a real IME.
    #[derive(Default)]
    struct MockIme {
        owner: Cell<u32>,
        caller: Cell<u32>,
        focus_ok: Cell<bool>,
        ctx: Cell<Option<u64>>,
        open: Cell<bool>,
        set_ok: Cell<bool>,
        notify_ok: Cell<bool>,
        layout_hkl: Cell<Option<usize>>,
        layout_after_focus: Cell<Option<usize>>,
        layout_ime: Cell<bool>,
        ime_wnd: Cell<bool>,
        conv: Cell<(u32, u32)>,
        set_conv_ok: Cell<bool>,
        press_ok: Cell<bool>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl MockIme {
        fn live() -> Self {
            Self {
                owner: Cell::new(7),
                caller: Cell::new(7),
                focus_ok: Cell::new(true),
                ctx: Cell::new(Some(0x00C0_FFEE)),
                open: Cell::new(true),
                set_ok: Cell::new(true),
                notify_ok: Cell::new(true),
                layout_hkl: Cell::new(Some(0xe001_0411)),
                layout_after_focus: Cell::new(None),
                layout_ime: Cell::new(true),
                ime_wnd: Cell::new(true),
                conv: Cell::new((0x19, 0)),
                set_conv_ok: Cell::new(true),
                press_ok: Cell::new(true),
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl ImeProbe for MockIme {
        fn current_thread(&self) -> u32 {
            self.caller.get()
        }
        fn owner_thread(&self, _hwnd: u64) -> u32 {
            self.owner.get()
        }
        fn focused(&self, _hwnd: u64) -> bool {
            self.calls.borrow_mut().push("focus");
            if let Some(hkl) = self.layout_after_focus.get() {
                self.layout_hkl.set(Some(hkl));
            }
            self.focus_ok.get()
        }
        fn context(&self, _hwnd: u64) -> Option<u64> {
            self.calls.borrow_mut().push("context");
            self.ctx.get()
        }
        fn release_context(&self, _hwnd: u64, _ctx: u64) {
            self.calls.borrow_mut().push("release");
        }
        fn open_status(&self, _ctx: u64) -> bool {
            self.open.get()
        }
        fn set_open_status(&self, _ctx: u64, open: bool) -> bool {
            self.calls.borrow_mut().push("set_open");
            self.open.set(open);
            true
        }
        fn set_composition(&self, _ctx: u64, _text: &str) -> bool {
            self.calls.borrow_mut().push("set_composition");
            self.set_ok.get()
        }
        fn conversion_status(&self, _ctx: u64) -> (u32, u32) {
            self.conv.get()
        }
        fn set_conversion_status(&self, _ctx: u64, conversion: u32, sentence: u32) -> bool {
            self.calls.borrow_mut().push("set_conversion");
            if self.set_conv_ok.get() {
                self.conv.set((conversion, sentence));
            }
            self.set_conv_ok.get()
        }
        fn press_key(&self, _vk: u16) -> bool {
            self.calls.borrow_mut().push("press");
            self.press_ok.get()
        }
        fn notify(&self, _ctx: u64, op: u32) -> bool {
            self.calls.borrow_mut().push("notify");
            let _ = op;
            self.notify_ok.get()
        }
        fn input_locale(&self) -> Option<InputLocale> {
            self.layout_hkl.get().map(|hkl| InputLocale {
                hkl,
                is_ime: self.layout_ime.get(),
            })
        }
        fn default_ime_window(&self, _hwnd: u64) -> bool {
            self.ime_wnd.get()
        }
    }

    #[test]
    fn drive_injected_when_every_call_is_accepted() {
        let probe = MockIme::live();
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(
            outcome,
            OsImeOutcome::Injected {
                action: "ime-compose-commit",
                ..
            }
        ));
        assert_eq!(
            *probe.calls.borrow(),
            vec!["focus", "context", "set_composition", "notify", "release"]
        );
    }

    #[test]
    fn drive_not_run_on_foreign_thread() {
        let probe = MockIme::live();
        probe.owner.set(9);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::NotRun { .. }));
        assert!(probe.calls.borrow().is_empty());
    }

    #[test]
    fn drive_not_run_on_dead_hwnd() {
        let probe = MockIme::live();
        probe.owner.set(0);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::NotRun { .. }));
    }

    #[test]
    fn drive_not_run_on_empty_text() {
        let probe = MockIme::live();
        let outcome = drive_inner(&probe, 0xBEEF, "");
        assert!(matches!(outcome, OsImeOutcome::NotRun { .. }));
    }

    #[test]
    fn drive_blocked_when_focus_refused() {
        let probe = MockIme::live();
        probe.focus_ok.set(false);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        // Focus failure stops before any context work.
        assert_eq!(*probe.calls.borrow(), vec!["focus"]);
    }

    #[test]
    fn drive_blocked_when_no_context() {
        let probe = MockIme::live();
        probe.ctx.set(None);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
    }

    #[test]
    fn drive_blocked_when_composition_refused() {
        let probe = MockIme::live();
        probe.set_ok.set(false);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        assert!(probe.calls.borrow().contains(&"release"));
    }

    #[test]
    fn drive_blocked_when_commit_refused_cancels() {
        let probe = MockIme::live();
        probe.notify_ok.set(false);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        // CPS_CANCEL cleanup then release.
        assert_eq!(
            *probe.calls.borrow(),
            vec![
                "focus",
                "context",
                "set_composition",
                "notify",
                "notify",
                "release"
            ]
        );
    }

    #[test]
    fn drive_restores_open_status_when_it_opened_the_ime() {
        let probe = MockIme::live();
        probe.open.set(false);
        let outcome = drive_inner(&probe, 0xBEEF, "かな");
        assert!(matches!(outcome, OsImeOutcome::Injected { .. }));
        // open (true) then restore (false) — two set_open calls.
        assert_eq!(
            probe
                .calls
                .borrow()
                .iter()
                .filter(|c| **c == "set_open")
                .count(),
            2
        );
        assert!(!probe.open.get());
    }

    #[test]
    fn typed_drive_injected_when_every_call_is_accepted() {
        let probe = MockIme::live();
        let mut pumps = Vec::new();
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |point| {
            pumps.push(match point {
                TypedPumpPoint::Composition => "composition",
                TypedPumpPoint::Commit => "commit",
            });
        });
        assert!(matches!(
            outcome,
            OsImeOutcome::Injected {
                action: "ime-typed-compose-commit",
                ..
            }
        ));
        assert_eq!(pumps, vec!["composition", "commit"]);
        // focus/context/open, conversion force, k + a, Enter, conversion
        // restore, release — two set_conversion calls (force + restore)
        // and three presses (k, a, Return).
        assert_eq!(
            probe
                .calls
                .borrow()
                .iter()
                .filter(|c| **c == "press")
                .count(),
            3
        );
        assert_eq!(
            probe
                .calls
                .borrow()
                .iter()
                .filter(|c| **c == "set_conversion")
                .count(),
            2
        );
        assert!(probe.calls.borrow().contains(&"release"));
    }

    #[test]
    fn typed_drive_restores_conversion_mode() {
        let probe = MockIme::live();
        probe.conv.set((0x0, 0x8));
        let outcome = typed_drive_inner(&probe, 0xBEEF, "a", &mut |_| {});
        assert!(matches!(outcome, OsImeOutcome::Injected { .. }));
        assert_eq!(probe.conv.get(), (0x0, 0x8));
    }

    #[test]
    fn typed_drive_not_run_on_non_ascii_romaji() {
        let probe = MockIme::live();
        for bad in ["", "KA", "か", "k1"] {
            let outcome = typed_drive_inner(&probe, 0xBEEF, bad, &mut |_| {});
            assert!(matches!(outcome, OsImeOutcome::NotRun { .. }), "{bad:?}");
        }
        assert!(probe.calls.borrow().is_empty());
    }

    #[test]
    fn typed_drive_blocked_when_conversion_refused() {
        let probe = MockIme::live();
        probe.set_conv_ok.set(false);
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| {});
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        // No keystrokes typed, context still released.
        assert!(!probe.calls.borrow().contains(&"press"));
        assert!(probe.calls.borrow().contains(&"release"));
    }

    #[test]
    fn typed_drive_blocked_when_keystroke_refused() {
        let probe = MockIme::live();
        probe.press_ok.set(false);
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| {});
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        // Conversion mode still restored, context still released.
        assert_eq!(
            probe
                .calls
                .borrow()
                .iter()
                .filter(|c| **c == "set_conversion")
                .count(),
            2
        );
        assert!(probe.calls.borrow().contains(&"release"));
    }

    #[test]
    fn typed_drive_not_run_on_foreign_thread() {
        let probe = MockIme::live();
        probe.owner.set(9);
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| {});
        assert!(matches!(outcome, OsImeOutcome::NotRun { .. }));
        assert!(probe.calls.borrow().is_empty());
    }

    #[test]
    fn preflight_effective_only_when_all_present() {
        let probe = MockIme::live();
        assert!(preflight_inner(&probe, 0xBEEF, ProfileRequirement::AnyIme).effective);
        probe.layout_ime.set(false);
        assert!(!preflight_inner(&probe, 0xBEEF, ProfileRequirement::AnyIme).effective);
        probe.layout_ime.set(true);
        probe.ctx.set(None);
        let report = preflight_inner(&probe, 0xBEEF, ProfileRequirement::AnyIme);
        assert!(!report.effective);
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.family == "ime_context" && !c.effective)
        );
        probe.ctx.set(Some(1));
        probe.ime_wnd.set(false);
        assert!(!preflight_inner(&probe, 0xBEEF, ProfileRequirement::AnyIme).effective);
    }

    #[test]
    fn japanese_romaji_preflight_requires_requested_native_profile_only() {
        let probe = MockIme::live();
        // Even an IME-associated US layout (observed on Hosted Windows)
        // cannot satisfy the Japanese keystroke composition contract.
        for hkl in [0x0409_0409, 0xe001_0804, 0x2000, 0x2400] {
            probe.layout_hkl.set(Some(hkl));
            assert!(preflight_inner(&probe, 0xBEEF, ProfileRequirement::AnyIme).effective);
            let typed = preflight_inner(&probe, 0xBEEF, ProfileRequirement::JapaneseRomaji);
            assert!(!typed.effective);
            let check = typed
                .checks
                .iter()
                .find(|check| check.family == "ime_japanese_romaji")
                .expect("typed profile observation");
            assert!(!check.effective);
            assert!(check.detail.contains(&format!("HKL {hkl:#x}")));
        }
        probe.layout_hkl.set(None);
        assert!(!preflight_inner(&probe, 0xBEEF, ProfileRequirement::JapaneseRomaji).effective);
        probe.layout_hkl.set(Some(0xe001_0411));
        probe.layout_ime.set(false);
        assert!(!preflight_inner(&probe, 0xBEEF, ProfileRequirement::JapaneseRomaji).effective);
        probe.layout_ime.set(true);
        assert!(preflight_inner(&probe, 0xBEEF, ProfileRequirement::JapaneseRomaji).effective);
    }

    #[test]
    fn japanese_romaji_drive_rejects_incompatible_profile_before_any_side_effect() {
        let probe = MockIme::live();
        for hkl in [Some(0x0409_0409), Some(0xe001_0804), Some(0x2000), None] {
            probe.layout_hkl.set(hkl);
            let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| panic!("must not pump"));
            assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
            assert!(
                probe.calls.borrow().is_empty(),
                "wrong profile touched focus/context"
            );
        }
        probe.layout_hkl.set(Some(0xe001_0411));
        probe.layout_ime.set(false);
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| panic!("must not pump"));
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        assert!(probe.calls.borrow().is_empty());
        // The generic composition drive is not restricted to Japanese.
        probe.layout_hkl.set(Some(0xe001_0804));
        probe.layout_ime.set(true);
        assert!(matches!(
            drive_inner(&probe, 0xBEEF, "text"),
            OsImeOutcome::Injected { .. }
        ));
    }

    #[test]
    fn japanese_romaji_drive_rechecks_profile_after_focus() {
        let probe = MockIme::live();
        probe.layout_after_focus.set(Some(0x0409_0409));
        let outcome = typed_drive_inner(&probe, 0xBEEF, "ka", &mut |_| panic!("must not pump"));
        assert!(matches!(outcome, OsImeOutcome::EnvironmentBlocked { .. }));
        assert_eq!(*probe.calls.borrow(), vec!["focus"]);
    }

    #[test]
    fn analyze_requires_full_commit_sequence() {
        let msg = |message: u32, lparam: isize| ImeDeliveredMessage {
            message,
            wparam: 0,
            lparam,
            text: None,
            comp_str: None,
            result_str: None,
        };
        // Only a start — not confirmed.
        let d = analyze(vec![msg(WM_IME_STARTCOMPOSITION_ID, 0)], true);
        assert!(!d.commit_confirmed());
        // Start + result-flagged composition + end, but no text.
        let d = analyze(
            vec![
                msg(WM_IME_STARTCOMPOSITION_ID, 0),
                msg(WM_IME_COMPOSITION_ID, GCS_RESULTSTR_BIT),
                msg(WM_IME_ENDCOMPOSITION_ID, 0),
            ],
            true,
        );
        assert!(!d.commit_confirmed());
        // With a committed char — confirmed.
        let mut char_msg = msg(WM_IME_CHAR_ID, 0);
        char_msg.wparam = u32::from('か') as usize;
        char_msg.text = Some('か');
        let d = analyze(
            vec![
                msg(WM_IME_STARTCOMPOSITION_ID, 0),
                msg(WM_IME_COMPOSITION_ID, GCS_RESULTSTR_BIT),
                char_msg,
                msg(WM_IME_ENDCOMPOSITION_ID, 0),
            ],
            true,
        );
        assert!(d.commit_confirmed());
        assert_eq!(d.committed_chars, 1);
        assert_eq!(d.committed_text.as_deref(), Some("か"));
        // A result-string read alone also proves committed text.
        let mut comp = msg(WM_IME_COMPOSITION_ID, GCS_RESULTSTR_BIT);
        comp.result_str = Some("かな".to_string());
        let d = analyze(
            vec![
                msg(WM_IME_STARTCOMPOSITION_ID, 0),
                comp,
                msg(WM_IME_ENDCOMPOSITION_ID, 0),
            ],
            true,
        );
        assert!(d.commit_confirmed());
        assert_eq!(d.result_text.as_deref(), Some("かな"));
        // Composition-flagged message without the result bit does not
        // count as a commit.
        let d = analyze(
            vec![
                msg(WM_IME_STARTCOMPOSITION_ID, 0),
                msg(WM_IME_COMPOSITION_ID, 0x0008),
                msg(WM_IME_ENDCOMPOSITION_ID, 0),
            ],
            true,
        );
        assert!(!d.result_composition);
        assert!(!d.commit_confirmed());
    }
}
