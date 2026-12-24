//! Host API oracle through the actual L1 worker + standard ABI fixtures.
//! The subprocess sets only explicit test gate variables, not global env.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
use ruviform_plugin_core::{HostInput, HostOutput, StateCaptureMode, StateCaptureProvenance};
use ruviform_plugin_host::{ProcessOutcomeProvenance, QuiescedCaptureError};
#[cfg(any(windows, target_os = "linux"))]
use ruviform_plugin_host::{ProcessOutcomeSubstitution, QuiescedReadAbort};

use super::*;

const VST3_STATEFUL: PluginDescriptor = PluginDescriptor {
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

const CLAP_STATEFUL: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-stateful",
    name: "test_stateful",
    vendor: "Ruviform Test",
    version: "0.0.0",
    features: &["audio-effect", "stereo"],
};

fn wait_for(mut ready: impl FnMut() -> bool, message: &str) {
    let deadline = Instant::now() + NOTIFY_TIMEOUT;
    while !ready() {
        assert!(Instant::now() < deadline, "{message}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn mark(dir: &Path, name: &str) {
    std::fs::write(dir.join(name), b"go").unwrap();
}

fn remove(dir: &Path, name: &str) {
    let path = dir.join(name);
    if path.exists() {
        std::fs::remove_file(path).unwrap();
    }
}

fn endpoint_block(
    endpoint: &mut PluginEndpoint,
    left: f32,
    right: f32,
    events: EventList<'_>,
) -> (ProcessOutcomeProvenance, [[f32; 8]; 2]) {
    let input = [[left; 8], [right; 8]];
    let input_list = [&input[0][..], &input[1][..]];
    let input_view = PlanarBufferView::new(&input_list).unwrap();
    let inputs = [HostInput(&input_view)];
    let mut output = [[0.0; 8]; 2];
    {
        let [left, right] = &mut output;
        let mut output_list = [&mut left[..], &mut right[..]];
        let mut output_view = PlanarBufferViewMut::new(&mut output_list).unwrap();
        let mut outputs = [HostOutput(&mut output_view)];
        let outcome = endpoint
            .process_with_provenance(&inputs, &mut outputs, events, None)
            .unwrap();
        (outcome.provenance, output)
    }
}

fn assert_new_pcm(endpoint: &mut PluginEndpoint, left: f32, right: f32, gain: f32) {
    // An observed reply bearing the new input's exact samples is required,
    // not simply replayed fallback PCM. Each loop advances the true ring.
    wait_for(
        || {
            let (provenance, output) = endpoint_block(endpoint, left, right, EventList::empty(8));
            provenance == ProcessOutcomeProvenance::Observed
                && output == [[left * gain; 8], [right * gain; 8]]
        },
        "actual ABI endpoint never delivered new exact stereo PCM",
    );
}

fn save(host: &mut PluginHost, handle: PluginHandle) -> Vec<u8> {
    match host.execute(HostCommand::SaveState { handle }).unwrap() {
        HostReply::State { bytes } => bytes,
        other => panic!("unexpected state reply: {other:?}"),
    }
}

fn assert_gain(bytes: &[u8], vst3: bool, expected: f64) {
    if vst3 {
        assert_eq!(bytes.len(), 48);
        assert_eq!(&bytes[..8], &[20, 0, 0, 0, b'R', b'F', b'S', b'T']);
        assert_eq!(&bytes[24..32], &[20, 0, 0, 0, b'R', b'F', b'S', b'T']);
        assert_eq!(
            f64::from_le_bytes(bytes[12..20].try_into().unwrap()),
            expected
        );
    } else {
        assert_eq!(bytes.len(), 20);
        assert_eq!(&bytes[..8], &[b'R', b'F', b'S', b'T', 2, 0, 0, 0]);
        assert_eq!(
            f64::from_le_bytes(bytes[8..16].try_into().unwrap()),
            expected
        );
    }
}

fn register(
    descriptor: PluginDescriptor,
    runner: OsString,
    isolation: OutOfProcessIsolation,
) -> PluginHost {
    let mut host = PluginHost::new();
    let mut spec = OutOfProcessSpec::new(descriptor, runner);
    spec.isolation = isolation;
    host.register_out_of_process(spec).unwrap();
    host
}

// An unadvertised inline control owner cannot promise bundled sibling
// continuity. This negative preflight must not create a lease or read hook.
fn assert_bundled_unsupported(descriptor: PluginDescriptor, runner: OsString) {
    let mut host = register(descriptor, runner, OutOfProcessIsolation::Bundled);
    let handle = instantiate(&mut host, descriptor);
    let sibling = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    let endpoint = host.prepare_endpoint(handle, bounds()).unwrap();
    let before = host.audio_counters(handle).unwrap();
    assert_eq!(
        host.runner_sharing(handle),
        Ok(RunnerSharing::Bundled { co_residents: 1 })
    );
    assert!(matches!(
        host.prepare_quiesced_state_capture(handle, endpoint.detach_token().unwrap()),
        Err(QuiescedCaptureError::Unsupported)
    ));
    assert!(!endpoint.quiesced_capture_admission_closed());
    assert_eq!(host.audio_counters(handle).unwrap(), before);
    drop(endpoint);
    destroy(&mut host, handle);
    destroy(&mut host, sibling);
}

fn positive_inflight_capture(
    host: &mut PluginHost,
    handle: PluginHandle,
    mut target: PluginEndpoint,
    mut sibling: PluginEndpoint,
    dir: &Path,
) -> (PluginEndpoint, PluginEndpoint, Vec<u8>) {
    let endpoint_token = target.detach_token().unwrap();
    let ticket = host
        .prepare_quiesced_state_capture(handle, endpoint_token)
        .unwrap();
    // Genuine worker-side process invocation is held before its event
    // mutation. The parent call has returned, but the actual child has not.
    let event = [fault_event(0.875)];
    let _ = endpoint_block(&mut target, 0.5, -0.25, EventList::new(&event, 8).unwrap());
    wait_for(
        || dir.join("process-armed").exists(),
        "actual ABI process never entered its barrier",
    );
    let before = host.audio_counters(handle).unwrap();
    assert_eq!(before.submitted_blocks, 1);
    assert_eq!(before.completed_blocks, 0);

    let (capture, returned_target, returned_sibling) = thread::scope(|scope| {
        let release = scope.spawn(move || {
            wait_for(
                || target.quiesced_capture_admission_closed(),
                "host gate was not closed while ABI process held",
            );
            if cfg!(any(windows, target_os = "linux")) {
                mark(dir, "process-go");
                wait_for(|| dir.join("armed").exists(), "ABI save hook never armed");
                // Same Bundled child, while the actual target save hook is
                // held on the independent control owner. Sibling must render real PCM.
                assert_new_pcm(&mut sibling, 0.125, -0.375, 1.0);
                assert!(target.quiesced_capture_admission_closed());
                mark(dir, "go");
            } else {
                // Dedicated children are genuinely independent even while
                // the target worker is in its ABI process barrier.
                assert_new_pcm(&mut sibling, 0.125, -0.375, 1.0);
                assert!(target.quiesced_capture_admission_closed());
                mark(dir, "process-go");
                mark(dir, "go");
            }
            (target, sibling)
        });
        let capture =
            host.capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false));
        let (target, sibling) = release.join().unwrap();
        (capture.unwrap(), target, sibling)
    });

    let watermark = capture.proof().watermark();
    assert_eq!(capture.proof().endpoint(), endpoint_token);
    assert_eq!(watermark.calls, 1);
    assert_eq!(watermark.submitted, 1);
    assert_eq!(watermark.settled, 1);
    assert_eq!(watermark.child_completed, 1);
    assert_eq!(watermark.child_rejected, 0);
    assert_eq!(watermark.capture_denials, 0);
    assert_eq!(watermark.lost_results, 0);
    assert_eq!(watermark.last_submitted, watermark.last_child_completed);
    assert!(
        capture
            .parameters()
            .params()
            .iter()
            .any(|param| param.id == ParamId(0))
    );
    assert!(!returned_target.quiesced_capture_admission_closed());
    assert!(
        host.revalidate_quiesced_capture(handle, capture.proof())
            .unwrap()
    );
    assert_eq!(capture.bytes(), save(host, handle));
    // An ordinary target control operation consumes the evidence scope.
    assert!(
        !host
            .revalidate_quiesced_capture(handle, capture.proof())
            .unwrap()
    );
    (returned_target, returned_sibling, capture.into_bytes())
}

#[cfg(any(windows, target_os = "linux"))]
fn cancelled_abi_read(
    host: &mut PluginHost,
    handle: PluginHandle,
    target: &PluginEndpoint,
    sibling: &mut PluginEndpoint,
    dir: &Path,
    initial: &[u8],
) {
    remove(dir, "armed");
    remove(dir, "go");
    let token = target.detach_token().unwrap();
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let cancel = AtomicBool::new(false);
    let outcome = thread::scope(|scope| {
        let signal = scope.spawn(|| {
            wait_for(|| dir.join("armed").exists(), "cancelled save did not arm");
            cancel.store(true, std::sync::atomic::Ordering::Release);
        });
        let outcome = host.capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &cancel);
        signal.join().unwrap();
        outcome
    });
    assert!(matches!(
        outcome,
        Err(QuiescedCaptureError::ReadPending {
            cause: QuiescedReadAbort::Cancelled
        })
    ));
    assert!(!target.quiesced_capture_admission_closed());
    assert!(matches!(
        host.prepare_quiesced_state_capture(handle, token),
        Err(QuiescedCaptureError::PreviousReadPending)
    ));
    assert_new_pcm(sibling, 0.125, -0.25, 1.0);
    mark(dir, "go");
    wait_for(
        || match host.prepare_quiesced_state_capture(handle, token) {
            Ok(_) => true,
            Err(QuiescedCaptureError::PreviousReadPending) => false,
            other => panic!("unexpected recovery: {other:?}"),
        },
        "cancelled read did not settle its original correlation",
    );
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let fresh = host
        .capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(fresh.bytes(), initial);
    let watermark = fresh.proof().watermark();
    assert_eq!(watermark.capture_denials, 1);
    assert_eq!(watermark.submitted, watermark.settled);
    assert!(
        host.revalidate_quiesced_capture(handle, fresh.proof())
            .unwrap()
    );
}

#[cfg(any(windows, target_os = "linux"))]
fn pending_read_refusals(
    host: &mut PluginHost,
    handle: PluginHandle,
    mut target: PluginEndpoint,
    mut sibling: PluginEndpoint,
    dir: &Path,
    initial: &[u8],
) -> (PluginEndpoint, PluginEndpoint) {
    let token = target.detach_token().unwrap();
    // Deadline while the *actual ABI read* is held. No host-owned child
    // kill, and the old read correlation does not admit a second same-target
    // state/control request. Sibling remains able to produce fresh PCM.
    remove(dir, "armed");
    remove(dir, "go");
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    assert!(matches!(
        host.capture_quiesced_state(
            handle,
            ticket,
            Duration::from_secs(2),
            &AtomicBool::new(false)
        ),
        Err(QuiescedCaptureError::ReadPending {
            cause: QuiescedReadAbort::Timeout
        })
    ));
    assert!(dir.join("armed").exists());
    assert!(!target.quiesced_capture_admission_closed());
    assert!(matches!(
        host.prepare_quiesced_state_capture(handle, token),
        Err(QuiescedCaptureError::PreviousReadPending)
    ));
    assert_eq!(
        host.execute(HostCommand::SaveState { handle }),
        Err(ruviform_plugin_core::HostError::StateOperationInProgress)
    );
    assert_new_pcm(&mut sibling, 0.25, -0.125, 1.0);
    mark(dir, "go");
    wait_for(
        || match host.prepare_quiesced_state_capture(handle, token) {
            Ok(_) => true,
            Err(QuiescedCaptureError::PreviousReadPending) => false,
            other => panic!("unexpected recovery: {other:?}"),
        },
        "late read did not converge to its original waiter",
    );
    assert_eq!(save(host, handle), initial);

    // A distinct read lease races a new target block carrying a conflicting
    // state mutation. Admission must refuse that one block; don't pretend
    // the read succeeded or the skipped event was delivered.
    remove(dir, "armed");
    remove(dir, "go");
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let (outcome, back) = thread::scope(|scope| {
        let attempt = scope.spawn(move || {
            wait_for(
                || dir.join("armed").exists(),
                "second state hook did not arm",
            );
            assert!(target.quiesced_capture_admission_closed());
            let event = [fault_event(0.0)];
            let _ = endpoint_block(&mut target, 0.5, -0.25, EventList::new(&event, 8).unwrap());
            target
        });
        let outcome =
            host.capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false));
        (outcome, attempt.join().unwrap())
    });
    target = back;
    assert!(matches!(
        outcome,
        Err(QuiescedCaptureError::ReadPending {
            cause: QuiescedReadAbort::ProcessAttempted
        })
    ));
    assert!(!target.quiesced_capture_admission_closed());
    assert_new_pcm(&mut sibling, 0.0625, -0.1875, 1.0);
    mark(dir, "go");
    wait_for(
        || match host.prepare_quiesced_state_capture(handle, token) {
            Ok(_) => true,
            Err(QuiescedCaptureError::PreviousReadPending) => false,
            other => panic!("unexpected recovery: {other:?}"),
        },
        "second late read did not converge",
    );

    // Traverse the exact skipped seq's legacy lookahead horizon before any
    // new event can obscure it. Historical fallback is deliberately visible.
    let mut seen_exclusion = false;
    for _ in 0..6 {
        let (provenance, _) = endpoint_block(&mut target, 0.375, 0.125, EventList::empty(8));
        seen_exclusion |= provenance
            == ProcessOutcomeProvenance::Substituted(
                ProcessOutcomeSubstitution::StateOperationInProgress,
            );
        thread::sleep(Duration::from_millis(3));
    }
    assert!(seen_exclusion);
    assert_eq!(save(host, handle), initial);
    cancelled_abi_read(host, handle, &target, &mut sibling, dir, initial);
    (target, sibling)
}

fn failed_read_and_child_death(descriptor: PluginDescriptor, runner: OsString) {
    // Fault fixtures use a separate dedicated child for each instance, so
    // deliberate process exit in the target cannot legitimately affect the
    // live sibling's independent PCM.
    let mut host = register(descriptor, runner, OutOfProcessIsolation::Dedicated);
    let handle = instantiate(&mut host, descriptor);
    let sibling_handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    drive_to_processing(&mut host, sibling_handle);
    let mut target = host.prepare_endpoint(handle, bounds()).unwrap();
    let mut sibling = host.prepare_endpoint(sibling_handle, bounds()).unwrap();
    let token = target.detach_token().unwrap();

    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let denied = [fault_event(8.5 / 9.0)];
    let _ = endpoint_block(&mut target, 0.5, -0.25, EventList::new(&denied, 8).unwrap());
    assert!(matches!(
        host.capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false)),
        Err(QuiescedCaptureError::Host(
            ruviform_plugin_core::HostError::PermissionDenied
                | ruviform_plugin_core::HostError::PluginFailed
        ))
    ));
    assert!(!target.quiesced_capture_admission_closed());
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    assert_new_pcm(&mut sibling, 0.125, -0.25, 1.0);

    // Clear the fault via the real data plane and capture again. A failed
    // read never granted a proof, but did not abandon the live owner.
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let clear = [fault_event(0.0)];
    let _ = endpoint_block(&mut target, 0.5, -0.25, EventList::new(&clear, 8).unwrap());
    let recovered = host
        .capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false))
        .unwrap();
    assert!(
        host.revalidate_quiesced_capture(handle, recovered.proof())
            .unwrap()
    );

    // A child-originated exit while the accepted block is unresolved must
    // not be mistaken for a settled successful receipt or state capture.
    let ticket = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let exit = [fault_event(2.42 / 9.0)];
    let _ = endpoint_block(&mut target, 0.5, -0.25, EventList::new(&exit, 8).unwrap());
    assert!(matches!(
        host.capture_quiesced_state(handle, ticket, NOTIFY_TIMEOUT, &AtomicBool::new(false)),
        Err(QuiescedCaptureError::Host(
            ruviform_plugin_core::HostError::Failed | ruviform_plugin_core::HostError::Ipc
        ))
    ));
    wait_for(
        || host.lifecycle_state(handle) == Some(LifecycleState::Failed),
        "actual target child did not converge",
    );
    assert!(!target.quiesced_capture_admission_closed());
    assert_new_pcm(&mut sibling, 0.25, -0.125, 1.0);
    drop(target);
    drop(sibling);
    destroy(&mut host, handle);
    destroy(&mut host, sibling_handle);
}

fn capture_lane(descriptor: PluginDescriptor, runner: OsString, vst3: bool, dir: &Path) {
    let isolation = if cfg!(any(windows, target_os = "linux")) {
        OutOfProcessIsolation::Bundled
    } else {
        OutOfProcessIsolation::Dedicated
    };
    let mut host = register(descriptor, runner.clone(), isolation);
    let handle = instantiate(&mut host, descriptor);
    let sibling_handle = instantiate(&mut host, descriptor);
    drive_to_processing(&mut host, handle);
    drive_to_processing(&mut host, sibling_handle);
    let target = host.prepare_endpoint(handle, bounds()).unwrap();
    let sibling = host.prepare_endpoint(sibling_handle, bounds()).unwrap();
    let token = target.detach_token().unwrap();
    let expected_sharing = if cfg!(any(windows, target_os = "linux")) {
        RunnerSharing::Bundled { co_residents: 1 }
    } else {
        RunnerSharing::Dedicated
    };
    assert_eq!(host.runner_sharing(handle), Ok(expected_sharing));
    let capabilities = host.negotiated_gui_capabilities(handle).unwrap();
    assert_eq!(
        capabilities & ruviform_plugin_core::wire::WIRE_CAPABILITY_QUIESCED_STATE_ISOLATION != 0,
        cfg!(any(windows, target_os = "linux"))
    );
    remove(dir, "stop-called");
    remove(dir, "deactivate-called");

    // Wrong owner/attach, superseded and consumed tickets cannot mint proof.
    assert!(matches!(
        host.prepare_quiesced_state_capture(sibling_handle, token),
        Err(QuiescedCaptureError::InvalidTicket)
    ));
    let old = host.prepare_quiesced_state_capture(handle, token).unwrap();
    let current = host.prepare_quiesced_state_capture(handle, token).unwrap();
    assert!(matches!(
        host.capture_quiesced_state(handle, old, NOTIFY_TIMEOUT, &AtomicBool::new(false)),
        Err(QuiescedCaptureError::InvalidTicket)
    ));
    assert!(matches!(
        host.capture_quiesced_state(handle, current, NOTIFY_TIMEOUT, &AtomicBool::new(true)),
        Err(QuiescedCaptureError::Cancelled)
    ));
    assert!(!target.quiesced_capture_admission_closed());
    let (mut target, mut sibling, bytes) =
        positive_inflight_capture(&mut host, handle, target, sibling, dir);
    assert_gain(&bytes, vst3, 1.75);
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    // Legacy provenance is still Unverified at a Processing boundary.
    let HostReply::CapturedState { outcome } = host
        .execute(HostCommand::CaptureState {
            handle,
            mode: StateCaptureMode::AdHoc,
        })
        .unwrap()
    else {
        panic!("expected legacy ad-hoc capture");
    };
    assert_eq!(outcome.bytes, bytes);
    assert!(matches!(
        outcome.provenance,
        StateCaptureProvenance::Unverified {
            lifecycle: LifecycleState::Processing
        }
    ));
    #[cfg(any(windows, target_os = "linux"))]
    {
        (target, sibling) = pending_read_refusals(&mut host, handle, target, sibling, dir, &bytes);
    }
    assert_new_pcm(&mut target, 0.375, 0.125, 1.75);
    assert_new_pcm(&mut sibling, 0.25, -0.125, 1.0);
    assert_eq!(target.detach_token(), Some(token));
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
    assert_eq!(
        host.lifecycle_state(sibling_handle),
        Some(LifecycleState::Processing)
    );
    assert!(!dir.join("stop-called").exists());
    assert!(!dir.join("deactivate-called").exists());
    drop(target);
    drop(sibling);
    destroy(&mut host, handle);
    destroy(&mut host, sibling_handle);
    if !cfg!(any(windows, target_os = "linux")) {
        assert_bundled_unsupported(descriptor, runner.clone());
    }
    failed_read_and_child_death(if vst3 { VST3_FAULT } else { CLAP_FAULT }, runner);
}

fn isolated_lane(name: &str, descriptor: PluginDescriptor, runner: OsString, vst3: bool) {
    if std::env::var("RUVIFORM_RF2010_CHILD").as_deref() == Ok(name) {
        let dir = PathBuf::from(std::env::var_os("RUVIFORM_FIXTURE_PROCESS_GATE_DIR").unwrap());
        capture_lane(descriptor, runner, vst3, &dir);
        return;
    }
    let dir = std::env::temp_dir().join(format!(
        "rf2010-{}-{}-{}",
        if vst3 { "vst3" } else { "clap" },
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--ignored", "--nocapture"])
        .env("RUVIFORM_RF2010_CHILD", name)
        .env("RUVIFORM_FIXTURE_PROCESS_GATE_DIR", &dir)
        .env("RUVIFORM_FIXTURE_STATE_GATE_DIR", &dir)
        .env("RUVIFORM_FIXTURE_STATE_GATE_PHASE", "save")
        .status()
        .unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(status.success(), "actual ABI subprocess failed: {status}");
}

#[test]
#[ignore = "requires workspace-built real VST3 stateful fixture and runner"]
fn real_abi_quiesced_capture_vst3() {
    isolated_lane(
        "quiesced_capture::real_abi_quiesced_capture_vst3",
        VST3_STATEFUL,
        vst3_runner(),
        true,
    );
}

#[test]
#[ignore = "requires workspace-built real CLAP stateful fixture and runner"]
fn real_abi_quiesced_capture_clap() {
    isolated_lane(
        "quiesced_capture::real_abi_quiesced_capture_clap",
        CLAP_STATEFUL,
        clap_runner(),
        false,
    );
}
