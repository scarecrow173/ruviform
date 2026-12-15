//! C1.4 CLAP original-window/shell observation. No global inventory, UIA,
//! screen recording, injected input, performance gate, or product promotion.
#![expect(unsafe_code)]
use super::{
    CLASS, ClapLibrary, RUNNER, Surface, TIMEOUT, Trial, capture, controls, sha256_hex, win32, wire,
};
use crate::c2_poc::{
    Dock, GWL_EXSTYLE_IDX, GuiSize, HostCommand, HostReply, OutOfProcessIsolation,
    OutOfProcessSpec, PluginHost, Recorder, WS_EX_TOOLWINDOW, WgcCapture, captured_to_pixel,
    color_fraction, coverage_facts, exposure_facts, park_behind_dock, poll_until,
    pollution_predicted, settle,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, IsTerminal},
    path::Path,
    sync::{atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::POINT,
    Graphics::Gdi::{GetDC, GetPixel, ReleaseDC},
    UI::{
        HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
        WindowsAndMessaging::{SetWindowTextW, WindowFromPoint},
    },
};

const CONTROL: &str = "VISIBLE VISIBLE";
const HIDDEN: &str = "ABSENT ABSENT";

fn check(ok: bool, why: &str) -> Result<(), String> {
    if ok { Ok(()) } else { Err(why.into()) }
}

fn row(rec: &mut Recorder, sub: &str, metrics: Value) {
    rec.row_json(
        "C1.4",
        sub,
        "Required",
        "Pass",
        None,
        metrics,
        "CLAP fixture exposure; shell is operator-observed",
    );
}

fn owned(trial: &Trial, editor: &Surface) -> bool {
    win32::window_pid(editor.container) == trial.pid
        && win32::window_pid(editor.editor) == trial.pid
        && win32::root_ancestor(editor.editor) == editor.container
        && win32::editor_named(editor.container, trial.pid, CLASS) == Some(editor.editor)
}

fn caption(trial: &Trial, ed: &Surface, text: &str) -> Result<(), String> {
    check(owned(trial, ed), "foreign CLAP container")?;
    let wide = text.encode_utf16().chain([0]).collect::<Vec<_>>();
    // SAFETY: owned dedicated test top-level (verified PID and child class);
    // wide points to a NUL-terminated allocation until the call returns.
    let ok = unsafe { SetWindowTextW(ed.container as usize as _, wide.as_ptr()) } != 0;
    check(
        ok && win32::window_text(ed.container) == text,
        "cannot label fixture",
    )
}

// No foreign text/images are read. Only one color at each owned sample
// point; no images persisted, and hit-test is repeated after the sample.
fn blue_points(hwnd: u64, painted: u64) -> Result<u8, String> {
    let rect = win32::client_screen_rect(hwnd)?;
    let w = rect.width();
    let h = rect.height();
    check(w >= 256 && h >= 192, "invalid fixture dimensions")?;
    let mut count = 0;
    for (x, y) in [
        (32, 32),
        (w / 2, h / 3),
        (w - 32, 32),
        (32, h - 32),
        (w - 32, h - 32),
    ] {
        let p = POINT {
            x: rect.left + x,
            y: rect.top + y,
        };
        // SAFETY: screen coordinates; compare HWND only, no title lookup.
        let is_paint = || unsafe { WindowFromPoint(p) as usize as u64 == painted };
        check(is_paint(), "foreign occlusion at owned probe")?;
        // SAFETY: read one pixel from the checked point. Always free the DC.
        let pix = unsafe {
            let dc = GetDC(std::ptr::null_mut());
            if dc.is_null() {
                return Err("screen DC unavailable".into());
            }
            let color = GetPixel(dc, p.x, p.y);
            ReleaseDC(std::ptr::null_mut(), dc);
            color
        };
        check(is_paint() && pix != u32::MAX, "unstable owned sample")?;
        let b = pix.to_le_bytes();
        count += u8::from(controls::blue(
            i32::from(b[0]),
            i32::from(b[1]),
            i32::from(b[2]),
        ));
    }
    Ok(count)
}

fn shell_ack(label: &str, expected: &'static str) -> Result<(), String> {
    eprintln!(
        "Observe only {label}: taskbar group then Alt+Tab (Escape to leave); go back to console."
    );
    eprintln!(
        "Type observed TASKBAR and ALT-TAB as VISIBLE or ABSENT, space-separated; UNKNOWN to stop."
    );
    let (sender, recv) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let line = std::io::stdin().lock().lines().next();
        // Do not retain, log, or propagate operator free-text.
        let ack = line.is_some_and(|r| r.is_ok_and(|s| s.trim() == expected));
        let _ignored = sender.send(ack);
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        check(win32::pump_messages(), "window message loop stopped")?;
        match recv.recv_timeout(Duration::from_millis(20)) {
            Ok(ack) => {
                return check(
                    ack,
                    "shell response absent, unknown, or contrary to expected",
                );
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Err("no shell observation in 60 seconds".into())
}

fn repaint(
    trial: &mut Trial,
    ed: &Surface,
    dock: &Dock,
    cap: &WgcCapture,
    size: GuiSize,
) -> Result<u64, String> {
    let initial = poll_until(TIMEOUT, Duration::from_millis(16), || cap.sink().latest())
        .ok_or("no baseline capture")?
        .0;
    trial.exec(HostCommand::SetGuiSize {
        handle: trial.handle,
        size,
    })?;
    win32::redraw_window(ed.container);
    let (frame, _) = poll_until(TIMEOUT, Duration::from_millis(16), || {
        let f = cap.sink().latest()?;
        (f.seq > initial.seq
            && (f.width, f.height) != (initial.width, initial.height)
            && color_fraction(&captured_to_pixel(&f), controls::blue) >= 0.5)
            .then_some(f)
    })
    .ok_or("no new blue frame after controlled stimulus")?;
    let seq = frame.seq;
    dock.present(frame);
    check(
        dock.shared.presented_seq.load(Ordering::Relaxed) == seq,
        "dock did not present captured frame",
    )?;
    settle(120);
    check(
        blue_points(dock.hwnd(), dock.hwnd())? == 5,
        "dock points are not blue",
    )?;
    Ok(seq)
}

fn observes(trial: &mut Trial, ed: &Surface, rec: &mut Recorder) -> Result<(), String> {
    let src = ed.container;
    let label = format!("RF1242 CLAP ORIGIN {}", trial.pid);
    caption(trial, ed, &label)?;
    win32::set_window_pos(
        src,
        72,
        72,
        0,
        0,
        win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
        0,
    )?;
    settle(180);
    check(
        win32::dpi_for_window(ed.editor) == 96
            && pollution_predicted(&exposure_facts(src))
            && blue_points(ed.editor, ed.editor)? == 5,
        "missing direct visible shell control",
    )?;
    shell_ack(&label, CONTROL)?;
    check(
        owned(trial, ed) && blue_points(ed.editor, ed.editor)? == 5,
        "direct control was moved or obscured",
    )?;
    row(
        rec,
        "direct",
        json!({"pid":trial.pid,"container":src,"editor":ed.editor,
        "source_points_blue":true,"prediction_taskbar_alt_tab":true,"taskbar":"visible",
        "alt_tab":"visible","shell_oracle":"operator-observed"}),
    );

    let dock = Dock::create(72, 72, 900, 680)?;
    let tested = concealed(trial, ed, &dock, rec, &label)
        .and_then(|()| minimize_restore(trial, ed, &dock, rec));
    dock.clear_relay();
    let finished = dock.finish();
    tested?;
    let counts = finished?;
    row(rec, "dock-cleanup", counts);
    Ok(())
}

fn concealed(
    trial: &mut Trial,
    ed: &Surface,
    dock: &Dock,
    rec: &mut Recorder,
    label: &str,
) -> Result<(), String> {
    let src = ed.container;
    check(owned(trial, ed), "original window changed")?;
    trial.exec(HostCommand::SetGuiVisibility {
        handle: trial.handle,
        visible: false,
    })?;
    let style = win32::window_long(src, GWL_EXSTYLE_IDX);
    win32::set_window_long(src, GWL_EXSTYLE_IDX, style | WS_EX_TOOLWINDOW)?;
    park_behind_dock(src, dock)?;
    trial.exec(HostCommand::SetGuiVisibility {
        handle: trial.handle,
        visible: true,
    })?;
    park_behind_dock(src, dock)?;
    let cap = dock.capture(trial.handle, src)?;
    let sampled: Result<(), String> = (|| {
        let seq = repaint(
            trial,
            ed,
            dock,
            &cap,
            GuiSize {
                width: 704.0,
                height: 512.0,
            },
        )?;
        let matches = || {
            let facts = exposure_facts(src);
            facts.visible
                && !facts.iconic
                && facts.exstyle_toolwindow
                && !pollution_predicted(&facts)
                && coverage_facts(src, dock)["fully_covered"] == true
        };
        check(
            owned(trial, ed) && matches() && blue_points(ed.editor, dock.hwnd())? == 5,
            "not actually covered by owned dock",
        )?;
        shell_ack(label, HIDDEN)?;
        check(
            owned(trial, ed) && matches() && blue_points(ed.editor, dock.hwnd())? == 5,
            "cover changed during shell observation",
        )?;
        row(
            rec,
            "concealed",
            json!({"pid":trial.pid,"container":src,"editor":ed.editor,
                "dock":dock.hwnd(),"source_points_covered":true,"capture_seq":seq,
                "prediction_taskbar_alt_tab":false,"taskbar":"absent","alt_tab":"absent",
                "shell_oracle":"operator-observed","source_visible":true,"source_toolwindow":true}),
        );
        Ok(())
    })();
    let stopped = cap.stop();
    dock.clear_relay();
    sampled?;
    stopped
}

fn minimize_restore(
    trial: &mut Trial,
    ed: &Surface,
    dock: &Dock,
    rec: &mut Recorder,
) -> Result<(), String> {
    let src = ed.container;
    // Minimizing is deliberately paired with route retirement, not a
    // claim that the WGC OS always stops automatically on minimize.
    check(owned(trial, ed), "wrong minimize target")?;
    win32::show_window(src, win32::SHOW_MINIMIZE);
    win32::invalidate_now(dock.hwnd());
    check(
        win32::is_iconic(src)
            && blue_points(dock.hwnd(), dock.hwnd())? == 0
            && dock.shared.route.borrow().is_none()
            && dock.shared.latest.lock().is_ok_and(|slot| slot.is_none()),
        "minimize/explicit retirement left a live frame",
    )?;
    row(
        rec,
        "minimized",
        json!({"pid":trial.pid,"container":src,"iconic":true,"explicit_retirement":true,"frame_cleared":true}),
    );
    win32::show_window(src, win32::SHOW_RESTORE);
    park_behind_dock(src, dock)?;
    let restored = dock.capture(trial.handle, src)?;
    let ok = repaint(
        trial,
        ed,
        dock,
        &restored,
        GuiSize {
            width: 640.0,
            height: 480.0,
        },
    )
    .and_then(|seq| {
        check(
            owned(trial, ed) && !win32::is_iconic(src) && blue_points(ed.editor, dock.hwnd())? == 5,
            "invalid restored source",
        )?;
        Ok(seq)
    });
    let closed = restored.stop();
    dock.clear_relay();
    let seq = ok?;
    closed?;
    row(
        rec,
        "restored",
        json!({"pid":trial.pid,"container":src,"editor":ed.editor,"fresh_capture":true,"capture_seq":seq}),
    );
    Ok::<_, String>(())
}

fn execute(out: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let fixture = exe.with_file_name("ruviform_plugin_test_clap.dll");
    let runner = exe.with_file_name(RUNNER);
    let hash = |path: &Path| sha256_hex(path).map_err(|e| e.to_string());
    let (eh, fh, rh) = (hash(&exe)?, hash(&fixture)?, hash(&runner)?);
    let library = ClapLibrary::load(&fixture).map_err(|e| e.to_string())?;
    let desc = controls::editor(library.descriptors()).ok_or("missing CLAP fixture")?;
    let mut rec = Recorder::create(&out.join("clap-exposure.jsonl"))?;
    capture::ensure_clean()?;
    check(
        win32::fixture_runners_named(RUNNER)?.is_empty(),
        "other CLAP fixture runner already exists",
    )?;
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(desc, runner.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    host.register_out_of_process(spec)
        .map_err(|e| e.to_string())?;
    let Ok(HostReply::Instantiated { handle }) = host.execute(HostCommand::Instantiate {
        plugin_id: desc.id.to_owned(),
    }) else {
        return Err("CLAP instantiate failed".into());
    };
    let pids = win32::fixture_runners_named(RUNNER)?;
    let [pid] = pids.as_slice() else {
        return Err("ambiguous CLAP fixture PID".into());
    };
    let pid = *pid;
    row(
        &mut rec,
        "identity",
        json!({"abi":"clap","pid":pid,"host_pid":std::process::id(),
        "fixture":desc.id,"exe_sha256":eh,"fixture_sha256":fh,"runner_sha256":rh,"native_dock_pass":false}),
    );
    let mut trial = Trial { host, handle, pid };
    let measured = (|| {
        trial.exec(HostCommand::Initialize { handle })?;
        let mask = trial
            .host
            .negotiated_gui_capabilities(handle)
            .map_err(|e| e.to_string())?;
        let need = wire::WIRE_CAPABILITY_GUI_FLOATING;
        check(
            mask & (need | wire::WIRE_CAPABILITY_GUI_DOCKED) == need,
            "expected Floating only fixture",
        )?;
        let ed = trial.open(1)?;
        let tested = observes(&mut trial, &ed, &mut rec);
        let closed = trial.close(&ed);
        tested.and(closed)
    })();
    if measured.is_err() {
        let _closed = trial.exec(HostCommand::CloseGui { handle });
    }
    let destroyed = trial.exec(HostCommand::Destroy { handle });
    drop(trial);
    let gone = poll_until(TIMEOUT, Duration::from_millis(16), || {
        win32::fixture_runners_named(RUNNER)
            .ok()?
            .is_empty()
            .then_some(())
    })
    .is_some();
    let clean = destroyed.is_ok() && gone && capture::ensure_clean().is_ok();
    if let Err(reason) = &measured {
        rec.row_json(
            "C1.4",
            "stop",
            "Required",
            "Fail",
            None,
            json!({"reason":reason,"clean":clean}),
            "incomplete exposure observations",
        );
    }
    measured?;
    check(clean, "fixture or capture not retired")?;
    row(
        &mut rec,
        "cleanup",
        json!({"pid":pid,"child_gone":true,"windows_gone":true,"wgc_stopped":true}),
    );
    Ok(())
}

/// Invoke the CLAP controlled shell visibility comparison.
///
/// # Errors
/// Returns an error if any precondition, observation or teardown fails.
pub fn run(args: &[OsString]) -> Result<(), String> {
    let [mode, path] = args else {
        return Err("usage: plugin-dock-c5-clap --exposure NEW_DIRECTORY".into());
    };
    check(
        mode == "--exposure"
            && !cfg!(debug_assertions)
            && cfg!(target_arch = "x86_64")
            && std::io::stdin().is_terminal()
            && std::io::stderr().is_terminal(),
        "requires a normal interactive x64 Windows release with foreground console",
    )?;
    check(
        !std::env::vars_os().any(|(k, _)| {
            let k = k.to_string_lossy().to_ascii_uppercase();
            k.starts_with("RVF_") || k == "RUVIFORM_L1_REAL_PLUGIN_DIR"
        }),
        "fixture overrides are forbidden",
    )?;
    // SAFETY: once, before creating any test windows.
    check(
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } != 0,
        "DPI setup",
    )?;
    let monitors = win32::display_monitors();
    check(
        monitors.len() == 1
            && monitors[0].1
            && monitors[0].0.width() >= 1920
            && monitors[0].0.height() >= 1080,
        "requires one physical/unobscured 1920x1080 desktop",
    )?;
    let out = Path::new(path);
    fs::create_dir(out).map_err(|_| "expected a new output directory")?;
    execute(out)
}
