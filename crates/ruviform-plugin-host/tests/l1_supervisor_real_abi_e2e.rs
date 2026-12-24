//! rf#1730 real-ABI monitor verification lanes.
//!
//! These tests are `#[ignore]`-gated because they require the workspace-built
//! VST3/CLAP fixture cdylibs and `l1-runner` executables. They intentionally
//! live in `ruviform-plugin-host`: the code under test is the host monitor,
//! while the real ABI fixtures provide the non-mock child behavior. Missing
//! artifacts are assertion failures, never silent skips.

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{AudioBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    Event, EventKind, EventList, GuiKeyDirection, GuiKeyEvent, GuiModifiers, GuiSize,
    LifecycleState, ParamEvent, ParamId, ParamValue, ParentLease, PluginDescriptor, ProcessConfig,
};
use ruviform_plugin_host::{
    EndpointBounds, FaultAttribution, HealthStatus, HostCommand, HostReply, OutOfProcessIsolation,
    OutOfProcessSpec, PluginEndpoint, PluginHandle, PluginHost, ResponsivenessPolicy,
    RestartPolicy, RestartRecipe, RestoreOutcome, RunnerSharing, StatePreservation,
    SupervisionEvent, Supervisor, TerminationMethod,
};
use ruviform_rt::RtContext;

const NOTIFY_TIMEOUT: Duration = Duration::from_secs(10);
const FRAMES: u32 = 512;

const VST3_FAULT: PluginDescriptor = PluginDescriptor {
    id: if cfg!(target_os = "windows") {
        "e4913a7c2b5f618da4e70c93d8b56f2a"
    } else {
        "7c3a91e45f2b8d61a4e70c93d8b56f2a"
    },
    name: "test_fault",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["Fx"],
};

const VST3_EDITOR: PluginDescriptor = PluginDescriptor {
    id: if cfg!(target_os = "windows") {
        "624c8a3f1e9d057ba6f348d9c2e75b81"
    } else {
        "3f8a4c629d1e7b05a6f348d9c2e75b81"
    },
    name: "test_editor",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["Fx"],
};

const CLAP_EDITOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-editor",
    name: "test_editor",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["audio-effect", "stereo"],
};

const CLAP_FAULT: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-fault",
    name: "test_fault",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["audio-effect", "stereo"],
};

fn artifact_path(env_name: &str, exe_name: &str, fixture_name: &str) -> OsString {
    let runner = std::env::var_os(env_name).map_or_else(
        || {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../target/debug")
                .join(exe_name)
        },
        PathBuf::from,
    );
    assert!(
        runner.is_file(),
        "real ABI runner missing at {} — build the l1-runner fixtures first",
        runner.display()
    );
    let fixture = runner.with_file_name(fixture_name);
    assert!(
        fixture.is_file(),
        "real ABI fixture missing at {} — it must be a sibling of the runner",
        fixture.display()
    );
    runner.into_os_string()
}

fn vst3_runner() -> OsString {
    artifact_path(
        "RUVIFORM_RF1730_VST3_L1_RUNNER",
        &format!(
            "ruviform-plugin-test-vst3-l1-runner{}",
            std::env::consts::EXE_SUFFIX
        ),
        &format!(
            "{}ruviform_plugin_test_vst3{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ),
    )
}

fn clap_runner() -> OsString {
    artifact_path(
        "RUVIFORM_RF1730_CLAP_L1_RUNNER",
        &format!(
            "ruviform-plugin-test-clap-l1-runner{}",
            std::env::consts::EXE_SUFFIX
        ),
        &format!(
            "{}ruviform_plugin_test_clap{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ),
    )
}

fn config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES).unwrap()
}

fn bounds() -> EndpointBounds {
    EndpointBounds {
        max_frames: FRAMES,
        channels: 2,
    }
}

fn processing_recipe(descriptor: PluginDescriptor) -> RestartRecipe {
    RestartRecipe {
        plugin_id: descriptor.id.to_owned(),
        config: Some(config()),
        start_processing: true,
        endpoint_bounds: Some(bounds()),
    }
}

fn monitor_policy() -> ResponsivenessPolicy {
    ResponsivenessPolicy {
        probe_interval: Duration::from_millis(25),
        slow_after: Duration::from_millis(40),
        probe_timeout: Duration::from_millis(220),
        busy_grace: Duration::from_millis(450),
        audio_timeout: Some(Duration::from_millis(120)),
        host_ui_timeout: None,
        plugin_ui_visible: None,
        graceful_timeout: Duration::from_millis(450),
        termination_timeout: Duration::from_secs(2),
    }
}

fn real_host(descriptor: PluginDescriptor, runner: OsString) -> PluginHost {
    let mut spec = OutOfProcessSpec::new(descriptor, runner);
    spec.isolation = OutOfProcessIsolation::Dedicated;
    spec.command_timeout = Duration::from_secs(2);
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    host
}

fn instantiate(host: &mut PluginHost, descriptor: PluginDescriptor) -> PluginHandle {
    match host.execute(HostCommand::Instantiate {
        plugin_id: descriptor.id.to_owned(),
    }) {
        Ok(HostReply::Instantiated { handle }) => handle,
        other => panic!("real ABI instantiate failed: {other:?}"),
    }
}

fn drive_to_processing(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
}

fn destroy(host: &mut PluginHost, handle: PluginHandle) {
    match host.lifecycle_state(handle) {
        Some(LifecycleState::Processing) => {
            host.execute(HostCommand::StopProcessing { handle })
                .unwrap();
            host.execute(HostCommand::Deactivate { handle }).unwrap();
            host.execute(HostCommand::Destroy { handle }).unwrap();
        }
        Some(LifecycleState::Activated) => {
            host.execute(HostCommand::Deactivate { handle }).unwrap();
            host.execute(HostCommand::Destroy { handle }).unwrap();
        }
        Some(LifecycleState::Created | LifecycleState::Initialized | LifecycleState::Failed) => {
            host.execute(HostCommand::Destroy { handle }).unwrap();
        }
        Some(other) => panic!("unexpected lifecycle for cleanup: {other:?}"),
        None => {}
    }
}

fn fault_event(normalized: f64) -> Event {
    Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(normalized).unwrap(),
        }),
    )
}

fn process_block(endpoint: &mut PluginEndpoint, ctx: &RtContext, events: EventList<'_>) {
    let mut slab = [1.0_f32; 16];
    endpoint
        .process_audio(
            &mut AudioBufferViewMut::try_new(&mut slab, 2, 8).unwrap(),
            events,
            None,
            ctx,
        )
        .unwrap();
}

fn restarted(
    events: &[SupervisionEvent],
    id: ruviform_plugin_host::SupervisedId,
) -> Option<(PluginHandle, PluginHandle, RestoreOutcome)> {
    events.iter().find_map(|event| match event {
        SupervisionEvent::Restarted {
            id: hit,
            old,
            new,
            restored,
            ..
        } if *hit == id => Some((*old, *new, *restored)),
        _ => None,
    })
}

fn termination_requested(
    events: &[SupervisionEvent],
    id: ruviform_plugin_host::SupervisedId,
) -> Option<(FaultAttribution, RunnerSharing, StatePreservation)> {
    events.iter().find_map(|event| match event {
        SupervisionEvent::TerminationRequested {
            id: hit,
            fault,
            impact,
            state_preservation,
            ..
        } if *hit == id => Some((*fault, *impact, *state_preservation)),
        _ => None,
    })
}

fn termination_confirmed(
    events: &[SupervisionEvent],
    id: ruviform_plugin_host::SupervisedId,
) -> Option<(TerminationMethod, StatePreservation, bool)> {
    events.iter().find_map(|event| match event {
        SupervisionEvent::TerminationConfirmed {
            id: hit,
            method,
            state_preservation,
            process_death_confirmed,
            ..
        } if *hit == id => Some((*method, *state_preservation, *process_death_confirmed)),
        _ => None,
    })
}

fn forced_termination_requested(
    events: &[SupervisionEvent],
    id: ruviform_plugin_host::SupervisedId,
) -> Option<RunnerSharing> {
    events.iter().find_map(|event| match event {
        SupervisionEvent::ForcedTerminationRequested {
            id: hit, impact, ..
        } if *hit == id => Some(*impact),
        _ => None,
    })
}

fn arm_audio_fault(
    host: &PluginHost,
    handle: PluginHandle,
    endpoint: &mut PluginEndpoint,
    ctx: &RtContext,
    normalized: f64,
) {
    let before = host.audio_counters(handle).unwrap().submitted_blocks;
    let fault = [fault_event(normalized)];
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        {
            let armed = EventList::new(&fault, 8).unwrap();
            process_block(endpoint, ctx, armed);
        }
        if host.audio_counters(handle).unwrap().submitted_blocks > before {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the armed real ABI fault block never entered the child submit channel"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn run_audio_hang_case(descriptor: PluginDescriptor, runner: OsString) {
    let mut host = real_host(descriptor, runner);
    let mut sup = Supervisor::new(RestartPolicy::default()).unwrap();
    let handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    let id = sup
        .watch_with_monitor(
            &mut host,
            handle,
            processing_recipe(descriptor),
            monitor_policy(),
        )
        .unwrap();
    let mut endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let ctx = RtContext::mint();

    let warmup_deadline = Instant::now() + Duration::from_secs(2);
    while host.audio_counters(handle).unwrap().completed_blocks == 0 {
        process_block(&mut endpoint, &ctx, EventList::empty(8));
        assert!(
            Instant::now() < warmup_deadline,
            "real ABI child never completed a warmup block"
        );
        thread::sleep(Duration::from_millis(2));
    }
    arm_audio_fault(&host, handle, &mut endpoint, &ctx, 0.375);

    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    let mut events = Vec::new();
    loop {
        process_block(&mut endpoint, &ctx, EventList::empty(8));
        events.extend(sup.poll(&mut host, Instant::now()));
        if restarted(&events, id).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "real ABI audio monitor events never arrived for {}: {events:?}",
            descriptor.id
        );
        thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(
        termination_requested(&events, id),
        Some((
            FaultAttribution::Audio,
            RunnerSharing::Dedicated,
            StatePreservation::NoCheckpoint
        )),
        "wrong audio-hang attribution for {}",
        descriptor.id
    );
    // Real ABI teardown still owns audio/control synchronization even
    // though the wedged audio thread does not wedge the command serve
    // loop: the bounded graceful attempt correctly times out here, so
    // the monitor must escalate to a process-wide kill and confirm death.
    assert_eq!(
        forced_termination_requested(&events, id),
        Some(RunnerSharing::Dedicated)
    );
    assert_eq!(
        termination_confirmed(&events, id),
        Some((
            TerminationMethod::ForcedRunnerKill,
            StatePreservation::NoCheckpoint,
            true
        ))
    );
    let (old, new, restored) = restarted(&events, id).unwrap();
    assert_eq!(old, handle);
    assert_eq!(restored, RestoreOutcome::NotRequested);
    assert_eq!(host.lifecycle_state(old), None);
    assert_eq!(host.lifecycle_state(new), Some(LifecycleState::Processing));
    assert_eq!(sup.unwatch(id), Some(new));
    destroy(&mut host, new);
}

fn run_process_death_case(descriptor: PluginDescriptor, runner: OsString) {
    let mut host = real_host(descriptor, runner);
    let mut sup = Supervisor::new(RestartPolicy::default()).unwrap();
    let handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    let id = sup
        .watch_with_monitor(
            &mut host,
            handle,
            processing_recipe(descriptor),
            monitor_policy(),
        )
        .unwrap();
    let mut endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let ctx = RtContext::mint();

    let warmup_deadline = Instant::now() + Duration::from_secs(2);
    while host.audio_counters(handle).unwrap().completed_blocks == 0 {
        process_block(&mut endpoint, &ctx, EventList::empty(8));
        assert!(
            Instant::now() < warmup_deadline,
            "real ABI child never completed a warmup block"
        );
        thread::sleep(Duration::from_millis(2));
    }
    arm_audio_fault(&host, handle, &mut endpoint, &ctx, 0.125);

    let started = Instant::now();
    let deadline = started + NOTIFY_TIMEOUT;
    let mut events = Vec::new();
    let mut observed_at = Vec::new();
    loop {
        let tick = sup.poll(&mut host, Instant::now());
        observed_at.extend(std::iter::repeat_n(started.elapsed(), tick.len()));
        events.extend(tick);
        if restarted(&events, id).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "real ABI process-death recovery never arrived for {}: {events:?}",
            descriptor.id
        );
        thread::sleep(Duration::from_millis(5));
    }

    // A host run can fail on either ABI. Keep the timestamp and typed status
    // for each event without printing or sleeping in the observation loop.
    let trace = || observed_at.iter().zip(&events).collect::<Vec<_>>();
    assert_eq!(
        (
            termination_requested(&events, id),
            forced_termination_requested(&events, id),
            termination_confirmed(&events, id),
        ),
        (None, None, None),
        "natural process death misattributed for {}: {:#?}",
        descriptor.id,
        trace(),
    );
    let (old, new, restored) = restarted(&events, id).unwrap();
    assert_eq!(old, handle);
    assert_eq!(restored, RestoreOutcome::NotRequested);
    assert_eq!(host.lifecycle_state(new), Some(LifecycleState::Processing));
    assert_eq!(sup.unwatch(id), Some(new));
    destroy(&mut host, new);
}

/// GUI-less real ABI children: an in-band audio-thread wedge is typed as
/// `Audio`, command IPC remains usable, the bounded graceful attempt is
/// honestly escalated to a confirmed forced kill when real audio/control
/// teardown cannot complete, and recreation reaches the recipe state on
/// both VST3 and CLAP.
#[test]
#[ignore = "requires workspace-built VST3/CLAP l1-runner fixtures; run after `cargo build -p ruviform-plugin-test-vst3 -p ruviform-plugin-test-clap --features l1-runner`"]
fn real_abi_gui_less_audio_hang_recovers_vst3_and_clap() {
    run_audio_hang_case(VST3_FAULT, vst3_runner());
    run_audio_hang_case(CLAP_FAULT, clap_runner());
}

/// GUI-less real ABI process death is crash evidence, not a probe-timeout
/// hang: recovery must not manufacture a monitor termination or a fault
/// attribution on either ABI.
#[test]
#[ignore = "requires workspace-built VST3/CLAP l1-runner fixtures; run after `cargo build -p ruviform-plugin-test-vst3 -p ruviform-plugin-test-clap --features l1-runner`"]
fn real_abi_gui_less_process_death_recovers_without_hang_attribution() {
    run_process_death_case(VST3_FAULT, vst3_runner());
    run_process_death_case(CLAP_FAULT, clap_runner());
}

fn open_hidden_floating(host: &mut PluginHost, handle: PluginHandle) {
    match host.execute(HostCommand::OpenGui {
        handle,
        parent: ParentLease::new(0, 0),
        size: GuiSize {
            width: 0.0,
            height: 0.0,
        },
    }) {
        Ok(HostReply::Opened { .. }) => {}
        other => panic!("real ABI floating open failed: {other:?}"),
    }
    // The container starts hidden; repeating that state is a true no-op
    // visibility command and the same challenge value the monitor uses.
    assert_eq!(
        host.execute(HostCommand::SetGuiVisibility {
            handle,
            visible: false,
        }),
        Ok(HostReply::Ok)
    );
}

fn close_reopen_hidden_floating(host: &mut PluginHost, handle: PluginHandle) {
    open_hidden_floating(host, handle);
    assert_eq!(
        host.execute(HostCommand::CloseGui { handle }),
        Ok(HostReply::Ok)
    );
    open_hidden_floating(host, handle);
}

fn close_open_gui(host: &mut PluginHost, handle: PluginHandle) {
    assert_eq!(
        host.execute(HostCommand::CloseGui { handle }),
        Ok(HostReply::Ok)
    );
}

fn run_floating_close_reopen_case(descriptor: PluginDescriptor, runner: OsString) {
    let mut host = real_host(descriptor, runner);
    let mut sup = Supervisor::new(RestartPolicy::default()).unwrap();
    let handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    close_reopen_hidden_floating(&mut host, handle);

    let mut policy = monitor_policy();
    policy.plugin_ui_visible = Some(false);
    let id = sup
        .watch_with_monitor(&mut host, handle, processing_recipe(descriptor), policy)
        .unwrap();
    let mut endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let ctx = RtContext::mint();
    let deadline = Instant::now() + Duration::from_millis(350);
    while Instant::now() < deadline {
        process_block(&mut endpoint, &ctx, EventList::empty(8));
        let events = sup.poll(&mut host, Instant::now());
        assert!(
            !events.iter().any(|event| matches!(
                event,
                SupervisionEvent::TerminationRequested { id: hit, .. }
                    | SupervisionEvent::ForcedTerminationRequested { id: hit, .. }
                    | SupervisionEvent::RecoveryFailed { id: hit, .. }
                    if *hit == id
            )),
            "healthy real ABI floating GUI was misclassified: {events:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(sup.health_status(id), Some(HealthStatus::Responsive));
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    assert_eq!(sup.unwatch(id), Some(handle));
    close_open_gui(&mut host, handle);
    destroy(&mut host, handle);
}

fn editor_hang_key() -> i16 {
    let raw = std::env::var("RVF_TEST_EDITOR_HANG_ON_KEYDOWN")
        .expect("set RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58 for the real editor UI-hang lane");
    let digits = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X"));
    digits.map_or_else(
        || raw.parse::<i16>().expect("decimal hang key"),
        |hex| i16::from_str_radix(hex, 16).expect("hex hang key"),
    )
}

fn run_floating_ui_hang_case(descriptor: PluginDescriptor, runner: OsString, key_code: i16) {
    let mut host = real_host(descriptor, runner);
    let mut sup = Supervisor::new(RestartPolicy::default()).unwrap();
    let handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    close_reopen_hidden_floating(&mut host, handle);

    let HostReply::State { bytes: checkpoint } = host
        .execute(HostCommand::SaveState { handle })
        .expect("editor state save before the UI fault")
    else {
        panic!("unexpected save reply");
    };
    let mut policy = monitor_policy();
    policy.plugin_ui_visible = Some(false);
    let id = sup
        .watch_with_monitor(&mut host, handle, processing_recipe(descriptor), policy)
        .unwrap();
    sup.set_checkpoint(id, checkpoint.clone()).unwrap();
    let mut endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let ctx = RtContext::mint();

    host.send_gui_key_unobserved_for_test(
        handle,
        GuiKeyEvent {
            direction: GuiKeyDirection::Down,
            key: 'x',
            key_code,
            modifiers: GuiModifiers::NONE,
        },
    )
    .unwrap();

    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    let mut events = Vec::new();
    loop {
        process_block(&mut endpoint, &ctx, EventList::empty(8));
        events.extend(sup.poll(&mut host, Instant::now()));
        if restarted(&events, id).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "real ABI UI monitor events never arrived for {}: {events:?}",
            descriptor.id
        );
        thread::sleep(Duration::from_millis(5));
    }

    assert_eq!(
        termination_requested(&events, id),
        Some((
            FaultAttribution::PluginUi,
            RunnerSharing::Dedicated,
            StatePreservation::CheckpointRegistered
        ))
    );
    assert_eq!(
        forced_termination_requested(&events, id),
        Some(RunnerSharing::Dedicated)
    );
    assert_eq!(
        termination_confirmed(&events, id),
        Some((
            TerminationMethod::ForcedRunnerKill,
            StatePreservation::CheckpointRegistered,
            true
        ))
    );
    let (old, new, restored) = restarted(&events, id).unwrap();
    assert_eq!(old, handle);
    assert_eq!(restored, RestoreOutcome::Applied);
    assert_eq!(host.lifecycle_state(new), Some(LifecycleState::Processing));

    assert_eq!(
        host.execute(HostCommand::SaveState { handle: new }),
        Ok(HostReply::State { bytes: checkpoint })
    );
    assert_eq!(sup.unwatch(id), Some(new));
    destroy(&mut host, new);
}

/// Real VST3/CLAP Floating close/recreate plus a fixture-injected
/// editor-thread wedge. The key is delivered fire-and-forget so the monitor
/// itself — not a synchronously blocked caller — observes the independent
/// channels. Scan bypasses the runner's correct instance-ordering hold,
/// audio keeps completing, the UI challenge expires, and teardown escalates
/// only after the bounded graceful attempt cannot retire the wedged UI
/// control face. The windows stay hidden; this lane uses no physical input.
#[test]
#[ignore = "creates hidden real Floating windows; requires workspace-built state-capable fixtures and RVF_TEST_EDITOR_HANG_ON_KEYDOWN=0x58"]
fn real_abi_floating_ui_hang_recovers_with_confirmed_forced_kill_vst3_and_clap() {
    let key_code = editor_hang_key();
    run_floating_ui_hang_case(VST3_EDITOR, vst3_runner(), key_code);
    run_floating_ui_hang_case(CLAP_EDITOR, clap_runner(), key_code);
}

/// Real VST3/CLAP Floating windows can close and recreate while GUI pump,
/// command IPC and audio probes all remain independently responsive. The
/// windows stay hidden; this lane uses no physical input.
#[test]
#[ignore = "creates hidden real Floating windows; requires workspace-built VST3/CLAP l1-runner fixtures"]
fn real_abi_floating_close_recreate_keeps_channels_healthy_vst3_and_clap() {
    run_floating_close_reopen_case(VST3_EDITOR, vst3_runner());
    run_floating_close_reopen_case(CLAP_EDITOR, clap_runner());
}

#[path = "l1_supervisor_real_abi_e2e/quiesced_capture.rs"]
mod quiesced_capture;
