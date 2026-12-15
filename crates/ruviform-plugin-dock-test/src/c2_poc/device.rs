//! Real-device acquisition only. Missing desktop, ETW, leak and independent
//! ABI observations cannot be inferred from a completed VST3 recording.
use super::super::{device_audio::DeviceArm, state};
use super::{
    Display, Duration, EndpointBounds, EndpointDetachStatus, Instant, L1EditorOps, Live,
    OutOfProcessIsolation, OutOfProcessSpec, Path, PluginHost, Resources, Value, Vst3Library,
    capture, editor_size, fixture_lib_name, json, open_floating_session, require, runner_file_name,
    send_key, settle, thread, win32,
};
use crate::dock_device_plan::{Mode, PLAN, Run, SCHEMA};
use ruviform_plugin_core::{GuiModifiers, GuiPointerButton, GuiPointerEvent, GuiPointerKind};
use ruviform_plugin_host::HostCommand;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::{
    Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW},
    UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
    },
};

#[path = "device_wgc.rs"]
mod device_wgc;
const MARKER: &[(&str, &str)] = &[("RVF_C4_MARKER", "1")];

fn now() -> Result<i64, String> {
    let mut ticks = 0;
    // SAFETY: live, writable local; QPC does not retain the pointer.
    unsafe { QueryPerformanceCounter(&raw mut ticks) }.map_err(|e| e.to_string())?;
    Ok(ticks)
}

fn size(host: &mut PluginHost, live: &mut Live, pair: bool, small: bool) -> Result<(), String> {
    let h = live.handle;
    let mut value = editor_size();
    (value.width, value.height) = if pair {
        (800.0, 540.0)
    } else if small {
        (1904.0, 1068.0)
    } else {
        (1920.0, 1080.0)
    };
    live.current()?
        .set_size(&mut L1EditorOps::new(host, h), value)
        .map_err(|e| format!("SetGuiSize: {e:?}"))
}

fn place(hwnd: u64, x: i32, y: i32, width: i32, height: i32) -> Result<(), String> {
    let outer = win32::window_rect(hwnd)?;
    let client = win32::client_screen_rect(hwnd)?;
    win32::set_window_pos(
        hwnd,
        x + outer.left - client.left,
        y + outer.top - client.top,
        width + outer.width() - client.width(),
        height + outer.height() - client.height(),
        win32::SWP_NOACTIVATE | win32::SWP_NOZORDER,
        0,
    )
}

fn fit(d: &Display, x: i32, y: i32) -> Result<(), String> {
    let frame = &d.surface.frame;
    place(
        d.surface.dock.hwnd(),
        x,
        y,
        i32::try_from(frame.width).map_err(|e| e.to_string())?,
        i32::try_from(frame.height).map_err(|e| e.to_string())?,
    )
}

struct Leg<'a> {
    live: &'a mut Live,
    pos: (i32, i32),
    display: Option<Display>,
    paints: device_wgc::Paints,
}

impl Leg<'_> {
    fn open(&mut self, host: &mut PluginHost, mode: Mode, seconds: u32) -> Result<(), String> {
        if !mode.open() {
            return Ok(());
        }
        let a = &mut *self.live;
        (a.id, a.container, a.editor) =
            open_floating_session(host, &mut a.sessions, a.handle, a.pid)?;
        size(host, a, mode.two(), false)?;
        let (x, y) = self.pos;
        let (width, height) = if mode.two() { (800, 540) } else { (1920, 1080) };
        place(a.container, x, y, width, height)?;
        settle(100);
        let client = win32::client_rect(a.editor)?;
        require(
            (client.width(), client.height()) == (width, height),
            "fixture editor rejected dimensions",
        )?;
        if mode.capture() {
            let d = self.display.insert(Display::open(a, x, seconds)?);
            // WGC captures the complete container, not just the editor
            // client. Compensate for non-client chrome, then measure the
            // actual result independently on every capture callback.
            let outer = win32::window_rect(a.container)?;
            let cw = i32::try_from(d.surface.frame.width).map_err(|e| e.to_string())?;
            let ch = i32::try_from(d.surface.frame.height).map_err(|e| e.to_string())?;
            win32::set_window_pos(
                a.container,
                x,
                y,
                outer.width() + width - cw,
                outer.height() + height - ch,
                win32::SWP_NOACTIVATE,
                1,
            )?;
            settle(150);
            d.tick(a)?;
            let sink = d.surface.capture.as_ref().ok_or("missing WGC")?.sink();
            self.paints.begin(sink, seconds)?;
            fit(d, x, y)?;
            // Surface::start used a smaller initial viewport. Align the
            // captured container with the final surface, not its old inset.
            win32::set_window_pos(
                a.container,
                x,
                y,
                0,
                0,
                win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
                1,
            )?;
        }
        Ok(())
    }

    fn tick(&mut self, mode: Mode) -> Result<(), String> {
        if let Some(d) = &mut self.display {
            let old_size = (d.surface.frame.width, d.surface.frame.height);
            let previous = d.surface.frame.seq;
            let submit = now()?;
            d.tick(self.live)?;
            if d.surface.frame.seq != previous {
                self.paints
                    .record(&d.surface.frame, self.live.pid, submit)?;
            }
            if old_size != (d.surface.frame.width, d.surface.frame.height) {
                fit(d, self.pos.0, self.pos.1)?;
            }
        } else if mode.open() {
            require(
                win32::editor(self.live.container, self.live.pid) == Some(self.live.editor),
                "floating editor vanished",
            )?;
            win32::redraw_window(self.live.container);
        }
        Ok(())
    }

    fn close(&mut self, host: &mut PluginHost) -> Result<(), String> {
        let surface = self
            .display
            .take()
            .map_or(Ok(()), |mut d| d.surface.close_window());
        let live = &mut *self.live;
        let session = if live.sessions.session(live.id).is_some() {
            live.close(host)
        } else {
            Ok(())
        };
        surface.and(session)
    }

    fn generation(&self) -> Option<u64> {
        self.display
            .as_ref()?
            .surface
            .frame
            .route
            .as_ref()
            .map(crate::dock_routing::Route::generation)
    }

    fn editor(&self) -> u64 {
        if self.live.sessions.session(self.live.id).is_some() {
            self.live.editor
        } else {
            0
        }
    }

    fn dock(&self) -> u64 {
        self.display.as_ref().map_or(0, |d| d.surface.dock.hwnd())
    }

    fn stream(&self) -> Value {
        json!({"pid":self.live.pid,"handle":format!("{:?}",self.live.handle),
            "generation":self.live.handle.generation()})
    }
}

#[derive(Default)]
struct Activity {
    steps: u64,
    resize_qpc: Vec<[i64; 2]>,
    keys: Vec<Value>,
    clicks: Vec<Value>,
}

impl Activity {
    fn report(self) -> Value {
        json!({"steps":self.steps,"resizes":self.resize_qpc.len(),
          "resize_qpc":self.resize_qpc,"key_pairs":self.keys.len(),
          "schedule":"fixed:no-rng","tick_ns":16_666_667,"click_every":60,"click_phase":31,
          "resize_every":6,"key_warmup_ticks":3,
          "keys":self.keys,"clicks":self.clicks})
    }

    fn drive(&mut self, host: &mut PluginHost, live: &mut Live, mode: Mode) -> Result<(), String> {
        // These are host commands, not evidence of hardware input. Join against
        // the independently observed receipt in the child marker, not this call.
        let h = live.handle;
        if mode.open()
            && self.steps >= 3
            && self
                .steps
                .is_multiple_of(if mode == Mode::Keys { 3 } else { 60 })
        {
            let qpc = now()?;
            send_key(host, h, 'b', 0x42).map_err(|e| format!("SendGuiKey: {e:?}"))?;
            self.keys
                .push(json!({"id":self.keys.len()+self.clicks.len()+1,"qpc":qpc}));
        }
        if mode.open() && self.steps % 60 == 31 {
            let qpc = now()?;
            for kind in [
                GuiPointerKind::ButtonDown(GuiPointerButton::Left),
                GuiPointerKind::ButtonUp(GuiPointerButton::Left),
            ] {
                host.execute(HostCommand::SendGuiPointer {
                    handle: h,
                    event: GuiPointerEvent {
                        kind,
                        x: 128.,
                        y: 88.,
                        modifiers: GuiModifiers::NONE,
                    },
                })
                .map_err(|e| format!("SendGuiPointer: {e:?}"))?;
            }
            self.clicks
                .push(json!({"id":self.keys.len()+self.clicks.len()+1,"qpc":qpc}));
        }
        if mode == Mode::Resize && self.steps.is_multiple_of(6) {
            // Bracket SetGuiSize on the UI thread. This is NOT the time a
            // resize became visible, nor proof that it caused a callback loss.
            let begin = now()?;
            size(host, live, false, self.resize_qpc.len().is_multiple_of(2))?;
            self.resize_qpc.push([begin, now()?]);
        }
        self.steps += 1;
        Ok(())
    }
}

struct Trial<'a> {
    mode: Mode,
    a: Leg<'a>,
    b: Option<Leg<'a>>,
}

impl Trial<'_> {
    // The lab owns native sessions and WGC routes, not production UI
    // lease ledgers or driver textures. Keep those unknown, not zero.
    fn ownership(&self) -> Result<Value, String> {
        let (issued, released) = crate::c2_poc::DOCKS.with(|map| {
            let map = map.borrow();
            (map.registered, map.released)
        });
        let mut active = Vec::new();
        let mut routes = Vec::new();
        for leg in std::iter::once(&self.a).chain(&self.b) {
            if let Some(id) = leg.live.sessions.session_for_instance(leg.live.handle) {
                require(id == leg.live.id, "foreign editor session")?;
                active.push(
                    json!({"pid":leg.live.pid,"slot":id.slot(),"generation":id.generation()}),
                );
            }
            if let Some(generation) = leg.generation() {
                require(leg.dock() != 0, "retired dock still active")?;
                routes.push(json!({"pid":leg.live.pid,"hwnd":leg.dock(),"generation":generation}));
            }
        }
        require(
            issued.checked_sub(released) == Some(routes.len() as u64),
            "unbalanced dock registry",
        )?;
        Ok(json!({"qpc":now()?,"registered":issued,"released":released,
            "sessions":active,"routes":routes,"texture_count":null,"parent_leases":null}))
    }
    fn counters(&self, host: &PluginHost) -> Value {
        Value::Array(
            std::iter::once(&self.a)
                .chain(&self.b)
                .map(|leg| {
                    host.audio_counters(leg.live.handle)
                        .map_or(Value::Null, |c| {
                            json!({
                "pid":leg.live.pid,"dropped_submits":c.dropped_submits,
                "slot_busy":c.dropped_submits_slot_busy,"channel_full":c.dropped_submits_chan_full,
                "results_failed":c.results_failed_observed,"results_dropped":c.results_dropped})
                        })
                })
                .collect(),
        )
    }

    fn info(&self) -> Value {
        let a = &self.a;
        let b = self.b.as_ref();
        json!({"arm":self.mode.name(),"pid":a.live.pid,"handle":format!("{:?}",a.live.handle),
            "editor_hwnd":a.editor(),"dock_hwnd":a.dock(),"generation":a.generation(),
            "sibling_pid":b.map(|x|x.live.pid),"sibling_handle":b.map(|x|format!("{:?}",x.live.handle)),
            "sibling_editor_hwnd":b.map(Leg::editor),"sibling_dock_hwnd":b.map(Leg::dock),
            "sibling_generation":b.and_then(Leg::generation)})
    }

    fn drive(
        &mut self,
        host: &mut PluginHost,
        seconds: u32,
        worker: &DeviceArm,
        row: &mut Value,
    ) -> Result<(), String> {
        let mut pids = vec![self.a.live.pid];
        if let Some(b) = &self.b {
            pids.push(b.live.pid);
        }
        let mut resources = Resources::begin(&pids)?;
        let mut ownership = Vec::with_capacity(seconds as usize + 1);
        let mut activity = Activity::default();
        if self.mode == Mode::Resize {
            activity.resize_qpc.reserve((seconds as usize + 4) * 10);
        }
        let mut second = Activity::default();
        let mut tick = Instant::now();
        let deadline = tick + Duration::from_secs(u64::from(seconds) + 3);
        let mut sample = tick + Duration::from_secs(1);
        while !worker.is_finished() {
            require(win32::pump_messages(), "UI pump quit")?;
            let time = Instant::now();
            require(time < deadline, "WASAPI duration watchdog")?;
            if time >= sample {
                resources.tick(&pids)?;
                ownership.push(self.ownership()?);
                sample += Duration::from_secs(1);
            }
            if time >= tick {
                self.a.tick(self.mode)?;
                if let Some(b) = &mut self.b {
                    b.tick(self.mode)?;
                    second.drive(host, b.live, self.mode)?;
                }
                activity.drive(host, self.a.live, self.mode)?;
                let step = Duration::from_nanos(16_666_667);
                tick += step;
                if tick < time {
                    tick = time + step;
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        row["key_period_ticks"] = json!(if self.mode == Mode::Keys { 3 } else { 60 });
        row["activity"] = activity.report();
        if self.b.is_some() {
            row["sibling_activity"] = second.report();
        }
        row["resources"] = resources.metrics();
        row["resources"]["ownership"] = Value::Array(ownership);
        Ok(())
    }

    fn measure(&mut self, host: &mut PluginHost, run: &Run, row: &mut Value) -> Result<(), String> {
        let mut tokens = Vec::new();
        let before = self.counters(host);
        let mut prepare = |leg: &Leg<'_>| {
            let endpoint = host
                .prepare_endpoint(
                    leg.live.handle,
                    EndpointBounds {
                        max_frames: 512,
                        channels: 2,
                    },
                )
                .map_err(|e| format!("prepare endpoint: {e:?}"))?;
            tokens.push(endpoint.detach_token().ok_or("missing detach token")?);
            Ok::<_, String>(endpoint)
        };
        let endpoints = (|| {
            let primary = prepare(&self.a)?;
            let sibling = self.b.as_ref().map(prepare).transpose()?;
            Ok::<_, String>((primary, sibling))
        })();
        let result = (|| {
            let (primary, sibling) = endpoints?;
            let path = run.dir.join(format!("{}.audio.jsonl", self.mode.name()));
            let worker = DeviceArm::start(primary, sibling, run.seconds, path)?;
            let start = i64::try_from(worker.start_qpc()).map_err(|e| e.to_string())?;
            row["start_qpc"] = json!(start);
            let mut live = self.info();
            live["start_qpc"] = json!(start);
            let drive = run
                .publish(live.clone(), "start", start)
                .and_then(|()| self.drive(host, run.seconds, &worker, row));
            if drive.is_err() {
                worker.cancel();
            }
            let end = now()?;
            // Stop the observer clock before the non-RT trace writer starts.
            row["end_qpc"] = json!(end);
            live["end_qpc"] = json!(end);
            let publish = run.publish(live, "stop", end);
            let (a, b, mut audio) = worker.stop()?;
            settle(120);
            require(
                b.is_some() == self.b.is_some(),
                "endpoint cardinality changed",
            )?;
            drop((a, b));
            audio["streams"] = Value::Array(
                std::iter::once(&self.a)
                    .chain(&self.b)
                    .zip(&tokens)
                    .map(|(leg, token)| {
                        let mut stream = leg.stream();
                        stream["host_run"] = json!(token.host_run().to_string());
                        stream["slot"] = json!(token.slot());
                        stream["attach_sequence"] = json!(token.attach_sequence());
                        stream
                    })
                    .collect(),
            );
            row["audio"] = audio;
            drive?;
            publish?;
            require(row["audio"]["complete"] == true, "incomplete WASAPI trace")?;
            self.write_visual(run, row, start, end)?;
            if let Some(d) = &mut self.a.display {
                row["visual"]["display"] = d.metrics()?;
            }
            if let Some(d) = self.b.as_mut().and_then(|b| b.display.as_mut()) {
                row["visual"]["sibling"] = d.metrics()?;
            }
            Ok::<_, String>(())
        })();
        // Never short-circuit the second release when an arm or first detach failed.
        let returned = tokens
            .into_iter()
            .map(|token| host.finalize_endpoint_detach_receipt(token))
            .filter(|receipt| receipt.status == EndpointDetachStatus::Success)
            .count();
        let detached = returned == if self.mode.two() { 2 } else { 1 };
        row["endpoint_returned"] = json!(detached);
        row["host_counters_including_warmup"] =
            json!({"before":before,"after":self.counters(host)});
        result.and(require(detached, "endpoint not returned"))
    }

    fn record(
        &mut self,
        host: &mut PluginHost,
        run: &mut Run,
        budget: &mut crate::dock_device_signal::Budget,
    ) -> Result<(), String> {
        let mut row = self.info();
        let before = self.ownership()?;
        let result = (|| {
            run.publish(self.info(), "before", now()?)?;
            settle(1000);
            self.a.open(host, self.mode, run.seconds)?;
            if let Some(b) = &mut self.b {
                b.open(host, self.mode, run.seconds)?;
            }
            row = self.info();
            row["gui_mask"] = json!(gui_bits(host, self.a.live)?);
            if let Some(second) = &self.b {
                row["sibling_gui_mask"] = json!(gui_bits(host, second.live)?);
            }
            run.publish(self.info(), "ready", now()?)?;
            settle(2000);
            self.measure(host, run, &mut row)
        })();
        let a = self.a.close(host);
        let b = self.b.as_mut().map_or(Ok(()), |leg| leg.close(host));
        let status = result.and(a).and(b).and(capture::ensure_clean());
        row["ownership_before"] = before;
        let after = self.ownership()?;
        require(
            after["sessions"] == json!([]) && after["routes"] == json!([]),
            "session or route survived close",
        )?;
        row["ownership_after"] = after;
        row["kind"] = json!("arm");
        row["error"] = json!(status.as_ref().err());
        let gate = status.and_then(|()| {
            let continuation = budget.observe(self.mode.name(), &row["audio"])?;
            if let Some(continuation) = continuation {
                row["resize_p99_continue"] = continuation.evidence();
            }
            Ok(())
        });
        row["halt"] = json!(gate.as_ref().err());
        let write = run.row(row);
        run.publish(self.info(), "post-close", now()?)?;
        settle(2000);
        write.and(gate)
    }
}

fn gui_bits(host: &PluginHost, live: &Live) -> Result<u32, String> {
    use ruviform_plugin_core::wire::{WIRE_CAPABILITY_GUI_DOCKED, WIRE_CAPABILITY_GUI_FLOATING};
    let mask = host
        .negotiated_gui_capabilities(live.handle)
        .map_err(|e| e.to_string())?;
    require(
        mask & WIRE_CAPABILITY_GUI_FLOATING != 0 && mask & WIRE_CAPABILITY_GUI_DOCKED == 0,
        "requires floating-only mechanism advertisement",
    )?;
    Ok(mask)
}

fn series(
    host: &mut PluginHost,
    id: &str,
    run: &mut Run,
    resize_p99_continue: bool,
) -> Result<(), String> {
    let mut a = Live::begin(host, id, MARKER)?;
    let mut b = None;
    let result = (|| {
        require(
            state(host, a.handle)?.len() == 48,
            "use matching c3-fixture",
        )?;
        a.close(host)?;
        let mut budget =
            crate::dock_device_signal::Budget::with_resize_p99_continue(resize_p99_continue);
        for mode in PLAN {
            if mode == Mode::Closed2 {
                let second = b.insert(Live::begin(host, id, MARKER)?);
                require(
                    second.pid != a.pid && second.handle != a.handle,
                    "aliased instances",
                )?;
                second.close(host)?;
            }
            let mut trial = Trial {
                mode,
                a: Leg {
                    live: &mut a,
                    pos: if mode.two() { (24, 80) } else { (0, 0) },
                    display: None,
                    paints: device_wgc::Paints::default(),
                },
                b: b.as_mut().map(|live| Leg {
                    live,
                    pos: (960, 80),
                    display: None,
                    paints: device_wgc::Paints::default(),
                }),
            };
            trial.record(host, run, &mut budget)?;
        }
        Ok::<_, String>(())
    })();
    // The sidecar checks for live peers. End that observation after the
    // final post-close sample and before deliberately retiring either PID.
    let notify = now().and_then(|ticks| {
        run.publish(
            json!({"arm":"pair","error":result.as_ref().err()}),
            "end",
            ticks,
        )
    });
    settle(250);
    let mut out = json!({"kind":"end"});
    let cleanup = a.cleanup(host, &mut out);
    let sibling = b.as_mut().map_or(Ok(()), |other| {
        let mut metrics = json!({});
        let status = other.cleanup(host, &mut metrics);
        out["sibling_cleanup"] = metrics["cleanup"].take();
        status
    });
    let status = result
        .and(notify)
        .and(cleanup)
        .and(sibling)
        .and(capture::ensure_clean());
    // Positive control is a separate, explicit private audio stream. Never
    // infer a detected xrun from deliberately missing its service deadline.
    let status = status.and_then(|()| {
        if std::env::var("RVF_C4_ETW_CONTROL").as_deref() == Ok("1") {
            out["control"] = DeviceArm::control()?;
        }
        Ok(())
    });
    out["error"] = json!(status.as_ref().err());
    status.and(run.row(out))
}

pub fn run(path: &Path) -> Result<(), String> {
    require(!cfg!(debug_assertions), "NotRun: use --release")?;
    require(
        std::env::var_os("RUVIFORM_L1_REAL_PLUGIN_DIR").is_none(),
        "unset fixture override",
    )?;
    let machine = std::env::var("RVF_C4_MACHINE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or("set RVF_C4_MACHINE with Windows build, CPU, GPU, driver and display")?;
    let seconds = std::env::var("RVF_C4_SECONDS")
        .unwrap_or_else(|_| "60".to_owned())
        .parse::<u32>()
        .map_err(|e| e.to_string())?;
    let resize_p99_continue = match std::env::var("RVF_C4_RESIZE_P99_CONTINUE") {
        Ok(value) if value == "0" => false,
        Ok(value) if value == "1" => true,
        Err(std::env::VarError::NotPresent) => false,
        _ => return Err("RVF_C4_RESIZE_P99_CONTINUE: 0 or 1".into()),
    };
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("no binary directory")?;
    let fixture = dir.join(fixture_lib_name());
    let runner = dir.join(runner_file_name());
    let hash = |p: &Path| crate::sha256_hex(p).map_err(|e| format!("{}: {e}", p.display()));
    let digests = (hash(&exe)?, hash(&runner)?, hash(&fixture)?);
    let mut hz = 0;
    // SAFETY: query fixed-size Win32 outputs with matching structure size
    // before loading the fixture or creating any windows on this process.
    let (display, dpi) = unsafe {
        QueryPerformanceFrequency(&raw mut hz).map_err(|e| e.to_string())?;
        require(
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0,
            "DPI setup failed",
        )?;
        let mut mode = DEVMODEW {
            dmSize: u16::try_from(size_of::<DEVMODEW>()).map_err(|e| e.to_string())?,
            ..Default::default()
        };
        require(
            EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &raw mut mode) != 0,
            "no active desktop",
        )?;
        (mode, GetDpiForSystem())
    };
    let mut run = Run::create(path, seconds, hz)?;
    run.row(
        json!({"kind":"run","schema":SCHEMA,"abi":"vst3","release":true,
        "machine":machine,"os":std::env::consts::OS,"arch":std::env::consts::ARCH,
        "host_pid":std::process::id(),"executable_sha256":digests.0,
        "runner_sha256":digests.1,"fixture_sha256":digests.2,"seconds":seconds,
        "monitor_count":win32::display_monitors().len(),"width":display.dmPelsWidth,
        "height":display.dmPelsHeight,"refresh_hz":display.dmDisplayFrequency,"dpi":dpi}),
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
    series(&mut host, descriptor.id, &mut run, resize_p99_continue)
}
