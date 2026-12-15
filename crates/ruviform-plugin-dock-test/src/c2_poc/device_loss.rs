//! C3.10 passive observer. Never causes a device reset or mutates a foreign window.
#![expect(unsafe_code)]
use super::{
    CapturedFrame, Dock, PluginHandle, capture::WgcCapture, captured_to_pixel, color_fraction,
    green_fraction, screen_capture_client, settle, win32,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    fs::File,
    io::Write,
    sync::{Arc, OnceLock, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use wgc_device_abi::{
    Win32::{
        Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice},
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::Interface,
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT},
    UI::WindowsAndMessaging::{DefWindowProcW, WM_PAINT},
};

#[derive(Default)]
pub(super) struct Observer(OnceLock<Binding>);
struct Binding {
    device: ID3D11Device,
    adapter: [u32; 2],
    vendor: u32,
    device_id: u32,
}
impl Observer {
    pub(super) fn attach(&self, device: ID3D11Device) -> Result<(), String> {
        let dxgi: IDXGIDevice = device.cast().map_err(|e| e.to_string())?;
        // SAFETY: these typed COM interfaces live on the capture thread.
        let desc =
            unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) }.map_err(|e| e.to_string())?;
        let adapter = [
            desc.AdapterLuid.LowPart,
            u32::from_ne_bytes(desc.AdapterLuid.HighPart.to_ne_bytes()),
        ];
        if adapter == [0; 2] || desc.VendorId == 0 || desc.DeviceId == 0 {
            return Err("unattributed hardware adapter".into());
        }
        self.0
            .set(Binding {
                device,
                adapter,
                vendor: desc.VendorId,
                device_id: desc.DeviceId,
            })
            .map_err(|_| "capture device already bound".into())
    }
}
impl Binding {
    fn reason(&self) -> u32 {
        // SAFETY: ID3D11Device is Send/Sync. Retain this exact capture
        // device across the poll; never query a newly created canary.
        unsafe { self.device.GetDeviceRemovedReason() }
            .map_or_else(|e| u32::from_ne_bytes(e.code().0.to_ne_bytes()), |()| 0)
    }
}
fn qpc() -> Result<u64, String> {
    let mut n = 0;
    // SAFETY: writable stack slot, no pointer retained.
    unsafe { QueryPerformanceCounter(&raw mut n) }.map_err(|e| e.to_string())?;
    u64::try_from(n).map_err(|_| "negative QPC".into())
}

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY: valid Win32 callback for our own window; paired paint/brush.
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let mut p = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &raw mut p);
        if !dc.is_null() {
            let brush = CreateSolidBrush(0x0020_f020);
            if !brush.is_null() {
                FillRect(dc, &raw const p.rcPaint, brush);
                DeleteObject(brush);
            }
            EndPaint(hwnd, &raw const p);
        }
        0
    }
}

fn watch(
    source: u64,
    dock: &Dock,
    cap: &WgcCapture,
    obs: &Observer,
    seconds: u64,
) -> Result<(Value, Option<CapturedFrame>), String> {
    let start = Instant::now();
    let mut healthy = None;
    let mut latest: Option<CapturedFrame> = None;
    let mut freq = 0;
    // SAFETY: QueryPerformanceFrequency writes to a valid stack slot.
    unsafe { QueryPerformanceFrequency(&raw mut freq) }.map_err(|e| e.to_string())?;
    let mut initial = 0;
    while start.elapsed() < Duration::from_secs(seconds + 4) {
        if !win32::pump_messages() || !win32::is_visible(source) || dock.hwnd() == 0 {
            return Err("owned windows closed during observation".into());
        }
        if let Some(binding) = obs.0.get() {
            let before = qpc()?;
            let hr = binding.reason();
            let after = qpc()?;
            if let Some((began, last_healthy, elapsed)) = healthy {
                let mut report = json!({"backend":"same-wgc-id3d11device",
                    "adapter":binding.adapter,"vendor":binding.vendor,"device":binding.device_id,
                    "qpc_hz":freq,"begin":began,"last_healthy":last_healthy,
                    "baseline_frame":initial,"last_healthy_frame":latest.as_ref().map(|f|f.seq),
                    "wait_limit_secs":seconds,"native_dock_pass":false});
                if hr != 0 {
                    if !matches!(hr, 0x887a_0005 | 0x887a_0006 | 0x887a_0007 | 0x887a_0020) {
                        return Err(format!("unexpected GetDeviceRemovedReason: 0x{hr:08x}"));
                    }
                    report["verdict"] = json!("DxgiLossObserved");
                    report["query_before"] = json!(before);
                    report["query_after"] = json!(after);
                    report["removed_hresult"] = json!(format!("0x{hr:08x}"));
                    report["capture_worker_done"] = json!(cap.sink().finished());
                    return Ok((report, latest));
                }
                if cap.sink().finished() {
                    return Err("WGC stopped, but same capture device still reports S_OK".into());
                }
                if start.elapsed().saturating_sub(elapsed) >= Duration::from_secs(seconds) {
                    report["last_healthy"] = json!(after);
                    report["verdict"] = json!("NotRun");
                    report["reason"] = json!("no same-device reason in the passive window");
                    return Ok((report, None));
                }
                healthy = Some((began, after, elapsed));
            } else if hr != 0 || cap.sink().finished() {
                return Err("device lost before healthy capture baseline".into());
            }
            if let Some(frame) = cap.sink().latest()
                && latest.as_ref().is_none_or(|p| frame.seq > p.seq)
                && (healthy.is_some() || green_fraction(&captured_to_pixel(&frame)) > 0.4)
            {
                if healthy.is_none() {
                    dock.present(frame.clone());
                    settle(70);
                    if dock.shared.presented_seq.load(Ordering::Relaxed) != frame.seq
                        || green_fraction(&screen_capture_client(dock.hwnd())?) <= 0.4
                    {
                        return Err("baseline not visible on owned dock".into());
                    }
                    let clean_at = qpc()?;
                    if binding.reason() != 0 {
                        return Err("capture lost during baseline".into());
                    }
                    healthy = Some((clean_at, clean_at, start.elapsed()));
                    initial = frame.seq;
                } else {
                    dock.present(frame.clone());
                }
                latest = Some(frame);
            }
        }
        if healthy.is_none() && start.elapsed() >= Duration::from_secs(4) {
            return Err("healthy same-device WGC baseline not captured".into());
        }
        win32::invalidate_now(source);
        thread::sleep(Duration::from_millis(60));
    }
    Err("observer stopped without complete timing evidence".into())
}

fn run_watch(seconds: u64) -> Result<Value, String> {
    // SAFETY: valid local window procedure backed by the test process.
    let source = unsafe {
        win32::DockWindow::create(
            "RF1242RecoverySource",
            "RF1242 passive DXGI observer",
            32,
            60,
            360,
            300,
            paint,
        )
    }?;
    win32::show_window(source.hwnd, win32::SHOW_SHOW);
    win32::invalidate_now(source.hwnd);
    let dock = Dock::create(440, 60, 380, 320)?;
    let probe = Arc::new(Observer::default());
    let route = dock.bind(PluginHandle::new(1, 0));
    let cap = WgcCapture::start_loss_probe(source.hwnd, route, Arc::clone(&probe))?;
    let weak = Arc::downgrade(cap.sink());
    let outcome = watch(source.hwnd, &dock, &cap, &probe, seconds);
    // Route retired before stopping: delayed frames cannot be restored.
    dock.clear_relay();
    if dock.hwnd() != 0 {
        win32::invalidate_now(dock.hwnd());
    }
    let stopped = cap.stop();
    let result = (|| {
        let (mut report, late) = outcome?;
        if let Some(frame) = late {
            let before = dock.shared.stale_frames.get();
            dock.present(frame);
            settle(100);
            let screen = screen_capture_client(dock.hwnd())?;
            let slate = color_fraction(&screen, |r, g, b| {
                (r - 40).abs() <= 4 && (g - 52).abs() <= 4 && (b - 48).abs() <= 4
            });
            let green = green_fraction(&screen);
            let rejected = dock.shared.stale_frames.get() == before + 1
                && dock.shared.latest.lock().is_ok_and(|v| v.is_none())
                && dock.shared.dib.borrow().is_none()
                && dock.shared.presented_seq.load(Ordering::Relaxed) == 0;
            report["invalidated"] =
                json!({"at":qpc()?,"stale_rejected":rejected,"slate":slate,"green":green});
        }
        report["host_pid"] = json!(std::process::id());
        report["capture_stop_error"] = json!(stopped.err());
        report["wgc_sink_released"] = json!(weak.upgrade().is_none());
        report["resource_boundary"] = json!("owned-harness-only");
        Ok::<_, String>(report)
    })();
    drop(probe);
    let cleanup = dock.finish();
    drop(source);
    let mut report = result?;
    report["dock_cleanup"] = cleanup?;
    Ok(report)
}

pub(super) fn run(args: &[OsString]) -> Result<u8, String> {
    let [_, path, max] = args else {
        return Err(
            "usage: plugin-dock-recovery --watch-dxgi-loss NEW_JSONL SECONDS (5..=300)".into(),
        );
    };
    if cfg!(debug_assertions) || !cfg!(target_arch = "x86_64") {
        return Err("Windows x64 release build required".into());
    }
    let seconds = max
        .to_str()
        .and_then(|s| s.parse().ok())
        .filter(|s| (5..=300).contains(s))
        .ok_or("invalid duration (5..=300 seconds)")?;
    let mut file = File::create_new(path).map_err(|e| e.to_string())?;
    let mut report = run_watch(seconds).unwrap_or_else(|e| {
        json!({"verdict":"InvalidOrIncomplete",
        "problem":e,"native_dock_pass":false})
    });
    report["probe"] = json!("plugin-dock-recovery");
    report["artifact_sha256"] = json!(
        crate::sha256_hex(&std::env::current_exe().map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
    );
    writeln!(file, "{report}").map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    println!("{report}");
    let clean = report["wgc_sink_released"] == true && report["capture_stop_error"].is_null();
    Ok(match report["verdict"].as_str() {
        Some("DxgiLossObserved")
            if clean
                && report["invalidated"]["stale_rejected"] == true
                && report["invalidated"]["slate"]
                    .as_f64()
                    .is_some_and(|x| x > 0.95)
                && report["invalidated"]["green"]
                    .as_f64()
                    .is_some_and(|x| x < 0.01) =>
        {
            0
        }
        Some("NotRun") if clean => 2,
        _ => 1,
    })
}
