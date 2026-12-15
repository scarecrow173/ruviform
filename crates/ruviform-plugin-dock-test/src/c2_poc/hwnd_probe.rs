//! C3.6 trigger observer: real numeric reuse across owned processes. The
//! route controls are synthetic data, not physical input or native frames.
#![expect(unsafe_code)]

use crate::dock_routing::{Registry, Reuse, Route};
use ruviform_plugin_core::PluginHandle;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, Command, Stdio},
    rc::Rc,
    sync::mpsc::{Receiver, channel},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP},
};

const LIMIT: u32 = 65_536;
const SEARCH: Duration = Duration::from_secs(12);
const PROBE: &str = "plugin-dock-recovery";

fn owner(hwnd: u64) -> u32 {
    if hwnd == 0 {
        0
    } else {
        super::win32::window_pid(hwnd)
    }
}

struct Window(HWND);

impl Window {
    fn create() -> Result<Self, String> {
        let class = [83u16, 84, 65, 84, 73, 67, 0]; // system STATIC class
        // SAFETY: both UTF-16 pointers are live, nul terminated, and never
        // retained; this thread owns the new hidden, parentless tool window.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class[6..].as_ptr(),
                WS_POPUP,
                0,
                0,
                16,
                16,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Self(hwnd))
    }

    fn number(&self) -> u64 {
        self.0 as usize as u64
    }

    fn close(mut self) -> Result<(), String> {
        let hwnd = std::mem::replace(&mut self.0, std::ptr::null_mut());
        // SAFETY: the live HWND was created synchronously by this same
        // thread; ownership is taken once, with no subsequent numeric call.
        if unsafe { DestroyWindow(hwnd) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: same as close; only touches this thread's window.
            unsafe { DestroyWindow(self.0) };
        }
    }
}

fn child(probe: Option<u64>) -> Result<(), String> {
    let mut input = std::io::stdin().lock();
    let mut line = String::new();
    let mut attempts = 0;
    let end = Instant::now() + SEARCH;
    while attempts < LIMIT && Instant::now() < end {
        let window = Window::create()?;
        attempts += 1;
        if probe.is_none_or(|expected| expected == window.number()) {
            println!("{} {attempts}", window.number());
            std::io::stdout().flush().map_err(|e| e.to_string())?;
            // Never stay alive waiting for input from an unrelated source:
            // the parent owns this pipe and EOF also triggers our teardown.
            input.read_line(&mut line).map_err(|e| e.to_string())?;
            window.close()?;
            println!("closed");
            return Ok(());
        }
        window.close()?;
        if attempts % 256 == 0 {
            thread::sleep(Duration::from_millis(1));
        }
    }
    println!("0 {attempts}");
    Ok(())
}

struct Guard {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<String>,
}

impl Guard {
    fn open(probe: Option<u64>) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut child = Command::new(exe)
            .arg("--owned-helper")
            .arg(probe.unwrap_or(0).to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let stdin = child.stdin.take();
        let (tx, rx) = channel();
        let guard = Self { child, stdin, rx };
        let mut guard = guard;
        let stdout = guard.child.stdout.take().ok_or("missing owned stdout")?;
        thread::Builder::new()
            .name("rf1242-owned-window".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(Result::ok).take(2) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(guard)
    }

    fn number(&self) -> Result<(u64, u32), String> {
        let line = self
            .rx
            .recv_timeout(SEARCH + Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        let (n, attempts) = line.split_once(' ').ok_or("window receipt")?;
        let n = n.parse().map_err(|_| "window number")?;
        let attempts = attempts.parse().map_err(|_| "window attempts")?;
        if (1..=LIMIT).contains(&attempts) && (n == 0 || owner(n) == self.child.id()) {
            Ok((n, attempts))
        } else {
            Err("window was not owned by the spawned helper".into())
        }
    }

    fn close(mut self, had_window: bool) -> Result<(), String> {
        drop(self.stdin.take()); // EOF; never call DestroyWindow on a foreign HWND.
        if had_window && self.rx.recv_timeout(Duration::from_secs(2)).as_deref() != Ok("closed") {
            return Err("owned window did not acknowledge release".into());
        }
        let end = Instant::now() + Duration::from_secs(2);
        while Instant::now() < end {
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                return status
                    .success()
                    .then_some(())
                    .ok_or_else(|| status.to_string());
            }
            thread::sleep(Duration::from_millis(4));
        }
        Err("owned fixture did not exit".into())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            // std::process::Child owns the specific spawned process handle.
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn observe() -> Result<Value, String> {
    let sibling = Guard::open(None)?;
    let (sibling_hwnd, _) = sibling.number()?;
    let old = Guard::open(None)?;
    let (old_hwnd, _) = old.number()?;
    let old_pid = old.child.id();
    let sibling_pid = sibling.child.id();
    if old_hwnd == 0 || sibling_hwnd == 0 || old_pid == sibling_pid || old_hwnd == sibling_hwnd {
        return Err("old or sibling fixture did not open".into());
    }
    let mut registry = Registry::new();
    // Deliberately keep the same synthetic plugin handle across reuse:
    // the route generation must decide even without an instance mismatch.
    let handle = PluginHandle::new(1, 2);
    let prior = Rc::new(Route::begin(handle, old_hwnd));
    let sibling_route = Rc::new(Route::begin(PluginHandle::new(2, 1), sibling_hwnd));
    if !registry.attach(old_hwnd, Rc::clone(&prior))
        || !registry.attach(sibling_hwnd, Rc::clone(&sibling_route))
        || !prior.accepts(&prior)
    {
        return Err("route baseline".into());
    }
    old.close(true)?;
    if owner(old_hwnd) != 0 {
        return Err("old HWND still owned after destruction; no absence bracket".into());
    }
    registry
        .detach(old_hwnd)
        .ok_or("old route missing")?
        .retire();
    let next = Guard::open(Some(old_hwnd))?;
    let (new_hwnd, attempts) = next.number()?;
    let pid = next.child.id();
    let result = if new_hwnd == 0 {
        json!({"verdict":"NotRun","reason":"not reassigned within bounded owned allocations",
               "old":{"hwnd":old_hwnd,"pid":old_pid},"attempts":attempts,"limit":LIMIT,
               "native_dock_pass":false})
    } else {
        let reuse = Reuse {
            old_hwnd,
            old_pid,
            new_hwnd,
            new_pid: owner(new_hwnd),
            spawned_pid: pid,
            sibling_pid,
        };
        if !reuse.observed() {
            return Err("not an exact number reassigned to a different spawned PID".into());
        }
        let next_route = Rc::new(Route::begin(handle, new_hwnd));
        if !registry.attach(new_hwnd, Rc::clone(&next_route)) {
            return Err("replacement route".into());
        }
        let frame = (*prior).clone();
        let keys = [(*prior).clone(), (*prior).clone()];
        // Route guard dry run only: no Win32 input or presentation call is
        // ever made with old/recycled HWND or intentionally stale data.
        let target_results = [&next_route, &sibling_route].map(|r| {
            (
                !r.accepts(&frame),
                keys.iter().filter(|key| !r.accepts(key)).count(),
            )
        });
        if target_results != [(true, 2); 2]
            || !next_route.accepts(&next_route)
            || !sibling_route.accepts(&sibling_route)
            || owner(new_hwnd) != pid
            || owner(sibling_hwnd) != sibling_pid
        {
            return Err("route isolation or ownership changed during controls".into());
        }
        registry
            .detach(new_hwnd)
            .ok_or("missing replacement route")?
            .retire();
        json!({"verdict":"HwndOwnerReuseObserved","attempts":attempts,"limit":LIMIT,
            "old":{"hwnd":old_hwnd,"pid":old_pid,"gen":prior.generation()},
            "new":{"hwnd":new_hwnd,"pid":pid,"gen":next_route.generation()},
            "sibling":{"hwnd":sibling_hwnd,"pid":sibling_pid,"gen":sibling_route.generation()},
            "old_hwnd_absent_before_reuse":true,"route_control_only":true,
            "rejected_per_route":{"frames":1,"keys":2},"native_dock_pass":false})
    };
    next.close(new_hwnd != 0)?;
    sibling.close(true)?;
    registry
        .detach(sibling_hwnd)
        .ok_or("missing sibling route")?
        .retire();
    if registry.registered != registry.released {
        return Err("route leak".into());
    }
    Ok(result)
}

/// Capture only this test runner's own bounded HWND-reuse evidence.
/// # Errors
/// Invalid arguments, observation, or fixture cleanup failures.
pub fn run() -> Result<u8, String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|arg| arg == "--watch-dxgi-loss") {
        #[cfg(feature = "c3-loss-probe")]
        return super::device_loss::run(&args);
        #[cfg(not(feature = "c3-loss-probe"))]
        {
            eprintln!("NotRun: --watch-dxgi-loss needs --features c3-loss-probe");
            return Ok(2);
        }
    }
    match args.as_slice() {
        [kind, raw] if kind == "--owned-helper" => {
            let n = raw
                .to_str()
                .ok_or("missing number")?
                .parse::<u64>()
                .map_err(|_| "invalid number")?;
            child((n != 0).then_some(n)).map(|()| 0)
        }
        [kind, path] if kind == "--hwnd-reuse" => {
            if cfg!(debug_assertions) || !cfg!(target_arch = "x86_64") {
                return Err("Windows x64 release build required".into());
            }
            let mut out = File::create_new(path).map_err(|e| e.to_string())?;
            let mut report = observe()?;
            report["probe"] = json!(PROBE);
            report["artifact_sha256"] = json!(
                crate::sha256_hex(&std::env::current_exe().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?
            );
            report["fixture_cleanup"] = json!(true);
            writeln!(out, "{report}").map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
            println!("{report}");
            Ok(if report["verdict"] == "NotRun" { 2 } else { 0 })
        }
        _ => Err("usage: plugin-dock-recovery --hwnd-reuse NEW_JSONL".into()),
    }
}
