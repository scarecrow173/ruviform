//! rf#1071 foundation slice — scoped offline attestation projection.
//!
//! ここでの positive `Verified` 入力は投影 plumbing を検査する合成値であり、
//! real ABI plugin の実行証拠ではない。real ABI harness・fixture oracle・
//! L1 evidence は `l1_offline_render_test_plugin_e2e.rs` の責務である。

use ruviform_audio::render::{PreflightError, PreparedRender, RenderError, TailSpec};
use ruviform_audio::typed::{CompilerConfig, DEFAULT_ALIGNMENT, OfflineRenderSupport};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, AttachError, AttachOptions, Attached, FrameIndexedPcmAttestation,
    FrameIndexedPcmAttestationError, FrameIndexedPcmAttestationStatus,
    L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE, OfflineCaptureMode, OfflineCaptureProvenance,
    OfflineCaptureTokenOutcome, OfflineHostMode, OfflineInitialStateSource, OfflinePluginAbi,
    OfflinePluginArtifact, OfflineRenderAttestation, OfflineRenderAttestationError,
    OfflineRenderCaptureEvidence, OfflineRenderCaptureScope, OfflineRenderEvidenceRef,
    OfflineRenderScope, PluginNodeFactory, attach, attach_with_offline_attestation,
    attach_with_options,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeId, NodeKind, PortDef, PortFormat, PortRef, Validator,
};
use ruviform_media_core::{DeliveryPolicy, ScheduleBudget, TimeBase};
use ruviform_plugin_core::{
    AdapterLoadProvenance, BufferView, BufferViewMut, BusDescriptor, BusDirection, BusRole,
    ErasedPlugin, EventList, LifecycleState, ParamInfo, Plugin, PluginArtifactIdentity,
    PluginDescriptor, PluginFactory, PluginProcessor, PrepareError, ProcessConfig, ProcessContext,
    ProcessResult, StateCaptureAgreementCapability, TransportInfo, erase, erase_sendable,
};
use ruviform_plugin_host::{EndpointBounds, HostCommand, HostError, HostReply, PluginHost};

const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.offline-attestation",
    name: "Offline Attestation Fixture",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

const BUSES: [BusDescriptor; 2] = [
    BusDescriptor {
        direction: BusDirection::Input,
        layout: ChannelLayout::Stereo,
        name: "Main In",
        role: BusRole::Main,
        enabled: true,
    },
    BusDescriptor {
        direction: BusDirection::Output,
        layout: ChannelLayout::Stereo,
        name: "Main Out",
        role: BusRole::Main,
        enabled: true,
    },
];

struct PassthroughPlugin;

impl PluginProcessor for PassthroughPlugin {
    fn prepare(
        &mut self,
        _config: &ProcessConfig,
        _context: &mut ProcessContext,
    ) -> Result<(), PrepareError> {
        Ok(())
    }

    fn process<I, O>(
        &mut self,
        inputs: &[I],
        outputs: &mut [O],
        _events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        for (input, output) in inputs.iter().zip(outputs.iter_mut()) {
            for ch in 0..output.channels() {
                if let (Some(src), Some(dst)) = (input.channel(ch), output.channel_mut(ch)) {
                    dst.copy_from_slice(src);
                }
            }
        }
        ProcessResult::CONTINUE
    }
}

impl Plugin for PassthroughPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }

    fn params(&self) -> &[ParamInfo] {
        &[]
    }

    fn buses(&self) -> Option<&[BusDescriptor]> {
        Some(&BUSES)
    }
}

struct PassthroughFactory;

impl PluginFactory for PassthroughFactory {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }

    fn adapter_load_provenance(&self) -> Option<AdapterLoadProvenance> {
        Some(AdapterLoadProvenance {
            artifact: Some(PluginArtifactIdentity::FixtureVersion(
                "fixture-v1".to_owned(),
            )),
            abi: "ruviform-native".to_owned(),
            adapter_revision: "a".repeat(64),
        })
    }

    fn create(&self) -> Box<dyn ErasedPlugin> {
        erase(PassthroughPlugin)
    }

    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(PassthroughPlugin))
    }
}

struct StaticPassthroughFactory;

impl PluginFactory for StaticPassthroughFactory {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }

    fn create(&self) -> Box<dyn ErasedPlugin> {
        erase(PassthroughPlugin)
    }

    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(PassthroughPlugin))
    }
}

struct AttachRig {
    _host: PluginHost,
    attached: Attached,
}

fn audio_format() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

fn attach_config() -> AttachConfig {
    let process_config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, 256).unwrap();
    AttachConfig {
        buses: BUSES.to_vec(),
        port_format: audio_format(),
        bounds: EndpointBounds {
            max_frames: 256,
            channels: 2,
        },
        process_config,
        frame_base: TimeBase::sample_rate(48_000).unwrap(),
        policy: DeliveryPolicy::Exact,
        budget: ScheduleBudget::default(),
        input: None,
    }
}

fn attach_rig(attestation: Option<&OfflineRenderAttestation>) -> AttachRig {
    attach_rig_with_factory(Box::new(PassthroughFactory), attestation)
}

fn attach_rig_with_factory(
    factory: Box<dyn PluginFactory>,
    attestation: Option<&OfflineRenderAttestation>,
) -> AttachRig {
    let mut host = PluginHost::new();
    host.register_factory(factory);
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("Instantiate")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let cfg = attach_config();
    host.execute(HostCommand::Activate {
        handle,
        config: cfg.process_config,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    let attached = match attestation {
        Some(attestation) => {
            let token = match host.execute(HostCommand::QueryProvenance { handle }) {
                Ok(HostReply::Provenance { provenance }) => provenance
                    .instance
                    .value()
                    .expect("L0 provenance binds the instance")
                    .token
                    .clone(),
                other => panic!("provenance query failed: {other:?}"),
            };
            let bound = attestation.clone().bind_instance(token);
            attach_with_offline_attestation(&mut host, handle, &cfg, &bound)
        }
        None => attach(&mut host, handle, &cfg),
    }
    .expect("attach");
    AttachRig {
        _host: host,
        attached,
    }
}

fn sha(seed: char) -> String {
    seed.to_string().repeat(64)
}

fn scope_for(cfg: &AttachConfig) -> OfflineRenderScope {
    OfflineRenderScope {
        plugin_id: DESCRIPTOR.id.to_owned(),
        plugin_version: DESCRIPTOR.version.to_owned(),
        artifact: OfflinePluginArtifact::FixtureVersion("fixture-v1".to_owned()),
        abi: OfflinePluginAbi::RuviformNative,
        host_mode: OfflineHostMode::L0,
        adapter_revision: sha('a'),
        buses: cfg.buses.clone(),
        port_format: cfg.port_format,
        bounds: cfg.bounds,
        process_config: cfg.process_config,
        frame_base: cfg.frame_base,
        policy: cfg.policy,
        budget: cfg.budget,
        live_input: cfg.input.is_some(),
        latency_frames: 0,
        capture: verified_capture_scope(),
        initial_state_sha256: sha('1'),
        transport_program_sha256: sha('2'),
        tail: TailSpec::None,
    }
}

fn verified_capture_scope() -> OfflineRenderCaptureScope {
    OfflineRenderCaptureScope {
        capability: StateCaptureAgreementCapability::Declared,
        mode: OfflineCaptureMode::Agreed,
        provenance: OfflineCaptureProvenance::VerifiedAgreement,
        lifecycle_boundary: LifecycleState::Activated,
        initial_state_source: OfflineInitialStateSource::CoordinatedCapture,
    }
}

fn capture_evidence(
    token_outcome: OfflineCaptureTokenOutcome,
    save_state_oracle_byte_identical: Option<bool>,
) -> OfflineRenderCaptureEvidence {
    OfflineRenderCaptureEvidence {
        token_outcome,
        save_state_oracle_byte_identical,
    }
}

fn evidence() -> OfflineRenderEvidenceRef {
    OfflineRenderEvidenceRef {
        artifact: "evidence/rf1071/synthetic-plumbing-only".to_owned(),
        oracle: "structural-plumbing-not-execution-v1".to_owned(),
        capture: capture_evidence(OfflineCaptureTokenOutcome::ExactEchoConsumed, Some(true)),
    }
}

fn verified_for(cfg: &AttachConfig) -> OfflineRenderAttestation {
    OfflineRenderAttestation::verified(scope_for(cfg), evidence()).unwrap()
}

#[test]
fn no_attestation_never_projects_verified() {
    let rig = attach_rig(None);
    assert_eq!(
        rig.attached.node.offline_support(),
        OfflineRenderSupport::Unknown
    );
    assert!(rig.attached.node.offline_attestation().is_none());
}

#[test]
fn matching_verified_attestation_projects_verified_as_plumbing() {
    let cfg = attach_config();
    let attestation = verified_for(&cfg);
    let rig = attach_rig(Some(&attestation));
    assert_eq!(
        rig.attached.node.offline_support(),
        OfflineRenderSupport::Verified,
        "structural projection only — not real-ABI execution evidence"
    );
    let stored = rig
        .attached
        .node
        .offline_attestation()
        .expect("the accepted attestation is stored as a non-RT snapshot");
    assert_eq!(stored.scope(), attestation.scope());
    assert_eq!(stored.status(), attestation.status());
    assert!(stored.instance_identity().is_some());
}

#[test]
fn scope_mismatch_never_projects_verified() {
    let cfg = attach_config();
    let mut scope = scope_for(&cfg);
    scope.live_input = true;
    let attestation = OfflineRenderAttestation::verified(scope, evidence()).unwrap();
    let rig = attach_rig(Some(&attestation));
    assert_eq!(
        rig.attached.node.offline_support(),
        OfflineRenderSupport::Unknown
    );
}

#[test]
fn provenance_dimension_mismatch_never_projects_verified() {
    let cfg = attach_config();
    for mutate in [
        (|scope: &mut OfflineRenderScope| scope.plugin_id.push_str(".other"))
            as fn(&mut OfflineRenderScope),
        (|scope: &mut OfflineRenderScope| scope.plugin_version.push_str(".other"))
            as fn(&mut OfflineRenderScope),
        (|scope: &mut OfflineRenderScope| {
            scope.artifact = OfflinePluginArtifact::FixtureVersion("other-fixture".to_owned());
        }) as fn(&mut OfflineRenderScope),
        (|scope: &mut OfflineRenderScope| scope.abi = OfflinePluginAbi::Vst3)
            as fn(&mut OfflineRenderScope),
        (|scope: &mut OfflineRenderScope| scope.host_mode = OfflineHostMode::L1)
            as fn(&mut OfflineRenderScope),
        (|scope: &mut OfflineRenderScope| scope.adapter_revision = sha('b'))
            as fn(&mut OfflineRenderScope),
    ] {
        let mut scope = scope_for(&cfg);
        mutate(&mut scope);
        let attestation = OfflineRenderAttestation::verified(scope, evidence()).unwrap();
        let rig = attach_rig(Some(&attestation));
        assert_eq!(
            rig.attached.node.offline_support(),
            OfflineRenderSupport::Unknown,
            "one host-observed provenance dimension mismatch must fail closed"
        );
    }
}

#[test]
fn missing_instance_binding_or_unsupported_provenance_never_projects_verified() {
    let cfg = attach_config();
    let attestation = verified_for(&cfg);

    // Do not bind the measurement instance token: even when every
    // other dimension matches, the attestation is not tied to this
    // instance and must not project Verified.
    let mut host = PluginHost::new();
    host.register_factory(Box::new(PassthroughFactory));
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("Instantiate")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: cfg.process_config,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    let attached = attach_with_offline_attestation(&mut host, handle, &cfg, &attestation)
        .expect("production attach path accepts the unbound input");
    assert_eq!(
        attached.node.offline_support(),
        OfflineRenderSupport::Unknown
    );

    // A statically linked factory honestly reports artifact/ABI/
    // adapter revision as Unsupported. Those dimensions must not be
    // filled from registration or caller-side declarations.
    let rig = attach_rig_with_factory(Box::new(StaticPassthroughFactory), Some(&attestation));
    assert_eq!(
        rig.attached.node.offline_support(),
        OfflineRenderSupport::Unknown
    );
}

#[test]
fn unverified_attestation_never_projects_verified() {
    let cfg = attach_config();
    let cases = [
        (
            OfflineRenderAttestation::declared(scope_for(&cfg)).unwrap(),
            OfflineRenderSupport::Declared,
        ),
        (
            OfflineRenderAttestation::not_run(scope_for(&cfg), "verification not executed")
                .unwrap(),
            OfflineRenderSupport::Unknown,
        ),
        (
            OfflineRenderAttestation::unsupported(scope_for(&cfg), "unsupported host mode")
                .unwrap(),
            OfflineRenderSupport::Unknown,
        ),
        (
            OfflineRenderAttestation::failed(scope_for(&cfg), "oracle mismatch").unwrap(),
            OfflineRenderSupport::Unknown,
        ),
    ];
    for (index, (attestation, expected)) in cases.into_iter().enumerate() {
        let rig = attach_rig(Some(&attestation));
        assert_eq!(
            rig.attached.node.offline_support(),
            expected,
            "case {index}: unverified input must keep its fail-closed level"
        );
    }
}

#[test]
fn runtime_transport_program_digest_match_is_exact_and_fail_closed() {
    let cfg = attach_config();
    let mut scope = scope_for(&cfg);
    scope.transport_program_sha256 = sha('f');
    let attestation = OfflineRenderAttestation::verified(scope, evidence()).unwrap();
    let matching = sha('f');
    assert!(attestation.runtime_transport_program_matches(&matching));
    assert!(
        !attestation.runtime_transport_program_matches(&sha('3')),
        "a one-digest difference must fail closed"
    );
    assert!(
        !attestation.runtime_transport_program_matches("2"),
        "short input is not a SHA-256 digest"
    );
    assert!(
        !attestation.runtime_transport_program_matches(&sha('f').to_uppercase()),
        "uppercase hex is outside the canonical digest format"
    );
}

#[test]
fn constructors_reject_invalid_digests_and_missing_detail() {
    let cfg = attach_config();
    let mut uppercase = scope_for(&cfg);
    uppercase.initial_state_sha256 = sha('A');
    assert!(matches!(
        OfflineRenderAttestation::verified(uppercase, evidence()),
        Err(OfflineRenderAttestationError::InvalidSha256(
            "initial_state_sha256"
        ))
    ));

    let mut bad_artifact = scope_for(&cfg);
    bad_artifact.artifact = OfflinePluginArtifact::BinarySha256("not-a-sha256".to_owned());
    assert!(matches!(
        OfflineRenderAttestation::verified(bad_artifact, evidence()),
        Err(OfflineRenderAttestationError::InvalidSha256("artifact"))
    ));

    assert!(matches!(
        OfflineRenderAttestation::not_run(scope_for(&cfg), ""),
        Err(OfflineRenderAttestationError::MissingDetail)
    ));
}

#[test]
fn positive_attestation_requires_scope_and_evidence_fields() {
    let cfg = attach_config();
    let mut scope = scope_for(&cfg);
    scope.plugin_id.clear();
    assert!(OfflineRenderAttestation::verified(scope, evidence()).is_err());

    let mut missing = evidence();
    missing.artifact.clear();
    assert!(OfflineRenderAttestation::verified(scope_for(&cfg), missing).is_err());
}

#[test]
fn capture_unsupported_byte_only_and_provenance_mismatch_never_construct_verified() {
    let cfg = attach_config();

    let mut unsupported_scope = scope_for(&cfg);
    unsupported_scope.capture = OfflineRenderCaptureScope {
        capability: StateCaptureAgreementCapability::Unsupported,
        mode: OfflineCaptureMode::NoCapture,
        provenance: OfflineCaptureProvenance::NoCapture,
        lifecycle_boundary: LifecycleState::Activated,
        initial_state_source: OfflineInitialStateSource::ByteOnlySave,
    };
    let unsupported_evidence = OfflineRenderEvidenceRef {
        capture: capture_evidence(OfflineCaptureTokenOutcome::Unsupported, None),
        ..evidence()
    };
    assert!(matches!(
        OfflineRenderAttestation::verified(unsupported_scope.clone(), unsupported_evidence),
        Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "capability"
        ))
    ));

    for (provenance, mode, source) in [
        (
            OfflineCaptureProvenance::HostStableBoundary,
            OfflineCaptureMode::AdHoc,
            OfflineInitialStateSource::AdHocCapture,
        ),
        (
            OfflineCaptureProvenance::Unverified,
            OfflineCaptureMode::AdHoc,
            OfflineInitialStateSource::AdHocCapture,
        ),
        (
            OfflineCaptureProvenance::NoCapture,
            OfflineCaptureMode::NoCapture,
            OfflineInitialStateSource::ByteOnlySave,
        ),
    ] {
        let mut scope = scope_for(&cfg);
        scope.capture.provenance = provenance;
        scope.capture.mode = mode;
        scope.capture.initial_state_source = source;
        assert!(
            matches!(
                OfflineRenderAttestation::verified(scope, evidence()),
                Err(OfflineRenderAttestationError::InvalidCaptureScope(_))
            ),
            "{provenance:?}/{mode:?}/{source:?} must not become positive offline evidence"
        );
    }

    for token_outcome in [
        OfflineCaptureTokenOutcome::EchoMismatch,
        OfflineCaptureTokenOutcome::ReuseRejected,
        OfflineCaptureTokenOutcome::StaleRejected,
        OfflineCaptureTokenOutcome::MismatchedRejected,
        OfflineCaptureTokenOutcome::ExpiredRejected,
        OfflineCaptureTokenOutcome::Unsupported,
        OfflineCaptureTokenOutcome::NotApplicable,
        OfflineCaptureTokenOutcome::NotRun,
    ] {
        let bad_evidence = OfflineRenderEvidenceRef {
            capture: capture_evidence(token_outcome, Some(true)),
            ..evidence()
        };
        assert!(matches!(
            OfflineRenderAttestation::verified(scope_for(&cfg), bad_evidence),
            Err(OfflineRenderAttestationError::InvalidCaptureEvidence(
                "token_outcome"
            ))
        ));
    }

    for oracle_match in [None, Some(false)] {
        let bad_evidence = OfflineRenderEvidenceRef {
            capture: capture_evidence(OfflineCaptureTokenOutcome::ExactEchoConsumed, oracle_match),
            ..evidence()
        };
        assert!(matches!(
            OfflineRenderAttestation::verified(scope_for(&cfg), bad_evidence),
            Err(OfflineRenderAttestationError::InvalidCaptureEvidence(
                "save_state_oracle_byte_identical"
            ))
        ));
    }

    let unsupported_attestation =
        OfflineRenderAttestation::unsupported(unsupported_scope, "capture seam unsupported")
            .unwrap();
    let rig = attach_rig(Some(&unsupported_attestation));
    assert_eq!(
        rig.attached.node.offline_support(),
        OfflineRenderSupport::Unknown,
        "capture unsupported input must never project offline Verified"
    );
}

#[test]
fn unstable_or_processing_capture_boundary_never_constructs_verified() {
    let cfg = attach_config();
    let mut scope = scope_for(&cfg);
    scope.capture.lifecycle_boundary = LifecycleState::Processing;
    assert!(matches!(
        OfflineRenderAttestation::verified(scope, evidence()),
        Err(OfflineRenderAttestationError::InvalidCaptureScope(
            "lifecycle_boundary"
        ))
    ));
}

fn port(direction: Direction, format: PortFormat) -> PortDef {
    PortDef {
        direction,
        role: ruviform_graph::PortRole::Main,
        format,
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    }
}

fn compile_prepared(attached: Attached) -> (PreparedRender, NodeId) {
    let mut builder = GraphBuilder::new();
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output, PortFormat::Audio(audio_format()))],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input, PortFormat::Audio(audio_format()))],
    });
    let connect = |from: PortRef, to: PortRef| ConnDef {
        from,
        to,
        delay: EdgeDelay::Zero,
        channel_map: None,
    };
    let port_ref = |node, port| PortRef { node, port };
    builder.connect(&connect(
        port_ref(source, source_ports[0]),
        port_ref(processor, processor_ports[0]),
    ));
    builder.connect(&connect(
        port_ref(processor, processor_ports[1]),
        port_ref(sink, sink_ports[0]),
    ));
    let graph = Validator::validate(&builder.build()).unwrap();
    let config = CompilerConfig {
        max_frames: 256,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 16,
        max_channels: 4,
        max_delay_lines: 4,
        max_delay_frames: 1_024,
        max_processors: 4,
    };
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let prepared = PreparedRender::compile(&graph, &mut factory, config, 8, 64).unwrap();
    (prepared, processor)
}

#[test]
fn production_plugin_node_without_attestation_is_rejected_by_preflight() {
    let rig = attach_rig(None);
    let (prepared, processor) = compile_prepared(rig.attached);
    let err = prepared.validate_offline_capabilities().unwrap_err();
    assert!(matches!(
        err,
        RenderError::Preflight(PreflightError::OfflineUnsupported { node, support })
            if node == processor && support == OfflineRenderSupport::Unknown
    ));
}

#[test]
fn frame_indexed_attach_is_rejected_on_l0_and_never_offline_verified() {
    let mut host = PluginHost::new();
    host.register_factory(Box::new(PassthroughFactory));
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("Instantiate")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let cfg = attach_config();
    host.execute(HostCommand::Activate {
        handle,
        config: cfg.process_config,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();

    assert!(matches!(
        attach_with_options(
            &mut host,
            handle,
            &cfg,
            AttachOptions::frame_indexed_pcm_v1(),
        ),
        Err(AttachError::Host(HostError::Unsupported))
    ));

    let legacy = attach_with_options(&mut host, handle, &cfg, AttachOptions::legacy())
        .expect("legacy attach remains available");
    assert_eq!(
        legacy.node.offline_support(),
        OfflineRenderSupport::Unknown,
        "frame-indexed rejection must not create or mutate offline Verified support"
    );
}

#[test]
fn frame_indexed_attestation_scaffold_keeps_non_positive_states_explicit() {
    assert_eq!(
        FrameIndexedPcmAttestation::not_run(""),
        Err(FrameIndexedPcmAttestationError::MissingDetail)
    );
    for (status, make) in [
        (
            FrameIndexedPcmAttestationStatus::Declared,
            FrameIndexedPcmAttestation::declared as fn() -> _,
        ),
        (
            FrameIndexedPcmAttestationStatus::Unsupported,
            (|| {
                FrameIndexedPcmAttestation::unsupported(
                    "positive data plane unsupported on this input",
                )
            }) as fn() -> _,
        ),
        (
            FrameIndexedPcmAttestationStatus::NotRun,
            (|| FrameIndexedPcmAttestation::not_run("impl-s6 real ABI oracle not run"))
                as fn() -> _,
        ),
    ] {
        let attestation = make().unwrap();
        assert_eq!(
            attestation.scope_identity(),
            L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE
        );
        assert_eq!(attestation.status(), status);
    }
    assert_ne!(
        FrameIndexedPcmAttestationStatus::Unsupported,
        FrameIndexedPcmAttestationStatus::Declared
    );
}
