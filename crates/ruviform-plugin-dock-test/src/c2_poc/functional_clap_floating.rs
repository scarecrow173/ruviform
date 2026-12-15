//! Same real CLAP ABI as the dock fixture, with *no* host dock or relay.
use super::{
    BLOCK_FRAMES_U32, CLASS, DeviceArm, Editor, EndpointBounds, HostCommand, Path, Recorder, TIME,
    Trial, Value, capture, inject_button, inject_window_down, json, qpc, read_child_rows, require,
    row, settle, token_json, win32, wire,
};
use crate::c2_poc::capture::WgcCapture;
use ruviform_plugin_core::GuiSize;
use ruviform_plugin_host::EndpointDetachStatus;
use std::{
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::{IMDT_MOUSE, IMO_INJECTED};

fn pointer(
    path: &Path,
    pid: u32,
    editor: &Editor,
    after: i64,
    msg: u32,
    n: u32,
) -> Result<Value, String> {
    let timeout = Instant::now() + TIME;
    while Instant::now() < timeout {
        let rows = read_child_rows(path)?;
        if let Some(raw) = rows.get(n as usize - 1) {
            require(
                rows.len() == n as usize
                    && raw["event"] == n
                    && raw["msg"] == msg
                    && raw["hardware"] == false
                    && raw["origin_id"] == IMO_INJECTED
                    && raw["device_type"] == IMDT_MOUSE
                    && raw["pid"] == pid
                    && raw["hwnd"] == editor.editor
                    && raw["root"] == editor.container
                    && raw["foreground"] == editor.container
                    && raw["wp"] == u32::from(msg == 0x0201)
                    && raw["qpc"].as_i64().is_some_and(|ts| ts >= after),
                "not exactly one direct injected CLAP pointer operation",
            )?;
            let lp = u32::try_from(raw["lp"].as_u64().ok_or("direct pointer coordinates")?)
                .map_err(|e| e.to_string())?;
            let (x, y) = (lp & 0xffff, lp >> 16);
            require(
                (192..704).contains(&x) && (96..512).contains(&y),
                "click outside the requested visible CLAP region",
            )?;
            let r = win32::client_screen_rect(editor.editor)?;
            require(
                win32::window_at_point(
                    r.left + i32::try_from(x).unwrap_or_default(),
                    r.top + i32::try_from(y).unwrap_or_default(),
                )
                .is_some_and(|w| w.0 == editor.editor),
                "direct CLAP pointer area is occluded",
            )?;
            return Ok(raw.clone());
        }
        thread::sleep(Duration::from_millis(12));
    }
    Err("direct CLAP pointer not observed from the SendInput driver".into())
}

pub(super) fn exercise(
    trial: &mut Trial,
    editor: &Editor,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    let handle = trial.handle;
    require(
        trial
            .host
            .negotiated_gui_capabilities(handle)
            .is_ok_and(|m| {
                m & (wire::WIRE_CAPABILITY_GUI_FLOATING | wire::WIRE_CAPABILITY_GUI_DOCKED)
                    == wire::WIRE_CAPABILITY_GUI_FLOATING
            }),
        "unexpected CLAP GUI capability",
    )?;
    trial.exec(HostCommand::SetGuiSize {
        handle,
        size: GuiSize {
            width: 704.0,
            height: 512.0,
        },
    })?;
    win32::set_window_pos(
        editor.container,
        64,
        100,
        0,
        0,
        win32::SWP_NOACTIVATE | win32::SWP_NOSIZE,
        0,
    )?;
    win32::redraw_window(editor.container);
    let cap = WgcCapture::start(editor.container)?;
    let ep = trial
        .host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| e.to_string())?;
    let detach = ep
        .detach_token()
        .ok_or("missing Floating CLAP detach receipt")?;
    let audio = DeviceArm::start(ep, None, 60, out.join("audio.jsonl"))?;
    let observed = (|| {
        let frame = |after, event| {
            super::super::floating::frame_for(
                &cap,
                (trial.pid, editor.container, editor.editor, CLASS),
                after,
                event,
            )
        };
        let (first, visible) = frame(qpc()?, 0)?;
        row(
            rec,
            "floating-start",
            "Pass",
            json!({"pid":trial.pid,"container":editor.container,"editor":editor.editor,
            "size":[704,512],"wgc":token_json(first),"display":visible,"relay":false,
            "handle":[handle.slot(),handle.generation()]}),
        );
        let mut last = first;
        for (step, wm, event, prompt) in [
            (
                "floating-down",
                0x0201,
                1,
                "CLAP Floating: inject LEFT DOWN near right quarter; hold",
            ),
            (
                "floating-up",
                0x0202,
                2,
                "CLAP Floating: inject LEFT release",
            ),
        ] {
            let start = qpc()?;
            eprintln!("{prompt}");
            if wm == 0x0201 {
                let size = win32::client_rect(editor.editor)?;
                inject_window_down(
                    editor.editor,
                    (size.width() * 3 / 4, size.height() / 2),
                    win32::MouseButton::Left,
                )?;
            } else {
                inject_button(win32::MouseButton::Left, false)?;
            }
            let raw = pointer(
                &out.join("child-input.jsonl"),
                trial.pid,
                editor,
                start,
                wm,
                event,
            )?;
            let (token, seen) = frame(raw["qpc"].as_i64().ok_or("child QPC")?, event)?;
            require(
                token.generation == first.generation
                    && token.seq > last.seq
                    && token.qpc > last.qpc
                    && raw["generation"] == token.generation
                    && !audio.is_finished(),
                "wrong Floating generation, sequence, or audio span",
            )?;
            row(
                rec,
                step,
                "Pass",
                json!({"pid":trial.pid,"child":raw,"wgc":token_json(token),
                "display":seen,"relay":false,"route":"floating-direct"}),
            );
            last = token;
        }
        settle(250);
        require(!audio.is_finished(), "Floating audio ended early")
    })();
    audio.cancel();
    let report = audio.stop();
    let closed = cap.stop();
    let closed_gui = trial.close(editor);
    let (endpoint, _, mut stats) = report?;
    drop(endpoint);
    let returned =
        trial.host.finalize_endpoint_detach_receipt(detach).status == EndpointDetachStatus::Success;
    stats["owner_pid"] = json!(trial.pid);
    stats["owner_handle"] = json!([handle.slot(), handle.generation()]);
    row(rec, "wasapi", "NotRun", stats);
    closed?;
    closed_gui?;
    capture::ensure_clean()?;
    require(returned, "Floating CLAP endpoint not returned")?;
    row(
        rec,
        "floating-teardown",
        "Pass",
        json!({"endpoint_returned":true,"capture_joined":true,"gui_closed":true,
        "dock_created":false}),
    );
    observed
}
