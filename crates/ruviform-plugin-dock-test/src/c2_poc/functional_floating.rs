//! Direct Floating positive control, never a Docked capability.
use super::{
    super::session_id_json, DeviceArm, EndpointBounds, L1EditorOps, Live, Path, PluginHost,
    Recorder, TIME, Token, Value, inject_button, inject_window_down, json, marker, qpc,
    read_child_rows, require, settle, token_json, win32,
};
use crate::c2_poc::capture::WgcCapture;
use crate::ospix::{ScreenRect, capture_screen_rect};
use std::{
    ffi::OsStr,
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Input::{IMDT_MOUSE, IMO_INJECTED};

fn roi(editor: u64, pid: u32, class: &str) -> Result<ScreenRect, String> {
    let r = win32::client_screen_rect(editor)?;
    let root = win32::root_ancestor(editor);
    require(
        root != editor
            && win32::window_pid(editor) == pid
            && win32::window_pid(root) == pid
            && win32::is_visible(editor)
            && !win32::is_iconic(root)
            && win32::dpi_for_window(editor) == 96
            && r.width() == 704
            && r.height() == 512,
        "not the expected direct Floating editor",
    )?;
    for (x, y) in [(8, 8), (184, 8), (8, 88), (184, 88), (96, 48)] {
        require(
            win32::window_at_point(r.left + x, r.top + y).is_some_and(|(w, c, title)| {
                w == editor && c == class && title.starts_with("rvf-test-editor-attach-")
            }),
            "direct fixture pixels are occluded or foreign",
        )?;
    }
    Ok(ScreenRect {
        left: r.left,
        top: r.top,
        width: 192,
        height: 96,
    })
}

pub(super) fn observe(editor: &OsStr, pid: &OsStr) -> Result<(), String> {
    observe_for(editor, pid, crate::c2_poc::EDITOR_CLASS)
}

pub(super) fn observe_for(editor: &OsStr, pid: &OsStr, class: &str) -> Result<(), String> {
    let editor = editor
        .to_string_lossy()
        .parse::<u64>()
        .map_err(|_| "fixture editor argument")?;
    let pid = pid
        .to_string_lossy()
        .parse::<u32>()
        .map_err(|_| "fixture pid argument")?;
    require(pid != std::process::id(), "observer must be independent")?;
    let r = roi(editor, pid, class)?;
    let shot = capture_screen_rect(r)?;
    let after = roi(editor, pid, class)?;
    require(
        (r.left, r.top) == (after.left, after.top),
        "direct ROI moved during observation",
    )?;
    let token = marker::read(&shot.rgba, 192 * 4, pid, &mut (8, 8))
        .ok_or("no direct fixture token on desktop")?;
    require(u64::from(token.child) == editor, "foreign token on desktop")?;
    println!(
        "{}",
        json!({"pid":std::process::id(),"source":"independent-floating-pixels",
        "token":token_json(token),"observed_qpc":qpc()?})
    );
    Ok(())
}

fn display_for(editor: u64, pid: u32, t: Token) -> Result<Value, String> {
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .args(["--observe-floating", &editor.to_string(), &pid.to_string()])
        .creation_flags(0x0800_0000)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                require(status.success(), "direct observer failed")?;
                break;
            }
            Ok(None) if Instant::now() < limit => thread::sleep(Duration::from_millis(12)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("owned direct observer timed out".into());
            }
        }
    }
    let mut bytes = Vec::new();
    child
        .stdout
        .take()
        .ok_or("observer stdout")?
        .take(4096)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let token = &v["token"];
    // A live Floating HWND can repaint between WGC and screen sampling.
    // Bind the same event/attachment and require a nonolder screen paint.
    require(
        v["pid"] == child.id()
            && v["source"] == "independent-floating-pixels"
            && token["child"] == t.child
            && token["generation"] == t.generation
            && token["seq"].as_u64().is_some_and(|x| x >= u64::from(t.seq))
            && token["event"] == t.event
            && token["kind"] == t.kind
            && token["qpc"].as_i64().is_some_and(|x| {
                x >= t.qpc && v["observed_qpc"].as_i64().is_some_and(|seen| seen >= x)
            }),
        "WGC and live Floating screen disagree on the attachment or event",
    )?;
    Ok(v)
}

fn frame(cap: &WgcCapture, live: &Live, after: i64, event: u32) -> Result<(Token, Value), String> {
    frame_for(
        cap,
        (
            live.pid,
            live.container,
            live.editor,
            crate::c2_poc::EDITOR_CLASS,
        ),
        after,
        event,
    )
}

pub(super) fn frame_for(
    cap: &WgcCapture,
    (pid, container, editor, class): (u32, u64, u64, &str),
    after: i64,
    event: u32,
) -> Result<(Token, Value), String> {
    let deadline = Instant::now() + TIME;
    while Instant::now() < deadline {
        require(
            win32::editor_named(container, pid, class) == Some(editor),
            "direct fixture disappeared",
        )?;
        if let Some(f) = cap.sink().latest()
            && let Some(t) = marker::read(&f.bgra, f.width as usize * 4, pid, &mut (8, 8))
            && t.qpc >= after
        {
            require(t.event <= event, "premature or duplicate direct input")?;
            if t.event == event {
                require(
                    u64::from(t.child) == editor && t.kind == if event == 0 { 0 } else { 3 },
                    "direct optical token differs",
                )?;
                return display_for(editor, pid, t).map(|v| (t, v));
            }
        }
        thread::sleep(Duration::from_millis(12));
    }
    Err("no direct Floating visual receipt".into())
}

fn injected(log: &Path, live: &Live, wm: &str, after: i64) -> Result<Value, String> {
    let limit = Instant::now() + TIME;
    while Instant::now() < limit {
        let rows = read_child_rows(log)?;
        for r in rows {
            if r["msg_id"] == wm && r["hwnd"] == live.editor {
                require(
                    r["hardware"] == false
                        && r["origin_id"] == IMO_INJECTED
                        && r["device_type"] == IMDT_MOUSE
                        && r["foreground"] == live.container
                        && r["root"] == live.container
                        && r["qpc"].as_i64().is_some_and(|x| x >= after),
                    "direct pointer receipt was not SendInput-injected mouse input, or was stale or off-focus",
                )?;
                return Ok(r);
            }
        }
        thread::sleep(Duration::from_millis(12));
    }
    Err("no injected pointer event at direct fixture".into())
}

pub(super) fn exercise(
    host: &mut PluginHost,
    live: &mut Live,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    let handle = live.handle;
    require(
        host.negotiated_gui_capabilities(handle)
            .is_ok_and(|m| m & 0x11 == 1),
        "wrong Floating capability",
    )?;
    let mut size = super::super::editor_size();
    (size.width, size.height) = (704.0, 512.0);
    live.current()?
        .set_size(&mut L1EditorOps::new(host, handle), size)
        .map_err(|e| format!("Floating resize: {e:?}"))?;
    win32::set_window_pos(
        live.container,
        64,
        100,
        0,
        0,
        win32::SWP_NOACTIVATE | win32::SWP_NOSIZE,
        0,
    )?;
    win32::redraw_window(live.container);
    let cap = WgcCapture::start(live.container)?;
    let endpoint = host
        .prepare_endpoint(
            handle,
            EndpointBounds {
                max_frames: super::BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("Floating endpoint: {e:?}"))?;
    let audio = DeviceArm::start(endpoint, None, 60, out.join("audio.jsonl"))?;
    let observed = (|| {
        let (t, v) = frame(&cap, live, qpc()?, 0)?;
        rec.row_json("VST3","floating-start","Required","Pass",Some("Attached"),
            json!({"pid":live.pid,"editor":live.editor,"container":live.container,
                "editor_size":[704,512],"session":session_id_json(live.id),"wgc":token_json(t),"display":v}),
            "directly visible Floating child; no host display compositor or input relay; OS input is SendInput-injected");
        let log = out.join("child-input.jsonl");
        for (n, wm, instruction) in [
            (
                1,
                "0x0201",
                "FLOATING: inject LEFT DOWN near right quarter; hold",
            ),
            (2, "0x0202", "FLOATING: inject LEFT release"),
        ] {
            let start = qpc()?;
            eprintln!("{instruction}");
            if wm == "0x0201" {
                let editor = win32::client_rect(live.editor)?;
                inject_window_down(
                    live.editor,
                    (editor.width() * 3 / 4, editor.height() / 2),
                    win32::MouseButton::Left,
                )?;
            } else {
                inject_button(win32::MouseButton::Left, false)?;
            }
            let event = injected(&log, live, wm, start)?;
            let (wgc, screen) = frame(&cap, live, event["qpc"].as_i64().ok_or("event clock")?, n)?;
            require(
                wgc.generation == t.generation && wgc.seq > t.seq,
                "direct attachment changed",
            )?;
            rec.row_json(
                "VST3",
                if n == 1 {
                    "floating-down"
                } else {
                    "floating-up"
                },
                "Required",
                "Pass",
                Some("Attached"),
                json!({"pid":live.pid,"event":event,"wgc":token_json(wgc),"display":screen,
                    "relay":false,"route":"floating-direct"}),
                instruction,
            );
        }
        require(!audio.is_finished(), "audio stopped too soon")?;
        settle(250);
        Ok::<(), String>(())
    })();
    audio.cancel();
    let samples = audio.stop();
    let capture_stop = cap.stop();
    let (end, _, s) = samples?;
    drop(end);
    rec.row_json(
        "VST3",
        "wasapi",
        "Required",
        "NotRun",
        Some("Attached"),
        s,
        "same direct fixture WASAPI; device xrun is not measured",
    );
    observed?;
    capture_stop
}
