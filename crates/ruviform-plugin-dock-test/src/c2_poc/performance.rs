//! Opt-in Windows C4 performance controls. No device, GPU, end-to-end
//! paint latency, or Native Dock acceptance can be inferred from these.
#[cfg(feature = "c4-device")]
#[path = "device.rs"]
pub(crate) mod device;

use super::{Live, Surface, editor_size, open_floating_session, require, send_key, win32};
use crate::c2_poc::{Recorder, capture, fixture_lib_name, runner_file_name, settle};
use crate::dock_bench::{Budget, Report, measure, quantiles};
use ruviform_plugin_host::{
    EndpointBounds, EndpointDetachStatus, L1EditorOps, OutOfProcessIsolation, OutOfProcessSpec,
    PluginHost,
};
use ruviform_plugin_vst3::host::Vst3Library;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

pub fn run(path: &Path) -> Result<i32, String> {
    capture::checked_run(path, execute)
}

fn sample(u: win32::Usage) -> Value {
    json!({"cpu_100ns":u.cpu_100ns,"private_bytes":u.private,"working_set_bytes":u.working,"handles":u.handles})
}

struct Resources {
    last: (Instant, win32::Usage),
    base: win32::Usage,
    cpu: Vec<u64>,
    peak: u64,
    warm: Option<u64>,
}

impl Resources {
    fn begin(pids: &[u32]) -> Result<Self, String> {
        let base = win32::usage(pids)?;
        Ok(Self {
            last: (Instant::now(), base),
            base,
            cpu: Vec::new(),
            peak: base.private,
            warm: None,
        })
    }

    fn tick(&mut self, pids: &[u32]) -> Result<(), String> {
        let usage = win32::usage(pids)?;
        let now = Instant::now();
        let elapsed = (now - self.last.0).as_nanos().max(1);
        let ticks = usage
            .cpu_100ns
            .checked_sub(self.last.1.cpu_100ns)
            .ok_or("CPU clock regressed")?;
        // A 100 ns clock tick times 10000 basis points per core.
        self.cpu.push(
            u64::try_from(u128::from(ticks) * 1_000_000 / elapsed).map_err(|_| "CPU overflow")?,
        );
        self.last = (now, usage);
        self.peak = self.peak.max(usage.private);
        if self.cpu.len() == 30 {
            self.warm = Some(usage.private);
        }
        Ok(())
    }

    fn metrics(&mut self) -> Value {
        let mean = self
            .cpu
            .iter()
            .sum::<u64>()
            .checked_div(self.cpu.len() as u64);
        json!({"before":sample(self.base),"last":sample(self.last.1),"peak_private_bytes":self.peak,"warmup30_private_bytes":self.warm,
             "one_core_basis_points":quantiles(&mut self.cpu),"mean_basis_points":mean,
             "gpu_percent":null,"gpu_textures":null})
    }
}

struct Display {
    surface: Surface,
    last: Instant,
    intervals: Vec<u64>,
    delays: Vec<u64>,
    skipped: u64,
}

impl Display {
    fn open(live: &Live, x: i32, seconds: u32) -> Result<Self, String> {
        let capacity = seconds as usize * 60 + 1;
        Ok(Self {
            surface: live.surface(x)?,
            last: Instant::now(),
            intervals: Vec::with_capacity(capacity),
            delays: Vec::with_capacity(capacity),
            skipped: 0,
        })
    }

    fn tick(&mut self, live: &Live) -> Result<(), String> {
        let sink = self
            .surface
            .capture
            .as_ref()
            .ok_or("capture missing")?
            .sink();
        require(
            !sink.finished()
                && self.surface.dock.hwnd() != 0
                && win32::editor(live.container, live.pid) == Some(live.editor),
            "lost editor, surface or WGC",
        )?;
        win32::redraw_window(live.container);
        if let Some(frame) = sink.latest().filter(|f| f.seq > self.surface.frame.seq) {
            self.skipped += frame.seq - self.surface.frame.seq - 1;
            self.surface.dock.present(frame.clone());
            require(
                self.surface
                    .dock
                    .shared
                    .presented_seq
                    .load(Ordering::Relaxed)
                    == frame.seq,
                "paint sequence mismatch",
            )?;
            let now = Instant::now();
            if !self.delays.is_empty() {
                self.intervals.push((now - self.last).as_micros() as u64);
            }
            self.last = now;
            self.delays.push(frame.copied.elapsed().as_micros() as u64);
            self.surface.frame = frame;
        }
        Ok(())
    }

    fn metrics(&mut self) -> Result<Value, String> {
        let slow = self.intervals.iter().filter(|&&n| n > 33_333).count();
        Ok(
            json!({"paint_interval_us":quantiles(&mut self.intervals),"copy_to_paint_us":quantiles(&mut self.delays),
            "intervals_over_two_vsync":slow,"skipped_buffers":self.skipped,"final":self.surface.snapshot()?}),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Load {
    Closed,
    Floating,
    Composed,
    Resize,
    Keys,
    Pair,
}

impl Load {
    fn name(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Floating => "floating",
            Self::Composed => "composed",
            Self::Resize => "resize",
            Self::Keys => "keys",
            Self::Pair => "pair",
        }
    }
}

struct Arm<'a> {
    load: Load,
    primary: &'a mut Live,
    sibling: Option<&'a Live>,
    seconds: u32,
    limit: Option<Budget>,
}

impl Arm<'_> {
    fn record(self, host: &mut PluginHost, out: &mut Value) -> Result<Report, String> {
        let h = self.primary.handle;
        *out = json!({"load":self.load.name(),"pid":self.primary.pid,"handle":format!("{h:?}"),"seconds":self.seconds});
        let mut pids = vec![self.primary.pid];
        if let Some(other) = self.sibling {
            require(
                other.pid != self.primary.pid && other.handle != h,
                "aliased sibling",
            )?;
            out["sibling_pid"] = json!(other.pid);
            pids.push(other.pid);
        }
        let mut first = if matches!(self.load, Load::Closed | Load::Floating) {
            None
        } else {
            Some(Display::open(self.primary, 24, self.seconds)?)
        };
        let mut second = self
            .sibling
            .map(|b| Display::open(b, 842, self.seconds))
            .transpose()?;
        let mut resources = Resources::begin(&pids)?;
        let endpoint = host
            .prepare_endpoint(
                h,
                EndpointBounds {
                    max_frames: 512,
                    channels: 2,
                },
            )
            .map_err(|e| format!("endpoint: {e:?}"))?;
        let token = endpoint.detach_token().ok_or("missing detach token")?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let start = Instant::now() + Duration::from_millis(80);
        let seconds = self.seconds;
        let limit = self.limit;
        let worker = thread::Builder::new()
            .name("c4-measured-leg".to_owned())
            .spawn(move || measure(endpoint, start, seconds, &flag, limit))
            .map_err(|e| e.to_string())?;
        let mut steps = 0u64;
        let mut keys = 0u64;
        let mut resized = 0u64;
        let drive = (|| {
            let measuring = start + crate::dock_bench::warmup();
            let until = measuring + Duration::from_secs(u64::from(seconds));
            let mut tick = measuring;
            let mut sampling = measuring + Duration::from_secs(1);
            while !worker.is_finished() && Instant::now() < until {
                require(win32::pump_messages(), "UI pump quit")?;
                let now = Instant::now();
                if now >= sampling {
                    resources.tick(&pids)?;
                    sampling += Duration::from_secs(1);
                }
                if now >= tick {
                    if let Some(d) = first.as_mut() {
                        d.tick(self.primary)?;
                    }
                    if let (Some(d), Some(b)) = (second.as_mut(), self.sibling) {
                        d.tick(b)?;
                    }
                    if self.load == Load::Keys && steps.is_multiple_of(3) {
                        send_key(host, h, 'b', 0x42).map_err(|e| format!("SendGuiKey: {e:?}"))?;
                        keys += 1;
                    }
                    if self.load == Load::Resize && steps.is_multiple_of(6) {
                        let mut size = editor_size();
                        if resized.is_multiple_of(2) {
                            size.width += 16.0;
                            size.height += 12.0;
                        }
                        self.primary
                            .current()?
                            .set_size(&mut L1EditorOps::new(host, h), size)
                            .map_err(|e| format!("SetGuiSize: {e:?}"))?;
                        resized += 1;
                    }
                    steps += 1;
                    tick += Duration::from_nanos(16_666_667);
                    if tick < now {
                        tick = now + Duration::from_nanos(16_666_667);
                    }
                }
                thread::sleep(Duration::from_millis(1));
            }
            Ok::<(), String>(())
        })();
        if drive.is_err() {
            stop.store(true, Ordering::Release);
        }
        let bound = Instant::now() + Duration::from_secs(3);
        while !worker.is_finished() && Instant::now() < bound {
            thread::sleep(Duration::from_millis(5));
        }
        require(worker.is_finished(), "audio worker join timeout")?;
        let result = worker.join().map_err(|_| "audio worker panic")?;
        let receipt = host.finalize_endpoint_detach_receipt(token);
        require(
            receipt.status == EndpointDetachStatus::Success,
            "endpoint not returned",
        )?;
        let report = result?;
        out["endpoint_returned"] = json!(true);
        out["audio"] = report.metrics.clone();
        out["activity"] = json!({"steps":steps,"key_pairs":keys,"resizes":resized});
        drive?;
        resources.tick(&pids)?;
        out["resources"] = resources.metrics();
        if let Some(d) = first.as_mut() {
            out["display"] = d.metrics()?;
            d.surface.close_window()?;
        }
        if let Some(d) = second.as_mut() {
            out["sibling"] = d.metrics()?;
            d.surface.close_window()?;
        }
        if self.load == Load::Keys {
            require(
                keys > 0 && win32::window_text(self.primary.editor).contains("kd:0062:0042"),
                "no keyboard token",
            )?;
        }
        if self.load == Load::Resize {
            require(resized >= 2, "resize stress not exercised")?;
        }
        require(
            report.complete,
            "incomplete audio, insufficient observed renders or additional misses",
        )?;
        if let Some(d) = first {
            require(
                d.delays.len() >= seconds as usize,
                "insufficient compositor updates",
            )?;
        }
        if let Some(d) = second {
            require(
                d.delays.len() >= seconds as usize,
                "insufficient sibling updates",
            )?;
        }
        Ok(report)
    }
}

fn series(
    host: &mut PluginHost,
    plugin_id: &str,
    a: &mut Live,
    seconds: u32,
    out: &mut Value,
) -> Result<(), String> {
    require(
        super::state(host, a.handle)?.len() == 48,
        "use the matching c3-fixture build with bounded event history",
    )?;
    a.close(host)?;
    let baseline = Arm {
        load: Load::Closed,
        primary: a,
        sibling: None,
        seconds,
        limit: None,
    }
    .record(host, &mut out["closed"])?;
    (a.id, a.container, a.editor) = open_floating_session(host, &mut a.sessions, a.handle, a.pid)?;
    let floating = Arm {
        load: Load::Floating,
        primary: a,
        sibling: None,
        seconds,
        limit: None,
    }
    .record(host, &mut out["floating"])?;
    let limit = Some(baseline.budget.stricter(floating.budget));
    let mut comparison_error = None;
    for load in [Load::Composed, Load::Resize, Load::Keys, Load::Pair] {
        let mut sibling = if load == Load::Pair {
            Some(Live::begin(host, plugin_id, &[])?)
        } else {
            None
        };
        let result = Arm {
            load,
            primary: a,
            sibling: sibling.as_ref(),
            seconds,
            limit,
        }
        .record(host, &mut out[load.name()]);
        if let Some(ref mut b) = sibling {
            b.cleanup(host, &mut out[load.name()])?;
        }
        let report = result?;
        if u128::from(report.p99) * 10 > u128::from(baseline.p99) * 11 && comparison_error.is_none()
        {
            comparison_error = Some("endpoint p99 exceeded baseline +10%".to_owned());
        }
    }
    a.close(host)?;
    settle(400);
    out["after_close"] = sample(win32::usage(&[a.pid])?);
    if let Some(error) = comparison_error {
        return Err(error);
    }
    Ok(())
}

fn execute(path: &Path) -> Result<i32, String> {
    let mut rec = Recorder::create(path)?;
    let seconds = std::env::var("RVF_C4_SECONDS")
        .unwrap_or_else(|_| "60".to_owned())
        .parse::<u32>()
        .map_err(|e| e.to_string())?;
    crate::dock_bench::count(seconds)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no binary directory")?;
    let fixture = dir.join(fixture_lib_name());
    let runner = dir.join(runner_file_name());
    let machine = std::env::var("RVF_C4_MACHINE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut out = json!({"seconds":seconds,"machine_operator_record":machine,"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "release":!cfg!(debug_assertions),"monitor_count":win32::display_monitors().len(),"rate":48000,"frames":512,
        "native_dock_pass":false,"driver":"paced PluginEndpoint, not WASAPI","fixture_sha256":crate::sha256_hex(&fixture).ok(),
        "runner_sha256":crate::sha256_hex(&runner).ok()});
    let result = (|| {
        require(
            !cfg!(debug_assertions) && machine.is_some(),
            "use --release and RVF_C4_MACHINE with Windows build, CPU, GPU, display and DPI",
        )?;
        require(
            std::env::var_os("RUVIFORM_L1_REAL_PLUGIN_DIR").is_none(),
            "unset fixture override",
        )?;
        require(
            out["fixture_sha256"].is_string() && out["runner_sha256"].is_string(),
            "fixture or runner hash unavailable",
        )?;
        let library = Vst3Library::load(&fixture).map_err(|e| e.to_string())?;
        let descriptor = *library
            .descriptors()
            .iter()
            .find(|d| d.name == "test_editor")
            .ok_or("test_editor missing")?;
        let mut spec = OutOfProcessSpec::new(descriptor, runner.into_os_string());
        spec.isolation = OutOfProcessIsolation::Dedicated;
        let mut host = PluginHost::new();
        host.register_out_of_process(spec)
            .map_err(|e| e.to_string())?;
        let mut primary = Live::begin(&mut host, descriptor.id, &[])?;
        let result = series(&mut host, descriptor.id, &mut primary, seconds, &mut out);
        let cleanup = primary.cleanup(&mut host, &mut out);
        result.and(cleanup)
    })();
    let detail = result.as_ref().err().map_or(
        "same-instance controlled endpoint comparison",
        String::as_str,
    );
    rec.row_json(
        "C4.1",
        "endpoint-comparison",
        "Required",
        if result.is_ok() {
            "Pass"
        } else if out.get("closed").is_none() {
            "NotRun"
        } else {
            "Fail"
        },
        None,
        out,
        detail,
    );
    for (case, sub, reason) in [
        (
            "C4.2",
            "device-xruns",
            "endpoint deadlines/substitutions are not device xruns; supply matched WASAPI traces and RT suite",
        ),
        (
            "C4.3",
            "end-to-end",
            "WGC copy to paint is not child paint or input to display; require independently stamped pixels",
        ),
        (
            "C4.4",
            "gpu-and-leak",
            "process counters do not include GPU textures; collect matched GPU counters and 1800-second phase",
        ),
        (
            "C4.5",
            "stress-acceptance",
            "stress controls cover primary endpoint with extra UI load; require second audio leg and device/GPU counters",
        ),
    ] {
        rec.row_json(
            case,
            sub,
            "Required",
            "NotRun",
            None,
            json!({"reason":reason}),
            reason,
        );
    }
    Ok(i32::from(result.is_err()))
}
