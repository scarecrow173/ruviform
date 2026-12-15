//! Scope: bounded Win32 fixture focus arbitration and explicit popup controls.
#![expect(unsafe_code)]
use super::{
    super::session_id_json, Check, DeviceArm, EndpointBounds, Event, Input, Live, Path, PluginHost,
    Recorder, Surface, TIME, WINDOW_TITLE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP,
    align_source, json, open_surface, qpc, receipt, refresh, require, settle, title, token_json,
    win32,
};
use crate::c2_poc::Dock;
use ruviform_plugin_core::{GuiFocusTarget, GuiPopupKind};
use ruviform_plugin_host::HostCommand;
use std::{
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::SetWindowTextW;

fn wait_host(
    aux: &Dock,
    surface: &mut Surface,
    msg: u32,
    not_before: i64,
) -> Result<Event, String> {
    let timeout = Instant::now() + TIME;
    loop {
        require(
            win32::pump_messages() && aux.hwnd() != 0,
            "host control closed",
        )?;
        {
            let mut input = aux.shared.manual.borrow_mut();
            let input = input.as_mut().ok_or("host control input not armed")?;
            require(
                !input.rejected,
                "wrong focus or non-hardware input into host control",
            )?;
            if !input.queue.is_empty() {
                let event = input.queue.remove(0);
                if event.msg == msg {
                    require(event.qpc >= not_before, "premature host control input")?;
                    return Ok(event);
                }
                require(
                    event.msg == super::WM_MOUSEMOVE,
                    "unexpected host control event",
                )?;
            }
        }
        if Instant::now() >= timeout {
            return Err("host control timed out".into());
        }
        refresh(surface)?;
        thread::sleep(Duration::from_millis(12));
    }
}

fn host_focus(check: &mut Check<'_>, aux: &Dock) -> Result<(), String> {
    let text = format!("{WINDOW_TITLE} HOST CONTROL - click here and tap D");
    let text = text.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: this process owns the auxiliary fixture window. The pointer
    // references the live NUL-terminated caption for the synchronous call.
    require(
        unsafe { SetWindowTextW(aux.hwnd() as usize as _, text.as_ptr()) } != 0,
        "host control caption",
    )?;
    title(check.surface, "Focus: click HOST CONTROL and tap D once")?;
    aux.shared.manual.replace(Some(Input::default()));
    let begin = qpc()?;
    let down = wait_host(aux, check.surface, WM_LBUTTONDOWN, begin)?;
    let up = wait_host(aux, check.surface, WM_LBUTTONUP, down.qpc + 1)?;
    check
        .host
        .execute(HostCommand::SetGuiFocusTarget {
            handle: check.live.handle,
            target: GuiFocusTarget::HostWindow,
        })
        .map_err(|e| format!("host focus intent: {e:?}"))?;
    let key = wait_host(aux, check.surface, WM_KEYDOWN, up.qpc + 1)?;
    let end = wait_host(aux, check.surface, WM_KEYUP, key.qpc + 1)?;
    require(
        win32::foreground_window() == aux.hwnd() && win32::get_focus() == aux.hwnd(),
        "host control did not receive real foreground/focus",
    )?;
    let child_title = win32::window_text(check.live.editor);
    require(
        child_title.contains("f:0") && !child_title.contains(":0044:"),
        "child failed to acknowledge focus return or leaked the host D",
    )?;
    let (t, hint, seen) = receipt(
        check.surface,
        check.live,
        qpc()?,
        check.token.event,
        check.token.kind,
    )?;
    require(
        t.generation == check.token.generation && t.seq > check.token.seq && hint == check.hint,
        "host-only key changed the visible plugin event",
    )?;
    check.rec.row_json("VST3","host-focus","Required","Pass",Some("Attached"),
        json!({"pid":check.live.pid,"foreground":win32::foreground_window(),"focus":win32::get_focus(),
            "host_hwnd":aux.hwnd(),"hardware_qpc":[down.qpc,up.qpc,key.qpc,end.qpc],
            "child_focus_off":true,"child_key_absent":true,"wgc":token_json(t),"display":seen}),
        "real host-only focus and key observed; no child key relay");
    check.token = t;
    Ok(())
}

fn popup(check: &mut Check<'_>) -> Result<(), String> {
    // The fixture dialog is created at (0,0). Keep that region free of the
    // always-on-top test Dock while preserving the source's concealment.
    let dock = check.surface.dock.hwnd();
    win32::set_window_pos(
        dock,
        256,
        60,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE | win32::SWP_NOZORDER,
        0,
    )?;
    align_source(check.surface, check.live)?;
    title(check.surface, "Observing fixture popups; do not interact")?;
    let mut rows = Vec::new();
    for (kind, prefix, token) in [
        (GuiPopupKind::Dialog, "rvf-test-editor-popup-", "po:"),
        (GuiPopupKind::ChildWindow, "rvf-test-editor-child-", "co:"),
    ] {
        let handle = check.live.handle;
        check
            .host
            .execute(HostCommand::SetGuiPopup {
                handle,
                kind,
                open: true,
            })
            .map_err(|e| format!("popup open: {e:?}"))?;
        settle(120);
        let dialog = kind == GuiPopupKind::Dialog;
        let scope = if dialog {
            win32::enum_windows()
        } else {
            win32::enum_children(check.live.editor)
        };
        let matches = scope
            .into_iter()
            .filter(|&w| {
                win32::window_pid(w) == check.live.pid && win32::window_text(w).starts_with(prefix)
            })
            .collect::<Vec<_>>();
        let [hwnd] = matches.as_slice() else {
            return Err("fixture popup absent or ambiguous".into());
        };
        let hwnd = *hwnd;
        let child_title = win32::window_text(check.live.editor);
        let style = win32::window_long(hwnd, -16);
        let related = win32::window_long(hwnd, -8) as u64;
        let direct_visible = if dialog {
            let r = win32::client_screen_rect(hwnd)?;
            win32::window_at_point(r.left + r.width() / 2, r.top + r.height() / 2)
                .is_some_and(|hit| hit.0 == hwnd)
        } else {
            false
        };
        require(
            win32::is_visible(hwnd)
                && child_title.contains(token)
                && if dialog {
                    style & 0x8000_0000 != 0 && related == check.live.container && direct_visible
                } else {
                    style & 0x4000_0000 != 0 && related == check.live.editor
                },
            "fixture popup class, ownership or visibility mismatch",
        )?;
        let pixels = if dialog {
            let capture = crate::c2_poc::screen_capture_client(hwnd)?;
            let fraction = crate::c2_poc::green_fraction(&capture);
            require(fraction > 0.4, "top-level popup pixels not seen")?;
            Some(fraction)
        } else {
            None
        };
        check
            .host
            .execute(HostCommand::SetGuiPopup {
                handle,
                kind,
                open: false,
            })
            .map_err(|e| format!("popup close: {e:?}"))?;
        settle(80);
        let close_title = win32::window_text(check.live.editor);
        require(
            !win32::is_window(hwnd) && close_title.contains(if dialog { "pc:" } else { "cc:" }),
            "popup did not destroy the expected window",
        )?;
        rows.push(json!({"kind":if dialog {"dialog"} else {"child-window"},
            "hwnd":hwnd,"owner":related,"observed_pid":check.live.pid,
            "center_hit":direct_visible,"screen_green":pixels,"destroyed":true}));
    }
    let (t, _, seen) = receipt(
        check.surface,
        check.live,
        qpc()?,
        check.token.event,
        check.token.kind,
    )?;
    check.rec.row_json("VST3","popup-controls","Required","Pass",Some("Attached"),
        json!({"pid":check.live.pid,"container":check.live.container,"editor":check.live.editor,
            "trigger":"explicit-fixture-command","popups":rows,"wgc":token_json(t),"display":seen}),
        "real Dialog and ChildWindow lifetime; not a physical popup gesture or a modal/menu verdict");
    check.token = t;
    Ok(())
}

fn trial(check: &mut Check<'_>) -> Result<(), String> {
    let aux = Dock::create(920, 80, 300, 180)?;
    host_focus(check, &aux)?;
    let hwnd = aux.hwnd();
    drop(aux);
    require(!win32::is_window(hwnd), "auxiliary host window survived")?;
    check
        .surface
        .dock
        .shared
        .manual
        .replace(Some(Input::default()));
    check.step(
        "Focus: left DOWN on Dock, wait for RELEASE",
        WM_LBUTTONDOWN,
        false,
        None,
    )?;
    check.step("Focus: RELEASE", WM_LBUTTONUP, false, None)?;
    check
        .host
        .execute(HostCommand::SetGuiFocusTarget {
            handle: check.live.handle,
            target: GuiFocusTarget::Editor,
        })
        .map_err(|e| format!("editor focus intent: {e:?}"))?;
    require(
        win32::foreground_window() == check.surface.dock.hwnd(),
        "focus stolen from the Dock",
    )?;
    let child = win32::gui_thread_info(win32::window_thread_id(check.live.editor))
        .ok_or("child GUI thread")?;
    require(
        child.hwnd_focus == check.live.editor
            && win32::window_text(check.live.editor).contains("f:1"),
        "editor focus intent missing on child thread",
    )?;
    let d = check.step("Focus: tap D once on the Dock", WM_KEYDOWN, true, None)?;
    check.step("Checking D release", WM_KEYUP, true, Some(d))?;
    check.surface.dock.shared.manual.take();
    require(
        win32::window_text(check.live.editor).contains("kd:0064:0044:0000,ku:0064:0044:0000"),
        "D was not routed back after focus return",
    )?;
    check.rec.row_json("VST3","dock-focus","Required","Pass",Some("Attached"),
        json!({"pid":check.live.pid,"dock":check.surface.dock.hwnd(),"editor":check.live.editor,
            "foreground":win32::foreground_window(),"child_focus":child.hwnd_focus,"aux_gone":true}),
        "real physical focus returned to the Dock, then test wire focused the intended child editor");
    popup(check)?;
    require(!check.audio.is_finished(), "audio worker exited early")?;
    settle(250);
    Ok(())
}

pub(super) fn exercise(
    host: &mut PluginHost,
    live: &mut Live,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    require(
        host.negotiated_gui_capabilities(live.handle)
            .is_ok_and(|m| m & 0x11 == 1),
        "focus controls require a Floating-only fixture",
    )?;
    let mut surface = open_surface(live)?;
    title(&surface, "Focus and popup controls: wait for instructions")?;
    let endpoint = host
        .prepare_endpoint(
            live.handle,
            EndpointBounds {
                max_frames: super::BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("same-instance endpoint unavailable: {e:?}"))?;
    let audio = DeviceArm::start(endpoint, None, 60, out.join("audio.jsonl"))?;
    let did = (|| {
        let (t, hint, seen) = receipt(&mut surface, live, qpc()?, 0, 0)?;
        rec.row_json("VST3","focus-start","Required","Pass",Some("Attached"),
           json!({"pid":live.pid,"session":session_id_json(live.id),"wgc":token_json(t),"display":seen}),
           "one dedicated VST3 instance, composited test surface");
        let mut check = Check {
            host,
            live,
            surface: &mut surface,
            audio: &audio,
            rec,
            token: t,
            hint,
            op: 0,
            child_log: out.join("child-input.jsonl"),
        };
        trial(&mut check)
    })();
    audio.cancel();
    let samples = audio.stop();
    let closed = if surface.dock.hwnd() != 0 {
        surface.close_window()
    } else {
        Ok(())
    };
    let (endpoint, _, report) = samples?;
    drop(endpoint);
    rec.row_json(
        "VST3",
        "wasapi",
        "Required",
        "NotRun",
        Some("Attached"),
        report,
        "raw callback receipts audited independently; no device xrun claim",
    );
    did?;
    closed
}
