use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, sync_channel},
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext},
};

mod desktop;
mod resources;
use desktop::Desktop;
use resources::{Group, Pdh};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn qpc() -> Result<i64> {
    let mut t = 0;
    // SAFETY: valid writable i64, QPC retains no pointer.
    unsafe { QueryPerformanceCounter(&mut t)? }
    Ok(t)
}

fn number(v: &Value, key: &str) -> Result<i64> {
    v[key]
        .as_i64()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("missing or invalid {key}").into())
}

struct Log {
    file: Option<File>,
    path: PathBuf,
}
impl Log {
    fn new(dir: &Path, name: &str) -> Self {
        Self {
            file: None,
            path: dir.join(name),
        }
    }
    fn write(&mut self, row: &Value) -> Result<()> {
        if self.file.is_none() {
            self.file = Some(File::create_new(&self.path)?)
        }
        let mut line = serde_json::to_vec(row)?;
        line.push(b'\n');
        self.file.as_mut().unwrap().write_all(&line)?;
        Ok(())
    }
}

// Keep PDH wildcard queries and process sampling off the desktop-readback
// thread. The bounded queue and scheduled-vs-actual timestamps expose stalls.
fn worker(path: PathBuf, rx: Receiver<(Value, &'static str, i64, Option<String>)>) -> Result<()> {
    let pdh = Pdh::new();
    let mut log = Log::new(&path, "resources.jsonl");
    let mut current = None;
    let mut arm = Value::Null;
    for (live, phase, due, luid) in rx {
        if live["arm"] != arm {
            current = Some(Group::open(&live)?);
            arm = live["arm"].clone();
        }
        let mut row = current.as_ref().ok_or("no arm")?.sample(
            &live,
            phase,
            pdh.as_ref(),
            luid.as_deref(),
        )?;
        row["scheduled_qpc"] = json!(due);
        log.write(&row)?;
    }
    Ok(())
}

fn wait(dir: &Path) -> Result<Value> {
    let start = Instant::now();
    let path = dir.join("live.json");
    while start.elapsed() < Duration::from_secs(120) {
        if path.try_exists()? {
            return Ok(serde_json::from_slice(&fs::read(path)?)?);
        }
        thread::sleep(Duration::from_millis(20));
    }
    Err("device runner did not publish live.json within 120 seconds".into())
}

fn post_close_resource_window(post_close_qpc: i64, due: i64, hz: i64) -> bool {
    (hz..=11 * hz).contains(&(due - post_close_qpc))
}

pub fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 1 {
        return Err("usage: plugin-dock-observer.exe OUTPUT_DIRECTORY".into());
    }
    let dir = PathBuf::from(&args[0]);
    let mut hz = 0;
    // SAFETY: Set DPI awareness before any window calls, fetch the same
    // machine-wide QPC frequency used by the device and child processes.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)?;
        QueryPerformanceFrequency(&mut hz)?;
    }
    let first = wait(&dir)?;
    let id = first["run_id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or("missing run_id")?;
    let host = number(&first, "host_pid")?;
    if first["stage"] == "end" {
        return Err("runner already finished".into());
    }
    let mut events = Log::new(&dir, "observer.jsonl");
    let mut display = Log::new(&dir, "display.jsonl");
    let (tx, rx) = sync_channel(2);
    let worker_dir = dir.clone();
    let handle = thread::spawn(move || worker(worker_dir, rx));
    let mut previous = Value::Null;
    let mut views = Default::default();
    let mut groups = None;
    let mut desktop = None;
    let mut gaps = BTreeSet::new();
    let mut next = 0;
    let mut check = 0;
    let mut last_boundary = Instant::now();

    let mut recovery = false;
    let mut next_recovery = 0_i64;
    let path = dir.join("live.json");
    loop {
        let live: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let stage = live["stage"].as_str().ok_or("no stage")?;
        if !matches!(
            live["schema"].as_str(),
            Some(
                "rf1242-native-v1"
                    | "rf1733-direct-callback-v1"
                    | "rf1733-separation-callback-v1"
                    | "rf1735-production-callback-v1"
                    | "rf1795-production-soak-v1",
            )
        ) || live["kind"] != "live"
            || live["run_id"] != id
            || number(&live, "host_pid")? != host
            || number(&live, "qpc_hz")? != hz
            || !matches!(
                stage,
                "before" | "ready" | "start" | "stop" | "post-close" | "end"
            )
        {
            return Err("unexpected runner or clock".into());
        }
        let now = qpc()?;
        let new_arm = previous["arm"] != live["arm"];
        let changed = new_arm || previous["stage"] != stage;
        if changed {
            last_boundary = Instant::now();
            gaps.clear();
            let mut boundary = live.clone();
            boundary["kind"] = json!("boundary");
            boundary["observer_pid"] = json!(std::process::id());
            boundary["observed_qpc"] = json!(now);
            events.write(&boundary)?;
            if stage == "end" {
                break;
            }
            if new_arm {
                groups = Some(Group::open(&live)?);
                views = Default::default();
                recovery = false;
                next_recovery = 0;
            } else if previous["pid"] != live["pid"]
                || previous["sibling_pid"] != live["sibling_pid"]
            {
                return Err("PID changed mid-arm".into());
            }
            if stage == "start" {
                next = number(&live, "start_qpc")?
                    .checked_add(hz)
                    .ok_or("QPC overflow")?;
            }
            previous = live.clone();
        }
        if now >= check && !(stage == "post-close" && recovery) {
            if let Err(e) = groups.as_ref().ok_or("no measurement group")?.alive() {
                let after: Value = serde_json::from_slice(&fs::read(&path)?)?;
                if after["run_id"] == id && after["stage"] == "end" {
                    continue;
                }
                return Err(e);
            }
            check = now + hz;
        }
        if last_boundary.elapsed().as_secs() > number(&live, "seconds")? as u64 + 120 {
            return Err("runner timed out".into());
        }
        let mut gap = |reason: String| -> Result<()> {
            if gaps.insert(reason.clone()) {
                events.write(&json!({"kind":"gap","stage":stage,"reason":reason,"run_id":id,
                    "observer_pid":std::process::id(),"host_pid":host,"arm":live["arm"],
                    "segment_index":live["segment_index"].clone(),"qpc":now,"qpc_hz":hz}))?;
            }
            Ok(())
        };
        if changed && desktop.is_none() {
            match Desktop::open() {
                Ok(d) => desktop = Some(d),
                Err(e) => gap(e.to_string())?,
            }
        }
        let sample = match stage {
            "before" if changed => Some(("before", now)),
            "start" if now >= next => {
                let due = next;
                next += hz;
                if now >= next {
                    gap("missed resource deadline".into())?;
                    next = now + hz;
                }
                let phase = match (due - number(&live, "start_qpc")?) / hz {
                    0..=29 => "ramp",
                    30 => "warm",
                    _ => "steady",
                };
                Some((phase, due))
            }
            "post-close" if now >= number(&live, "qpc")? + hz => {
                if next_recovery == 0 {
                    next_recovery = number(&live, "qpc")? + hz;
                }
                if now >= next_recovery + hz {
                    gap("missed post-close resource deadline".into())?;
                    next_recovery = now + hz;
                }
                if now >= next_recovery {
                    let due = next_recovery;
                    next_recovery += hz;
                    recovery = true;
                    if post_close_resource_window(number(&live, "qpc")?, due, hz) {
                        Some(("after_close", due))
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((phase, due)) = sample {
            tx.try_send((
                live.clone(),
                phase,
                due,
                desktop.as_ref().map(|d| d.luid.clone()),
            ))
            .map_err(|_| "resource sampler stalled or exited")?;
        }
        // Drain DXGI on every arm (matched observer overhead), but never
        // map desktop data until a live, attributed dock trial starts.
        if let Some(d) = &desktop {
            match d.frame(&live, &mut views) {
                Ok(rows) => {
                    if !rows.is_empty() {
                        let after: Value = serde_json::from_slice(&fs::read(&path)?)?;
                        if after["run_id"] != id
                            || after["stage"] != "start"
                            || after["arm"] != live["arm"]
                        {
                            continue;
                        }
                        for row in rows {
                            display.write(&row)?
                        }
                    }
                }
                Err(e) => {
                    gap(e.to_string())?;
                    thread::sleep(Duration::from_millis(4));
                }
            }
        } else {
            thread::sleep(Duration::from_millis(10))
        }
    }
    drop(tx);
    handle.join().map_err(|_| "resource worker panic")??;
    println!(
        "Raw observations only. Inspect observer.jsonl for gaps; missing controls remain NotRun."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::post_close_resource_window;

    #[test]
    fn post_close_resource_window_is_one_through_eleven_seconds() {
        let close = 1_000_000;
        let hz = 10_000_000;
        assert!(!post_close_resource_window(close, close, hz));
        assert!(post_close_resource_window(close, close + hz, hz));
        assert!(post_close_resource_window(close, close + 11 * hz, hz));
        assert!(!post_close_resource_window(close, close + 12 * hz, hz));
    }
}
