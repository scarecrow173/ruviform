//! Actual ABI/runner proof for per-instance dedicated candidate preparation.
//! The tests require built fixture pairs, so the standard real-ABI lane
//! selects both explicitly. PID observations are private test instrumentation.

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    Event, EventKind, EventList, HostInput, HostOutput, LifecycleState, ParamEvent, ParamId,
    ParamValue, PluginDescriptor, PluginHostMode, PluginProvenance, ProcessConfig, ProcessResult,
};

use super::{HostNotification, OutOfProcessSpec, PluginHost, RunnerSharing, Slot};
use crate::{HostCommand, HostError, HostReply, PluginHandle};

const FRAMES: u32 = 512;
const VST3: PluginDescriptor = PluginDescriptor {
    id: if cfg!(windows) {
        "946b2f8dc5a1073ef4b89d26c7e35a81"
    } else {
        "8d2f6b94a1c53e07f4b89d26c7e35a81"
    },
    name: "test_stateful",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["Fx"],
};

const CLAP: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-stateful",
    name: "test_stateful",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["audio-effect", "stereo"],
};

fn runner(format: &str) -> OsString {
    let env_name = format!("RUVIFORM_RF1730_{}_L1_RUNNER", format.to_uppercase());
    let path = PathBuf::from(std::env::var_os(&env_name).expect("explicit real ABI runner"));
    assert!(path.is_file(), "missing runner: {}", path.display());
    let fixture = path.with_file_name(format!(
        "{}ruviform_plugin_test_{format}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    assert!(fixture.is_file(), "missing fixture: {}", fixture.display());
    path.into_os_string()
}

fn instantiate(
    host: &mut PluginHost,
    descriptor: PluginDescriptor,
    dedicated: bool,
) -> PluginHandle {
    let reply = if dedicated {
        host.instantiate_dedicated(descriptor.id)
    } else {
        host.execute(HostCommand::Instantiate {
            plugin_id: descriptor.id.to_owned(),
        })
    };
    let HostReply::Instantiated { handle } = reply.expect("real ABI instantiate") else {
        panic!("unexpected instantiate reply");
    };
    handle
}

fn pid(host: &PluginHost, handle: PluginHandle) -> u32 {
    let Ok(Slot::OutOfProcess(instance)) = host.slot(handle) else {
        panic!("expected live audio child");
    };
    instance
        .child()
        .test_process_id()
        .expect("actual child PID")
}

fn activate(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES).unwrap(),
    })
    .unwrap();
    // A deliberately nondefault registered horizon applies identically
    // to normal and dedicated instances.
    assert_eq!(host.latency_frames(handle), Some(3 * FRAMES));
}

fn start(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
}

fn destroy_processing(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
    assert_eq!(host.lifecycle_state(handle), None);
}

fn state(host: &mut PluginHost, handle: PluginHandle) -> Vec<u8> {
    let HostReply::State { bytes } = host.execute(HostCommand::SaveState { handle }).unwrap()
    else {
        panic!("unexpected save reply");
    };
    assert!(!bytes.is_empty(), "real fixture must save nonempty state");
    bytes
}

fn provenance(host: &mut PluginHost, handle: PluginHandle) -> PluginProvenance {
    let HostReply::Provenance { provenance } = host
        .execute(HostCommand::QueryProvenance { handle })
        .unwrap()
    else {
        panic!("unexpected provenance reply");
    };
    *provenance
}

/// Exercise the same real host data plane as the consumer, rejecting warmup,
/// substituted output and foreign PCM as a passing match. The current block
/// can legitimately return a delayed prior block; repeat distinctive inputs
/// until a genuine matched completion reaches the fixed horizon.
fn matched_pcm(
    host: &mut PluginHost,
    handle: PluginHandle,
    input: [f32; 2],
    gain: f32,
    events: &[Event],
) {
    let left = [input[0]; FRAMES as usize];
    let right = [input[1]; FRAMES as usize];
    let input_channels: [&[f32]; 2] = [&left, &right];
    let input_view = PlanarBufferView::new(&input_channels).unwrap();
    let inputs = [HostInput(&input_view)];
    let expected = [input[0] * gain, input[1] * gain].map(f32::to_bits);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let prior = host.audio_counters(handle).unwrap().passthrough_submits;
        let mut out_left = [0.0; FRAMES as usize];
        let mut out_right = [0.0; FRAMES as usize];
        let mut output_channels: [&mut [f32]; 2] = [&mut out_left, &mut out_right];
        let mut output_view = PlanarBufferViewMut::new(&mut output_channels).unwrap();
        let mut outputs = [HostOutput(&mut output_view)];
        assert_eq!(
            host.process(
                handle,
                &inputs,
                &mut outputs,
                EventList::new(events, FRAMES).unwrap(),
                None,
            ),
            Ok(ProcessResult::CONTINUE)
        );
        if host.audio_counters(handle).unwrap().passthrough_submits == prior
            && out_left.iter().all(|v| v.to_bits() == expected[0])
            && out_right.iter().all(|v| v.to_bits() == expected[1])
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no matched ABI PCM: observed {:?}, expected {expected:?}, counters {:?}",
            [out_left[0], out_right[0]].map(f32::to_bits),
            host.audio_counters(handle)
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn gain_event(normalized: f64) -> Event {
    Event::new(
        0,
        EventKind::ParamValue(ParamEvent {
            param_id: ParamId(0),
            value: ParamValue::new(normalized).unwrap(),
        }),
    )
}

fn assert_bundled_live(host: &PluginHost, handles: [PluginHandle; 2], shared_pid: u32) {
    for handle in handles {
        assert_eq!(
            host.lifecycle_state(handle),
            Some(LifecycleState::Processing)
        );
        assert_eq!(
            host.runner_sharing(handle),
            Ok(RunnerSharing::Bundled { co_residents: 1 })
        );
        assert_eq!(pid(host, handle), shared_pid);
    }
}

fn assert_isolated_failure(host: &mut PluginHost, handle: PluginHandle) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(HostNotification::InstanceFailed {
            handle: failed,
            exit,
            ..
        }) = host.try_recv_notification()
        {
            assert_eq!(failed, handle, "unrelated live instance failed");
            assert!(
                exit.code.is_some() || exit.signal.is_some(),
                "unobserved exit"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "missing dedicated failure receipt"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.lifecycle_state(handle), Some(LifecycleState::Failed));
    assert!(host.try_recv_notification().is_none());
}

fn real_abi(descriptor: PluginDescriptor, format: &str) {
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, runner(format));
    spec.lookahead_blocks = 3;
    host.register_out_of_process(spec).unwrap();

    let a = instantiate(&mut host, descriptor, false);
    let b = instantiate(&mut host, descriptor, false);
    let shared_pid = pid(&host, a);
    assert_ne!(a, b);
    assert_eq!(pid(&host, b), shared_pid);
    for handle in [a, b] {
        activate(&mut host, handle);
        start(&mut host, handle);
    }
    assert_bundled_live(&host, [a, b], shared_pid);
    matched_pcm(&mut host, a, [0.5, -0.25], 0.75, &[gain_event(0.375)]);
    matched_pcm(&mut host, b, [-0.25, 0.5], 1.75, &[gain_event(0.875)]);
    host.execute(HostCommand::StopProcessing { handle: b })
        .unwrap();
    let saved = state(&mut host, b);
    start(&mut host, b);
    let source = provenance(&mut host, b);
    assert_eq!(
        source.host_mode.value(),
        Some(&PluginHostMode::OutOfProcess)
    );
    assert!(source.artifact.value().is_some());

    let candidate = instantiate(&mut host, descriptor, true);
    let candidate_pid = pid(&host, candidate);
    assert_ne!(candidate_pid, shared_pid);
    assert_eq!(host.runner_sharing(candidate), Ok(RunnerSharing::Dedicated));
    activate(&mut host, candidate);
    let candidate_provenance = provenance(&mut host, candidate);
    assert_eq!(candidate_provenance.descriptor, source.descriptor);
    assert_eq!(candidate_provenance.artifact, source.artifact);
    assert_eq!(candidate_provenance.abi, source.abi);
    assert_eq!(candidate_provenance.host_mode, source.host_mode);
    assert_ne!(candidate_provenance.instance, source.instance);
    host.execute(HostCommand::RestoreState {
        handle: candidate,
        bytes: saved.clone(),
    })
    .unwrap();
    assert_eq!(state(&mut host, candidate), saved);
    start(&mut host, candidate);
    matched_pcm(&mut host, candidate, [0.125, -0.25], 1.75, &[]);
    destroy_processing(&mut host, candidate);
    assert_bundled_live(&host, [a, b], shared_pid);
    assert!(host.try_recv_notification().is_none());
    println!(
        "{format}: normal bundled PID {shared_pid}, successful dedicated candidate PID {candidate_pid}"
    );

    let failed = instantiate(&mut host, descriptor, true);
    assert_ne!(failed, candidate, "cleanup did not invalidate old handle");
    let failed_pid = pid(&host, failed);
    assert_ne!(failed_pid, shared_pid);
    activate(&mut host, failed);
    assert_eq!(
        host.execute(HostCommand::RestoreState {
            handle: failed,
            bytes: vec![0xaa, 0xbb]
        }),
        Err(HostError::PluginFailed)
    );
    assert_eq!(host.force_kill_runner(failed), Ok(RunnerSharing::Dedicated));
    assert_isolated_failure(&mut host, failed);
    host.execute(HostCommand::Destroy { handle: failed })
        .unwrap();
    assert_eq!(host.lifecycle_state(failed), None);
    assert_bundled_live(&host, [a, b], shared_pid);
    // Different samples after failure make stale output unable to pass.
    matched_pcm(&mut host, a, [-0.5, 0.25], 0.75, &[]);
    matched_pcm(&mut host, b, [0.25, -0.5], 1.75, &[]);
    let ordinary = instantiate(&mut host, descriptor, false);
    assert_eq!(pid(&host, ordinary), shared_pid);
    assert_eq!(
        host.runner_sharing(ordinary),
        Ok(RunnerSharing::Bundled { co_residents: 2 })
    );
    host.execute(HostCommand::Destroy { handle: ordinary })
        .unwrap();
    assert_bundled_live(&host, [a, b], shared_pid);
    destroy_processing(&mut host, a);
    destroy_processing(&mut host, b);
    assert!(host.try_recv_notification().is_none());
    println!(
        "{format}: failed candidate PID {failed_pid}; bundled PID {shared_pid}, both sibling gains and ordinary route preserved"
    );
}

#[test]
#[ignore = "requires workspace-built stateful VST3 ABI fixture and matching runner"]
fn dedicated_candidate_real_vst3_preserves_bundled_siblings() {
    real_abi(VST3, "vst3");
}

#[test]
#[ignore = "requires workspace-built stateful CLAP ABI fixture and matching runner"]
fn dedicated_candidate_real_clap_preserves_bundled_siblings() {
    real_abi(CLAP, "clap");
}
