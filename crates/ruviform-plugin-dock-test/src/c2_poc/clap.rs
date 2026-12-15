//! RF#1242 independent, SendInput-driven CLAP fixture controls. No VST3 inference,
//! driver input, performance gate, or production capability promotion.
use super::{
    BLOCK_FRAMES_U32, Dock, GuiSize, HostCommand, HostReply, OutOfProcessIsolation,
    OutOfProcessSpec, ParentLease, PixelCapture, PluginHandle, PluginHost, ProcessConfig,
    SampleRate, WgcCapture, audio_block, capture, captured_to_pixel, color_fraction,
    park_behind_dock, poll_until, screen_capture_client, settle, win32, wire,
};
use crate::{clap_controls as controls, dock_routing, sha256_hex};
use ruviform_plugin_clap::host::ClapLibrary;
use ruviform_plugin_core::{GuiKeyDirection, GuiKeyEvent, GuiModifiers};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(super) const CLASS: &str = "RuviformClapTestEditor";
pub(super) const RUNNER: &str = "ruviform-plugin-test-clap-l1-runner.exe";
const TIMEOUT: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_millis(16);

fn row(out: &mut File, case: &str, sub: &str, mut value: Value) -> Result<(), String> {
    value["case"] = json!(case);
    value["sub"] = json!(sub);
    value["abi"] = json!("clap");
    writeln!(out, "{value}").map_err(|e| e.to_string())
}

/// Collect the control evidence in a new JSONL file. An exit code of zero
/// means the controls completed, never that C5.1 or C5.2 is accepted.
///
/// # Errors
/// Fails on missing/ambiguous artifacts, failed observations, I/O or teardown.
pub fn run(path: &Path) -> Result<(), String> {
    let mut out = File::create_new(path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let result = trial(&mut out);
    if let Err(reason) = &result {
        row(&mut out, "C5.1", "error", json!({"reason":reason}))?;
    }
    for case in ["C5.1", "C5.2"] {
        row(
            &mut out,
            case,
            "acceptance",
            json!({"verdict":"NotRun","native_dock_pass":false}),
        )?;
    }
    out.sync_all().map_err(|e| e.to_string())?;
    result
}

fn trial(out: &mut File) -> Result<(), String> {
    capture::ensure_clean()?;
    if std::env::var_os("RUVIFORM_L1_REAL_PLUGIN_DIR").is_some() {
        return Err("unset RUVIFORM_L1_REAL_PLUGIN_DIR; C5 requires sibling artifacts".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let fixture = exe.with_file_name("ruviform_plugin_test_clap.dll");
    let runner = exe.with_file_name(RUNNER);
    let digest = |p: &Path| sha256_hex(p).map_err(|e| format!("{}: {e}", p.display()));
    let hashes = (digest(&fixture)?, digest(&runner)?, digest(&exe)?);
    let library = ClapLibrary::load(&fixture).map_err(|e| e.to_string())?;
    let descriptor =
        controls::editor(library.descriptors()).ok_or("missing/ambiguous CLAP editor")?;
    let mut spec = OutOfProcessSpec::new(descriptor, runner.into_os_string());
    spec.isolation = OutOfProcessIsolation::Dedicated;
    let mut host = PluginHost::new();
    host.register_out_of_process(spec)
        .map_err(|e| e.to_string())?;
    let before = win32::fixture_runners_named(RUNNER)?;
    let Ok(HostReply::Instantiated { handle }) = host.execute(HostCommand::Instantiate {
        plugin_id: descriptor.id.to_owned(),
    }) else {
        return Err("CLAP dedicated Instantiate failed".into());
    };
    let pid = dock_routing::new_runner(&before, &win32::fixture_runners_named(RUNNER)?)
        .ok_or("dedicated CLAP runner absent or ambiguous")?;
    row(
        out,
        "C5.1",
        "identity",
        json!({
            "fixture_id":descriptor.id,"editor_class":CLASS,"fixture_sha256":hashes.0,
            "runner_sha256":hashes.1,"exe_sha256":hashes.2,"runner_pid":pid,"wire":wire::WIRE_VERSION
        }),
    )?;
    let dock = Dock::create(100, 100, 840, 620)?;
    let mut test = Trial { host, handle, pid };
    let result = test.measure(out, &dock);
    if result.is_err() {
        let _ = test.host.execute(HostCommand::CloseGui { handle });
    }
    // Run every teardown edge, even when one fails. Never emit a clean row
    // unless all commands, child exit, WGC join and dock release succeeded.
    let stop = test.exec(HostCommand::StopProcessing { handle });
    let off = test.exec(HostCommand::Deactivate { handle });
    let destroy = test.exec(HostCommand::Destroy { handle });
    drop(test);
    let counts = dock.finish()?;
    capture::ensure_clean()?;
    result?;
    stop?;
    off?;
    destroy?;
    poll_until(TIMEOUT, POLL, || {
        (!win32::fixture_runners_named(RUNNER).ok()?.contains(&pid)).then_some(())
    })
    .ok_or("CLAP runner did not exit")?;
    row(
        out,
        "C5.1",
        "cleanup",
        json!({
            "runner_gone":true,"windows_gone":true,"wgc_stopped":true,
            "registered":counts["registered"],"released":counts["released"]
        }),
    )
}

pub(super) struct Trial {
    pub(super) host: PluginHost,
    pub(super) handle: PluginHandle,
    pub(super) pid: u32,
}

pub(super) struct Surface {
    pub(super) gui: super::GuiHandle,
    pub(super) container: u64,
    pub(super) editor: u64,
}

impl Trial {
    pub(super) fn exec(&mut self, command: HostCommand) -> Result<HostReply, String> {
        self.host.execute(command).map_err(|e| e.to_string())
    }

    pub(super) fn open(&mut self, generation: u32) -> Result<Surface, String> {
        // The child owns a floating L1 container. Do not pass the dock as
        // owner: owned windows sit above their owner, defeating occlusion.
        let reply = self.exec(HostCommand::OpenGui {
            handle: self.handle,
            parent: ParentLease::new(generation, 0),
            size: GuiSize {
                width: 640.0,
                height: 480.0,
            },
        })?;
        let HostReply::Opened { gui, .. } = reply else {
            return Err(format!("unexpected OpenGui reply: {reply:?}"));
        };
        // L1 creates a hidden container. Showing it is a separate operation.
        self.exec(HostCommand::SetGuiVisibility {
            handle: self.handle,
            visible: true,
        })?;
        poll_until(TIMEOUT, POLL, || {
            let container = win32::container(self.pid)?;
            let editor = win32::editor_named(container, self.pid, CLASS)?;
            (win32::is_visible(container) && win32::is_visible(editor)).then_some(Surface {
                gui,
                container,
                editor,
            })
        })
        .map(|(v, _)| v)
        .ok_or_else(|| "missing CLAP editor or wrong PID/parent/class".into())
    }

    pub(super) fn close(&mut self, surface: &Surface) -> Result<(), String> {
        self.exec(HostCommand::CloseGui {
            handle: self.handle,
        })?;
        poll_until(TIMEOUT, POLL, || {
            (!win32::is_window(surface.editor) && !win32::is_window(surface.container))
                .then_some(())
        })
        .ok_or("old CLAP windows still live")?;
        Ok(())
    }

    pub(super) fn save(&mut self) -> Result<Vec<u8>, String> {
        match self.exec(HostCommand::SaveState {
            handle: self.handle,
        })? {
            HostReply::State { bytes } => Ok(bytes),
            other => Err(format!("expected editor state: {other:?}")),
        }
    }

    fn measure(&mut self, out: &mut File, dock: &Dock) -> Result<(), String> {
        let handle = self.handle;
        self.exec(HostCommand::Initialize { handle })?;
        let rate = SampleRate::new(48_000).map_err(|_| "invalid sample rate")?;
        let config =
            ProcessConfig::new(rate, 1, BLOCK_FRAMES_U32).map_err(|_| "invalid block size")?;
        self.exec(HostCommand::Activate { handle, config })?;
        self.exec(HostCommand::StartProcessing { handle })?;
        let initial = self
            .save()
            .map_err(|e| format!("C5 editor state (build c5-fixture): {e}"))?;
        if initial != controls::INITIAL {
            return Err("wrong CLAP initial state".into());
        }
        let first = self.open(1)?;
        if win32::window_text(first.editor) != "rvf-test-editor-attach-1" {
            return Err("wrong CLAP first attachment".into());
        }
        win32::set_window_pos(
            first.container,
            1030,
            80,
            0,
            0,
            win32::SWP_NOSIZE | win32::SWP_NOACTIVATE,
            0,
        )?;
        settle(200);
        let direct_blue = color_fraction(&screen_capture_client(first.editor)?, controls::blue);
        if direct_blue < 0.5 {
            return Err(format!(
                "Floating control occluded or wrong color: {direct_blue}"
            ));
        }
        park_behind_dock(first.container, dock)?;
        settle(100);
        let capture = dock.capture(handle, first.container)?;
        self.pixels(out, dock, &first, &capture, direct_blue)?;
        self.audio(out)?;
        self.keys(out, first.editor)?;
        self.exec(HostCommand::RestoreState {
            handle,
            bytes: controls::MARKED.to_vec(),
        })?;
        let changed = self.save()?;
        if changed != controls::MARKED {
            return Err("CLAP bookmark update failed".into());
        }
        let old_frame = capture
            .sink()
            .latest()
            .ok_or("missing stale-frame control")?;
        capture.stop()?;
        dock.clear_relay();
        self.close(&first)?;
        let second = self.open(2)?;
        if second.gui == first.gui {
            return Err("CLAP reused GUI token across reopen".into());
        }
        let stale_rejected = self.reject_stale(dock, &second, old_frame)?;
        let reopened = self.save()?;
        let title = win32::window_text(second.editor);
        if !controls::state_matches(&reopened, &title, true) {
            return Err(format!("state or attachment mismatch on reopen: {title}"));
        }
        self.exec(HostCommand::RestoreState {
            handle,
            bytes: initial.clone(),
        })?;
        let restored = self.save()?;
        let restored_title = win32::window_text(second.editor);
        row(
            out,
            "C5.1",
            "state-reopen",
            json!({
                "runner_pid":self.pid,"initial":hex(&initial),"changed":hex(&changed),
                "reopened":hex(&reopened),"restored":hex(&restored),
                "title":title,"restored_title":restored_title,"stale_rejected":stale_rejected
            }),
        )?;
        if !controls::state_matches(&restored, &restored_title, false) {
            return Err("CLAP original state or live title failed to restore".into());
        }
        self.close(&second)
    }

    fn reject_stale(
        &self,
        dock: &Dock,
        second: &Surface,
        old_frame: super::CapturedFrame,
    ) -> Result<bool, String> {
        park_behind_dock(second.container, dock)?;
        let next = dock.capture(self.handle, second.container)?;
        let (frame, _) = poll_until(TIMEOUT, POLL, || {
            let frame = next.sink().latest()?;
            (color_fraction(&captured_to_pixel(&frame), controls::blue) >= 0.5).then_some(frame)
        })
        .ok_or("missing reopened CLAP frame")?;
        let new_seq = frame.seq;
        dock.present(frame);
        let discarded = dock.shared.stale_frames.get();
        dock.present(old_frame);
        let stale_rejected = dock.shared.stale_frames.get() == discarded + 1
            && dock.shared.presented_seq.load(Ordering::Relaxed) == new_seq;
        next.stop()?;
        dock.clear_relay();
        if !stale_rejected {
            return Err("retired CLAP route crossed reopen".into());
        }
        Ok(stale_rejected)
    }

    fn pixels(
        &mut self,
        out: &mut File,
        dock: &Dock,
        surface: &Surface,
        capture: &WgcCapture,
        direct_blue: f64,
    ) -> Result<(), String> {
        let mask = self
            .host
            .negotiated_gui_capabilities(self.handle)
            .map_err(|e| format!("missing GUI mask: {e}"))?;
        let floating = mask & wire::WIRE_CAPABILITY_GUI_FLOATING != 0;
        let docked = mask & wire::WIRE_CAPABILITY_GUI_DOCKED != 0;
        let blue = |capture: &PixelCapture| color_fraction(capture, controls::blue);
        let (initial, _) = poll_until(TIMEOUT, POLL, || capture.sink().latest())
            .ok_or("missing initial WGC frame")?;
        self.exec(HostCommand::SetGuiSize {
            handle: self.handle,
            size: GuiSize {
                width: 704.0,
                height: 512.0,
            },
        })?;
        let resized = win32::client_rect(surface.editor)?;
        if (resized.width(), resized.height()) != (704, 512) {
            return Err("CLAP editor did not resize".into());
        }
        let ((frame, fraction), _) = poll_until(TIMEOUT, POLL, || {
            let frame = capture.sink().latest()?;
            let fraction = blue(&captured_to_pixel(&frame));
            (fraction >= 0.5
                && frame.seq > initial.seq
                && (frame.width, frame.height) != (initial.width, initial.height))
                .then_some((frame, fraction))
        })
        .ok_or("no CLAP blue WGC frame")?;
        let seq = frame.seq;
        dock.present(frame);
        settle(120);
        let dock_blue = blue(&screen_capture_client(dock.hwnd())?);
        let container_pid = win32::window_pid(surface.container);
        let editor_pid = win32::window_pid(surface.editor);
        row(
            out,
            "C5.1",
            "floating-wgc",
            json!({
                "runner_pid":self.pid,"container_pid":container_pid,"editor_pid":editor_pid,
                "attach_seq":1,"floating":floating,"docked":docked,"blue":fraction,
                "dock_blue":dock_blue,"frames":capture.sink().frame_count(),
                "direct_blue":direct_blue,"resize_width":resized.width(),"resize_height":resized.height()
            }),
        )?;
        if !floating
            || docked
            || self.pid != container_pid
            || editor_pid != self.pid
            || dock.shared.presented_seq.load(Ordering::Relaxed) != seq
            || dock_blue < 0.5
        {
            return Err("CLAP attachment, identity or dock presentation mismatch".into());
        }
        Ok(())
    }

    fn audio(&mut self, out: &mut File) -> Result<(), String> {
        // Repeat an asymmetric stereo ramp: exactness compares against the
        // delayed child output, not the current value of a changing ramp.
        let mut block = || audio_block(&mut self.host, self.handle, 17);
        for _ in 0..4 {
            block();
        }
        let (mut matched, mut exact, mut substituted, mut dropped, mut failed) =
            (0u32, 0u32, 0u32, 0u32, 0u32);
        for _ in 0..24 {
            let b = block();
            matched += u32::from(b.matched && b.host_error.is_none());
            exact += u32::from(b.exact);
            substituted += u32::from(b.substituted);
            dropped += u32::from(b.dropped);
            failed += u32::from(b.failed || b.host_error.is_some());
        }
        row(
            out,
            "C5.1",
            "audio",
            json!({
                "blocks":24,"matched":matched,"exact":exact,
                "substituted":substituted,"dropped":dropped,"failed":failed
            }),
        )?;
        if (matched, exact, substituted, dropped, failed) != (24, 24, 0, 0, 0) {
            return Err("unmatched, inexact or failed CLAP audio".into());
        }
        Ok(())
    }

    fn keys(&mut self, out: &mut File, editor: u64) -> Result<(), String> {
        let handle = self.handle;
        self.exec(HostCommand::SetGuiFocus {
            handle,
            focused: true,
        })?;
        for direction in [GuiKeyDirection::Down, GuiKeyDirection::Up] {
            self.exec(HostCommand::SendGuiKey {
                handle,
                event: GuiKeyEvent {
                    direction,
                    key: 'a',
                    key_code: 0x41,
                    modifiers: GuiModifiers::NONE,
                },
            })?;
        }
        let title = win32::window_text(editor);
        row(
            out,
            "C5.2",
            "relay-controls",
            json!({"synthetic":true,"title":title}),
        )?;
        if title != "rvf-test-editor-attach-1|f:1,kd:0061:0041:0000,ku:0061:0041:0000" {
            return Err("missing or out-of-order CLAP synthetic focus/key tokens".into());
        }
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut value = String::new();
    for b in bytes {
        let _ = write!(value, "{b:02x}");
    }
    value
}

/// Record independent SendInput-driven CLAP controls (requires both
/// c5-clap and c4-device). This cannot advertise a native capability.
///
/// # Errors
/// Returns an error on missing or ambiguous evidence, unsupported platform
/// prerequisites, failed teardown, or I/O errors.
#[cfg(feature = "c4-device")]
pub fn sendinput(args: &[std::ffi::OsString]) -> Result<(), String> {
    super::lifecycle::sendinput_clap::run(args)
}

/// Test-only A/B/A′ isolation sequence using the real CLAP editor.
///
/// # Errors
/// Requires a clean interactive Windows desktop, matching fixtures, and
/// complete child/audio/capture evidence with verified resource cleanup.
#[cfg(feature = "c4-device")]
pub fn pair(args: &[std::ffi::OsString]) -> Result<(), String> {
    super::lifecycle::pair_clap(args)
}

#[cfg(feature = "c4-device")]
#[path = "exposure_clap.rs"]
mod exposure;
#[cfg(feature = "c4-device")]
pub use exposure::run as exposure_probe;
