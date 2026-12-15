//! Follow-up to the observed nine-operation VST3 lane. The same L1 endpoint
//! stays live through close, reattach, changed state, resize and real input.
use super::{
    super::{arm_fault, clean_matched, session_id_json},
    Check, DeviceArm, EndpointBounds, Input, L1EditorOps, Live, Path, PluginHost, PointerTarget,
    Recorder, Surface, Token, WM_LBUTTONDOWN, WM_LBUTTONUP, json, open_floating_session,
    open_surface, qpc, receipt, require, settle, state, state_hash, title, token_json, win32,
};
use ruviform_plugin_host::{HostCommand, HostReply};

fn restore(host: &mut PluginHost, live: &Live, expected: &[u8]) -> Result<Vec<u8>, String> {
    require(
        matches!(
            host.execute(HostCommand::RestoreState {
                handle: live.handle,
                bytes: expected.to_vec()
            }),
            Ok(HostReply::Ok)
        ),
        "fixture refused state restore",
    )?;
    let actual = state(host, live.handle)?;
    require(actual == expected, "state readback differs from request")?;
    Ok(actual)
}

struct Receipts {
    initial: Vec<u8>,
    saved: Vec<u8>,
}

impl Receipts {
    fn prepare(host: &mut PluginHost, live: &Live) -> Result<Self, String> {
        let initial = state(host, live.handle)?;
        // The existing test_editor Fault parameter accepts the inert 0.5
        // plain value (mode zero). This stages state through the real ABI
        // data plane before the sole WASAPI endpoint takes ownership.
        require(
            arm_fault(host, live.handle, 0.5 / 9.0) && clean_matched(host, live.handle, 16) >= 4,
            "inert state mutation did not reach test editor",
        )?;
        let saved = state(host, live.handle)?;
        require(saved != initial, "non-default state was not observed")?;
        Ok(Self { initial, saved })
    }
}

fn trial(
    host: &mut PluginHost,
    live: &mut Live,
    surface: &mut Surface,
    audio: &DeviceArm,
    rec: &mut Recorder,
    out: &Path,
    saved: &Receipts,
) -> Result<(), String> {
    let handle = live.handle;
    let prior_id = live.id;
    let prior_dock = surface.dock.hwnd();
    let (before, _, visible) = receipt(surface, live, qpc()?, 0, 0)?;
    rec.row_json("VST3","before-reopen","Required","Pass",Some("Attached"),
        json!({"pid":live.pid,"handle":{"slot":handle.slot(),"generation":handle.generation()},
            "session":session_id_json(prior_id),"wgc":token_json(before),"display":visible,
            "wgc_generation":surface.frame.route.as_ref().map(crate::dock_routing::Route::generation),
            "initial_sha256":state_hash(&saved.initial),"saved_nondefault_sha256":state_hash(&saved.saved),
            "state_source":"inert-fixture-parameter"}), "ABI-level fixture state, not a user parameter gesture");
    title(surface, "Reopening at 704 x 512; wait")?;
    let old = surface.frame.clone();
    surface.dock.shared.relay.set(true);
    let queued = surface.queued()?;
    surface.close_window()?;
    require(
        !win32::is_window(prior_dock),
        "old host test HWND is still live",
    )?;
    live.close(host)?;
    let closed = state(host, handle)?;
    require(closed == saved.saved, "closing GUI changed saved state")?;
    let returned_default = restore(host, live, &saved.initial)?;

    (live.id, live.container, live.editor) =
        open_floating_session(host, &mut live.sessions, handle, live.pid)?;
    require(
        live.id != prior_id && state(host, handle)? == saved.initial,
        "reopened session inherited a stale lease or failed default readback",
    )?;
    let restored = restore(host, live, &saved.saved)?;
    let mut size = super::super::editor_size();
    (size.width, size.height) = (704.0, 512.0);
    live.current()?
        .set_size(&mut L1EditorOps::new(host, handle), size)
        .map_err(|e| format!("resize: {e:?}"))?;
    *surface = open_surface(live)?;
    title(surface, "Checking new 704 x 512 editor; wait")?;
    surface.dock.shared.relay.set(true);
    surface.reject(host, handle, &old, queued)?;
    surface.dock.shared.relay.set(false);
    let (fresh, hint, visible) = receipt(surface, live, qpc()?, 0, 0)?;
    let dims = win32::client_rect(live.editor)?;
    require(
        (dims.width(), dims.height()) == (704, 512) && fresh.generation > before.generation,
        "no fresh 704 x 512 editor",
    )?;
    rec.row_json("VST3","reopened","Required","Pass",Some("Attached"),
        json!({"pid":live.pid,"session":session_id_json(live.id),"editor":live.editor,
            "editor_size":[704,512],"wgc":token_json(fresh),"display":visible,
            "wgc_generation":surface.frame.route.as_ref().map(crate::dock_routing::Route::generation),
            "before_restore_sha256":state_hash(&returned_default),
            "after_restore_sha256":state_hash(&restored),"after_close_sha256":state_hash(&closed),
            "stale_frames_rejected":1,"stale_keys_rejected":2}), "default read back first; saved non-default then restored");

    let mut check = Check {
        host,
        live,
        surface,
        audio,
        rec,
        token: fresh,
        hint,
        op: 0,
        child_log: out.join("child-input.jsonl"),
    };
    let final_token = click_after_resize(&mut check)?;
    let final_dims = win32::client_rect(live.editor)?;
    require(
        (final_dims.width(), final_dims.height()) == (704, 512),
        "editor dimensions changed during input",
    )?;
    let final_state = state(host, handle)?;
    require(
        final_state == saved.saved,
        "injected input changed the non-default state under test",
    )?;
    let after_final_restore = restore(host, live, &saved.initial)?;
    rec.row_json(
        "VST3",
        "restored-initial",
        "Required",
        "Pass",
        Some("Attached"),
        json!({"pid":live.pid,"after_click_sha256":state_hash(&final_state),
            "restored_initial_sha256":state_hash(&after_final_restore),
            "last_child_qpc":final_token.qpc,"qpc":qpc()?}),
        "same L1 instance after injected post-resize click",
    );
    require(
        !audio.is_finished(),
        "audio worker exited before functional cleanup",
    )?;
    // Ensure the independent stream sampler has a nonempty trailing window.
    settle(250);
    Ok(())
}

fn click_after_resize(check: &mut Check<'_>) -> Result<Token, String> {
    check
        .surface
        .dock
        .shared
        .input
        .replace(Some(Input::default()));
    check.step(
        "704x512: inject LEFT DOWN near right quarter; hold",
        WM_LBUTTONDOWN,
        true,
        None,
        PointerTarget::RightQuarter,
    )?;
    check.step(
        "704x512: inject LEFT release",
        WM_LBUTTONUP,
        true,
        None,
        PointerTarget::RightQuarter,
    )?;
    check.surface.dock.shared.input.take();
    Ok(check.token)
}

pub(super) fn exercise(
    host: &mut PluginHost,
    live: &mut Live,
    out: &Path,
    rec: &mut Recorder,
) -> Result<(), String> {
    require(
        host.negotiated_gui_capabilities(live.handle)
            .is_ok_and(|v| v & 0x11 == 1),
        "fixture must report Floating only",
    )?;
    let saved = Receipts::prepare(host, live)?;
    let mut surface = open_surface(live)?;
    title(&surface, "Follow-up: preparing WASAPI; wait")?;
    let endpoint = host
        .prepare_endpoint(
            live.handle,
            EndpointBounds {
                max_frames: super::BLOCK_FRAMES_U32,
                channels: 2,
            },
        )
        .map_err(|e| format!("same-instance endpoint unavailable: {e:?}"))?;
    let audio = DeviceArm::start(endpoint, None, 60, out.join("audio.jsonl"))?;
    let observed = trial(host, live, &mut surface, &audio, rec, out, &saved);
    audio.cancel();
    let samples = audio.stop();
    let closed = if surface.dock.hwnd() != 0 {
        surface.close_window()
    } else {
        Ok(())
    };
    let (endpoint, _, report) = samples?;
    drop(endpoint);
    rec.row_json(
        "VST3",
        "wasapi",
        "Required",
        "NotRun",
        Some("Attached"),
        report,
        "raw callback receipts audited independently; no device xrun claim",
    );
    observed?;
    closed?;
    Ok(())
}
