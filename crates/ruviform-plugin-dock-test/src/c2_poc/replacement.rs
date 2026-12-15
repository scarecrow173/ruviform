//! Test-only, opt-in C3.13 extension. One WASAPI endpoint belongs to B
//! throughout. A and A' use distinct-from-B, non-device host blocks.
//! The input is test wire traffic, never hardware input or a product mode.
use super::super::COMMAND_TIMEOUT;
use super::{
    BLOCK_FRAMES_U32, EndpointBounds, FAULT_EXIT_42, Live, PluginHandle, PluginHost, Surface,
    Value, arm_fault, capture, device_audio::DeviceArm, functional, json, require, send_key,
    session_id_json, settle, win32,
};
use crate::c2_poc::{BLOCK_FRAMES, submit_block};
use crate::c2_poc::{
    DOCKS, Recorder, fixture_lib_name, marker::Token, pace_submit, runner_file_name,
};
use ruviform_plugin_core::wire;
use ruviform_plugin_host::{OutOfProcessIsolation, OutOfProcessSpec};
use ruviform_plugin_vst3::host::Vst3Library;
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Weak},
};

#[path = "pair_device.rs"]
mod pair_device;

const MARKERS: &[(&str, &str)] = &[("RVF_C4_MARKER", "1"), ("RVF_FUNCTIONAL_MARKER", "1")];

#[derive(Clone, Copy)]
enum Fixture {
    Vst3,
    #[cfg(feature = "c5-clap")]
    Clap,
}

impl Fixture {
    fn case(self) -> &'static str {
        match self {
            Self::Vst3 => "VST3-pair",
            #[cfg(feature = "c5-clap")]
            Self::Clap => "CLAP-pair",
        }
    }

    fn runner(self) -> String {
        match self {
            Self::Vst3 => runner_file_name(),
            #[cfg(feature = "c5-clap")]
            Self::Clap => crate::c2_poc::clap::RUNNER.to_owned(),
        }
    }

    fn class(self) -> &'static str {
        match self {
            Self::Vst3 => crate::c2_poc::EDITOR_CLASS,
            #[cfg(feature = "c5-clap")]
            Self::Clap => crate::c2_poc::clap::CLASS,
        }
    }

    fn color(self) -> fn(&crate::ospix::PixelCapture) -> f64 {
        match self {
            Self::Vst3 => crate::c2_poc::green_fraction,
            #[cfg(feature = "c5-clap")]
            Self::Clap => |p| crate::c2_poc::color_fraction(p, crate::clap_controls::blue),
        }
    }

    fn run(self, args: &[std::ffi::OsString]) -> Result<(), String> {
        let [mode, path] = args else {
            return Err(
                "expected --pair-replacement (VST3) or --pair (CLAP), then NEW_OUTPUT_DIRECTORY"
                    .into(),
            );
        };
        let (expected, log, abi, fixture_file) = match self {
            Self::Vst3 => (
                "--pair-replacement",
                "pair.jsonl",
                "vst3",
                fixture_lib_name(),
            ),
            #[cfg(feature = "c5-clap")]
            Self::Clap => (
                "--pair",
                "clap-pair.jsonl",
                "clap",
                "ruviform_plugin_test_clap.dll".to_owned(),
            ),
        };
        let paired_device = match self {
            Self::Vst3 => mode == "--pair-replacement-device",
            #[cfg(feature = "c5-clap")]
            Self::Clap => mode == "--pair-device",
        };
        require(
            (mode == expected || paired_device)
                && !cfg!(debug_assertions)
                && cfg!(target_arch = "x86_64"),
            "interactive release x64 only",
        )?;
        for (key, _) in std::env::vars_os() {
            let key = key.to_string_lossy().to_ascii_uppercase();
            require(
                !key.starts_with("RVF_") && !key.starts_with("RUVIFORM_L1_"),
                "use clean shell without fixture overrides",
            )?;
        }
        // SAFETY: set once before allocating windows in this test process.
        require(
            unsafe {
                windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                    windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                )
            } != 0,
            "DPI setup",
        )?;
        let screens = win32::display_monitors();
        require(
            screens.len() == 1
                && screens[0].1
                && screens[0].0.width() >= 1920
                && screens[0].0.height() >= 1080,
            "one unobscured 1920x1080 desktop required",
        )?;
        let out = PathBuf::from(path);
        fs::create_dir(&out).map_err(|e| format!("new directory required: {e}"))?;
        let out = fs::canonicalize(out).map_err(|e| e.to_string())?;
        let mut rec = Recorder::create(&out.join(log))?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dir = exe.parent().ok_or("executable directory")?;
        let fixture = dir.join(fixture_file);
        let runner_name = self.runner();
        let runner = dir.join(&runner_name);
        let hash = |p: &Path| crate::sha256_hex(p).map_err(|e| e.to_string());
        // Keep the selected module loaded through descriptor use. The
        // dedicated runner independently checks the actual ABI at bind.
        let vst3;
        #[cfg(feature = "c5-clap")]
        let clap;
        let descriptor = match self {
            Self::Vst3 => {
                vst3 = Vst3Library::load(&fixture).map_err(|e| e.to_string())?;
                *vst3
                    .descriptors()
                    .iter()
                    .find(|d| d.name == "test_editor")
                    .ok_or("missing VST3 test_editor")?
            }
            #[cfg(feature = "c5-clap")]
            Self::Clap => {
                clap = ruviform_plugin_clap::host::ClapLibrary::load(&fixture)
                    .map_err(|e| e.to_string())?;
                crate::clap_controls::editor(clap.descriptors())
                    .ok_or("missing unique CLAP test_editor")?
            }
        };
        emit(
            &mut rec,
            self,
            "identity",
            json!({"host":std::process::id(),"abi":abi,
            "exe":hash(&exe)?,"fixture":hash(&fixture)?,"runner":hash(&runner)?,"fixture_id":descriptor.id,
            "editor_class":self.class(),"native_dock_pass":false,"hardware_input":false}),
        );
        let mut host = PluginHost::new();
        let mut spec = OutOfProcessSpec::new(descriptor, runner.into_os_string());
        spec.isolation = OutOfProcessIsolation::Dedicated;
        spec.command_timeout = COMMAND_TIMEOUT;
        host.register_out_of_process(spec)
            .map_err(|e| e.to_string())?;
        capture::ensure_clean()?;
        require(
            win32::fixture_runners_named(&runner_name)?.is_empty(),
            "existing test runners: use a clean session",
        )?;
        #[cfg(feature = "c5-clap")]
        if let Self::Clap = self {
            let path = out.to_str().ok_or("output directory must be UTF-8")?;
            // SAFETY: Windows process environment calls are thread-safe on
            // this platform. Set this once before spawning measured threads;
            // each owned CLAP child writes a distinct PID-keyed journal.
            unsafe { std::env::set_var("RVF_CLAP_PAIR_LOG_DIR", path) };
        }
        let mut b = Side::open(&mut host, descriptor.id, self, 910)?;
        let result = run_audio(
            &mut host,
            descriptor.id,
            self,
            &mut b,
            &out,
            &mut rec,
            paired_device,
        );
        let cleanup = b.finish(&mut host, &mut rec, "retire-B");
        let (registered, released) = DOCKS.with(|r| {
            let d = r.borrow();
            (d.registered, d.released)
        });
        let no_runners = win32::fixture_runners_named(&runner_name).is_ok_and(|r| r.is_empty());
        let end = result
            .and(cleanup)
            .and_then(|()| capture::ensure_clean())
            .and_then(|()| {
                require(
                    registered == 3 && released == 3 && no_runners,
                    "dock registrations not balanced",
                )
            });
        rec.row_json(
            self.case(),
            "end",
            "Required",
            if end.is_ok() { "Pass" } else { "Fail" },
            None,
            json!({"no_runners":no_runners,"registered":registered,"released":released,
                "host":std::process::id(),"error":end.as_ref().err()}),
            "end of controlled sequence; separate audit required",
        );
        end
    }
}

struct Side {
    fixture: Fixture,
    live: Live,
    surface: Surface,
    sink: Weak<capture::FrameSink>,
    marker: Option<Token>,
}

impl Side {
    fn open(host: &mut PluginHost, id: &str, fixture: Fixture, x: i32) -> Result<Self, String> {
        let mut live = match fixture {
            Fixture::Vst3 => Live::begin(host, id, MARKERS)?,
            #[cfg(feature = "c5-clap")]
            Fixture::Clap => Live::begin_named(host, id, &fixture.runner(), fixture.class())?,
        };
        let started = (|| {
            require(
                host.negotiated_gui_capabilities(live.handle)
                    .is_ok_and(|caps| caps & 0x11 == wire::WIRE_CAPABILITY_GUI_FLOATING),
                "expected Floating only",
            )?;
            let surface = Surface::start_for(
                live.handle,
                live.pid,
                live.container,
                live.editor,
                x,
                fixture.class(),
                fixture.color(),
            )?;
            functional::title(
                &surface,
                if x == 32 {
                    "A: automatic replacement - no input"
                } else {
                    "B: automatic survivor - no input"
                },
            )?;
            // Keep the two unscaled marker ROIs separate. Never move a source
            // owned by another process, or use an operator-supplied HWND.
            let dock = surface.dock.hwnd();
            let client = win32::client_rect(dock)?;
            let outer = win32::window_rect(dock)?;
            let w = i32::try_from(surface.frame.width).map_err(|_| "invalid source width")?;
            let h = i32::try_from(surface.frame.height).map_err(|_| "invalid source height")?;
            require(
                (192..=840).contains(&w) && (96..=800).contains(&h),
                "unsupported source size",
            )?;
            win32::set_window_pos(
                dock,
                x,
                60,
                outer.width() - client.width() + w,
                outer.height() - client.height() + h,
                win32::SWP_NOZORDER | win32::SWP_NOACTIVATE,
                0,
            )?;
            require(
                win32::container(live.pid) == Some(live.container),
                "foreign source",
            )?;
            functional::align_source(&surface, &live)?;
            let sink = Arc::downgrade(surface.capture.as_ref().ok_or("no capture")?.sink());
            Ok::<_, String>((surface, sink))
        })();
        match started {
            Ok((surface, sink)) => Ok(Self {
                fixture,
                live,
                surface,
                sink,
                marker: None,
            }),
            Err(reason) => {
                let cleanup =
                    live.cleanup_for(host, &mut json!({}), &fixture.runner(), fixture.class());
                Err(format!("{reason}; partial-open cleanup={cleanup:?}"))
            }
        }
    }

    fn observe(&mut self, host: &mut PluginHost, key: Option<u8>) -> Result<Value, String> {
        let start = functional::qpc()?;
        let mut count = self.marker.map_or(0, |t| t.event);
        if let Some(code) = key {
            send_key(
                host,
                self.live.handle,
                char::from(code.to_ascii_lowercase()),
                i16::from(code),
            )
            .map_err(|e| format!("wire key: {e:?}"))?;
            count += 1;
        }
        let (token, _, screen) = functional::receipt_for(
            &mut self.surface,
            (
                self.live.pid,
                self.live.container,
                self.live.editor,
                self.fixture.class(),
            ),
            start,
            count,
            u8::from(count > 0),
        )?;
        require(
            token.validate(self.marker, start, functional::qpc()?)?,
            "stale optical token",
        )?;
        let route = self
            .surface
            .frame
            .route
            .as_ref()
            .ok_or("missing capture route")?;
        let handle = self.live.handle;
        self.marker = Some(token);
        let editor_title = win32::window_text(self.live.editor);
        Ok(
            json!({"pid":self.live.pid,"editor":self.live.editor,"container":self.live.container,
            "handle":[handle.slot(),handle.generation()],"session":session_id_json(self.live.id),
            "route":route.generation(),"captured":self.surface.frame.seq,"start":start,"wire":key,"editor_title":editor_title,
            "wgc":{"child":token.child,"generation":token.generation,"seq":token.seq,"event":token.event,
                "kind":token.kind,"qpc":token.qpc},"display":screen}),
        )
    }

    fn finish(
        mut self,
        host: &mut PluginHost,
        rec: &mut Recorder,
        name: &str,
    ) -> Result<(), String> {
        let shared = Rc::downgrade(&self.surface.dock.shared);
        let closed = self.surface.close_window();
        drop(self.surface);
        let mut m = json!({"pid":self.live.pid, "dock_closed":closed.is_ok(),
            "registration_gone":shared.upgrade().is_none(),"capture_gone":self.sink.upgrade().is_none()});
        let cleanup =
            self.live
                .cleanup_for(host, &mut m, &self.fixture.runner(), self.fixture.class());
        let result = closed.and(cleanup).and_then(|()| {
            require(
                shared.upgrade().is_none() && self.sink.upgrade().is_none(),
                "dock or WGC sink retained",
            )
        });
        rec.row_json(
            self.fixture.case(),
            name,
            "Required",
            if result.is_ok() { "Pass" } else { "Fail" },
            None,
            m,
            "retire only the dedicated fixture",
        );
        result
    }
}

fn emit(rec: &mut Recorder, fixture: Fixture, name: &str, m: Value) {
    rec.row_json(
        fixture.case(),
        name,
        "Required",
        "Pass",
        None,
        m,
        "controlled test-only observations",
    );
}

fn probe(host: &mut PluginHost, handle: PluginHandle, fresh: bool) -> Result<Value, String> {
    // Never send either A stimulus to a device. Both differ from B's
    // balanced sequence and from each other, even if a slot is recycled.
    let level = if fresh { -0.125_f32 } else { 0.5_f32 };
    let left = [level; BLOCK_FRAMES];
    let right = [-0.5 * level; BLOCK_FRAMES];
    let start = functional::qpc()?;
    for index in 0..10 {
        let block = submit_block(host, handle, &left, &right);
        require(
            block.matched && block.host_error.is_none() && (index < 2 || block.exact),
            "A block missing, substituted or not exact",
        )?;
        pace_submit();
    }
    Ok(
        json!({"handle":[handle.slot(),handle.generation()],"left":level,"prefill":2,
        "blocks":8,"matched_exact":8,"start":start,"end":functional::qpc()?}),
    )
}

fn exercise(
    host: &mut PluginHost,
    id: &str,
    fixture: Fixture,
    b: &mut Side,
    rec: &mut Recorder,
    device: &mut Option<pair_device::Evidence<'_>>,
) -> Result<(), String> {
    let mut a = Side::open(host, id, fixture, 32)?;
    let old_pid = a.live.pid;
    let old_handle = a.live.handle;
    let before = (|| {
        require(
            old_pid != b.live.pid && old_handle != b.live.handle,
            "A/B identity collision",
        )?;
        emit(rec, fixture, "A0", a.observe(host, None)?);
        emit(rec, fixture, "B0", b.observe(host, None)?);
        emit(rec, fixture, "A", a.observe(host, Some(b'A'))?);
        emit(rec, fixture, "B", b.observe(host, Some(b'B'))?);
        emit(rec, fixture, "a-audio", probe(host, old_handle, false)?);
        if let Some(device) = device {
            device.play(host, &a, false)?;
        }
        let frame = a.surface.frame.clone();
        let to_new = a.surface.queued()?;
        let to_other = a.surface.queued()?;
        let mut m = json!({"pid":old_pid,"start":functional::qpc()?});
        require(
            arm_fault(host, old_handle, FAULT_EXIT_42),
            "A fault unarmed",
        )?;
        a.live.after_exit(host, 42, &mut m)?;
        m["lost"] = a.surface.blank()?;
        m["end"] = json!(functional::qpc()?);
        emit(rec, fixture, "exit-A", m);
        Ok::<_, String>((frame, to_new, to_other))
    })();
    let done = a.finish(host, rec, "retire-A");
    let (frame, to_new, to_other) = before?;
    done?;
    emit(rec, fixture, "surviving-B", b.observe(host, Some(b'C'))?);
    let mut next = Side::open(host, id, fixture, 32)?;
    let after = (|| {
        require(
            next.live.pid != old_pid
                && next.live.pid != b.live.pid
                && next.live.handle != old_handle
                && next.live.handle != b.live.handle
                && host.lifecycle_state(old_handle).is_none(),
            "retired A still routable or ambiguous identity",
        )?;
        emit(rec, fixture, "new-A", next.observe(host, None)?);
        next.surface
            .reject_for(host, next.live.handle, &frame, to_new, fixture.color())?;
        b.surface
            .reject_for(host, b.live.handle, &frame, to_other, fixture.color())?;
        emit(
            rec,
            fixture,
            "reject",
            json!({"old_pid":old_pid,"targets":[next.live.pid,b.live.pid],
            "rejected_each":{"frames":1,"keys":2}}),
        );
        emit(rec, fixture, "new-A-clean", next.observe(host, None)?);
        emit(rec, fixture, "B-clean", b.observe(host, None)?);
        emit(rec, fixture, "new-A-key", next.observe(host, Some(b'D'))?);
        emit(rec, fixture, "B-key", b.observe(host, Some(b'E'))?);
        emit(
            rec,
            fixture,
            "new-A-audio",
            probe(host, next.live.handle, true)?,
        );
        if let Some(device) = device {
            device.play(host, &next, true)?;
        }
        // The last key sent to B must not change the new A optical marker.
        emit(rec, fixture, "new-A-final", next.observe(host, None)?);
        Ok::<(), String>(())
    })();
    let done = next.finish(host, rec, "retire-new-A");
    after.and(done)?;
    emit(rec, fixture, "B-final", b.observe(host, Some(b'F'))?);
    Ok(())
}

fn run_audio(
    host: &mut PluginHost,
    id: &str,
    fixture: Fixture,
    b: &mut Side,
    out: &Path,
    rec: &mut Recorder,
    paired_device: bool,
) -> Result<(), String> {
    let mut device = paired_device
        .then(|| pair_device::Evidence::open(out))
        .transpose()?;
    let endpoint = host
        .prepare_endpoint(
            b.live.handle,
            EndpointBounds {
                max_frames: BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("B endpoint: {e:?}"))?;
    let token = endpoint
        .detach_token()
        .ok_or("no B endpoint detach receipt")?;
    let arm = DeviceArm::start(endpoint, None, 60, out.join("audio.jsonl"))?;
    let result = exercise(host, id, fixture, b, rec, &mut device);
    settle(250);
    let alive = !arm.is_finished();
    arm.cancel();
    let (primary, _, mut report) = arm.stop()?;
    drop(primary);
    report["owner_pid"] = json!(b.live.pid);
    report["owner_handle"] = json!([b.live.handle.slot(), b.live.handle.generation()]);
    report["endpoint_returned"] = json!(
        host.finalize_endpoint_detach_receipt(token).status
            == ruviform_plugin_host::EndpointDetachStatus::Success
    );
    rec.row_json(
        fixture.case(),
        "wasapi",
        "Required",
        "NotRun",
        None,
        report,
        "continuous B; audit raw callbacks separately, not a device-xrun verdict",
    );
    result?;
    require(alive, "B audio ended early")
}

pub fn run() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.first().is_some_and(|s| s == "--observe") {
        functional::run()
    } else {
        Fixture::Vst3.run(&args)
    }
}

#[cfg(feature = "c5-clap")]
pub(in crate::c2_poc) fn run_clap(args: &[std::ffi::OsString]) -> Result<(), String> {
    Fixture::Clap.run(args)
}
