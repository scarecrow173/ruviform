//! RF#1242 C2 Native Dock — Phase 2 (Interaction fidelity) slice 1:
//! input-delivery observation under dock-occlusion concealment.
//!
//! Phase 1 (`plugin-dock-c2-poc`) proved live capture survives
//! dock-occlusion concealment. This lane measures the input half of
//! the same concealment state, per
//! `evidence/rf1242/poc-phase0-plan.md` §5 C2.1–C2.7:
//!
//! * **wire verbs** (`SendGuiKey`/`SetGuiFocus`/`SetGuiFocusTarget`/
//!   `SetGuiPopup`/`SendGuiPointer`) — the synthetic delivery arms,
//!   observed through the fixture's title-token log (keys) and its
//!   opt-in `RVF_TEST_EDITOR_INPUT_LOG` raw-message recorder
//!   (pointer);
//! * **real OS input** (`SendInput` keyboard/mouse, `PostMessage`
//!   controls) — observed through the fixture's opt-in
//!   `RVF_TEST_EDITOR_INPUT_LOG` raw-message recorder (a per-HWND
//!   `GWLP_WNDPROC` subclass inside the test plugin, JSONL), the
//!   dock's own input journal, `GetGUIThreadInfo`/`GetForegroundWindow`
//!   focus facts, and a test-only dock→wire key relay that stands in
//!   for the host-surface translation a production C2 dock must
//!   perform. The relay uses only existing wire verbs — no contract
//!   change.
//!
//! Honest scope: this slice does NOT verify IME, accessibility,
//! popup kinds beyond the wire's `Dialog`/`ChildWindow` vocabulary,
//! OS-level double-click timing (the wire's `DoubleClick` kind
//! carries the host's decision, not the OS's), pointer capture,
//! host-shortcut conflict, DPI-scaled input transform, horizontal
//! wheel, or OS auto-repeat — each is recorded `NotRun`/`Unsupported`
//! with its production impact, never `Pass`. Real OS input and
//! synthetic wire delivery are recorded as distinct arms throughout;
//! a `PostMessage` arm separates "message reached the HWND" from "OS
//! input pipeline delivered it". Phase 3 added the `SendGuiPointer`
//! wire verb (wire v17): pointer delivery is message synthesis into
//! the plugin's own HWND tree, which is precisely why it reaches a
//! concealed surface a physical cursor cannot — the
//! `wire-pointer-occlusion-contrast` row measures both arms at the
//! same screen point.
//!
//! **RT contract:** non-RT only. **Test-only:** nothing here ships.

#![expect(unsafe_code)]
#![expect(clippy::cast_possible_truncation)]
#![expect(clippy::cast_sign_loss)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ruviform_audio_core::SampleRate;
use ruviform_plugin_core::{
    GuiFocusTarget, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiPointerButton, GuiPointerEvent,
    GuiPointerKind, GuiPopupKind, GuiSize, HostError, ParentLease, ProcessConfig,
};
use ruviform_plugin_host::{HostCommand, HostNotification, HostReply, PluginHandle, PluginHost};
use ruviform_plugin_vst3::host::Vst3Library;
use serde_json::json;

use super::win32::{self, MouseButton};
use super::{
    BLOCK_FRAMES_U32, Dock, EDITOR_CLASS, GWL_EXSTYLE_IDX, GWLP_HWNDPARENT_IDX, Recorder,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, coverage_facts, exposure_facts, fixture_lib_name, instantiate,
    park_behind_dock, poll_until, runner_file_name, settle, teardown,
};
use crate::dock_pointer::{Action, Geometry, Sample};

/// Fixture env var naming the child-side raw message log — must be
/// set before the L1 runner spawns so the plugin inherits it.
const INPUT_LOG_ENV: &str = "RVF_TEST_EDITOR_INPUT_LOG";

// ---------------------------------------------------------------------
// lane context + oracles
// ---------------------------------------------------------------------

struct Ctx {
    rec: Recorder,
    dock: Dock,
    host: PluginHost,
    handle: PluginHandle,
    container: u64,
    runner_pid: u32,
    editor: u64,
    /// Owning thread of the editor child HWND — the thread whose
    /// `GetGUIThreadInfo` reports the plugin-side focus state (the
    /// container may live on a different runner thread).
    editor_tid: u32,
    child_log: PathBuf,
}

impl Ctx {
    #[expect(clippy::too_many_arguments)]
    fn row(
        &mut self,
        case: &str,
        sub: &str,
        requirement: &str,
        verdict: &str,
        runtime: Option<&str>,
        metrics: serde_json::Value,
        detail: &str,
    ) {
        self.rec
            .row_json(case, sub, requirement, verdict, runtime, metrics, detail);
    }

    fn exec(&mut self, cmd: HostCommand) -> Result<HostReply, HostError> {
        self.host.execute(cmd)
    }

    /// Editor title events — `rvf-test-editor-attach-N|tok,tok,…`.
    fn events(&self) -> Vec<String> {
        let title = win32::window_text(self.editor);
        let Some((_, events)) = title.split_once('|') else {
            return Vec::new();
        };
        if events.is_empty() {
            return Vec::new();
        }
        events.split(',').map(str::to_owned).collect()
    }

    fn event_mark(&self) -> usize {
        self.events().len()
    }

    fn events_since(&self, mark: usize) -> Vec<String> {
        self.events().into_iter().skip(mark).collect()
    }

    /// Raw child-side message records — every line the fixture's
    /// recorder wrote (all plugin HWNDs: editor child, popups,
    /// child windows).
    fn child_records(&self) -> Vec<serde_json::Value> {
        let Ok(text) = std::fs::read_to_string(&self.child_log) else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    fn child_mark(&self) -> usize {
        self.child_records().len()
    }

    /// Message names recorded for `hwnd` since `mark`.
    fn child_msgs(&self, hwnd: u64, mark: usize) -> Vec<String> {
        self.child_records()
            .into_iter()
            .skip(mark)
            .filter(|v| v["hwnd"].as_u64() == Some(hwnd))
            .filter_map(|v| v["msg"].as_str().map(str::to_owned))
            .collect()
    }

    /// Diagnostics record for the runner child — the L1 host
    /// retains a bounded per-child capture (stderr tail + lifecycle
    /// phase + failure cause). `None`-equivalent JSON when no record
    /// exists (child healthy) so rows stay honest either way.
    ///
    /// `try_recv_notification` is what mints the record for a
    /// `Failed` child — drain it first so an `InstanceFailed`
    /// (exit status + classified cause) and the frozen stderr tail
    /// are both observable instead of a bare `Err(Ipc)`.
    fn child_diag_json(&mut self) -> serde_json::Value {
        const TAIL: usize = 4096;
        let mut notifications = Vec::new();
        while let Some(note) = self.host.try_recv_notification() {
            if let HostNotification::InstanceFailed {
                handle,
                exit,
                cause,
                ..
            } = note
            {
                notifications.push(json!({
                    "handle_slot": handle.slot(),
                    "exit_code": exit.code,
                    "exit_signal": exit.signal,
                    "cause": format!("{cause:?}"),
                }));
            }
        }
        match self.host.diagnostics_for_handle(self.handle) {
            Some(record) => {
                let bytes = &record.stderr.bytes;
                let start = bytes.len().saturating_sub(TAIL);
                json!({
                    "diagnostics_id": record.diagnostics_id,
                    "phase": format!("{:?}", record.phase),
                    "cause": record.cause.as_ref().map(|c| format!("{c:?}")),
                    "cleanup_error": record.cleanup_error,
                    "stderr_tail": String::from_utf8_lossy(&bytes[start..]),
                    "notifications": notifications,
                })
            }
            None => json!({
                "note": "no diagnostics record — child healthy or record evicted",
                "notifications": notifications,
            }),
        }
    }
}

/// Window title of `hwnd` — popup/child windows carry their own
/// `rvf-test-editor-*` titles, not the event log.
fn window_title(hwnd: u64) -> String {
    win32::window_text(hwnd)
}

/// Center of a [`win32::WinRect`] — `midpoint` arithmetic, which
/// cannot overflow the way `(a + b) / 2` can.
fn rect_center(r: &win32::WinRect) -> (i32, i32) {
    (r.left.midpoint(r.right), r.top.midpoint(r.bottom))
}

fn gui_thread_json(info: Option<win32::GuiThreadInfo>) -> serde_json::Value {
    info.map_or(serde_json::Value::Null, |i| {
        json!({
            "flags": i.flags,
            "hwnd_active": i.hwnd_active,
            "hwnd_focus": i.hwnd_focus,
            "hwnd_capture": i.hwnd_capture,
            "hwnd_menu_owner": i.hwnd_menu_owner,
            "hwnd_caret": i.hwnd_caret,
        })
    })
}

fn key_event(
    direction: GuiKeyDirection,
    key: char,
    key_code: i16,
    modifiers: GuiModifiers,
) -> GuiKeyEvent {
    GuiKeyEvent {
        direction,
        key,
        key_code,
        modifiers,
    }
}

fn wire_key(
    ctx: &mut Ctx,
    direction: GuiKeyDirection,
    key: char,
    key_code: i16,
    modifiers: GuiModifiers,
) -> Result<HostReply, HostError> {
    ctx.exec(HostCommand::SendGuiKey {
        handle: ctx.handle,
        event: key_event(direction, key, key_code, modifiers),
    })
}

fn pointer_event(kind: GuiPointerKind, x: f64, y: f64, modifiers: GuiModifiers) -> GuiPointerEvent {
    GuiPointerEvent {
        kind,
        x,
        y,
        modifiers,
    }
}

fn wire_pointer(
    ctx: &mut Ctx,
    kind: GuiPointerKind,
    x: f64,
    y: f64,
    modifiers: GuiModifiers,
) -> Result<HostReply, HostError> {
    ctx.exec(HostCommand::SendGuiPointer {
        handle: ctx.handle,
        event: pointer_event(kind, x, y, modifiers),
    })
}

/// One decoded child-side mouse record — the `wp`/`lp` fields the
/// pointer cases assert on (the recorder emits them as `0x`-hex
/// strings).
struct ChildMouseMsg {
    msg: String,
    wp: u32,
    lp: u32,
}

/// Child-side records for `hwnd` since `mark`, decoded to
/// `(msg, wparam, lparam)` — every recorded message, not only mouse
/// ones (callers filter by name).
fn child_msgs_decoded(ctx: &Ctx, hwnd: u64, mark: usize) -> Vec<ChildMouseMsg> {
    ctx.child_records()
        .into_iter()
        .skip(mark)
        .filter(|v| v["hwnd"].as_u64() == Some(hwnd))
        .filter_map(|v| {
            let msg = v["msg"].as_str()?.to_owned();
            let wp = u32::from_str_radix(v["wp"].as_str()?.strip_prefix("0x")?, 16).ok()?;
            let lp = u32::from_str_radix(v["lp"].as_str()?.strip_prefix("0x")?, 16).ok()?;
            Some(ChildMouseMsg { msg, wp, lp })
        })
        .collect()
}

/// `MAKELPARAM` decode — signed client x in the low word, signed
/// client y in the high word.
fn lp_xy(lp: u32) -> (i32, i32) {
    fn word(bits: u32) -> i32 {
        i32::from((bits as u16).cast_signed())
    }
    (word(lp), word(lp >> 16))
}

/// Decode the `lp=0x…` payload of one dock journal line
/// (`"{name} hwnd=0x… wp=0x… lp=0x…"`) into signed dock-client
/// coordinates — the journal's record of where a real input event
/// actually landed.
fn dock_lp_xy(line: &str) -> Option<(i32, i32)> {
    let lp_hex = line.split("lp=0x").nth(1)?;
    let lp = u32::from_str_radix(lp_hex.trim(), 16).ok()?;
    Some(lp_xy(lp))
}

/// `wParam` `MK_*` bits the pointer cases assert (winuser.h values —
/// the same constants the runner's delivery synthesizes).
const MK_LBUTTON_BIT: u32 = 0x0001;
const MK_RBUTTON_BIT: u32 = 0x0002;
const MK_SHIFT_BIT: u32 = 0x0004;
const MK_CONTROL_BIT: u32 = 0x0008;
const MK_MBUTTON_BIT: u32 = 0x0010;

/// Message-name table mirroring the fixture recorder's set — the
/// dock-side journal uses the same vocabulary so dock/plugin records
/// compare directly.
fn dock_message_name(msg: u32) -> Option<&'static str> {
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

pub(super) struct PendingKey {
    route: crate::dock_routing::Route,
    event: GuiKeyEvent,
    msg: u32,
    vk: u16,
}

// Drain on the orchestrator after dispatch returns. Re-entry may retire the
// session or enqueue more messages; never hold a queue borrow across execute.
fn pump_relay(ctx: &mut Ctx, ms: u64) {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if !win32::pump_messages() {
            return;
        }
        let batch = ctx.dock.shared.queue.take();
        dispatch_batch(&mut ctx.host, ctx.handle, &ctx.dock, batch);
        std::thread::sleep(Duration::from_millis(4));
    }
}

pub(super) fn dispatch_batch(
    host: &mut PluginHost,
    handle: PluginHandle,
    dock: &Dock,
    batch: Vec<PendingKey>,
) {
    let shared = &dock.shared;
    for PendingKey {
        route,
        event,
        msg,
        vk,
    } in batch
    {
        if route.instance != handle || !shared.relay.get() || !shared.accepts(Some(&route)) {
            shared.stale_inputs.set(shared.stale_inputs.get() + 1);
            continue;
        }
        let result = host.execute(HostCommand::SendGuiKey {
            handle: route.instance,
            event,
        });
        let outcome = match result {
            Ok(_) => "Ok".to_owned(),
            Err(e) => format!("Err({e:?})"),
        };
        if let Ok(mut inputs) = shared.inputs.lock()
            && inputs.len() < 8192
        {
            inputs.push(format!(
                "relay {} vk=0x{vk:02x} key={:?} mods=0x{:04x} -> {outcome}",
                dock_message_name(msg).unwrap_or("?"),
                event.key,
                event.modifiers.bits,
            ));
        }
    }
}

/// Record input and enqueue wire events, never borrow the host in a window proc.
pub(super) fn observe_dock_input(hwnd: u64, msg: u32, wparam: usize, lparam: isize) {
    let Some(shared) = super::dock_shared(hwnd) else {
        return;
    };
    let Some(name) = dock_message_name(msg) else {
        return;
    };
    let record = format!(
        "{name} hwnd=0x{hwnd:x} wp=0x{wparam:08x} lp=0x{:08x}",
        lparam as u32
    );
    if let Ok(mut inputs) = shared.inputs.lock()
        && inputs.len() < 8192
    {
        inputs.push(record);
    }
    // This is separate from the key relay. Acquisition and dispatch are
    // separated by the no-relay control's observation interval.
    let action = match msg {
        0x0201 => Some(Action::Down),
        0x0202 => Some(Action::Up),
        0x0200 => Some(Action::Move),
        0x0215 | 0x0008 => Some(Action::Lost),
        _ => None,
    };
    if let Some(action) = action
        && let Some(trace) = shared.pointer.borrow_mut().as_mut()
        && let Some(route) = shared.route.borrow().clone()
    {
        if trace.len() < 256 {
            trace.push(Sample {
                route,
                action,
                client: lp_xy(lparam as u32),
                buttons: wparam as u32,
            });
        } else {
            // Poison the whole sample rather than replaying a prefix.
            trace.clear();
            route.retire();
        }
    }
    if msg != win32::WM_KEYDOWN_MSG && msg != win32::WM_KEYUP_MSG {
        return;
    }
    // Relay leg — only when the Phase 2 lane installed it.
    if !shared.relay.get() {
        return;
    }
    let Some(route) = shared.route.borrow().clone() else {
        return;
    };
    let vk = u16::try_from(wparam).unwrap_or(0);
    let direction = if msg == win32::WM_KEYDOWN_MSG {
        GuiKeyDirection::Down
    } else {
        GuiKeyDirection::Up
    };
    let mut modifiers = GuiModifiers::NONE;
    if win32::key_state_down(win32::VK_SHIFT) {
        modifiers = modifiers.union(GuiModifiers::SHIFT);
    }
    if win32::key_state_down(win32::VK_MENU) {
        modifiers = modifiers.union(GuiModifiers::ALTERNATE);
    }
    if win32::key_state_down(win32::VK_CONTROL) {
        modifiers = modifiers.union(GuiModifiers::COMMAND);
    }
    let event = key_event(
        direction,
        win32::vk_to_unicode_char(vk).unwrap_or('\0'),
        i16::try_from(vk).unwrap_or(-1),
        modifiers,
    );
    let mut queue = shared.queue.borrow_mut();
    if queue.len() < 8192 {
        queue.push(PendingKey {
            route,
            event,
            msg,
            vk,
        });
    } else {
        shared.stale_inputs.set(shared.stale_inputs.get() + 1);
    }
}

// ---------------------------------------------------------------------
// fail rows — every case gets an honest row when setup cannot run
// ---------------------------------------------------------------------

fn fail_rows(rec: &mut Recorder, verdict: &str, reason: &str) {
    for case in ["C2.1", "C2.2", "C2.3", "C2.4", "C2.5", "C2.6", "C2.7"] {
        rec.row_json(
            case,
            "all",
            "Required",
            verdict,
            None,
            json!({"reason": reason}),
            reason,
        );
    }
}

// ---------------------------------------------------------------------
// C2.1 — input relay contract (synthetic wire arm)
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c2_1_wire(ctx: &mut Ctx) {
    // focus-on — `SetGuiFocus(true)` → `onFocus(1)` → fixture
    // `SetFocus(editor)` on the child thread + `f:1` token.
    let focus = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: true,
    });
    settle(200);
    let events = ctx.events();
    let f1 = events.iter().filter(|e| e.as_str() == "f:1").count();
    let gui = win32::gui_thread_info(ctx.editor_tid);
    ctx.row(
        "C2.1",
        "wire-focus-on",
        "Required",
        if focus.is_ok() && f1 >= 1 { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "result": format!("{focus:?}"),
            "f1_tokens": f1,
            "title_tail": events.iter().rev().take(6).cloned().collect::<Vec<_>>(),
            "child_thread": gui_thread_json(gui),
        }),
        "SetGuiFocus(true) → onFocus(1) → f:1 token; child-thread GUI state recorded (focus ownership detail in C2.7)",
    );

    // key down/up — 'a' (vk 0x41) with no modifiers.
    let mark = ctx.event_mark();
    let down = wire_key(ctx, GuiKeyDirection::Down, 'a', 0x41, GuiModifiers::NONE);
    let up = wire_key(ctx, GuiKeyDirection::Up, 'a', 0x41, GuiModifiers::NONE);
    settle(150);
    let new = ctx.events_since(mark);
    let kd = new.iter().any(|e| e == "kd:0061:0041:0000");
    let ku = new.iter().any(|e| e == "ku:0061:0041:0000");
    let ordered = new
        .iter()
        .position(|e| e == "kd:0061:0041:0000")
        .zip(new.iter().position(|e| e == "ku:0061:0041:0000"))
        .is_some_and(|(d, u)| d < u);
    ctx.row(
        "C2.1",
        "wire-key-down-up",
        "Required",
        if down.is_ok() && up.is_ok() && kd && ku && ordered {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "down": format!("{down:?}"),
            "up": format!("{up:?}"),
            "new_events": new,
        }),
        "SendGuiKey Down/Up 'a' → kd:0061:0041:0000 then ku:0061:0041:0000 in order — synthetic wire delivery works under concealment",
    );

    // modifiers — 'b' (vk 0x42) with SHIFT|COMMAND → VST3 bits 1|4=5.
    let mark = ctx.event_mark();
    let mods = GuiModifiers::SHIFT.union(GuiModifiers::COMMAND);
    let _ = wire_key(ctx, GuiKeyDirection::Down, 'b', 0x42, mods);
    let _ = wire_key(ctx, GuiKeyDirection::Up, 'b', 0x42, mods);
    settle(150);
    let new = ctx.events_since(mark);
    let hit = new
        .iter()
        .any(|e| e.starts_with("kd:0062:0042:") && e.ends_with(":0005"));
    ctx.row(
        "C2.1",
        "wire-key-modifiers",
        "Required",
        if hit { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({"new_events": new, "gui_modifiers_bits": mods.bits}),
        "SHIFT|COMMAND → VST3 KeyModifier 0x0005 recorded in the kd token — modifier translation verified on the wire arm",
    );

    // repeat — four Downs with no intervening Ups (what a held key
    // produces at the verb layer; the wire has no repeat flag).
    let mark = ctx.event_mark();
    for _ in 0..4 {
        let _ = wire_key(ctx, GuiKeyDirection::Down, 'c', 0x43, GuiModifiers::NONE);
    }
    let _ = wire_key(ctx, GuiKeyDirection::Up, 'c', 0x43, GuiModifiers::NONE);
    settle(150);
    let new = ctx.events_since(mark);
    let downs = new
        .iter()
        .filter(|e| e.as_str() == "kd:0063:0043:0000")
        .count();
    let ups = new
        .iter()
        .filter(|e| e.as_str() == "ku:0063:0043:0000")
        .count();
    ctx.row(
        "C2.1",
        "wire-key-repeat",
        "Required",
        if downs == 4 && ups == 1 {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({"new_events": new, "down_count": downs, "up_count": ups}),
        "4× Down + 1× Up → 4 kd + 1 ku tokens — repeat is host-driven re-delivery, not a wire flag",
    );

    // ordering — scripted focus/key sequence, exact suffix match.
    let mark = ctx.event_mark();
    let _ = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: false,
    });
    let _ = wire_key(ctx, GuiKeyDirection::Down, 'd', 0x44, GuiModifiers::NONE);
    let _ = wire_key(ctx, GuiKeyDirection::Up, 'd', 0x44, GuiModifiers::NONE);
    let _ = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: true,
    });
    let _ = wire_key(ctx, GuiKeyDirection::Down, 'e', 0x45, GuiModifiers::NONE);
    let _ = wire_key(ctx, GuiKeyDirection::Up, 'e', 0x45, GuiModifiers::NONE);
    let _ = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: false,
    });
    settle(200);
    let new = ctx.events_since(mark);
    let expected: Vec<&str> = vec![
        "f:0",
        "kd:0064:0044:0000",
        "ku:0064:0044:0000",
        "f:1",
        "kd:0065:0045:0000",
        "ku:0065:0045:0000",
        "f:0",
    ];
    let ordered =
        new.len() >= expected.len() && new.iter().zip(expected.iter()).all(|(a, b)| a == b);
    ctx.row(
        "C2.1",
        "wire-ordering",
        "Required",
        if ordered { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({"new_events": new, "expected_prefix": expected}),
        "focus off → 'd' down/up → focus on → 'e' down/up → focus off produced the exact token order — in-order delivery confirmed",
    );

    // focus targets — Editor / EditorElement{7} / HostWindow.
    let mark = ctx.event_mark();
    let t_editor = ctx.exec(HostCommand::SetGuiFocusTarget {
        handle: ctx.handle,
        target: GuiFocusTarget::Editor,
    });
    settle(120);
    let mid = ctx.events_since(mark);
    let t_elem = ctx.exec(HostCommand::SetGuiFocusTarget {
        handle: ctx.handle,
        target: GuiFocusTarget::EditorElement { element: 7 },
    });
    settle(120);
    let after_elem = ctx.events_since(mark);
    let gui_after_elem = win32::gui_thread_info(ctx.editor_tid);
    let t_host = ctx.exec(HostCommand::SetGuiFocusTarget {
        handle: ctx.handle,
        target: GuiFocusTarget::HostWindow,
    });
    settle(200);
    let final_events = ctx.events_since(mark);
    let gui_after_host = win32::gui_thread_info(ctx.editor_tid);
    let fe7 = after_elem.iter().any(|e| e == "fe:7:1");
    ctx.row(
        "C2.1",
        "wire-focus-targets",
        "Required",
        if t_editor.is_ok() && t_elem.is_ok() && fe7 {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "editor_result": format!("{t_editor:?}"),
            "element_result": format!("{t_elem:?}"),
            "host_result": format!("{t_host:?}"),
            "events_after_editor": mid,
            "events_after_element": after_elem,
            "events_after_host": final_events,
            "gui_after_element": gui_thread_json(gui_after_elem),
            "gui_after_host": gui_thread_json(gui_after_host),
        }),
        "SetGuiFocusTarget Editor→f:1, EditorElement{7}→fe:7:1, HostWindow→focus return recorded — element/host targets are delivery intents, not OS-focus claims",
    );

    // contract surface notes — the Input Relay axes this wire does
    // and does not carry (identity/generation/ack/timeout/cancel).
    ctx.row(
        "C2.1",
        "wire-contract-notes",
        "Required",
        "Pass",
        Some("Attached"),
        json!({
            "gui_key_event_fields": ["direction", "key", "key_code", "modifiers"],
            "no_instance_or_generation_field": true,
            "ack": "synchronous HostReply::Ok per verb — no separate ack channel",
            "timeout": "no child-side deadline; parent command_timeout is the only bound (wedged hook → child kill)",
            "cancellation": "no cancel verb; CloseGui is the only surface teardown",
            "stale_rejection": "handle-liveness only ({slot,generation}); input verbs carry no surface-generation token",
        }),
        "contract facts recorded — stale-input rejection is generation-of-handle only; a stale *surface* generation cannot be expressed on this wire",
    );
}

// ---------------------------------------------------------------------
// C2.4 — popup fidelity (wire arm; other kinds honestly NotRun)
// ---------------------------------------------------------------------

/// Finds a top-level `RuviformTestEditor` window whose title starts
/// with `prefix` — the fixture's popup naming.
fn find_popup(prefix: &str, pid: u32) -> Option<u64> {
    crate::dock_routing::matching_window(
        pid,
        win32::find_all_by_class(EDITOR_CLASS)
            .into_iter()
            .filter(|hwnd| win32::window_text(*hwnd).starts_with(prefix))
            .map(|hwnd| (hwnd, win32::window_pid(hwnd))),
    )
}

/// Finds a `WS_CHILD` descendant of `parent` titled `prefix…`.
fn find_child_window(parent: u64, prefix: &str) -> Option<u64> {
    win32::enum_children(parent)
        .into_iter()
        .find(|hwnd| win32::window_text(*hwnd).starts_with(prefix))
}

fn popup_facts(hwnd: u64) -> serde_json::Value {
    let rect = win32::window_rect(hwnd).ok();
    let center = rect.map(|r| rect_center(&r));
    let at_point = center.and_then(|(x, y)| {
        win32::window_at_point(x, y).map(|(h, class, _)| json!({"hwnd": h, "class": class}))
    });
    json!({
        "is_window": win32::is_window(hwnd),
        "is_visible": win32::is_visible(hwnd),
        "rect": rect.map(|r| [r.left, r.top, r.right, r.bottom]),
        "exstyle": win32::window_long(hwnd, GWL_EXSTYLE_IDX),
        "window_at_center": at_point,
    })
}

#[expect(clippy::too_many_lines)]
fn case_c2_4_popup(ctx: &mut Ctx) {
    // Dialog — `WS_POPUP` top-level surface.
    let mark = ctx.event_mark();
    let open = ctx.exec(HostCommand::SetGuiPopup {
        handle: ctx.handle,
        kind: GuiPopupKind::Dialog,
        open: true,
    });
    settle(250);
    let events = ctx.events_since(mark);
    let popup = find_popup("rvf-test-editor-popup-", win32::window_pid(ctx.editor));
    let facts = popup.map_or(serde_json::Value::Null, popup_facts);
    let po = events.iter().any(|e| e.starts_with("po:"));
    let child_diag = ctx.child_diag_json();
    ctx.row(
        "C2.4",
        "popup-dialog-open",
        "Required",
        if open.is_ok() && po && popup.is_some() {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "result": format!("{open:?}"),
            "new_events": events,
            "popup_hwnd": popup,
            "facts": facts,
            "child_diagnostics": child_diag,
        }),
        "SetGuiPopup(Dialog,open) → po:N token + real WS_POPUP HWND discovered; window_at_center records which surface owns the popup's screen position (dock occlusion state). child_diagnostics carries the runner child's captured stderr/lifecycle record — a transport-level Err(Ipc) here means the child died or wedged on this verb",
    );

    let close = ctx.exec(HostCommand::SetGuiPopup {
        handle: ctx.handle,
        kind: GuiPopupKind::Dialog,
        open: false,
    });
    settle(250);
    let events = ctx.events_since(mark);
    let still_alive = popup.is_some_and(win32::is_window);
    ctx.row(
        "C2.4",
        "popup-dialog-close",
        "Required",
        if close.is_ok() && events.iter().any(|e| e.starts_with("pc:")) && !still_alive {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "result": format!("{close:?}"),
            "new_events": events,
            "popup_still_alive": still_alive,
        }),
        "SetGuiPopup(Dialog,close) → pc:N token + popup HWND destroyed",
    );

    // ChildWindow — `WS_CHILD` nested under the editor child.
    let mark = ctx.event_mark();
    let open = ctx.exec(HostCommand::SetGuiPopup {
        handle: ctx.handle,
        kind: GuiPopupKind::ChildWindow,
        open: true,
    });
    settle(250);
    let events = ctx.events_since(mark);
    let child = find_child_window(ctx.editor, "rvf-test-editor-child-");
    let parent = child.map(|h| win32::window_long(h, GWLP_HWNDPARENT_IDX) as u64);
    let facts = child.map_or(serde_json::Value::Null, popup_facts);
    let co = events.iter().any(|e| e.starts_with("co:"));
    let child_diag = ctx.child_diag_json();
    ctx.row(
        "C2.4",
        "popup-childwindow-open",
        "Required",
        if open.is_ok() && co && child.is_some() {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "result": format!("{open:?}"),
            "new_events": events,
            "child_hwnd": child,
            "parent_hwnd": parent,
            "parent_is_editor": parent == Some(ctx.editor),
            "facts": facts,
            "child_diagnostics": child_diag,
        }),
        "SetGuiPopup(ChildWindow,open) → co:N token + WS_CHILD HWND under the editor child (EnumChildWindows oracle)",
    );

    let close = ctx.exec(HostCommand::SetGuiPopup {
        handle: ctx.handle,
        kind: GuiPopupKind::ChildWindow,
        open: false,
    });
    settle(250);
    let events = ctx.events_since(mark);
    let still_alive = child.is_some_and(win32::is_window);
    ctx.row(
        "C2.4",
        "popup-childwindow-close",
        "Required",
        if close.is_ok() && events.iter().any(|e| e.starts_with("cc:")) && !still_alive {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "result": format!("{close:?}"),
            "new_events": events,
            "child_still_alive": still_alive,
        }),
        "SetGuiPopup(ChildWindow,close) → cc:N token + child HWND destroyed",
    );

    // Popup kinds beyond the wire vocabulary — GuiPopupKind names only
    // Dialog/ChildWindow; context menus, dropdowns, tooltips, file
    // dialogs and OS-modal surfaces have no verb and no fixture
    // producer. Recorded, never Pass.
    ctx.row(
        "C2.4",
        "popup-kinds-beyond-wire",
        "Deferred",
        "NotRun",
        None,
        json!({
            "wire_vocabulary": ["Dialog", "ChildWindow"],
            "unverified": ["context menu", "dropdown/combo popup", "tooltip", "file dialog", "OS-modal dialog"],
            "production_impact": "a C2 host cannot distinguish or route plugin popup kinds the wire does not name; z-order/clip/activation policy for auxiliary surfaces is undefined until the contract grows",
        }),
        "popup kinds outside GuiPopupKind{Dialog,ChildWindow} are unobservable on wire v15 — deferred pending contract decision",
    );
}

// ---------------------------------------------------------------------
// C2.3 — keyboard: real OS input vs synthetic wire delivery
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c2_3_keyboard(ctx: &mut Ctx) {
    // -- arm A: real OS key on the dock → dock→wire relay → plugin --
    // A real click first gives the dock foreground+focus through the
    // OS's own activation path (no SetForegroundWindow privilege
    // needed), then SendInput keys exercise the physical-input queue.
    ctx.dock.set_relay(ctx.handle);
    ctx.dock.take_inputs();
    let dock_center = win32::client_screen_rect(ctx.dock.hwnd())
        .ok()
        .map(|r| rect_center(&r));
    let mut arm_a = json!({});
    if let Some((cx, cy)) = dock_center {
        let _ = win32::inject_mouse_move(cx, cy);
        pump_relay(ctx, 120);
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
        pump_relay(ctx, 250);
        arm_a["click_to_activate"] = json!({
            "foreground_after_click": win32::foreground_window(),
            "dock_hwnd": ctx.dock.hwnd(),
            "thread_focus": win32::get_focus(),
        });
        // Inject 'd' (vk 0x44) down+up as separate events — the mark
        // must precede injection or an earlier 'd' token (the ordering
        // case used the same key) would false-positive the check.
        let mark = ctx.event_mark();
        let _ = win32::inject_key(0x44, true);
        pump_relay(ctx, 80);
        let _ = win32::inject_key(0x44, false);
        pump_relay(ctx, 300);
        let dock_inputs = ctx.dock.take_inputs();
        let new = ctx.events_since(mark);
        let kd = new.iter().find(|e| e.starts_with("kd:0064:0044:"));
        let ku = new.iter().find(|e| e.starts_with("ku:0064:0044:"));
        arm_a["dock_inputs"] = json!(dock_inputs);
        arm_a["plugin_kd"] = json!(kd);
        arm_a["plugin_ku"] = json!(ku);
        arm_a["foreground"] = json!(win32::foreground_window());
        arm_a["new_events"] = json!(new);
        let relay_ok = dock_inputs
            .iter()
            .any(|l| l.contains("relay WM_KEYDOWN") && l.contains("-> Ok"));
        let delivered = kd.is_some() && ku.is_some() && relay_ok;
        ctx.row(
            "C2.3",
            "os-key-via-dock-relay",
            "Required",
            if delivered { "Pass" } else { "Fail" },
            Some("Attached"),
            json!({
                "arm": "real OS SendInput → dock wndproc → SendGuiKey → plugin onKeyDown/onKeyUp",
                "dock_center": [cx, cy],
                "details": arm_a,
            }),
            "real OS keyboard input landed on the dock surface and the test-only relay delivered it as SendGuiKey — plugin observed kd/ku tokens identical in shape to the wire arm",
        );
    } else {
        ctx.row(
            "C2.3",
            "os-key-via-dock-relay",
            "Required",
            "Fail",
            Some("Attached"),
            json!({"reason": "dock client rect unavailable"}),
            "could not locate dock client rect for click-to-activate",
        );
    }

    // -- arm B: modifier chord through the same relay --
    ctx.dock.take_inputs();
    let mark = ctx.event_mark();
    let _ = win32::inject_chord(0x45, &[win32::VK_CONTROL]); // Ctrl+'e'
    pump_relay(ctx, 300);
    let dock_inputs = ctx.dock.take_inputs();
    let new = ctx.events_since(mark);
    // Ctrl held → `vk_to_unicode_char` yields the control char
    // `\u{5}` (ENQ), not 'e' — the token's key field is 0x0005 while
    // `key_code` stays the VK 0x45 and mods carry COMMAND (0x0004).
    let ctrl_token = new.iter().find(|e| e.as_str() == "kd:0005:0045:0004");
    ctx.row(
        "C2.3",
        "os-key-modifier-via-relay",
        "Required",
        if ctrl_token.is_some() { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "dock_inputs": dock_inputs,
            "new_events": new,
            "expected_token": "kd:0005:0045:0004",
            "note": "key=\\u{5} is ToUnicode's control-char answer for Ctrl+'e'; COMMAND maps to VST3 kCommandKey 0x0004",
        }),
        "Ctrl+'e' chord → dock WM_KEYDOWN with Ctrl held → relay modifiers=COMMAND → VST3 kCommandKey bit in token (key field is the control char, not 'e')",
    );

    // -- arm C: no-relay control — same physical path, relay off --
    ctx.dock.clear_relay();
    ctx.dock.take_inputs();
    let mark = ctx.event_mark();
    let _ = win32::inject_key(0x48, true); // 'h'
    settle(80);
    let _ = win32::inject_key(0x48, false);
    settle(250);
    let dock_inputs = ctx.dock.take_inputs();
    let new = ctx.events_since(mark);
    let saw_key_msg = dock_inputs.iter().any(|l| l.starts_with("WM_KEYDOWN"));
    let plugin_got = new.iter().any(|e| e.starts_with("kd:0068:0048:"));
    ctx.row(
        "C2.3",
        "os-key-no-relay-control",
        "Required",
        if saw_key_msg && !plugin_got { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "dock_inputs": dock_inputs,
            "new_events": new,
            "dock_saw_key": saw_key_msg,
            "plugin_got_key": plugin_got,
        }),
        "control: with the relay removed the same OS key reaches the dock wndproc but produces no plugin token — the relay is the delivery mechanism, not ambient plumbing",
    );

    // -- arm D: direct-to-child real OS keyboard --
    // (mark captured before injection so stale tokens cannot match)
    // Wire focus first (fixture SetFocus(editor) on the child thread),
    // then try to make the child thread's queue the OS input target.
    let _ = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: true,
    });
    settle(200);
    let child_tid = win32::window_thread_id(ctx.editor);
    let gui_before = win32::gui_thread_info(child_tid);
    let mut attempts = json!({});
    // Attempt 1: plain SetForegroundWindow on the container.
    attempts["plain_set_foreground"] = json!(win32::set_foreground_window(ctx.container));
    settle(120);
    // Attempt 2: AttachThreadInput our↔child then SetForegroundWindow.
    let attached = win32::attach_thread_input(child_tid, true);
    attempts["attach_thread_input"] = json!(attached);
    if attached {
        attempts["attached_set_foreground"] = json!(win32::set_foreground_window(ctx.container));
        settle(120);
        let _ = win32::attach_thread_input(child_tid, false);
    }
    let gui_after = win32::gui_thread_info(child_tid);
    let foreground = win32::foreground_window();
    let child_mark = ctx.child_mark();
    let event_mark = ctx.event_mark();
    let _ = win32::inject_key(0x46, true); // 'f'
    settle(80);
    let _ = win32::inject_key(0x46, false);
    settle(300);
    let child_msgs = ctx.child_msgs(ctx.editor, child_mark);
    let new_events = ctx.events_since(event_mark);
    let kd_f = new_events.iter().find(|e| e.starts_with("kd:0066:0046:"));
    let wm_keydown = child_msgs
        .iter()
        .filter(|m| m.as_str() == "WM_KEYDOWN")
        .count();
    let wm_keyup = child_msgs
        .iter()
        .filter(|m| m.as_str() == "WM_KEYUP")
        .count();
    ctx.row(
        "C2.3",
        "os-key-direct-to-child",
        "Required",
        "Unsupported",
        Some("Attached"),
        json!({
            "child_tid": child_tid,
            "gui_before": gui_thread_json(gui_before),
            "attempts": attempts,
            "gui_after": gui_thread_json(gui_after),
            "foreground_window": foreground,
            "child_msgs_since": child_msgs,
            "wm_keydown_count": wm_keydown,
            "wm_keyup_count": wm_keyup,
            "plugin_kd_token": kd_f,
            "new_events": new_events,
        }),
        "real OS keyboard cannot reach the plugin verb layer: no Win32→IPlugView bridge exists in the runner (DefWindowProcW children) — SendGuiKey is the only keyboard path; OS messages may reach the HWND but never become onKeyDown",
    );

    // -- arm E: PostMessage control — message reaches HWND, not OS --
    let child_mark = ctx.child_mark();
    let mark = ctx.event_mark();
    // Synthetic lparam: repeat=1, scan≈vk, prev-state/transition bits
    // for up. Exact scan code is irrelevant to the recorder.
    let lp_down: isize = 1 | (0x46isize << 16);
    let lp_up: isize = 0xC000_0001isize | (0x46isize << 16);
    let posted_down = win32::post_message(ctx.editor, win32::WM_KEYDOWN_MSG, 0x46, lp_down);
    let posted_up = win32::post_message(ctx.editor, win32::WM_KEYUP_MSG, 0x46, lp_up);
    settle(300);
    let child_msgs = ctx.child_msgs(ctx.editor, child_mark);
    let new = ctx.events_since(mark);
    ctx.row(
        "C2.3",
        "posted-message-control",
        "Required",
        if posted_down && posted_up && child_msgs.iter().any(|m| m == "WM_KEYDOWN") {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "posted_down": posted_down,
            "posted_up": posted_up,
            "child_msgs_since": child_msgs,
            "new_events": new,
        }),
        "PostMessageW reaches the editor HWND's wndproc (recorder sees WM_KEYDOWN/UP) but produces no kd:/ku: token — proves the recorder observes window traffic that never traverses wire verbs, separating 'message arrived' from 'verb delivered'",
    );

    // -- arm F: OS auto-repeat — SendInput held key does not repeat --
    ctx.dock.set_relay(ctx.handle);
    ctx.dock.take_inputs();
    let _ = win32::inject_key(0x4A, true); // 'j' down, held
    std::thread::sleep(Duration::from_millis(750));
    let _ = win32::inject_key(0x4A, false);
    pump_relay(ctx, 250);
    let dock_inputs = ctx.dock.take_inputs();
    let downs = dock_inputs
        .iter()
        .filter(|l| l.starts_with("WM_KEYDOWN") && l.contains("wp=0x0000004a"))
        .count();
    ctx.row(
        "C2.3",
        "os-key-auto-repeat",
        "Required",
        "NotRun",
        Some("Attached"),
        json!({
            "held_ms": 750,
            "wm_keydown_count": downs,
            "dock_inputs_tail": dock_inputs.iter().rev().take(8).cloned().collect::<Vec<_>>(),
            "note": "SendInput-injected held keys do not auto-repeat (repeat is keyboard-driver generated for physical devices); physical-keyboard repeat remains unverified",
        }),
        "OS auto-repeat requires physical keyboard hardware — injected input shows the baseline (1 down per press); recorded honestly as unverified",
    );
    ctx.dock.clear_relay();

    // -- host shortcut conflict — the PoC dock has no shortcut surface --
    ctx.row(
        "C2.3",
        "host-shortcut-conflict",
        "Deferred",
        "NotRun",
        None,
        json!({
            "unverified": ["host/application shortcut interception", "plugin shortcut vs host shortcut arbitration"],
            "production_impact": "a production C2 host must define which shortcuts it consumes before forwarding; the wire carries no 'consumed' marker, so arbitration policy is a contract gap",
        }),
        "no host shortcut surface exists in the PoC dock — deferred pending host-side policy definition",
    );
}

// ---------------------------------------------------------------------
// C2.2 — mouse/pointer: real OS input vs the wire's missing verbs
// ---------------------------------------------------------------------

fn pointer_geometry(ctx: &Ctx) -> Option<Geometry> {
    let dock = ctx.dock.hwnd();
    if dock == 0 || win32::editor(ctx.container, ctx.runner_pid) != Some(ctx.editor) {
        return None;
    }
    let display = win32::client_rect(dock).ok()?;
    let container = win32::client_rect(ctx.container).ok()?;
    let editor = win32::client_screen_rect(ctx.editor).ok()?;
    let editor_origin = win32::screen_to_client(ctx.container, editor.left, editor.top)?;
    Some(Geometry {
        display: (display.width(), display.height()),
        container: (container.width(), container.height()),
        editor: (editor.width(), editor.height()),
        editor_origin,
        dpi: [
            win32::dpi_for_window(dock),
            win32::dpi_for_window(ctx.container),
            win32::dpi_for_window(ctx.editor),
        ],
    })
}

// Replay only the already observed dock gesture; there is no second OS
// injection. Never start replay on incomplete or unowned input. No pointer
// capture, focus change or system-wide cursor interaction is introduced.
fn replay_trace(
    ctx: &mut Ctx,
    route: &crate::dock_routing::Route,
    geometry: Option<Geometry>,
    drag: bool,
    control_clean: bool,
) -> Result<serde_json::Value, String> {
    let g = geometry.ok_or("missing geometry")?;
    let trace = ctx.dock.shared.pointer.take().ok_or("retired trace")?;
    if !control_clean {
        return Err("control reached child without relay".into());
    }
    let steps = crate::dock_pointer::plan(route, g, &trace, drag)?;
    let mut delivered = Vec::new();
    let mark = ctx.child_mark();
    for step in &steps {
        let kind = match step.action {
            Action::Down => GuiPointerKind::ButtonDown(GuiPointerButton::Left),
            Action::Move => GuiPointerKind::Move,
            Action::Up => GuiPointerKind::ButtonUp(GuiPointerButton::Left),
            Action::Lost => return Err("lost capture".into()),
        };
        if pointer_geometry(ctx) != Some(g)
            || route.instance != ctx.handle
            || !ctx.dock.shared.accepts(Some(route))
        {
            return Err("geometry, DPI or target changed".into());
        }
        wire_pointer(
            ctx,
            kind,
            f64::from(step.surface.0),
            f64::from(step.surface.1),
            GuiModifiers::NONE,
        )
        .map_err(|e| format!("wire error: {e:?}"))?;
        delivered.push(json!({"action":format!("{:?}",step.action),"container":step.surface,"editor":step.child}));
    }
    settle(300);
    let messages = child_msgs_decoded(ctx, ctx.editor, mark);
    let actual = messages
        .iter()
        .filter(|m| {
            matches!(
                m.msg.as_str(),
                "WM_LBUTTONDOWN" | "WM_MOUSEMOVE" | "WM_LBUTTONUP"
            )
        })
        .collect::<Vec<_>>();
    let exact = pointer_geometry(ctx) == Some(g)
        && ctx.dock.shared.accepts(Some(route))
        && actual.len() == steps.len()
        && actual.iter().zip(&steps).all(|(m, s)| {
            let expected = match s.action {
                Action::Down => "WM_LBUTTONDOWN",
                Action::Move => "WM_MOUSEMOVE",
                Action::Up => "WM_LBUTTONUP",
                Action::Lost => return false,
            };
            m.msg == expected && lp_xy(m.lp) == s.child && m.wp == u32::from(s.action != Action::Up)
        });
    Ok(
        json!({"exact":exact,"display":g.display,"container":g.container,"editor_origin":g.editor_origin,
        "dpi":g.dpi,"trace":delivered,"child_msgs":msgs_json(&messages),
        "control_clean":control_clean,"live_capture":false,"pixels_verified":false}),
    )
}

/// One real-OS mouse probe: move to `point`, run `act`, then record
/// dock-side journal + child-side recorder + title delta. The verdict
/// stays `Unsupported` — real OS input still cannot reach the
/// concealed plugin HWND (the wire v17 `SendGuiPointer` verb is the
/// *synthetic* arm, covered by `case_c2_2_pointer`, not an OS-input
/// delivery path) — while the metrics carry the honest dock-side
/// receipt.
fn mouse_probe(ctx: &mut Ctx, sub: &str, point: (i32, i32), act: impl FnOnce()) -> bool {
    ctx.dock.take_inputs();
    let replay = matches!(sub, "mouse-left-click" | "mouse-drag").then(|| {
        let route = ctx.dock.bind(ctx.handle);
        ctx.dock.shared.pointer.replace(Some(Vec::new()));
        (route, pointer_geometry(ctx))
    });
    let child_mark = ctx.child_mark();
    let event_mark = ctx.event_mark();
    let title_before = window_title(ctx.editor);
    let _ = win32::inject_mouse_move(point.0, point.1);
    settle(120);
    act();
    settle(300);
    let dock_inputs = ctx.dock.take_inputs();
    let child_msgs = ctx.child_msgs(ctx.editor, child_mark);
    let new_events = ctx.events_since(event_mark);
    let title_after = window_title(ctx.editor);
    let at_point = win32::window_at_point(point.0, point.1)
        .map(|(h, class, _)| json!({"hwnd": h, "class": class}));
    let interesting_dock: Vec<&String> = dock_inputs
        .iter()
        .filter(|l| {
            l.starts_with("WM_LBUTTON")
                || l.starts_with("WM_RBUTTON")
                || l.starts_with("WM_MBUTTON")
                || l.starts_with("WM_MOUSEWHEEL")
                || l.starts_with("WM_MOUSEMOVE")
                || l.starts_with("WM_CAPTURECHANGED")
        })
        .collect();
    ctx.row(
        "C2.2",
        sub,
        "Required",
        "Unsupported",
        Some("Attached"),
        json!({
            "point": [point.0, point.1],
            "window_at_point": at_point,
            "dock_inputs": interesting_dock,
            "dock_input_count": dock_inputs.len(),
            "child_msgs": child_msgs,
            "new_events": new_events,
            "title_changed": title_before != title_after,
        }),
        "real OS mouse input lands on the topmost dock surface (journal records it) — the concealed plugin HWND cannot be hit-tested by a physical cursor, so no OS-input delivery path to the plugin exists (the wire v17 SendGuiPointer synthetic arm is measured separately in wire-pointer-*)",
    );
    if let Some((route, geometry)) = replay {
        let clean = !child_msgs
            .iter()
            .any(|name| name.starts_with("WM_LBUTTON") || name == "WM_MOUSEMOVE");
        let result = replay_trace(ctx, &route, geometry, sub == "mouse-drag", clean);
        ctx.dock.clear_relay();
        let (verdict, metrics) = match result {
            Ok(metrics) => (
                if metrics["exact"] == true {
                    "Pass"
                } else {
                    "Fail"
                },
                metrics,
            ),
            Err(reason) => ("Fail", json!({"reason":reason})),
        };
        ctx.row(
            "C2.2",
            &format!("dock-replay-{sub}"),
            "Required",
            verdict,
            Some("Attached"),
            metrics,
            "observed dock trace replayed once through SendGuiPointer; exact child messages only, not live capture or pixel acceptance",
        );
        return verdict == "Pass";
    }
    true
}

#[expect(clippy::too_many_lines)]
fn case_c2_2_mouse(ctx: &mut Ctx) -> bool {
    let dock_rect = win32::window_rect(ctx.dock.hwnd()).ok();
    let Some(dock_rect) = dock_rect else {
        ctx.row(
            "C2.2",
            "all",
            "Required",
            "Fail",
            Some("Attached"),
            json!({"reason": "dock rect unavailable"}),
            "cannot place mouse probes without the dock rect",
        );
        return false;
    };
    let (cx, cy) = rect_center(&dock_rect);
    let left_third = dock_rect.left + (dock_rect.width() / 3);
    let right_third = dock_rect.right - (dock_rect.width() / 3);

    // -- coordinate transform / DPI facts (measurement, not delivery) --
    let editor_client = win32::client_screen_rect(ctx.editor).ok();
    let editor_window = win32::window_rect(ctx.editor).ok();
    let dock_client = win32::client_screen_rect(ctx.dock.hwnd()).ok();
    let transform_checks = [
        ("dock_center", cx, cy, ctx.dock.hwnd()),
        ("editor_center", editor_window.map_or(0, |r| r.left.midpoint(r.right)), editor_window.map_or(0, |r| r.top.midpoint(r.bottom)), ctx.editor),
    ]
    .iter()
    .map(|(name, x, y, hwnd)| {
        json!({
            "probe": name,
            "screen_point": [x, y],
            "screen_to_client": win32::screen_to_client(*hwnd, *x, *y),
            "client_screen_rect": if *hwnd == ctx.dock.hwnd() { dock_client.map(|r| [r.left,r.top,r.right,r.bottom]) } else { editor_client.map(|r| [r.left,r.top,r.right,r.bottom]) },
        })
    })
    .collect::<Vec<_>>();
    ctx.row(
        "C2.2",
        "coordinate-transform-dpi",
        "Required",
        "NotRun",
        Some("Attached"),
        json!({
            "reason": "the OS-input screen→client leg remains unmeasurable end-to-end — real pointer input cannot reach the concealed surface; the wire arm's container-client→plugin-client transform is asserted per-message in the wire-pointer-* rows",
            "transform_checks": transform_checks,
            "dock_dpi": win32::dpi_for_window(ctx.dock.hwnd()),
            "editor_dpi": win32::dpi_for_window(ctx.editor),
            "container_dpi": win32::dpi_for_window(ctx.container),
            "virtual_screen": {
                "left": win32::virtual_screen().0,
                "top": win32::virtual_screen().1,
                "width": win32::virtual_screen().2,
                "height": win32::virtual_screen().3,
            },
            "monitors": win32::display_monitors().iter().map(|(r,p)| json!({"rect":[r.left,r.top,r.right,r.bottom],"primary":p})).collect::<Vec<_>>(),
        }),
        "geometric mapping facts recorded (client/screen rects, ScreenToClient round-trips, DPI per window); the OS-input-path transform itself has no delivery mechanism under concealment — the wire-pointer-* rows measure the synthetic arm's transform instead",
    );

    // -- left click --
    if !mouse_probe(ctx, "mouse-left-click", (cx, cy), || {
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        settle(60);
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
    }) {
        return false;
    }

    // -- right click --
    mouse_probe(ctx, "mouse-right-click", (cx, cy), || {
        let _ = win32::inject_mouse_button(MouseButton::Right, true);
        settle(60);
        let _ = win32::inject_mouse_button(MouseButton::Right, false);
    });

    // -- double click -- two clicks inside the double-click interval;
    // whether the OS reports LBUTTONDBLCLK is dock-side behavior,
    // recorded raw.
    mouse_probe(ctx, "mouse-double-click", (cx, cy), || {
        for _ in 0..2 {
            let _ = win32::inject_mouse_button(MouseButton::Left, true);
            settle(50);
            let _ = win32::inject_mouse_button(MouseButton::Left, false);
            settle(60);
        }
    });

    // -- drag across the dock --
    if !mouse_probe(ctx, "mouse-drag", (cx, cy), || {
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        settle(60);
        for x in [left_third, cx, right_third] {
            let _ = win32::inject_mouse_move(x, cy);
            settle(60);
        }
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
    }) {
        return false;
    }

    // -- wheel --
    mouse_probe(ctx, "mouse-wheel", (cx, cy), || {
        let _ = win32::inject_wheel(120);
        settle(80);
        let _ = win32::inject_wheel(-120);
    });

    // -- hover (move only, no button) --
    mouse_probe(ctx, "mouse-hover", (cx, cy), || {
        let _ = win32::inject_mouse_move(cx - 60, cy);
        settle(80);
        let _ = win32::inject_mouse_move(cx + 60, cy);
        settle(80);
    });

    // -- modifier + click -- Shift held during a left click.
    mouse_probe(ctx, "mouse-modifier-click", (cx, cy), || {
        let _ = win32::inject_key(win32::VK_SHIFT, true);
        settle(60);
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        settle(50);
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
        settle(60);
        let _ = win32::inject_key(win32::VK_SHIFT, false);
    });

    // -- drag outside the dock rect -- start inside, end outside;
    // the dock loses the cursor mid-drag (no capture), recorded.
    let outside = (dock_rect.right + 120, cy);
    mouse_probe(ctx, "mouse-drag-outside-dock", (cx, cy), || {
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        settle(60);
        for x in [cx + 60, dock_rect.right - 10, outside.0] {
            let _ = win32::inject_mouse_move(x, cy);
            settle(80);
        }
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
    });

    // Never click an unrelated desktop window for a negative control.
    ctx.row("C2.2","mouse-click-outside-dock","Required","NotRun",Some("Attached"),
        json!({"reason":"requires an isolated owned second surface; outside coordinates rejected by replay planner"}),
        "no desktop click outside the fixture");

    // -- posted-mouse control -- PostMessage reaches the editor HWND
    // proc (recorder sees it) with zero OS-input involvement.
    // lparam packs client x|y<<16 = (0x28,0x50).
    let child_mark = ctx.child_mark();
    let posted = win32::post_message(ctx.editor, win32::WM_LBUTTONDOWN_MSG, 0x0001, 0x0050_0028);
    let _ = win32::post_message(ctx.editor, win32::WM_LBUTTONUP_MSG, 0x0000, 0x0050_0028);
    settle(250);
    let child_msgs = ctx.child_msgs(ctx.editor, child_mark);
    ctx.row(
        "C2.2",
        "posted-mouse-control",
        "Required",
        if posted && child_msgs.iter().any(|m| m == "WM_LBUTTONDOWN") {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "posted": posted,
            "child_msgs": child_msgs,
        }),
        "PostMessageW mouse messages reach the editor wndproc (recorder confirms) — control separating HWND-message delivery from OS-input delivery and from verb delivery",
    );

    // -- pointer capture — the plugin cannot capture (no input path);
    // the dock itself never calls SetCapture, so drags die at its
    // edge. Recorded as contract gap, not a failure of an existing
    // mechanism.
    ctx.row(
        "C2.2",
        "pointer-capture",
        "Deferred",
        "NotRun",
        None,
        json!({
            "unverified": ["plugin-side SetCapture/mouse capture", "capture-loss during drag", "capture across monitor/DPI change"],
            "production_impact": "pointer capture is how plugin surfaces keep drags alive outside their rects; without a mouse delivery path there is nothing to capture — contract must define capture ownership before adoption",
        }),
        "no mouse delivery path exists, so capture semantics are unobservable — deferred",
    );
    true
}

// ---------------------------------------------------------------------
// C2.2 Phase 3 — wire pointer delivery (`SendGuiPointer`, wire v17)
// ---------------------------------------------------------------------

/// Ordered-subsequence check — every expected message name appears
/// in `msgs` in order; records the OS or plugin posts on its own are
/// tolerated between them.
fn ordered_subsequence(msgs: &[ChildMouseMsg], expected: &[&str]) -> bool {
    let mut rest = msgs.iter();
    expected.iter().all(|name| rest.any(|m| m.msg == *name))
}

/// `lParam` point within `tol` px of `expected` on both axes — the
/// wire→HWND coordinate round-trip's honest tolerance (rounding plus
/// any unmodeled non-client offset).
fn lp_near(lp: u32, expected: (f64, f64), tol: i32) -> bool {
    let (x, y) = lp_xy(lp);
    (x - expected.0.round() as i32).abs() <= tol && (y - expected.1.round() as i32).abs() <= tol
}

fn msgs_json(msgs: &[ChildMouseMsg]) -> serde_json::Value {
    json!(
        msgs.iter()
            .map(|m| json!({
                "msg": m.msg,
                "wp": format!("0x{:08x}", m.wp),
                "lp": format!("0x{:08x}", m.lp),
            }))
            .collect::<Vec<_>>()
    )
}

/// Sends `steps` as wire `SendGuiPointer` events in order — each is
/// a separate host command the runner marshals onto its UI thread,
/// and the per-step settle keeps posting order deterministic — then
/// returns the decoded child-side records since the mark. `Err`
/// carries the first wire-level refusal.
fn run_pointer_seq(
    ctx: &mut Ctx,
    steps: &[(GuiPointerKind, f64, f64, GuiModifiers)],
) -> Result<Vec<ChildMouseMsg>, String> {
    let mark = ctx.child_mark();
    for &(kind, x, y, modifiers) in steps {
        wire_pointer(ctx, kind, x, y, modifiers)
            .map_err(|e| format!("SendGuiPointer {kind:?} -> {e}"))?;
        settle(60);
    }
    settle(300);
    Ok(child_msgs_decoded(ctx, ctx.editor, mark))
}

/// Emits one C2.2 wire-pointer row — `Pass` iff every wire reply
/// succeeded AND the decoded child records contain `expected` as an
/// ordered subsequence AND `extra_ok` accepts them.
fn emit_pointer_row(
    ctx: &mut Ctx,
    sub: &str,
    result: &Result<Vec<ChildMouseMsg>, String>,
    expected: &[&str],
    extra_ok: impl Fn(&[ChildMouseMsg]) -> bool,
    extra_metrics: &serde_json::Value,
    detail: &str,
) {
    let (verdict, metrics) = match result {
        Ok(msgs) => {
            let pass = ordered_subsequence(msgs, expected) && extra_ok(msgs);
            (
                if pass { "Pass" } else { "Fail" },
                json!({
                    "expected": expected,
                    "child_msgs": msgs_json(msgs),
                    "extra": extra_metrics,
                }),
            )
        }
        Err(e) => (
            "Fail",
            json!({
                "expected": expected,
                "wire_error": e,
                "extra": extra_metrics,
            }),
        ),
    };
    ctx.row(
        "C2.2",
        sub,
        "Required",
        verdict,
        Some("Attached"),
        metrics,
        detail,
    );
}

#[expect(clippy::too_many_lines)]
fn case_c2_2_pointer(ctx: &mut Ctx) {
    // Container-client geometry — the wire event space (`x`/`y` are
    // container-client logical units). The editor child fills the
    // container's client area, so container-client and editor-client
    // coords nearly coincide; the child client origin is still
    // measured (not assumed) for the `lParam` checks.
    let Some(client) = win32::client_screen_rect(ctx.container).ok() else {
        ctx.row(
            "C2.2",
            "wire-pointer-all",
            "Required",
            "Fail",
            Some("Attached"),
            json!({"reason": "container client rect unavailable"}),
            "cannot place wire pointer events without container geometry",
        );
        return;
    };
    let (cw, ch) = (client.right - client.left, client.bottom - client.top);
    let (px, py) = (f64::from(cw) / 2.0, f64::from(ch) / 2.0);
    let origin = win32::client_screen_rect(ctx.editor)
        .ok()
        .and_then(|r| win32::screen_to_client(ctx.container, r.left, r.top));
    // Container-client event point → expected editor-client `lParam`
    // point (the runner posts in the hit-tested child's own client
    // space).
    let to_child = |x: f64, y: f64| -> (f64, f64) {
        origin.map_or((x, y), |(ox, oy)| (x - f64::from(ox), y - f64::from(oy)))
    };
    let center_child = to_child(px, py);
    let none = GuiModifiers::NONE;

    // -- move / hover --
    let res = run_pointer_seq(ctx, &[(GuiPointerKind::Move, px, py, none)]);
    emit_pointer_row(
        ctx,
        "wire-pointer-move",
        &res,
        &["WM_MOUSEMOVE"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_MOUSEMOVE")
                .is_some_and(|m| lp_near(m.lp, center_child, 4))
        },
        &json!({"event_client": [px, py], "expected_child_client": [center_child.0, center_child.1], "child_origin_in_container": origin}),
        "wire v17 SendGuiPointer(Move) synthesizes WM_MOUSEMOVE into the concealed plugin HWND — lParam carries the child-client coordinates a physical cursor at the same spot would produce",
    );

    // -- left click --
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-left-click",
        &res,
        &["WM_LBUTTONDOWN", "WM_LBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_LBUTTONDOWN")
                .is_some_and(|m| m.wp & MK_LBUTTON_BIT != 0 && lp_near(m.lp, center_child, 4))
                && msgs
                    .iter()
                    .find(|m| m.msg == "WM_LBUTTONUP")
                    .is_some_and(|m| m.wp & MK_LBUTTON_BIT == 0)
        },
        &json!({"expected_child_client": [center_child.0, center_child.1]}),
        "wire v17 SendGuiPointer delivers a synthesized left click — WM_LBUTTONDOWN carries MK_LBUTTON, WM_LBUTTONUP does not, matching the OS wParam transition",
    );

    // -- right click --
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Right),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Right),
                px,
                py,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-right-click",
        &res,
        &["WM_RBUTTONDOWN", "WM_RBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_RBUTTONDOWN")
                .is_some_and(|m| m.wp & MK_RBUTTON_BIT != 0)
                && msgs
                    .iter()
                    .find(|m| m.msg == "WM_RBUTTONUP")
                    .is_some_and(|m| m.wp & MK_RBUTTON_BIT == 0)
        },
        &json!({}),
        "wire v17 SendGuiPointer delivers a synthesized right click — WM_RBUTTONDOWN/UP with the MK_RBUTTON transition",
    );

    // -- middle click --
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Middle),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Middle),
                px,
                py,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-middle-click",
        &res,
        &["WM_MBUTTONDOWN", "WM_MBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_MBUTTONDOWN")
                .is_some_and(|m| m.wp & MK_MBUTTON_BIT != 0)
                && msgs
                    .iter()
                    .find(|m| m.msg == "WM_MBUTTONUP")
                    .is_some_and(|m| m.wp & MK_MBUTTON_BIT == 0)
        },
        &json!({}),
        "wire v17 SendGuiPointer delivers a synthesized middle click — WM_MBUTTONDOWN/UP with the MK_MBUTTON transition",
    );

    // -- double click -- the OS stream for a double-click is
    // DOWN UP DBLCLK UP (the second press reports as DBLCLK, not a
    // second DOWN); the wire's explicit DoubleClick kind mirrors it.
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::DoubleClick(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                px,
                py,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-double-click",
        &res,
        &[
            "WM_LBUTTONDOWN",
            "WM_LBUTTONUP",
            "WM_LBUTTONDBLCLK",
            "WM_LBUTTONUP",
        ],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_LBUTTONDBLCLK")
                .is_some_and(|m| m.wp & MK_LBUTTON_BIT != 0)
        },
        &json!({}),
        "wire v17 SendGuiPointer(DoubleClick) synthesizes WM_LBUTTONDBLCLK in the OS double-click stream position — the dock/host owns the double-click decision, the adapter only delivers it",
    );

    // -- drag -- down at p1, moves to p2/p3 while held (each carrying
    // MK_LBUTTON), up at p3.
    let (x1, y1) = (px - 60.0, py);
    let (x2, y2) = (px + 60.0, py);
    let drag_steps = [
        (
            GuiPointerKind::ButtonDown(GuiPointerButton::Left),
            x1,
            y1,
            none,
        ),
        (GuiPointerKind::Move, px, py, none),
        (GuiPointerKind::Move, x2, y2, none),
        (
            GuiPointerKind::ButtonUp(GuiPointerButton::Left),
            x2,
            y2,
            none,
        ),
    ];
    let res = run_pointer_seq(ctx, &drag_steps);
    let end_child = to_child(x2, y2);
    emit_pointer_row(
        ctx,
        "wire-pointer-drag",
        &res,
        &[
            "WM_LBUTTONDOWN",
            "WM_MOUSEMOVE",
            "WM_MOUSEMOVE",
            "WM_LBUTTONUP",
        ],
        |msgs| {
            let moves: Vec<&ChildMouseMsg> =
                msgs.iter().filter(|m| m.msg == "WM_MOUSEMOVE").collect();
            moves.len() == 2
                && moves.iter().all(|m| m.wp & MK_LBUTTON_BIT != 0)
                && moves.last().is_some_and(|m| lp_near(m.lp, end_child, 4))
                && msgs
                    .iter()
                    .find(|m| m.msg == "WM_LBUTTONUP")
                    .is_some_and(|m| lp_near(m.lp, end_child, 4))
        },
        &json!({"drag_end_child_client": [end_child.0, end_child.1]}),
        "wire v17 SendGuiPointer drag — held-button state rides wParam: WM_MOUSEMOVE during the drag carries MK_LBUTTON and tracks the moving client point",
    );

    // -- wheel -- WM_MOUSEWHEEL's wParam high word is the signed
    // delta (120 = one notch, WHEEL_DELTA convention), its lParam is
    // *screen* coordinates — asserted on wParam only.
    let res = run_pointer_seq(
        ctx,
        &[
            (GuiPointerKind::Wheel { delta: 120 }, px, py, none),
            (GuiPointerKind::Wheel { delta: -120 }, px, py, none),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-wheel",
        &res,
        &["WM_MOUSEWHEEL", "WM_MOUSEWHEEL"],
        |msgs| {
            let wheels: Vec<&ChildMouseMsg> =
                msgs.iter().filter(|m| m.msg == "WM_MOUSEWHEEL").collect();
            wheels.len() == 2
                && wheels
                    .first()
                    .is_some_and(|m| i32::from(((m.wp >> 16) as u16).cast_signed()) == 120)
                && wheels
                    .get(1)
                    .is_some_and(|m| i32::from(((m.wp >> 16) as u16).cast_signed()) == -120)
        },
        &json!({"note": "WM_MOUSEWHEEL lParam is screen-space — not client-asserted"}),
        "wire v17 SendGuiPointer(Wheel) synthesizes WM_MOUSEWHEEL — signed detent delta in the wParam high word, both directions",
    );

    // -- modifier click -- COMMAND maps to MK_CONTROL on the Win32
    // leg (on Windows the command modifier *is* Control); SHIFT maps
    // to MK_SHIFT. ALTERNATE has no MK_* slot and drops by contract.
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                px,
                py,
                GuiModifiers::COMMAND,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                px,
                py,
                GuiModifiers::COMMAND,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-modifier-click",
        &res,
        &["WM_LBUTTONDOWN", "WM_LBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_LBUTTONDOWN")
                .is_some_and(|m| m.wp & MK_CONTROL_BIT != 0)
        },
        &json!({"modifiers": "COMMAND", "mapped_mk": "MK_CONTROL", "dropped": "ALTERNATE has no MK_* slot — documented lossy leg"}),
        "wire v17 SendGuiPointer carries GuiModifiers into the synthesized wParam — COMMAND surfaces as MK_CONTROL on the Win32 leg",
    );

    // -- shift click -- the other representable modifier leg.
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                px,
                py,
                GuiModifiers::SHIFT,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                px,
                py,
                GuiModifiers::SHIFT,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-shift-click",
        &res,
        &["WM_LBUTTONDOWN", "WM_LBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_LBUTTONDOWN")
                .is_some_and(|m| m.wp & MK_SHIFT_BIT != 0)
        },
        &json!({"modifiers": "SHIFT", "mapped_mk": "MK_SHIFT"}),
        "wire v17 SendGuiPointer carries GuiModifiers::SHIFT into the synthesized wParam as MK_SHIFT",
    );

    // -- out of bounds -- a point outside the container's client area
    // resolves to no descendant: defined drop, wire reply still Ok,
    // zero child records.
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                4000.0,
                4000.0,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                4000.0,
                4000.0,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-out-of-bounds",
        &res,
        &[],
        <[ChildMouseMsg]>::is_empty,
        &json!({"event_client": [4000.0, 4000.0], "container_client": [cw, ch]}),
        "wire v17 SendGuiPointer outside the container's client bounds is a defined drop — Ok reply, no message reaches the plugin HWND (an uncaptured surface gets no out-of-bounds pointer messages)",
    );

    // -- origin exact -- (0,0) is a valid client coordinate, not a
    // size: the position conversion must NOT floor it to (1,1) the
    // way the size conversion does. lParam must decode to exactly
    // (0,0) in child-client space (child origin measured at
    // container-client (0,0) by the earlier rows).
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                0.0,
                0.0,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                0.0,
                0.0,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-origin-exact",
        &res,
        &["WM_LBUTTONDOWN", "WM_LBUTTONUP"],
        |msgs| {
            msgs.iter()
                .find(|m| m.msg == "WM_LBUTTONDOWN")
                .is_some_and(|m| lp_xy(m.lp) == (0, 0))
        },
        &json!({"event_client": [0.0, 0.0], "expected_child_client": [0, 0]}),
        "wire v17 SendGuiPointer at client (0,0) delivers at exactly (0,0) — position conversion keeps zero (no size-style floor to 1)",
    );

    // -- negative coords -- valid wire data (the codec carries
    // negative positions; the roundtrip test itself uses y=-12.25)
    // must hit-test OUTSIDE and drop, never clamp inside. Before the
    // gui_coord fix this point floored to (1,1) and delivered.
    let res = run_pointer_seq(
        ctx,
        &[
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                -100.0,
                -100.0,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                -100.0,
                -100.0,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-negative-out-of-bounds",
        &res,
        &[],
        <[ChildMouseMsg]>::is_empty,
        &json!({"event_client": [-100.0, -100.0]}),
        "wire v17 SendGuiPointer at negative client coords is a defined drop — Ok reply, zero child records (negatives are coordinates, not sizes: no floor-clamp into the surface)",
    );

    // -- sub-pixel / edge rounding -- f64 positions round to device
    // pixels like every other coord path: (0.4,0.4) and (-0.4,-0.4)
    // both land on (0,0); (cw-1.5,ch-1.5) lands on the last inside
    // pixel; (cw-0.5,ch-0.5) rounds to (cw,ch) — outside — and drops.
    let inside_corner = to_child(f64::from(cw) - 1.0, f64::from(ch) - 1.0);
    let res = run_pointer_seq(
        ctx,
        &[
            (GuiPointerKind::Move, 0.4, 0.4, none),
            (GuiPointerKind::Move, -0.4, -0.4, none),
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                f64::from(cw) - 1.5,
                f64::from(ch) - 1.5,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                f64::from(cw) - 1.5,
                f64::from(ch) - 1.5,
                none,
            ),
            (
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                f64::from(cw) - 0.5,
                f64::from(ch) - 0.5,
                none,
            ),
            (
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
                f64::from(cw) - 0.5,
                f64::from(ch) - 0.5,
                none,
            ),
        ],
    );
    emit_pointer_row(
        ctx,
        "wire-pointer-subpixel-edge",
        &res,
        &[
            "WM_MOUSEMOVE",
            "WM_MOUSEMOVE",
            "WM_LBUTTONDOWN",
            "WM_LBUTTONUP",
        ],
        |msgs| {
            let moves: Vec<&ChildMouseMsg> =
                msgs.iter().filter(|m| m.msg == "WM_MOUSEMOVE").collect();
            let downs: Vec<&ChildMouseMsg> =
                msgs.iter().filter(|m| m.msg == "WM_LBUTTONDOWN").collect();
            moves.len() == 2
                && moves.iter().all(|m| lp_xy(m.lp) == (0, 0))
                && downs.len() == 1
                && downs
                    .first()
                    .is_some_and(|m| lp_near(m.lp, inside_corner, 2))
        },
        &json!({
            "subpixel_to_origin": [[0.4, 0.4], [-0.4, -0.4]],
            "inside_last_pixel": [f64::from(cw) - 1.5, f64::from(ch) - 1.5],
            "outside_edge": [f64::from(cw) - 0.5, f64::from(ch) - 0.5],
            "expected_inside_child_client": [inside_corner.0, inside_corner.1],
        }),
        "wire v17 SendGuiPointer sub-pixel positions round to device pixels — ±0.4 lands on (0,0), the last inside pixel delivers, the rounded-outside edge drops",
    );

    // -- occlusion contrast — the capstone row: the SAME screen
    // pixel (the wire event's own delivered device point, covered by
    // the topmost dock) receives a wire click that IS delivered and
    // a real OS click that is NOT. The real arm injects at the wire
    // arm's delivered screen coordinate — container client origin +
    // the gui_coord-rounded event point — so both arms provably hit
    // the identical pixel, not merely the same occluded region.
    // The wire arm's delivered device point is `gui_coord`'s rounding
    // of the event coords; its screen position is the client-rect
    // origin plus that point — the same transform the runner's
    // `ClientToScreen` performs.
    let (sx, sy) = (
        client.left + px.round() as i32,
        client.top + py.round() as i32,
    );
    let mark_wire = ctx.child_mark();
    let wire_down = wire_pointer(
        ctx,
        GuiPointerKind::ButtonDown(GuiPointerButton::Left),
        px,
        py,
        none,
    );
    let wire_up = wire_pointer(
        ctx,
        GuiPointerKind::ButtonUp(GuiPointerButton::Left),
        px,
        py,
        none,
    );
    settle(300);
    let wire_msgs = child_msgs_decoded(ctx, ctx.editor, mark_wire);
    // Real OS arm at the identical screen point. The cursor is
    // positioned with `GetCursorPos` verification (absolute
    // normalized coords are many-to-one at pixel edges — the first
    // guess can land one pixel off), and the dock journal's own
    // `lParam` decodes where the click actually landed, so the Pass
    // oracle requires BOTH read-backs to equal the asserted pixel.
    let mark_real = ctx.child_mark();
    ctx.dock.take_inputs();
    let cursor_actual = win32::move_cursor_exact(sx, sy);
    settle(80);
    let _ = win32::inject_mouse_button(MouseButton::Left, true);
    settle(60);
    let _ = win32::inject_mouse_button(MouseButton::Left, false);
    settle(300);
    let real_child = child_msgs_decoded(ctx, ctx.editor, mark_real);
    let dock_inputs = ctx.dock.take_inputs();
    let real_mouse: Vec<&ChildMouseMsg> = real_child
        .iter()
        .filter(|m| {
            m.msg.starts_with("WM_LBUTTON")
                || m.msg.starts_with("WM_RBUTTON")
                || m.msg.starts_with("WM_MBUTTON")
                || m.msg == "WM_MOUSEMOVE"
                || m.msg == "WM_MOUSEWHEEL"
        })
        .collect();
    // The dock journal's `WM_LBUTTONDOWN` `lParam` is the ground
    // truth of where the real click landed — decode it to
    // dock-client coords and map through the dock's client origin.
    let dock_origin = win32::client_screen_rect(ctx.dock.hwnd())
        .ok()
        .map(|r| (r.left, r.top));
    let real_click_screen = dock_inputs
        .iter()
        .find(|l| l.starts_with("WM_LBUTTONDOWN"))
        .and_then(|l| dock_lp_xy(l))
        .and_then(|(lx, ly)| dock_origin.map(|(ox, oy)| (ox + lx, oy + ly)));
    // The wire arm's own delivered pixel — decode each click
    // message's child-client `lParam`, map back through the measured
    // editor origin and the container client origin, and require the
    // SAME asserted screen pixel the real arm verified. A wire-side
    // drift fails the row exactly like a real-side one — the oracle
    // binds both arms to the asserted point, no tolerance.
    let wire_click_screen = |msg_name: &str| -> Option<(i32, i32)> {
        wire_msgs.iter().find(|m| m.msg == msg_name).and_then(|m| {
            let (lx, ly) = lp_xy(m.lp);
            origin.map(|(ox, oy)| (client.left + ox + lx, client.top + oy + ly))
        })
    };
    let wire_down_screen = wire_click_screen("WM_LBUTTONDOWN");
    let wire_up_screen = wire_click_screen("WM_LBUTTONUP");
    let wire_ok = wire_down.is_ok() && wire_up.is_ok();
    let wire_delivered = ordered_subsequence(&wire_msgs, &["WM_LBUTTONDOWN", "WM_LBUTTONUP"]);
    let verdict = if wire_ok
        && wire_delivered
        && real_mouse.is_empty()
        && wire_down_screen == Some((sx, sy))
        && wire_up_screen == Some((sx, sy))
        && cursor_actual == Some((sx, sy))
        && real_click_screen == Some((sx, sy))
    {
        "Pass"
    } else {
        "Fail"
    };
    ctx.row(
        "C2.2",
        "wire-pointer-occlusion-contrast",
        "Required",
        verdict,
        Some("Attached"),
        json!({
            "screen_point": [sx, sy],
            "container_client_point": [px, py],
            "wire_device_client_point": [px.round() as i32, py.round() as i32],
            "cursor_pos_verified": cursor_actual.map(|p| [p.0, p.1]),
            "real_click_screen_point": real_click_screen.map(|p| [p.0, p.1]),
            "wire_down_screen_point": wire_down_screen.map(|p| [p.0, p.1]),
            "wire_up_screen_point": wire_up_screen.map(|p| [p.0, p.1]),
            "wire_replies": [format!("{wire_down:?}"), format!("{wire_up:?}")],
            "wire_child_msgs": msgs_json(&wire_msgs),
            "real_os_child_msgs": msgs_json(&real_child),
            "real_os_dock_inputs": dock_inputs.iter().filter(|l| {
                l.starts_with("WM_LBUTTON") || l.starts_with("WM_MOUSE")
            }).collect::<Vec<_>>(),
        }),
        "capstone: at the identical screen pixel (the wire event's own delivered device point, dock-covered), wire v17 SendGuiPointer delivers WM_LBUTTONDOWN/UP into the concealed plugin HWND — its decoded lParam mapped through the measured editor origin equals the asserted pixel — while a real SendInput click, GetCursorPos- and dock-journal-verified at that same pixel, lands on the topmost dock and reaches no plugin window; message synthesis bypasses occlusion by construction",
    );
}

// ---------------------------------------------------------------------
// C2.7 — focus ownership
// ---------------------------------------------------------------------

#[expect(clippy::too_many_lines)]
fn case_c2_7_focus(ctx: &mut Ctx) {
    // dock click → foreground/active ownership.
    let before_fg = win32::foreground_window();
    let before_gui = win32::gui_thread_info(win32::current_thread_id());
    let dock_center = win32::client_screen_rect(ctx.dock.hwnd())
        .ok()
        .map(|r| rect_center(&r));
    if let Some((cx, cy)) = dock_center {
        let _ = win32::inject_mouse_move(cx, cy);
        settle(100);
        let _ = win32::inject_mouse_button(MouseButton::Left, true);
        settle(50);
        let _ = win32::inject_mouse_button(MouseButton::Left, false);
        settle(300);
    }
    let after_fg = win32::foreground_window();
    let after_gui = win32::gui_thread_info(win32::current_thread_id());
    let dock_focus = win32::get_focus();
    ctx.row(
        "C2.7",
        "dock-click-foreground",
        "Required",
        if after_fg == ctx.dock.hwnd() { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "foreground_before": before_fg,
            "foreground_after": after_fg,
            "dock_hwnd": ctx.dock.hwnd(),
            "thread_gui_before": gui_thread_json(before_gui),
            "thread_gui_after": gui_thread_json(after_gui),
            "thread_focus": dock_focus,
        }),
        "real click on the dock → OS foreground/activation moved to the dock surface — the host surface owns focus on click, as a C2 dock must",
    );

    // wire focus → child thread GUI state.
    let _ = ctx.exec(HostCommand::SetGuiFocus {
        handle: ctx.handle,
        focused: true,
    });
    settle(250);
    let gui = win32::gui_thread_info(ctx.editor_tid);
    let editor_is_focus = gui.is_some_and(|g| g.hwnd_focus == ctx.editor);
    ctx.row(
        "C2.7",
        "wire-focus-child-state",
        "Required",
        if editor_is_focus { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "child_thread": gui_thread_json(gui),
            "editor_hwnd": ctx.editor,
            "focus_is_editor": editor_is_focus,
        }),
        "SetGuiFocus(true) → onFocus(1) → fixture SetFocus(editor) — GetGUIThreadInfo on the child thread shows the editor HWND owning focus",
    );

    // HostWindow return — focus intent goes back to the host side.
    let mark = ctx.event_mark();
    let host_ret = ctx.exec(HostCommand::SetGuiFocusTarget {
        handle: ctx.handle,
        target: GuiFocusTarget::HostWindow,
    });
    settle(250);
    let events = ctx.events_since(mark);
    let gui = win32::gui_thread_info(ctx.editor_tid);
    ctx.row(
        "C2.7",
        "hostwindow-focus-return",
        "Required",
        if host_ret.is_ok() { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "result": format!("{host_ret:?}"),
            "new_events": events,
            "child_thread": gui_thread_json(gui),
        }),
        "SetGuiFocusTarget(HostWindow) accepted; child-thread focus state recorded — focus return is a delivery intent the plugin honors via onFocus(0)",
    );

    // stuck-focus check — does wire key delivery still reach the
    // plugin after focus returned to the host? (onKeyDown does not
    // gate on focus state — the measurement records the fact.)
    let mark = ctx.event_mark();
    let _ = wire_key(ctx, GuiKeyDirection::Down, 'x', 0x58, GuiModifiers::NONE);
    let _ = wire_key(ctx, GuiKeyDirection::Up, 'x', 0x58, GuiModifiers::NONE);
    settle(200);
    let new = ctx.events_since(mark);
    let still_delivered = new.iter().any(|e| e == "kd:0078:0058:0000");
    ctx.row(
        "C2.7",
        "focus-return-key-delivery",
        "Required",
        if still_delivered { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "new_events": new,
            "key_still_delivered": still_delivered,
        }),
        "after HostWindow focus return, SendGuiKey still produced kd:/ku: tokens — wire key delivery is independent of the plugin's recorded focus state (focus ownership is advisory on this wire, not enforced)",
    );

    // unverified remainder — multi-instance focus arbitration,
    // OS-modal focus theft, oscillation under rapid switching.
    ctx.row(
        "C2.7",
        "focus-oscillation-multi",
        "Deferred",
        "NotRun",
        None,
        json!({
            "unverified": ["multi-instance focus arbitration", "OS-modal/dialog focus theft", "rapid focus oscillation", "focus across monitor move"],
            "production_impact": "focus ownership rules decide which surface owns keys when several plugin editors coexist; single-instance measurement cannot generalize",
        }),
        "single-instance focus slice measured; arbitration policy is a contract gap — deferred",
    );
}

// ---------------------------------------------------------------------
// C2.5 / C2.6 — honestly deferred scopes
// ---------------------------------------------------------------------

fn case_c2_5_ime(ctx: &mut Ctx) {
    ctx.row(
        "C2.5",
        "ime-composition",
        "Deferred",
        "NotRun",
        None,
        json!({
            "unverified": [
                "IME composition start/update/cancel delivery",
                "committed-text vs key-event distinction",
                "candidate window placement under concealment",
                "IME ownership across dock/plugin boundary",
            ],
            "production_impact": "CJK/input-method users cannot compose text if the host consumes or misroutes IME messages; the wire carries key events only — no IME verb exists, so composition semantics are undefined until the contract grows. The real_dock lane's os_ime driver covers the GPUI dock, not this Win32 surface",
        }),
        "IME requires OS input-method infrastructure plus a text-commit contract the wire does not have — deferred, never Pass",
    );
}

fn case_c2_6_a11y(ctx: &mut Ctx) {
    ctx.row(
        "C2.6",
        "accessibility",
        "Deferred",
        "NotRun",
        None,
        json!({
            "unverified": [
                "UIA/MSAA tree exposure of the concealed plugin surface",
                "screen-reader focus traversal",
                "high-contrast/system-color propagation",
                "keyboard-only operation completeness",
            ],
            "production_impact": "concealment that hides the plugin from hit-testing may also hide it from assistive tech if the host does not project an a11y surrogate; no a11y observation lane exists for this surface — adoption requires an explicit a11y story",
        }),
        "no accessibility observation mechanism exists for the concealed surface — deferred, never Pass",
    );
}

// ---------------------------------------------------------------------
// C2.1 tail — stale-input rejection after CloseGui
// ---------------------------------------------------------------------

fn case_c2_1_stale(ctx: &mut Ctx) {
    let close = ctx.exec(HostCommand::CloseGui { handle: ctx.handle });
    settle(300);
    let probes: Vec<(&str, HostCommand)> = vec![
        (
            "send-gui-key",
            HostCommand::SendGuiKey {
                handle: ctx.handle,
                event: key_event(GuiKeyDirection::Down, 'z', 0x5A, GuiModifiers::NONE),
            },
        ),
        (
            "set-gui-focus",
            HostCommand::SetGuiFocus {
                handle: ctx.handle,
                focused: true,
            },
        ),
        (
            "set-gui-focus-target",
            HostCommand::SetGuiFocusTarget {
                handle: ctx.handle,
                target: GuiFocusTarget::Editor,
            },
        ),
        (
            "set-gui-popup",
            HostCommand::SetGuiPopup {
                handle: ctx.handle,
                kind: GuiPopupKind::Dialog,
                open: true,
            },
        ),
    ];
    let mut results = Vec::new();
    let mut all_rejected = true;
    for (name, cmd) in probes {
        let r = ctx.exec(cmd);
        all_rejected &= r.is_err();
        results.push(json!({"probe": name, "result": format!("{r:?}")}));
    }
    let child_diag = ctx.child_diag_json();
    ctx.row(
        "C2.1",
        "stale-input-rejection",
        "Required",
        if all_rejected { "Pass" } else { "Fail" },
        Some("Attached"),
        json!({
            "close_result": format!("{close:?}"),
            "probes": results,
            "child_diagnostics": child_diag,
        }),
        "every input verb on the closed/dead surface returns a defined HostError — no panic, no hang, no delivery; rejection is handle-liveness, not surface-generation (see wire-contract-notes). close_result is recorded: a child already dead before CloseGui still satisfies the defined-rejection property",
    );
}

// ---------------------------------------------------------------------
// run — lane entry
// ---------------------------------------------------------------------

/// # Panics
/// Never in practice — unwraps are on infallible-by-construction
/// values only.
#[expect(clippy::too_many_lines)]
pub fn run(evidence_path: &Path) -> Result<i32, String> {
    let mut rec = Recorder::create(evidence_path)?;

    // Child-side raw message log — sibling of the evidence file so
    // both artifacts land in evidence/rf1242/. The stem derives from
    // the evidence path so a Phase 3 run (`phase3-c2-evidence.jsonl`)
    // never overwrites Phase 2's `phase2-c2-child-input.jsonl`.
    // Removed first so the recorder's seq restarts clean.
    let child_stem = evidence_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("c2")
        .trim_end_matches("-evidence")
        .trim_end_matches("-results");
    let child_log = evidence_path.with_file_name(format!("{child_stem}-child-input.jsonl"));
    let _ = std::fs::remove_file(&child_log);
    // SAFETY: called before the dock window and any worker thread
    // exist — the process is still single-threaded, so no concurrent
    // env read can race the mutation (edition-2024 `set_var` is
    // unsafe for exactly that reason).
    unsafe {
        std::env::set_var(INPUT_LOG_ENV, &child_log);
    }

    // -- environment -----------------------------------------------------
    let monitors = win32::display_monitors();
    rec.row_json(
        "environment",
        "phase2-c2",
        "Required",
        "Pass",
        None,
        json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "monitors": monitors.iter().map(|(r, p)| json!({
                "rect": [r.left, r.top, r.right, r.bottom],
                "primary": p,
            })).collect::<Vec<_>>(),
            "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
            "child_input_log": child_log.display().to_string(),
            "input_arms": ["wire-verbs", "wire-pointer-verbs", "sendinput-real-os", "postmessage-control", "dock-relay"],
        }),
        "input-delivery observation lane environment record (Phase 2 keyboard/focus + Phase 3 pointer arms)",
    );

    // -- dock window -----------------------------------------------------
    let dock = match Dock::create(120, 120, 840, 620) {
        Ok(d) => d,
        Err(e) => {
            fail_rows(
                &mut rec,
                "NotRun",
                &format!("dock window creation failed: {e}"),
            );
            return Ok(0);
        }
    };
    rec.row_json(
        "dock-surface",
        "create",
        "Required",
        "Pass",
        Some("Attached"),
        json!({"hwnd": dock.hwnd()}),
        "test-only Win32 dock surface created — opaque fill (no capture frames this lane; input routing needs z-order coverage only)",
    );

    // -- fixture + host --------------------------------------------------
    let bin_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    let plugin_dir = std::env::var_os("RVF_C2_PLUGIN_DIR").map_or(bin_dir, PathBuf::from);
    let fixture_path = plugin_dir.join(fixture_lib_name());
    let runner_path = plugin_dir.join(runner_file_name());
    if !fixture_path.is_file() || !runner_path.is_file() {
        fail_rows(
            &mut rec,
            "NotRun",
            &format!(
                "fixture={} runner={} — build with `cargo build --release -p ruviform-plugin-test-vst3 --features l1-runner`",
                fixture_path.display(),
                runner_path.display(),
            ),
        );
        return Ok(0);
    }
    let library = match Vst3Library::load(&fixture_path) {
        Ok(l) => l,
        Err(e) => {
            fail_rows(&mut rec, "Fail", &format!("Vst3Library::load failed: {e}"));
            return Ok(0);
        }
    };
    let Some(descriptor) = library
        .descriptors()
        .iter()
        .find(|d| d.name == "test_editor")
        .copied()
    else {
        fail_rows(&mut rec, "Fail", "no test_editor descriptor in fixture");
        return Ok(0);
    };

    let mut host = PluginHost::new();
    let mut spec =
        ruviform_plugin_host::OutOfProcessSpec::new(descriptor, runner_path.into_os_string());
    spec.isolation = ruviform_plugin_host::OutOfProcessIsolation::Dedicated;
    if let Err(e) = host.register_out_of_process(spec) {
        fail_rows(&mut rec, "Fail", &format!("register_out_of_process: {e}"));
        return Ok(0);
    }
    let (handle, runner_pid) = match instantiate(&mut host, descriptor.id) {
        Ok(h) => h,
        Err(e) => {
            fail_rows(&mut rec, "Fail", &format!("Instantiate: {e}"));
            return Ok(0);
        }
    };
    let config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, BLOCK_FRAMES_U32).unwrap();
    for (sub, cmd) in [
        ("initialize", HostCommand::Initialize { handle }),
        ("activate", HostCommand::Activate { handle, config }),
        ("start-processing", HostCommand::StartProcessing { handle }),
    ] {
        if let Err(e) = host.execute(cmd) {
            fail_rows(&mut rec, "Fail", &format!("{sub}: {e}"));
            return Ok(0);
        }
    }

    // -- open editor GUI (floating — the wire's only advertised mode)
    // `parent` payload 0: the wire parent is consumed by the runner
    // ONLY as a `GWLP_HWNDPARENT` owner hint. Owning the container
    // to the dock would make dock-occlusion concealment impossible —
    // Win32 keeps an owned window above its owner in z-order, so the
    // plugin tree could never sit below the dock surface (observed:
    // dock-center hit-tests resolving to the editor child and real
    // clicks landing on the container). Phase 1's capture arm did
    // not depend on z-order; the input arm does.
    let open = host.execute(HostCommand::OpenGui {
        handle,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 640.0,
            height: 480.0,
        },
    });
    if !matches!(open, Ok(HostReply::Opened { .. })) {
        fail_rows(&mut rec, "Fail", &format!("OpenGui: {open:?}"));
        return Ok(0);
    }
    rec.row_json(
        "gui-open",
        "floating",
        "Required",
        "Pass",
        Some("Attached"),
        json!({"result": format!("{open:?}")}),
        "OpenGui(Floating) accepted — same attach path Phase 1 used",
    );

    // -- locate container + editor child HWNDs -------------------------
    let container = poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
        win32::container(runner_pid)
    });
    let Some((container, _)) = container else {
        fail_rows(
            &mut rec,
            "Fail",
            "RuviformL1GuiContainer not found within 10s",
        );
        teardown(&mut host, handle, &mut rec);
        return Ok(0);
    };
    let editor = poll_until(Duration::from_secs(10), Duration::from_millis(50), || {
        win32::editor(container, runner_pid)
    });
    let Some((editor, _)) = editor else {
        fail_rows(
            &mut rec,
            "Fail",
            "RuviformTestEditor child HWND not found within 10s",
        );
        teardown(&mut host, handle, &mut rec);
        return Ok(0);
    };
    rec.row_json(
        "window-identity",
        "discovery",
        "Required",
        "Pass",
        Some("Attached"),
        json!({
            "container": container,
            "editor": editor,
            "container_title": win32::window_text(container),
            "editor_title": win32::window_text(editor),
            "container_pid": win32::window_pid(container),
        }),
        "container + editor HWNDs discovered under dock-occlusion setup",
    );

    if !win32::is_visible(container) {
        win32::show_window(container, win32::SHOW_SHOW);
        settle(200);
    }
    // Known-clear placement first (same rationale as Phase 1), then
    // conceal behind the dock.
    let _ = win32::set_window_pos(
        container,
        1030,
        80,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        0,
    );
    settle(200);

    // -- concealment — same mutations as Phase 1's conceal_container,
    //    recorded under the Phase 2 case id (no capture arm this lane)
    let style_result = win32::set_window_long(
        container,
        GWL_EXSTYLE_IDX,
        win32::window_long(container, GWL_EXSTYLE_IDX) | WS_EX_TOOLWINDOW,
    );
    // The runner can re-raise its container asynchronously after a
    // park (observed across runs: the z-order race resolves
    // differently depending on child-side timing). Verify-and-
    // repark: hit-test the container's own screen center — a point
    // the dock provably covers once `fully_covered` holds — while
    // the plugin's own root answers, park again and re-check.
    // Deliberately NO `ShowWindow` here: `SW_SHOW` activates the
    // window and re-raises it in z-order, undoing `HWND_BOTTOM`
    // (observed: dock-center hits resolving to the editor child and
    // real clicks landing on the container instead of the dock).
    // The container is already visible from the pre-concealment
    // check above, and `HWND_BOTTOM`/`SWP_NOACTIVATE` never hide it.
    let mut park_attempts: Vec<serde_json::Value> = Vec::new();
    for attempt in 0..8u32 {
        // Drop topmost-band membership before the bottom insert —
        // `HWND_BOTTOM` only reaches the bottom of the band the
        // window already occupies, so a stray `WS_EX_TOPMOST` would
        // pin the container above the dock forever.
        let _ = win32::set_window_pos(
            container,
            0,
            0,
            0,
            0,
            win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            win32::HWND_NOTOPMOST,
        );
        let park = park_behind_dock(container, &dock);
        settle(300);
        // Probe point recomputed each attempt: the container moves
        // during the park, and a stale point can sit outside the
        // dock-covered region entirely (observed: a rect sampled at
        // the known-clear position hit an unrelated Chromium
        // window, vacuously "passing" the concealment check).
        let probe = win32::window_rect(container).ok().map(|r| rect_center(&r));
        let hit = probe.and_then(|(x, y)| {
            win32::window_at_point(x, y).map(|(h, class, _)| {
                let root = win32::root_ancestor(h);
                json!({
                    "hwnd": h,
                    "class": class,
                    "point": [x, y],
                    "root": root,
                    "root_is_container": root == container,
                })
            })
        });
        let plugin_on_top = hit
            .as_ref()
            .and_then(|v| v["root_is_container"].as_bool())
            .unwrap_or(false);
        park_attempts.push(json!({
            "attempt": attempt,
            "park_result": format!("{park:?}"),
            "probe": "container_center",
            "hit": hit,
        }));
        if !plugin_on_top {
            break;
        }
    }
    // Re-assert dock topmost immediately before the hit-test read —
    // the dock holds HWND_TOPMOST for the lane's duration, but
    // another topmost-band window (observed: a Chromium surface) can
    // sit above it; re-inserting puts the dock back at the band top.
    let _ = win32::set_window_pos(
        dock.hwnd(),
        0,
        0,
        0,
        0,
        win32::SWP_NOMOVE | win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        u64::MAX, // HWND_TOPMOST
    );
    settle(200);
    let after = exposure_facts(container);
    let coverage = coverage_facts(container, &dock);
    let dock_facts = json!({
        "is_window": win32::is_window(dock.hwnd()),
        "is_visible": win32::is_visible(dock.hwnd()),
        "exstyle": win32::window_long(dock.hwnd(), GWL_EXSTYLE_IDX),
        "topmost": win32::window_long(dock.hwnd(), GWL_EXSTYLE_IDX) & WS_EX_TOPMOST != 0,
        "rect": win32::window_rect(dock.hwnd()).ok().map(|r| [r.left, r.top, r.right, r.bottom]),
        "container_exstyle": win32::window_long(container, GWL_EXSTYLE_IDX),
        "container_topmost": win32::window_long(container, GWL_EXSTYLE_IDX) & WS_EX_TOPMOST != 0,
    });
    let dock_center = win32::client_screen_rect(dock.hwnd())
        .ok()
        .map(|r| rect_center(&r));
    let at_dock = dock_center.and_then(|(x, y)| {
        win32::window_at_point(x, y).map(|(h, class, _)| {
            let root = win32::root_ancestor(h);
            json!({"hwnd": h, "class": class, "point": [x, y], "root": root, "root_is_container": root == container})
        })
    });
    let at_container = win32::window_rect(container)
        .ok()
        .map(|r| rect_center(&r))
        .and_then(|(x, y)| {
        win32::window_at_point(x, y).map(|(h, class, _)| {
            let root = win32::root_ancestor(h);
            json!({"hwnd": h, "class": class, "point": [x, y], "root": root, "root_is_container": root == container})
        })
    });
    let fully = coverage["fully_covered"].as_bool().unwrap_or(false);
    // The concealment claim is "no plugin window is the hit target"
    // — the covering surface may be the dock or any other window
    // above it; what must never answer is the container's own tree
    // (the editor child included, via its GA_ROOT). The authoritative
    // probe is the container center: inside both rects whenever
    // `fully_covered` holds.
    let hit_is_plugin = at_container
        .as_ref()
        .and_then(|v| v["root_is_container"].as_bool())
        .unwrap_or(false);
    rec.row_json(
        "C2.0",
        "concealment",
        "Required",
        if style_result.is_ok() && fully && !hit_is_plugin {
            "Pass"
        } else {
            "Fail"
        },
        Some("Attached"),
        json!({
            "style_result": format!("{style_result:?}"),
            "exposure": {
                "visible": after.visible,
                "iconic": after.iconic,
                "exstyle_toolwindow": after.exstyle_toolwindow,
                "on_screen": after.on_screen,
                "owner_hwnd": after.owner_hwnd,
            },
            "coverage": coverage,
            "dock": dock_facts,
            "park_attempts": park_attempts,
            "window_at_dock_center": at_dock,
            "window_at_container_center": at_container,
        }),
        "dock-occlusion concealment established — hit-testing at the container's own screen center (inside both rects once fully covered) resolves away from the plugin's window tree, so real OS pointer input cannot reach the plugin HWND by construction",
    );

    // -- lane context ----------------------------------------------------
    let mut ctx = Ctx {
        rec,
        dock,
        host,
        handle,
        container,
        editor,
        runner_pid,
        editor_tid: win32::window_thread_id(editor),
        child_log,
    };

    case_c2_1_wire(&mut ctx);
    case_c2_3_keyboard(&mut ctx);
    if !case_c2_2_mouse(&mut ctx) {
        // Do not send more gestures if a button may have remained held.
        for (case, sub) in [
            ("C2.2", "remaining-pointer-arms"),
            ("C2.7", "all"),
            ("C2.4", "all"),
            ("C2.1", "remaining-stale-arm"),
            ("C2.5", "all"),
            ("C2.6", "all"),
        ] {
            ctx.row(case,sub,"Required","NotRun",None,
                json!({"reason":"C2.2 basic click or drag failed; rerun after fixing the first failure"}),
                "Phase 2 stop condition");
        }
        teardown(&mut ctx.host, ctx.handle, &mut ctx.rec);
        ctx.rec.row_json(
            "lane",
            "aborted",
            "Required",
            "Fail",
            None,
            json!({"routing":ctx.dock.finish()?}),
            "C2.2 replay failure",
        );
        return Ok(1);
    }
    case_c2_2_pointer(&mut ctx);
    case_c2_7_focus(&mut ctx);
    // Popup runs after every other GUI-dependent case: a transport-
    // level failure on this verb can kill the runner child, and the
    // stale-input case still yields defined rejections on a dead
    // handle — evidence order preserves the most signal first.
    case_c2_4_popup(&mut ctx);
    case_c2_1_stale(&mut ctx);
    case_c2_5_ime(&mut ctx);
    case_c2_6_a11y(&mut ctx);

    let diag = ctx.child_diag_json();
    ctx.rec.row_json(
        "child-diagnostics",
        "stderr-tail",
        "Required",
        "Pass",
        None,
        json!({"diagnostics": diag}),
        "runner child diagnostics record at lane end — stderr tail + lifecycle phase behind any transport-level (Err(Ipc)) case failure",
    );

    teardown(&mut ctx.host, ctx.handle, &mut ctx.rec);
    ctx.rec.row_json(
        "lane",
        "complete",
        "Required",
        "Pass",
        None,
        json!({
            "routing": ctx.dock.finish()?,
            "cases": ["C2.0", "C2.1", "C2.2", "C2.3", "C2.4", "C2.5", "C2.6", "C2.7"],
            "child_input_log": ctx.child_log.display().to_string(),
        }),
        "input-delivery slice finished (Phase 2 keyboard/focus/popup + Phase 3 wire pointer) — verdicts are per-case rows; unverified scope declared per row",
    );
    Ok(0)
}
