//! The optional stateful CLAP sibling through the ordinary generic L1 runner.

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use ruviform_audio_core::{PlanarBufferView, PlanarBufferViewMut};
use ruviform_plugin_core::{
    AdapterIdentity, DeclaredTail, EventList, HostInput, HostOutput, L1ArtifactLaunch,
    LifecycleState, PluginDescriptor, PluginHostMode, ProvenanceAuthority, ProvenanceField,
    StateCaptureMode, StateCaptureProvenance, TailFact, wire,
};
use ruviform_plugin_host::{
    EndpointAttachOptions, EndpointBounds, HostCommand, HostReply, L1ArtifactLauncher,
    OutOfProcessIsolation, PluginEndpoint, PluginHandle, PluginHost, ProcessOutcomeProvenance,
};

use super::{
    EXPECTED, FRAMES, FRAMES_U32, begin_capture, config, fixture_path, instantiate,
    rfst_v2_payload, sample_eq, save_state,
};

const STATEFUL_TAIL: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform-test.clap-test-stateful-tail",
    name: "test_stateful_tail",
    ..EXPECTED
};
const RESTORED_GAIN: f64 = 0.75;

struct FixtureDirectory(PathBuf);

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stage_first_party_fixture() -> (FixtureDirectory, PathBuf, L1ArtifactLaunch) {
    let source = fixture_path();
    let runner = source
        .parent()
        .unwrap()
        .join(format!(
            "ruviform-plugin-clap-artifact-runner{}",
            std::env::consts::EXE_SUFFIX
        ))
        .canonicalize()
        .expect("build the generic artifact runner in this test target first");
    let adapter = AdapterIdentity::new("clap").unwrap();
    let built = L1ArtifactLaunch::measure(&source, adapter.clone())
        .expect("build the opted-in first-party CLAP fixture before testing");
    // A new, exclusively created location, not a search directory or a
    // runner-sibling fallback. The child checks the original build SHA.
    let dir = ruviform_test_support::test_tmp_dir()
        .join(format!("rf-clap-stateful-tail-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let stage = FixtureDirectory(dir);
    let artifact = stage.0.join(source.file_name().unwrap());
    fs::copy(built.artifact_path(), &artifact).unwrap();
    let launch = L1ArtifactLaunch::new(
        artifact.canonicalize().unwrap(),
        built.artifact_sha256().clone(),
        adapter,
    );
    (stage, runner, launch)
}

fn open_with_legacy_state(
    host: &mut PluginHost,
    runner: &std::path::Path,
    artifact: &L1ArtifactLaunch,
    descriptor: PluginDescriptor,
) -> PluginHandle {
    let launcher =
        L1ArtifactLauncher::new(descriptor, runner.as_os_str().to_owned(), artifact.clone());
    let mut spec = launcher.out_of_process_spec();
    spec.isolation = OutOfProcessIsolation::Dedicated;
    host.register_out_of_process(spec).unwrap();
    let handle = instantiate(host, descriptor.id);
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let bytes = [
        b"RFST".as_slice(),
        &1_u32.to_le_bytes(),
        &RESTORED_GAIN.to_le_bytes(),
    ]
    .concat();
    host.execute(HostCommand::RestoreState { handle, bytes })
        .unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: config(),
    })
    .unwrap();

    let HostReply::Provenance { provenance } = host
        .execute(HostCommand::QueryProvenance { handle })
        .unwrap()
    else {
        panic!("expected real CLAP instance provenance");
    };
    assert_eq!(
        provenance.abi,
        ProvenanceField::host_observed("clap".into())
    );
    assert_eq!(
        provenance.host_mode,
        ProvenanceField::host_observed(PluginHostMode::OutOfProcess)
    );
    assert_eq!(
        provenance.artifact,
        ProvenanceField::host_observed(artifact.artifact_identity())
    );
    assert!(matches!(
        &provenance.descriptor,
        ProvenanceField::Value { authority: ProvenanceAuthority::ScanVerified, value }
            if value.matches(&descriptor)
    ));
    handle
}

fn agreed_activated_state(host: &mut PluginHost, handle: PluginHandle) -> Vec<u8> {
    let context = begin_capture(host, handle);
    assert_eq!(context.boundary(), LifecycleState::Activated);
    let token = context.token();
    let HostReply::CapturedState { outcome } = host
        .execute(HostCommand::CaptureState {
            handle,
            mode: StateCaptureMode::Agreed { token },
        })
        .unwrap()
    else {
        panic!("expected actual coordinated CLAP state");
    };
    assert!(matches!(
        outcome.provenance,
        StateCaptureProvenance::VerifiedAgreement {
            token: echoed, lifecycle: LifecycleState::Activated
        } if echoed == token
    ));
    assert_eq!(outcome.bytes, save_state(host, handle));
    outcome.bytes
}

fn require_observed_gain(endpoint: &mut PluginEndpoint, input: &[[f32; FRAMES]; 2]) {
    let input_channels = [&input[0][..], &input[1][..]];
    let input_view = PlanarBufferView::new(&input_channels[..]).unwrap();
    let input_ports = [HostInput(&input_view)];
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let mut output = [[0.0_f32; FRAMES]; 2];
        let outcome = {
            let [left, right] = &mut output;
            let mut channels = [&mut left[..], &mut right[..]];
            let mut view = PlanarBufferViewMut::new(&mut channels[..]).unwrap();
            let mut ports = [HostOutput(&mut view)];
            endpoint
                .process_with_provenance(
                    &input_ports,
                    &mut ports,
                    EventList::empty(FRAMES_U32),
                    None,
                )
                .unwrap()
        };
        // Exclude substitution and any earlier lookahead block. An
        // observed impulse scaled by the restored gain is not passthrough.
        if outcome.provenance == ProcessOutcomeProvenance::Observed
            && output.iter().zip(input).all(|(got, src)| {
                got.iter()
                    .zip(src)
                    .all(|(&got, &src)| sample_eq(got, src * 0.75))
            })
        {
            return;
        }
        assert!(Instant::now() < deadline, "never received matching ABI PCM");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
#[ignore = "requires the opted-in first-party cdylib and generic CLAP L1 runner"]
fn negotiated_state_and_zero_tail_on_one_clap_instance() {
    assert_eq!(wire::WIRE_VERSION, 20);
    let (_stage, runner, launch) = stage_first_party_fixture();
    let mut host = PluginHost::new();
    let legacy = open_with_legacy_state(&mut host, &runner, &launch, EXPECTED);
    let active = open_with_legacy_state(&mut host, &runner, &launch, STATEFUL_TAIL);
    let expected_state = rfst_v2_payload(RESTORED_GAIN);
    assert_eq!(agreed_activated_state(&mut host, legacy), expected_state);
    assert_eq!(agreed_activated_state(&mut host, active), expected_state);

    let old = host.observe_l1_tail(legacy).unwrap();
    let DeclaredTail::Snapshot(old_snapshot) = old.declaration() else {
        panic!("expected a quiescent no-extension CLAP snapshot");
    };
    assert_eq!(old_snapshot.fact, TailFact::Unavailable);
    assert!(!host.revalidate_l1_tail(legacy, &old).unwrap());
    let proof = host.observe_l1_tail(active).unwrap();
    let DeclaredTail::Snapshot(snapshot) = proof.declaration() else {
        panic!("expected an explicit quiescent CLAP declaration");
    };
    assert_eq!(snapshot.fact, TailFact::Zero);
    assert_eq!(snapshot.rate_hz.get(), 48_000);
    assert!(!host.revalidate_l1_tail(legacy, &proof).unwrap());

    host.execute(HostCommand::StartProcessing { handle: active })
        .unwrap();
    let mut endpoint = host
        .prepare_endpoint_with_options(
            active,
            EndpointBounds {
                max_frames: FRAMES_U32,
                channels: 2,
            },
            EndpointAttachOptions::frame_indexed_pcm_v1(),
        )
        .unwrap();
    let mut impulse = [[0.0_f32; FRAMES]; 2];
    impulse[0][0] = 0.5;
    impulse[1][0] = -0.25;
    require_observed_gain(&mut endpoint, &impulse);
    require_observed_gain(&mut endpoint, &[[0.0; FRAMES]; 2]);
    drop(endpoint);
    assert_eq!(
        host.execute(HostCommand::StopProcessing { handle: active }),
        Ok(HostReply::Ok)
    );
    assert_eq!(agreed_activated_state(&mut host, active), expected_state);
    assert!(host.revalidate_l1_tail(active, &proof).unwrap());
    host.execute(HostCommand::RestoreState {
        handle: active,
        bytes: expected_state,
    })
    .unwrap();
    assert_eq!(host.declared_tail(active), Ok(DeclaredTail::Stale));
    assert!(!host.revalidate_l1_tail(active, &proof).unwrap());

    for handle in [active, legacy] {
        host.execute(HostCommand::Deactivate { handle }).unwrap();
        host.execute(HostCommand::Destroy { handle }).unwrap();
    }
}
