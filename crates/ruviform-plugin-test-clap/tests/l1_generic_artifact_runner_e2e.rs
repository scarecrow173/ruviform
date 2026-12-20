//! ruviform#1242 first-slice direct evidence: the production generic CLAP
//! artifact runner serves this crate's real `test_gain` cdylib from an
//! arbitrary staging path, with no runner-sibling fixture resolution.
//!
//! Every test is `#[ignore]`-gated because the canonical
//! `mise run test-l1-real-plugin` lane builds both the fixture cdylib and the
//! adapter's `host`-feature artifact-runner binary first.

#![cfg(feature = "l1-runner")]

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut, SampleRate};
use ruviform_plugin_core::{
    AdapterIdentity, ArtifactSha256, EventList, FailureCause, HostError, HostInput, HostOutput,
    L1ArtifactLaunch, L1PcmDeliveryContract, PluginDescriptor, PluginHostMode, ProcessConfig,
    ProcessResult, ProvenanceField, wire,
};
use ruviform_plugin_host::{
    EndpointAttachOptions, EndpointBounds, HostCommand, HostReply, L1ArtifactLauncher,
    PluginEndpoint, PluginHandle, PluginHost,
};

const ABI: &str = "clap";
const WRONG_ABI: &str = "vst3";
const FRAMES: usize = 512;
const FRAMES_U32: u32 = 512;
static STAGING_COUNTER: AtomicU64 = AtomicU64::new(1);

fn fixture_lib_name() -> String {
    format!(
        "{}ruviform_plugin_test_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

fn expected_descriptor() -> PluginDescriptor {
    PluginDescriptor {
        id: "org.ruviform-test.clap-test-gain",
        name: "test_gain",
        vendor: "Ruviform Test",
        version: "0.0.0",
        features: &["audio-effect", "stereo"],
    }
}

fn test_runner_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ruviform-plugin-test-clap-l1-runner"))
}

fn artifact_runner_program() -> OsString {
    let path = test_runner_path()
        .parent()
        .expect("target profile dir")
        .join(format!(
            "ruviform-plugin-clap-artifact-runner{}",
            std::env::consts::EXE_SUFFIX
        ));
    assert!(
        path.is_file(),
        "generic CLAP artifact runner missing at {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path.into_os_string()
}

fn fixture_path() -> PathBuf {
    let path = test_runner_path()
        .parent()
        .expect("target profile dir")
        .join(fixture_lib_name());
    assert!(
        path.is_file(),
        "test CLAP cdylib missing at {} — `mise run test-l1-real-plugin` builds it",
        path.display()
    );
    path
}

struct StagingDir(PathBuf);

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stage_artifact(test: &str) -> (StagingDir, PathBuf) {
    let serial = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-rf1242-clap-{test}-{}-{serial}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let staged = dir.join(fixture_lib_name());
    fs::copy(fixture_path(), &staged).unwrap();
    assert!(staged.is_file());
    (StagingDir(dir), staged)
}

fn adapter_identity(abi: &str) -> AdapterIdentity {
    AdapterIdentity::new(abi).expect("test ABI identity is a valid machine token")
}

fn measured_launcher(descriptor: PluginDescriptor, artifact_path: &PathBuf) -> L1ArtifactLauncher {
    L1ArtifactLauncher::measure(
        descriptor,
        artifact_runner_program(),
        artifact_path,
        adapter_identity(ABI),
    )
    .unwrap()
}

fn instantiate(host: &mut PluginHost, plugin_id: &str) -> Result<PluginHandle, HostError> {
    match host.execute(HostCommand::Instantiate {
        plugin_id: plugin_id.to_owned(),
    }) {
        Ok(HostReply::Instantiated { handle }) => Ok(handle),
        Ok(other) => panic!("unexpected Instantiate reply: {other:?}"),
        Err(error) => Err(error),
    }
}

fn drive_to_processing(host: &mut PluginHost, handle: PluginHandle) {
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
}

fn process_endpoint_blocks(endpoint: &mut PluginEndpoint) {
    for _ in 0..3 {
        let left = vec![0.25_f32; FRAMES];
        let right = vec![-0.25_f32; FRAMES];
        let input = [&left[..], &right[..]];
        let input_view = PlanarBufferView::new(&input[..]).unwrap();
        let inputs = [HostInput(&input_view)];
        let mut out_left = vec![0.0_f32; FRAMES];
        let mut out_right = vec![0.0_f32; FRAMES];
        let mut out_list = [&mut *out_left, &mut *out_right];
        let mut output_view = PlanarBufferViewMut::new(&mut out_list).unwrap();
        let mut outputs = [HostOutput(&mut output_view)];
        thread::sleep(Duration::from_millis(5));
        assert_eq!(
            endpoint.process(&inputs, &mut outputs, EventList::empty(FRAMES_U32), None),
            Ok(ProcessResult::CONTINUE)
        );
    }
}

fn assert_instance_provenance(
    host: &mut PluginHost,
    handle: PluginHandle,
    descriptor: PluginDescriptor,
    artifact: &L1ArtifactLaunch,
) {
    let provenance = match host.execute(HostCommand::QueryProvenance { handle }) {
        Ok(HostReply::Provenance { provenance }) => *provenance,
        other => panic!("provenance query failed: {other:?}"),
    };
    match &provenance.descriptor {
        ProvenanceField::Value { value, .. } => assert!(value.matches(&descriptor)),
        other => panic!("descriptor provenance unavailable: {other:?}"),
    }
    assert_eq!(
        provenance.artifact,
        ProvenanceField::host_observed(artifact.artifact_identity())
    );
    assert_eq!(
        provenance.abi,
        ProvenanceField::host_observed(ABI.to_owned())
    );
    assert_eq!(
        provenance.host_mode,
        ProvenanceField::host_observed(PluginHostMode::OutOfProcess)
    );
}

fn spawn_failure(launcher: &L1ArtifactLauncher, plugin_id: &str) -> HostError {
    let mut host = PluginHost::new();
    host.register_out_of_process(launcher.out_of_process_spec())
        .unwrap();
    match instantiate(&mut host, plugin_id) {
        Ok(_) => panic!("negative control unexpectedly instantiated"),
        Err(error) => error,
    }
}

fn assert_pre_mint_failure(error: HostError) {
    assert!(
        matches!(error, HostError::SpawnFailed { .. } | HostError::Ipc),
        "expected a fail-closed pre-mint error, got {error:?}"
    );
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_serves_clap_from_arbitrary_staging_path() {
    let (_staging, artifact_path) = stage_artifact("positive");
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    assert_eq!(launcher.protocol().wire_version(), wire::WIRE_VERSION);
    assert_eq!(
        launcher.protocol().frame_indexed_pcm_contract(),
        L1PcmDeliveryContract::FrameIndexedPcmV1
    );

    let spec = launcher.out_of_process_spec();
    assert_eq!(spec.args, launcher.artifact().runner_args());
    let mut host = PluginHost::new();
    host.register_out_of_process(spec).unwrap();
    let handle = instantiate(&mut host, descriptor.id).unwrap();
    let gui_mask = host.negotiated_gui_capabilities(handle).unwrap();
    assert_eq!(
        gui_mask & wire::WIRE_CAPABILITY_GUI_DOCKED != 0,
        cfg!(target_os = "windows"),
        "production generic artifact runner advertises GUI_DOCKED exactly where its verified direct-attach mechanism exists"
    );
    drive_to_processing(&mut host, handle);
    assert_instance_provenance(&mut host, handle, descriptor, launcher.artifact());

    let endpoint = host
        .prepare_endpoint_with_options(
            handle,
            EndpointBounds {
                max_frames: FRAMES_U32,
                channels: 2,
            },
            EndpointAttachOptions::frame_indexed_pcm_v1(),
        )
        .unwrap();
    assert_eq!(
        endpoint.pcm_delivery_contract(),
        L1PcmDeliveryContract::FrameIndexedPcmV1
    );
    assert!(endpoint.frame_indexed_pcm_budget().is_some());
    assert_eq!(endpoint.latency_frames(), 1024);
    let mut endpoint = endpoint;
    process_endpoint_blocks(&mut endpoint);
    drop(endpoint);

    host.execute(HostCommand::StopProcessing { handle })
        .unwrap();
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_rejects_descriptor_identity_mismatch() {
    let (_staging, artifact_path) = stage_artifact("descriptor-mismatch");
    let mut descriptor = expected_descriptor();
    descriptor.id = "org.ruviform-test.not-the-staged-artifact";
    let launcher = measured_launcher(descriptor, &artifact_path);
    let error = spawn_failure(&launcher, descriptor.id);
    assert!(
        matches!(
            error,
            HostError::SpawnFailed {
                cause: FailureCause::Handshake,
                ..
            }
        ),
        "descriptor mismatch must fail the scan handshake, got {error:?}"
    );
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_rejects_adapter_identity_mismatch() {
    let (_staging, artifact_path) = stage_artifact("adapter-mismatch");
    let descriptor = expected_descriptor();
    let measured = L1ArtifactLaunch::measure(&artifact_path, adapter_identity(ABI)).unwrap();
    let wrong = L1ArtifactLaunch::new(
        measured.artifact_path().to_path_buf(),
        measured.artifact_sha256().clone(),
        adapter_identity(WRONG_ABI),
    );
    let launcher = L1ArtifactLauncher::new(descriptor, artifact_runner_program(), wrong);
    assert_pre_mint_failure(spawn_failure(&launcher, descriptor.id));
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_rejects_artifact_digest_mismatch() {
    let (_staging, artifact_path) = stage_artifact("digest-mismatch");
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&artifact_path)
        .unwrap();
    file.write_all(&[0]).unwrap();
    drop(file);
    assert_pre_mint_failure(spawn_failure(&launcher, descriptor.id));
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_rejects_missing_artifact_path() {
    let (_staging, artifact_path) = stage_artifact("path-missing");
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    fs::remove_file(&artifact_path).unwrap();
    assert_pre_mint_failure(spawn_failure(&launcher, descriptor.id));
}

#[test]
#[ignore = "requires the workspace-built generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_rejects_unsupported_artifact() {
    let serial = STAGING_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = ruviform_test_support::test_tmp_dir().join(format!(
        "ruviform-rf1242-clap-unsupported-{}-{serial}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).unwrap();
    let staging = StagingDir(dir);
    let artifact_path = staging.0.join("not-a-plugin.bin");
    fs::write(&artifact_path, b"not a CLAP module").unwrap();
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    assert_pre_mint_failure(spawn_failure(&launcher, descriptor.id));
}

#[test]
#[ignore = "requires the workspace-built fixture and generic artifact runner — run through mise run test-l1-real-plugin"]
fn generic_artifact_runner_digest_mismatch_rejects_before_module_entry() {
    let (staging, artifact_path) = stage_artifact("digest-entry-oracle");
    let wrong_launch = L1ArtifactLaunch::new(
        artifact_path,
        ArtifactSha256::new("0".repeat(64)).unwrap(),
        adapter_identity(ABI),
    );
    let marker = staging.0.join("module-entry-was-executed");
    let output = Command::new(artifact_runner_program())
        .args(wrong_launch.runner_args())
        .env("RUVIFORM_RF1242_ENTRY_MARKER", &marker)
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(
        output.stdout.is_empty(),
        "digest mismatch must fail before the Hello byte stream: {:?}",
        output.stdout
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("artifact identity mismatch before load"),
        "expected deterministic pre-load rejection, got stderr: {stderr}"
    );
    assert!(
        !marker.exists(),
        "mismatched clap artifact executed its module entry/scan path"
    );
}

#[test]
#[ignore = "requires the repository-built fixture and generic runner from test-l1-real-plugin"]
fn one_shot_scan_reports_real_fixture_classes_without_creating_a_live_host() {
    use std::collections::BTreeSet;
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    use ruviform_plugin_core::scan_artifact::{measure_scan_bytes, open_scan_file};
    use ruviform_plugin_host::{ArtifactScanError, scan_artifact_once};

    let (_staging, module) = stage_artifact("scan-only");
    let runner = PathBuf::from(artifact_runner_program())
        .canonicalize()
        .unwrap();
    let build = measure_scan_bytes(open_scan_file(&runner).unwrap()).unwrap();
    let launch = L1ArtifactLaunch::measure(&module, adapter_identity(ABI)).unwrap();
    let cancel = AtomicBool::new(false);
    let deadline = || Instant::now() + Duration::from_secs(15);

    let report = scan_artifact_once(&runner, &build, &launch, deadline(), &cancel).unwrap();
    assert_eq!(&report.artifact_sha256, launch.artifact_sha256());
    assert_eq!(report.adapter_identity.as_str(), ABI);
    assert_eq!(report.runner_sha256, build);
    assert!(
        report
            .descriptors
            .iter()
            .any(|row| row.matches(&expected_descriptor()))
    );
    assert!(
        report
            .descriptors
            .iter()
            .any(|row| row.name == "test_editor")
    );
    let ids: BTreeSet<_> = report.descriptors.iter().map(|row| &row.id).collect();
    assert_eq!(ids.len(), report.descriptors.len());

    let wrong = L1ArtifactLaunch::measure(&module, adapter_identity(WRONG_ABI)).unwrap();
    assert_eq!(
        scan_artifact_once(&runner, &build, &wrong, deadline(), &cancel),
        Err(ArtifactScanError::AdapterMismatch)
    );
}

fn require_observed_audio_block(endpoint: &mut PluginEndpoint) -> ProcessResult {
    use ruviform_plugin_host::ProcessOutcomeProvenance;
    use std::time::Instant;

    let end = Instant::now() + Duration::from_secs(4);
    let input = [&[0.25_f32; FRAMES][..], &[-0.25_f32; FRAMES][..]];
    let input_view = PlanarBufferView::new(&input[..]).unwrap();
    let inputs = [HostInput(&input_view)];
    loop {
        let mut left = [0.0_f32; FRAMES];
        let mut right = [0.0_f32; FRAMES];
        let mut channels = [&mut left[..], &mut right[..]];
        let mut view = PlanarBufferViewMut::new(&mut channels[..]).unwrap();
        let mut outputs = [HostOutput(&mut view)];
        let outcome = endpoint
            .process_with_provenance(&inputs, &mut outputs, EventList::empty(FRAMES_U32), None)
            .unwrap();
        if outcome.provenance == ProcessOutcomeProvenance::Observed {
            return outcome.result;
        }
        assert!(
            Instant::now() < end,
            "no exact real-ABI block outcome before tail revalidation"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

/// A real ABI declaration is observed on one live runner/activation before
/// processing, then independently queried after Stop and before Deactivate.
/// Equal declarations on a sibling, replacement, or later activation cannot
/// authenticate this observation.
#[test]
#[ignore = "requires workspace fixture + generic runner; mise run test-l1-real-plugin"]
fn declared_tail_is_bound_to_the_live_instance_and_activation() {
    use ruviform_plugin_core::{DeclaredTail, TailFact};
    use std::num::NonZeroU32;

    let (_staging, artifact_path) = stage_artifact("live-tail");
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    let mut host = PluginHost::new();
    host.register_out_of_process(launcher.out_of_process_spec())
        .unwrap();
    let handle = instantiate(&mut host, descriptor.id).unwrap();
    let other = instantiate(&mut host, descriptor.id).unwrap();
    for h in [handle, other] {
        host.execute(HostCommand::Initialize { handle: h }).unwrap();
    }
    assert_eq!(host.declared_tail(handle), Ok(DeclaredTail::Unavailable));
    let mut previous = None;
    for (rate, expected) in [
        (48_000, TailFact::Zero),
        (32_001, TailFact::Finite(NonZeroU32::new(257).unwrap())),
        (32_002, TailFact::Unbounded),
        (32_001, TailFact::Finite(NonZeroU32::new(257).unwrap())),
    ] {
        for h in [handle, other] {
            host.execute(HostCommand::Activate {
                handle: h,
                config: ProcessConfig::new(SampleRate::new(rate).unwrap(), 1, FRAMES_U32).unwrap(),
            })
            .unwrap();
        }
        if let Some(old) = previous.as_ref() {
            assert!(!host.revalidate_l1_tail(handle, old).unwrap());
        }
        let before = host.observe_l1_tail(handle).unwrap();
        let DeclaredTail::Snapshot(snapshot) = before.declaration() else {
            panic!("expected a live declaration at {rate} Hz");
        };
        assert_eq!(snapshot.fact, expected);
        assert_eq!(snapshot.rate_hz.get(), rate);
        assert!(!host.revalidate_l1_tail(other, &before).unwrap());
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        assert_eq!(host.declared_tail(handle), Ok(DeclaredTail::Unavailable));
        // Observed provenance excludes transport fallback, which can otherwise
        // return the same Continue result without executing an ABI block.
        let mut endpoint = host
            .prepare_endpoint_with_options(
                handle,
                EndpointBounds {
                    max_frames: FRAMES_U32,
                    channels: 2,
                },
                EndpointAttachOptions::frame_indexed_pcm_v1(),
            )
            .unwrap();
        let observed = require_observed_audio_block(&mut endpoint);
        drop(endpoint);
        // CLAP's returned block reports no tail even while its live extension
        // declares a finite or unbounded value. A block hint is not the declaration.
        assert_eq!(observed, ProcessResult::CONTINUE);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        assert!(host.revalidate_l1_tail(handle, &before).unwrap());
        for h in [handle, other] {
            host.execute(HostCommand::Deactivate { handle: h }).unwrap();
        }
        assert!(!host.revalidate_l1_tail(handle, &before).unwrap());
        previous = Some(before);
    }
    for h in [handle, other] {
        host.execute(HostCommand::Destroy { handle: h }).unwrap();
    }
    assert!(host.revalidate_l1_tail(handle, &previous.unwrap()).is_err());
}

#[test]
#[ignore = "requires the real CLAP artifact runner and test fixture"]
fn declared_tail_recheck_rejects_a_silent_change_and_latches_stale() {
    use ruviform_plugin_core::{DeclaredTail, TailFact};
    use std::num::NonZeroU32;

    let (_staging, artifact_path) = stage_artifact("silent-tail-change");
    let descriptor = expected_descriptor();
    let launcher = measured_launcher(descriptor, &artifact_path);
    let mut host = PluginHost::new();
    host.register_out_of_process(launcher.out_of_process_spec())
        .unwrap();
    let handle = instantiate(&mut host, descriptor.id).unwrap();
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: ProcessConfig::new(SampleRate::new(32_003).unwrap(), 1, FRAMES_U32).unwrap(),
    })
    .unwrap();
    let before = host.observe_l1_tail(handle).unwrap();
    let DeclaredTail::Snapshot(snapshot) = before.declaration() else {
        panic!("expected a live initial declaration");
    };
    assert_eq!(
        snapshot.fact,
        TailFact::Finite(NonZeroU32::new(257).unwrap())
    );
    assert!(host.revalidate_l1_tail(handle, &before).unwrap());

    // The first stop changes the ABI getter to 513 silently. The second
    // puts 257 back. Neither stop changes the host activation.
    for _ in 0..2 {
        host.execute(HostCommand::StartProcessing { handle })
            .unwrap();
        assert_eq!(host.declared_tail(handle), Ok(DeclaredTail::Unavailable));
        let mut endpoint = host
            .prepare_endpoint_with_options(
                handle,
                EndpointBounds {
                    max_frames: FRAMES_U32,
                    channels: 2,
                },
                EndpointAttachOptions::frame_indexed_pcm_v1(),
            )
            .unwrap();
        assert_eq!(
            require_observed_audio_block(&mut endpoint),
            ProcessResult::CONTINUE
        );
        drop(endpoint);
        host.execute(HostCommand::StopProcessing { handle })
            .unwrap();
        assert!(!host.revalidate_l1_tail(handle, &before).unwrap());
        assert_eq!(host.declared_tail(handle), Ok(DeclaredTail::Stale));
    }
    host.execute(HostCommand::Deactivate { handle }).unwrap();
    host.execute(HostCommand::Destroy { handle }).unwrap();
}

#[test]
#[ignore = "requires the real CLAP artifact runner and test fixture"]
fn declared_tail_distinguishes_absent_clap_extension_from_explicit_zero() {
    use ruviform_plugin_core::{DeclaredTail, TailFact};

    let (_staging, artifact_path) = stage_artifact("missing-tail");
    let mut host = PluginHost::new();
    let gain = expected_descriptor();
    let no_extension = PluginDescriptor {
        id: "org.ruviform-test.clap-test-fault",
        name: "test_fault",
        ..gain
    };
    for (descriptor, expected_fact) in [
        (gain, TailFact::Zero),
        (no_extension, TailFact::Unavailable),
    ] {
        let launcher = measured_launcher(descriptor, &artifact_path);
        host.register_out_of_process(launcher.out_of_process_spec())
            .unwrap();
        let handle = instantiate(&mut host, descriptor.id).unwrap();
        host.execute(HostCommand::Initialize { handle }).unwrap();
        host.execute(HostCommand::Activate {
            handle,
            config: ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES_U32).unwrap(),
        })
        .unwrap();
        let observed = host.observe_l1_tail(handle).unwrap();
        let DeclaredTail::Snapshot(snapshot) = observed.declaration() else {
            panic!("expected the activation to identify the tail fact");
        };
        assert_eq!(snapshot.fact, expected_fact);
        assert_eq!(
            host.revalidate_l1_tail(handle, &observed).unwrap(),
            expected_fact == TailFact::Zero,
        );
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}
