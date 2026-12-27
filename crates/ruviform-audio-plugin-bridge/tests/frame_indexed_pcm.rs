//! Production-bridge evidence for the impl-s4 frame-indexed PCM opt-in.
//!
//! The child is launched through `cargo run` for the same package-boundary
//! reason as `detach_receipt.rs`. These tests validate implementation and
//! runtime-scope projection only; they are not real ABI evidence.

use std::time::Duration;

use ruviform_audio::render::{PreflightError, PreparedRender, RenderError, TailSpec};
use ruviform_audio::typed::{
    Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphProcessor, GraphRuntime, OfflineRenderSupport,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, AttachError, AttachOptions, Attached, Backend, CapabilityLevel,
    FrameIndexedPcmAttestation, FrameIndexedPcmAttestationError, FrameIndexedPcmAttestationStatus,
    FrameIndexedPcmEvidenceLane, FrameIndexedPcmEvidenceRef, FrameIndexedPcmFallbackZero,
    FrameIndexedPcmOfflineRenderGeometry, FrameIndexedPcmScope, OfflineCaptureMode,
    OfflineCaptureProvenance, OfflineHostMode, OfflineInitialStateSource, OfflinePluginAbi,
    OfflinePluginArtifact, OfflineRenderCaptureScope, OfflineRenderScope, PluginNodeFactory,
    attach_with_frame_indexed_attestation_and_options, attach_with_options,
    frame_indexed_pcm_v1_capability_for,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeKind, PortDef, PortFormat, PortRef, Validator,
};
use ruviform_media_core::{DeliveryPolicy, ScheduleBudget, TimeBase};
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, FrameIndexedPcmBudget, L1PcmDeliveryContract,
    LifecycleState, OwnedPluginDescriptor, PluginArtifactIdentity, PluginHostMode,
    PluginInstanceIdentity, PluginProvenance, ProcessConfig, ProvenanceField,
    StateCaptureAgreementCapability,
};
use ruviform_plugin_host::{
    DiagnosticQuery, EndpointAttachOptions, EndpointBounds, HostCommand, HostError, HostReply,
    PluginHandle, PluginHost, ProcessOutcomeProvenance, ProcessOutcomeSubstitution,
    ProcessOutcomeUnobservability,
};
use ruviform_rt::RtContext;

mod cargo_l1_worker;
use cargo_l1_worker::{WORKER_DESCRIPTOR, cargo_worker_spec};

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

const FRAMES: u32 = 128;
const LOOKAHEAD_BLOCKS: u32 = 2;

fn audio_format() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

fn process_config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), 1, FRAMES).unwrap()
}

fn attach_config() -> AttachConfig {
    AttachConfig {
        buses: BUSES.to_vec(),
        port_format: audio_format(),
        bounds: EndpointBounds {
            max_frames: FRAMES,
            channels: 2,
        },
        process_config: process_config(),
        frame_base: TimeBase::sample_rate(48_000).unwrap(),
        policy: DeliveryPolicy::Exact,
        budget: ScheduleBudget::default(),
        input: None,
    }
}

fn processing_host_with_config(
    extra_args: &[&str],
    activation: ProcessConfig,
) -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(cargo_worker_spec(Some(extra_args)))
        .unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
        })
        .inspect_err(|error| {
            if let HostError::SpawnFailed { diagnostics_id, .. } = error {
                match host.diagnostics_query(*diagnostics_id) {
                    DiagnosticQuery::Found(record) => {
                        let stderr = &record.stderr;
                        eprintln!(
                            "L1 instantiate id={diagnostics_id} phase={:?} cause={:?} cleanup_error={} stderr_bytes={} dropped={} eof={} drain_timeout={} unread={}",
                            record.phase,
                            record.cause,
                            record.cleanup_error.is_some(),
                            stderr.total_read_bytes,
                            stderr.dropped_bytes,
                            stderr.eof,
                            stderr.drain_deadline_exceeded,
                            stderr.unread_bytes_observed
                        );
                    }
                    other => eprintln!("L1 instantiate id={diagnostics_id} {other:?}"),
                }
            }
        })
        .unwrap()
    else {
        panic!("unexpected instantiate reply")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: activation,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    (host, handle)
}

fn processing_host(extra_args: &[&str]) -> (PluginHost, PluginHandle) {
    processing_host_with_config(extra_args, process_config())
}

fn expected_budget() -> FrameIndexedPcmBudget {
    FrameIndexedPcmBudget::new(process_config(), LOOKAHEAD_BLOCKS, 2).unwrap()
}

fn sha(byte: u8) -> String {
    char::from(byte).to_string().repeat(64)
}

fn scoped_frame_attestation(
    cfg: &AttachConfig,
    budget: FrameIndexedPcmBudget,
    instance_identity: &str,
) -> FrameIndexedPcmAttestation {
    let execution = OfflineRenderScope {
        plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
        plugin_version: WORKER_DESCRIPTOR.version.to_owned(),
        artifact: OfflinePluginArtifact::FixtureVersion("fixture-v1".to_owned()),
        abi: OfflinePluginAbi::RuviformNative,
        host_mode: OfflineHostMode::L1,
        adapter_revision: sha(b'a'),
        buses: cfg.buses.clone(),
        port_format: cfg.port_format,
        bounds: cfg.bounds,
        process_config: cfg.process_config,
        frame_base: cfg.frame_base,
        policy: cfg.policy,
        budget: cfg.budget,
        live_input: cfg.input.is_some(),
        latency_frames: budget.fixed_latency_frames(),
        capture: OfflineRenderCaptureScope {
            capability: StateCaptureAgreementCapability::Declared,
            mode: OfflineCaptureMode::Agreed,
            provenance: OfflineCaptureProvenance::VerifiedAgreement,
            lifecycle_boundary: LifecycleState::Processing,
            initial_state_source: OfflineInitialStateSource::CoordinatedCapture,
        },
        initial_state_sha256: sha(b'b'),
        transport_program_sha256: sha(b'c'),
        tail: TailSpec::None,
    };
    let scope = FrameIndexedPcmScope {
        execution,
        instance_identity: instance_identity.to_owned(),
        contract_version: "v1".to_owned(),
        frame_budget: budget,
        offline_render: FrameIndexedPcmOfflineRenderGeometry {
            range_start: 0,
            range_end: 1_024,
            tail: TailSpec::None,
            callback_chunk: 128,
        },
    };
    let lane = |name: &str| FrameIndexedPcmEvidenceLane {
        artifact: format!("synthetic-{name}-artifact"),
        oracle: format!("synthetic-{name}-oracle-v1"),
    };
    let evidence = FrameIndexedPcmEvidenceRef {
        live_click_law: lane("live-click"),
        scheduled_click_law: lane("scheduled-click"),
        offline_render: lane("offline-render"),
        rt_negative_hardening: lane("rt-negative"),
        formal_hardening: lane("formal"),
        fallback_zero: FrameIndexedPcmFallbackZero {
            warmup_limited_to_contract_exclusion: true,
            submit_dropped_zero: true,
            missing_zero: true,
            mismatch_zero: true,
            rejected_zero: true,
            result_failure_zero: true,
            outcome_loss_zero: true,
            receipt_loss_zero: true,
            pass_through_after_warmup_zero: true,
        },
    };
    FrameIndexedPcmAttestation::runtime_verified(scope, evidence)
        .expect("synthetic attestation schema")
}

fn provenance_for(instance_identity: &str) -> PluginProvenance {
    PluginProvenance {
        descriptor: ProvenanceField::scan_verified(OwnedPluginDescriptor::from(WORKER_DESCRIPTOR)),
        artifact: ProvenanceField::host_observed(PluginArtifactIdentity::FixtureVersion(
            "fixture-v1".to_owned(),
        )),
        abi: ProvenanceField::host_observed("ruviform-native".to_owned()),
        host_mode: ProvenanceField::host_observed(PluginHostMode::OutOfProcess),
        adapter_revision: ProvenanceField::host_observed(sha(b'a')),
        instance: ProvenanceField::host_observed(PluginInstanceIdentity {
            token: instance_identity.to_owned(),
        }),
    }
}

fn port(direction: Direction) -> PortDef {
    PortDef {
        direction,
        role: ruviform_graph::PortRole::Main,
        format: PortFormat::Audio(audio_format()),
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    }
}

fn build_graph(
    attached: &Attached,
) -> (
    ruviform_graph::ValidatedGraph,
    ruviform_graph::NodeId,
    ruviform_graph::PortId,
) {
    let mut builder = GraphBuilder::new();
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output)],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input)],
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
    (
        Validator::validate(&builder.build()).unwrap(),
        processor,
        source_ports[0],
    )
}

fn compiler_config() -> CompilerConfig {
    CompilerConfig {
        max_frames: FRAMES as usize,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 8,
        max_channels: 4,
        max_delay_lines: 4,
        max_delay_frames: 1_024,
        max_processors: 4,
    }
}

#[test]
fn frame_indexed_attach_exposes_budget_without_promoting_unbound_provenance() {
    let (mut host, handle) = processing_host(&[]);
    let cfg = attach_config();
    let budget = expected_budget();
    let attestation = scoped_frame_attestation(&cfg, budget, "l1:test:instance");
    let attached = attach_with_frame_indexed_attestation_and_options(
        &mut host,
        handle,
        &cfg,
        &attestation,
        AttachOptions::frame_indexed_pcm_v1(),
    )
    .expect("positive frame-indexed L1 attach");

    let surface = &attached.frame_indexed_pcm;
    assert_eq!(
        surface.pcm_delivery_contract(),
        L1PcmDeliveryContract::FrameIndexedPcmV1
    );
    assert_eq!(surface.endpoint_latency_frames(), 256);
    let observed_budget = surface.budget().expect("positive budget");
    assert_eq!(observed_budget, budget);
    assert_eq!(observed_budget.min_frames(), 1);
    assert_eq!(observed_budget.max_frames(), FRAMES);
    assert_eq!(observed_budget.max_inflight_blocks(), LOOKAHEAD_BLOCKS + 1);
    assert_eq!(
        observed_budget.ring_frame_capacity(),
        (LOOKAHEAD_BLOCKS + 1) * FRAMES
    );
    assert_eq!(observed_budget.fixed_latency_frames(), 256);
    assert_eq!(observed_budget.ring_frame_capacity(), 384);
    assert_eq!(observed_budget.max_inflight_blocks(), 3);
    assert_eq!(observed_budget.ring_sample_bytes(), 3_072);
    assert_eq!(observed_budget.frame_validity_bytes(), 3_072);
    assert_eq!(observed_budget.completion_metadata_bytes(), 120);
    assert_eq!(observed_budget.worst_case_bytes(), 6_264);
    assert!(
        !surface.runtime_verified(),
        "the L1 test fixture reports no load provenance, so even a well-formed synthetic scope must not promote"
    );
    assert_eq!(
        surface
            .attestation()
            .map(FrameIndexedPcmAttestation::status),
        Some(FrameIndexedPcmAttestationStatus::RuntimeVerified)
    );

    let node_latency = attached.node.latency();
    assert_eq!(node_latency, surface.endpoint_latency_frames());
    let (graph, processor, _) = build_graph(&attached);
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let prepared = PreparedRender::compile(&graph, &mut factory, compiler_config(), 8, 64).unwrap();
    assert_eq!(
        prepared.total_latency(),
        u64::from(surface.endpoint_latency_frames()),
        "render PDC must use the same endpoint latency the frame-indexed budget declares"
    );
}

#[test]
fn mismatched_or_declared_attestation_is_not_promoted() {
    let (mut host, handle) = processing_host(&[]);
    let cfg = attach_config();
    let budget = expected_budget();
    let wrong_latency_budget =
        FrameIndexedPcmBudget::new(process_config(), LOOKAHEAD_BLOCKS + 1, 2).unwrap();
    let wrong_budget = FrameIndexedPcmBudget::new(process_config(), LOOKAHEAD_BLOCKS, 1).unwrap();
    let mut wrong_channel_cfg = cfg.clone();
    wrong_channel_cfg.bounds.channels = 1;
    for attestation in [
        scoped_frame_attestation(&cfg, wrong_latency_budget, "l1:test:instance"),
        scoped_frame_attestation(&wrong_channel_cfg, wrong_budget, "l1:test:instance"),
        FrameIndexedPcmAttestation::declared().unwrap(),
        FrameIndexedPcmAttestation::not_run("runtime oracle not executed").unwrap(),
    ] {
        let attached = attach_with_frame_indexed_attestation_and_options(
            &mut host,
            handle,
            &cfg,
            &attestation,
            AttachOptions::frame_indexed_pcm_v1(),
        )
        .expect("attach remains usable");
        assert!(matches!(
            attached.frame_indexed_pcm.budget(),
            Some(value) if value == budget
        ));
        assert!(!attached.frame_indexed_pcm.runtime_verified());
        drop(attached.node);
        drop(attached.control);
        assert!(host.try_recv_notification().is_none());
    }
}

#[test]
fn runtime_scope_matching_requires_exact_instance_provenance_and_evidence_schema() {
    let (mut host, handle) = processing_host(&[]);
    let cfg = attach_config();
    let budget = expected_budget();
    let token = "l1:test:instance";
    let attestation = scoped_frame_attestation(&cfg, budget, token);
    let endpoint = host
        .prepare_endpoint_with_options(
            handle,
            cfg.bounds,
            EndpointAttachOptions::frame_indexed_pcm_v1(),
        )
        .expect("coherent frame-indexed endpoint");
    let provenance = provenance_for(token);
    assert!(attestation.matches_attach(&cfg, &endpoint, &provenance));

    let evidence = attestation.evidence().expect("positive evidence").clone();
    let scope = attestation.scope().expect("positive scope").clone();
    for mutate in [
        (|scope: &mut FrameIndexedPcmScope| scope.instance_identity = "l1:test:other".to_owned())
            as fn(&mut FrameIndexedPcmScope),
        |scope: &mut FrameIndexedPcmScope| {
            scope.execution.plugin_id = "org.example.other".to_owned();
        },
        |scope: &mut FrameIndexedPcmScope| {
            scope.execution.artifact =
                OfflinePluginArtifact::FixtureVersion("fixture-v2".to_owned());
        },
        |scope: &mut FrameIndexedPcmScope| scope.execution.adapter_revision = sha(b'd'),
    ] {
        let mut changed = scope.clone();
        mutate(&mut changed);
        let changed = FrameIndexedPcmAttestation::runtime_verified(changed, evidence.clone())
            .expect("mutated scope remains schema-valid");
        assert!(
            !changed.matches_attach(&cfg, &endpoint, &provenance),
            "same latency/budget must not replay across instance, plugin, artifact or adapter revision"
        );
    }

    let mut latency_inconsistent = scope.clone();
    latency_inconsistent.execution.latency_frames += 1;
    assert!(matches!(
        FrameIndexedPcmAttestation::runtime_verified(latency_inconsistent, evidence.clone()),
        Err(FrameIndexedPcmAttestationError::InconsistentBudget(
            "fixed_latency_frames"
        ))
    ));

    let mut missing_evidence = evidence.clone();
    missing_evidence.live_click_law.artifact.clear();
    assert!(matches!(
        FrameIndexedPcmAttestation::runtime_verified(scope.clone(), missing_evidence),
        Err(FrameIndexedPcmAttestationError::MissingEvidenceField(
            "live_click_law.artifact"
        ))
    ));
    let mut fallback_not_zero = evidence;
    fallback_not_zero.fallback_zero.mismatch_zero = false;
    assert!(matches!(
        FrameIndexedPcmAttestation::runtime_verified(scope, fallback_not_zero),
        Err(FrameIndexedPcmAttestationError::FallbackZeroNotSatisfied(
            "mismatch_zero"
        ))
    ));
}

#[test]
fn min_frames_zero_activation_rejects_frame_indexed_attach() {
    let activation = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 0, FRAMES).unwrap();
    let (mut host, handle) = processing_host_with_config(&[], activation);
    let cfg = attach_config();
    assert!(matches!(
        attach_with_options(
            &mut host,
            handle,
            &cfg,
            AttachOptions::frame_indexed_pcm_v1(),
        ),
        Err(AttachError::Host(HostError::Prepare(
            ruviform_plugin_core::PrepareError::UnsupportedConfig
        )))
    ));
}

#[test]
fn attestation_rejection_does_not_query_provenance_before_host_preflight() {
    let activation = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 0, FRAMES).unwrap();
    // Scan, CreateInstance, Initialize, Activate and StartProcessing are
    // messages 1-5. A pre-preflight provenance query would be message 6, so
    // SaveState would become message 7 and the child would exit before
    // dispatching it. With validation first, no provenance query is sent for
    // the rejected attach and SaveState is the live sixth message.
    let (mut host, handle) = processing_host_with_config(&["--crash-after-msgs=7"], activation);
    let cfg = attach_config();
    let attestation = scoped_frame_attestation(&cfg, expected_budget(), "l1:test:instance");
    assert!(matches!(
        attach_with_frame_indexed_attestation_and_options(
            &mut host,
            handle,
            &cfg,
            &attestation,
            AttachOptions::frame_indexed_pcm_v1(),
        ),
        Err(AttachError::Host(HostError::Prepare(
            ruviform_plugin_core::PrepareError::UnsupportedConfig
        )))
    ));
    assert!(
        matches!(
            host.execute(HostCommand::SaveState { handle }),
            Ok(HostReply::State { .. })
        ),
        "the rejected attestation attach must not send a provenance query before host preflight"
    );
}

#[test]
fn frame_indexed_node_without_positive_attestation_fails_offline_preflight() {
    let (mut host, handle) = processing_host(&[]);
    let cfg = attach_config();
    let attached = attach_with_options(
        &mut host,
        handle,
        &cfg,
        AttachOptions::frame_indexed_pcm_v1(),
    )
    .expect("frame-indexed attach");
    let (graph, processor, _) = build_graph(&attached);
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let prepared = PreparedRender::compile(&graph, &mut factory, compiler_config(), 8, 64).unwrap();
    let err = prepared.validate_offline_capabilities().unwrap_err();
    assert!(matches!(
        err,
        RenderError::Preflight(PreflightError::OfflineUnsupported { node, support })
            if node == processor && support == OfflineRenderSupport::Unknown
    ));
}

struct LiveRig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: ruviform_audio_plugin_bridge::PluginNodeControl,
    frame_indexed_pcm: ruviform_audio_plugin_bridge::FrameIndexedPcmSurface,
    src_out: ruviform_graph::PortId,
}

fn live_rig(extra_args: &[&str]) -> LiveRig {
    let (mut host, handle) = processing_host(extra_args);
    let cfg = attach_config();
    let attached = attach_with_options(
        &mut host,
        handle,
        &cfg,
        AttachOptions::frame_indexed_pcm_v1(),
    )
    .expect("positive frame-indexed attach");
    let (graph, processor, src_out) = build_graph(&attached);
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let config = compiler_config();
    let (mut runtime, rt) = GraphRuntime::new(&config, 4, 4);
    let compiled = Compiler::new(config)
        .compile(
            &graph,
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .unwrap();
    runtime.publish(compiled).unwrap();
    LiveRig {
        _host: host,
        _runtime: runtime,
        rt,
        control: attached.control,
        frame_indexed_pcm: attached.frame_indexed_pcm,
        src_out,
    }
}

fn feed_and_process_len(rig: &mut LiveRig, frames: usize) {
    {
        let mut slot = rig.rt.input_writer(rig.src_out, frames).unwrap();
        slot.data.channel_mut(0).unwrap()[..frames].fill(0.25);
        slot.data.channel_mut(1).unwrap()[..frames].fill(0.5);
    }
    rig.rt.process(frames, &RtContext::mint()).unwrap();
}

fn feed_and_process(rig: &mut LiveRig) {
    feed_and_process_len(rig, FRAMES as usize);
}

#[test]
fn warmup_fallback_is_reported_as_substituted_not_observed() {
    let mut rig = live_rig(&[]);
    feed_and_process(&mut rig);
    let outcomes = rig.control.drain_process_outcomes();
    let first = outcomes.first().copied().expect("outcome report");
    assert_eq!(first.frames, FRAMES);
    assert!(matches!(
        first.provenance,
        ProcessOutcomeProvenance::Substituted(ProcessOutcomeSubstitution::LatencyWarmup)
    ));
}

#[test]
fn missing_fallback_is_reported_as_unobservable_not_observed() {
    let mut rig = live_rig(&["--block-service-ms=250"]);
    for _ in 0..5 {
        feed_and_process(&mut rig);
    }
    let outcomes = rig.control.drain_process_outcomes();
    assert!(outcomes.iter().any(|outcome| matches!(
        outcome.provenance,
        ProcessOutcomeProvenance::Unobservable(ProcessOutcomeUnobservability::Missing)
    )));
    assert!(
        outcomes
            .iter()
            .all(|outcome| !matches!(outcome.provenance, ProcessOutcomeProvenance::Observed))
    );
}

#[test]
fn frame_indexed_pcm_v1_is_declared_but_never_positive_in_impl_s4() {
    let l1 = frame_indexed_pcm_v1_capability_for(Backend::L1);
    assert_eq!(
        l1.contract_identity,
        ruviform_plugin_core::L1_FRAME_INDEXED_PCM_V1_CONTRACT
    );
    assert_eq!(
        l1.attestation_scope_identity,
        ruviform_audio_plugin_bridge::L1_FRAME_INDEXED_PCM_V1_ATTESTATION_SCOPE
    );
    assert_eq!(l1.contract, CapabilityLevel::Declared);
    assert_eq!(l1.positive_delivery, CapabilityLevel::Declared);
    assert_eq!(l1.attestation, CapabilityLevel::Declared);

    for backend in [Backend::L0, Backend::Clap, Backend::Vst3] {
        let row = frame_indexed_pcm_v1_capability_for(backend);
        assert_eq!(row.contract, CapabilityLevel::Unavailable);
        assert_eq!(row.attestation, CapabilityLevel::Unavailable);
    }
    for backend in [Backend::L0, Backend::L1, Backend::Clap, Backend::Vst3] {
        let row = frame_indexed_pcm_v1_capability_for(backend);
        assert_ne!(row.contract, CapabilityLevel::Verified);
        assert_ne!(row.positive_delivery, CapabilityLevel::Verified);
        assert_ne!(row.attestation, CapabilityLevel::Verified);
    }
}

#[test]
fn frame_ring_diagnostics_stay_silent_until_opted_in() {
    let mut rig = live_rig(&[]);
    feed_and_process(&mut rig);
    assert!(
        rig.control.drain_frame_ring_diagnostics().is_empty(),
        "the observer is disabled by default and must not allocate or enqueue records"
    );
}

#[test]
fn frame_ring_diagnostics_expose_cursor_spans_coverage_and_identity() {
    let mut rig = live_rig(&[]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    for _ in 0..5 {
        feed_and_process(&mut rig);
    }

    let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert_eq!(batch.len, 5, "one record per physical frame-indexed call");
    assert!(!batch.had_loss(), "five records fit the bounded handoff");
    let records = batch.as_slice();
    assert!(
        records.iter().all(|record| record.version
            == ruviform_plugin_core::FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1)
    );
    assert!(
        records
            .iter()
            .all(|record| record.identity.present && record.identity.endpoint_slot == 0)
    );
    assert!(records.iter().all(|record| record.identity.node_id != 0));
    assert!(records.iter().all(|record| record.physical_epoch == 0));
    assert!(
        records
            .iter()
            .all(|record| record.physical_frames == FRAMES)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.fixed_latency_frames == 256)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.ring_capacity_frames == 384)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.production_input_frames == FRAMES)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.output_source_frames == FRAMES)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.coverage.classified_frames() == FRAMES)
    );
    assert!(
        records
            .iter()
            .all(|record| record.observation.stream_cursor_after
                >= record.observation.stream_cursor_before)
    );
    assert!(
        records
            .windows(2)
            .all(|pair| pair[1].observation.physical_block_index
                > pair[0].observation.physical_block_index)
    );
    assert!(matches!(
        records[0].observation.output,
        ruviform_plugin_core::FrameRingOutputObservation::Warmup
    ));
    assert_eq!(records[0].observation.coverage.warmup_frames, FRAMES);
}

/// A variable-length production stream can make one fixed-latency output
/// span straddle a validated older block and a still-missing newer block.
/// The drain record must expose that real production mixture as `Mixed`.
#[test]
fn frame_ring_diagnostics_live_drain_reports_mixed_validated_missing_span() {
    let mut rig = live_rig(&["--hang-blocks-after=1"]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    feed_and_process_len(&mut rig, 1);
    // The fixture answers the first `BlockIn`, then answers no later block
    // doorbells while still servicing control commands. Give the immediate
    // first completion a bounded non-RT window to reach the host result queue.
    std::thread::sleep(Duration::from_millis(50));
    feed_and_process_len(&mut rig, 127);
    feed_and_process_len(&mut rig, 128);
    // The first three valid production spans total exactly the 256-frame
    // fixed latency. This call scans `[0,17)`, straddling the validated
    // one-frame first block and the still-unanswered second block.
    feed_and_process_len(&mut rig, 17);

    let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert!(!batch.had_loss());
    let mixed = batch
        .as_slice()
        .iter()
        .find(|record| {
            matches!(
                record.observation.output,
                ruviform_plugin_core::FrameRingOutputObservation::Mixed
            )
        })
        .expect("one production drain record exposes mixed coverage");
    assert_eq!(mixed.observation.output_source_start, 0);
    assert_eq!(mixed.observation.output_source_frames, 17);
    assert_eq!(mixed.observation.coverage.validated_frames, 1);
    assert_eq!(mixed.observation.coverage.missing_frames, 16);
    assert_eq!(mixed.observation.coverage.classified_frames(), 17);
}

/// Variable-length production can also straddle negative stream time at
/// the fixed-latency boundary. The production drain record must split the
/// warmup prefix from real ring coverage instead of marking the whole call
/// warmup.
#[test]
fn frame_ring_diagnostics_live_drain_splits_warmup_straddle_coverage() {
    let mut rig = live_rig(&["--hang-blocks-after=3"]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    feed_and_process_len(&mut rig, 1);
    std::thread::sleep(Duration::from_millis(50));
    feed_and_process_len(&mut rig, 71);
    std::thread::sleep(Duration::from_millis(50));
    feed_and_process_len(&mut rig, 128);
    // The first three valid production spans total 200 frames. This
    // 100-frame call has output start 200, so its 256-frame-latency source
    // is `[-56,44)`: 56 warmup frames plus real coverage `[0,44)`.
    feed_and_process_len(&mut rig, 100);

    let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert!(!batch.had_loss());
    let straddle = batch
        .as_slice()
        .iter()
        .find(|record| {
            record.observation.stream_cursor_before == 200
                && record.observation.output_source_frames == 100
        })
        .expect("one production drain record exposes the warmup straddle");
    assert_eq!(straddle.observation.output_source_start, 0);
    assert_eq!(straddle.observation.coverage.warmup_frames, 56);
    assert_eq!(straddle.observation.coverage.validated_frames, 44);
    assert_eq!(straddle.observation.coverage.missing_frames, 0);
    assert_eq!(straddle.observation.coverage.classified_frames(), 100);
    assert!(matches!(
        straddle.observation.output,
        ruviform_plugin_core::FrameRingOutputObservation::Mixed
    ));
}

/// Queue-full loss is explicit and bounded. After draining the backlog,
/// newly enqueued records carry the same cumulative drop total instead of
/// silently restarting loss accounting.
#[test]
fn frame_ring_diagnostics_queue_full_reports_loss_and_resumes_with_total() {
    let mut rig = live_rig(&[]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    for _ in 0..ruviform_plugin_core::FRAME_RING_DIAGNOSTICS_QUEUE_CAPACITY + 4 {
        feed_and_process(&mut rig);
    }

    let first = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert_eq!(
        first.len,
        ruviform_plugin_core::FRAME_RING_DIAGNOSTICS_BATCH_CAPACITY
    );
    assert_eq!(first.dropped_before, 4);
    assert_eq!(first.dropped_after, 4);
    assert!(first.had_loss());

    loop {
        let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
        assert_eq!(batch.dropped_after, 4);
        if batch.len == 0 {
            break;
        }
    }

    feed_and_process(&mut rig);
    let resumed = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert_eq!(resumed.len, 1);
    assert_eq!(resumed.dropped_before, 4);
    assert_eq!(resumed.dropped_after, 4);
    assert_eq!(resumed.as_slice()[0].diagnostics_dropped_total, 4);
}

/// Once the child pipeline is warm, a fully validated output source span
/// must surface as a `Validated` record whose coverage, completion,
/// transpose and span algebra all match an independent oracle. Drained
/// positive coverage is diagnostic evidence only: it must not promote
/// the consumer-facing capability surface (rf#1226 non-promotion rule).
#[test]
fn frame_ring_diagnostics_live_drain_reports_validated_positive_span() {
    let mut rig = live_rig(&[]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    let mut validated = Vec::new();
    for _ in 0..64 {
        feed_and_process(&mut rig);
        // A block's completion must reach the host inside its
        // `lookahead`-call output horizon; pace the calls so the real
        // child/reader pipeline is never the thing under test.
        std::thread::sleep(Duration::from_millis(10));
        let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
        assert!(!batch.had_loss());
        validated.extend(batch.as_slice().iter().copied().filter(|record| {
            matches!(
                record.observation.output,
                ruviform_plugin_core::FrameRingOutputObservation::Validated
            )
        }));
        if validated.len() >= 2 {
            break;
        }
    }
    assert!(
        validated.len() >= 2,
        "a warm child pipeline must produce validated positive records"
    );

    for (index, record) in validated.iter().enumerate() {
        assert_eq!(
            record.version,
            ruviform_plugin_core::FRAME_RING_DIAGNOSTICS_RECORD_VERSION_V1
        );
        assert!(record.identity.present);
        assert!(record.identity.node_id != 0);
        assert_eq!(record.physical_frames, FRAMES);
        assert_eq!(record.diagnostics_dropped_total, 0);
        let obs = record.observation;
        assert_ne!(obs.expected_sequence, 0);
        assert_eq!(obs.drained_completion_sequence, obs.expected_sequence);
        assert_eq!(
            obs.completion,
            ruviform_plugin_core::FrameRingCompletionObservation::Completed
        );
        assert_eq!(
            obs.drained_completion,
            ruviform_plugin_core::FrameRingCompletionObservation::Completed
        );
        assert_eq!(
            obs.transpose,
            ruviform_plugin_core::FrameRingTransposeObservation::Published
        );
        assert_eq!(
            obs.output,
            ruviform_plugin_core::FrameRingOutputObservation::Validated
        );
        // Independent span algebra: the output source span is exactly the
        // ring coverage of the block submitted `lookahead` calls earlier.
        assert_eq!(obs.production_input_start, obs.stream_cursor_before);
        assert_eq!(obs.production_input_frames, FRAMES);
        assert_eq!(
            obs.stream_cursor_after,
            obs.stream_cursor_before + u64::from(FRAMES)
        );
        assert_eq!(obs.fixed_latency_frames, 256);
        assert_eq!(obs.ring_capacity_frames, 384);
        assert_eq!(obs.output_source_frames, FRAMES);
        assert_eq!(
            obs.output_source_start,
            obs.stream_cursor_before - obs.fixed_latency_frames
        );
        assert_eq!(obs.coverage.validated_frames, FRAMES);
        assert_eq!(obs.coverage.classified_frames(), FRAMES);
        assert!(obs.promotions_total >= 1);
        assert!(obs.fallbacks_total >= 2);
        if index > 0 {
            let previous = validated[index - 1].observation;
            assert!(obs.stream_cursor_before > previous.stream_cursor_before);
            // The counters are cumulative per attach session and records
            // drain in observation order, so each must be non-decreasing
            // along the validated subsequence.
            assert!(obs.promotions_total >= previous.promotions_total);
            assert!(obs.invalidations_total >= previous.invalidations_total);
            assert!(obs.submit_drops_total >= previous.submit_drops_total);
            assert!(obs.fallbacks_total >= previous.fallbacks_total);
        }
    }

    assert_eq!(
        rig.frame_indexed_pcm.pcm_delivery_contract(),
        L1PcmDeliveryContract::FrameIndexedPcmV1
    );
    assert!(rig.frame_indexed_pcm.attestation().is_none());
    assert!(
        !rig.frame_indexed_pcm.runtime_verified(),
        "drained validated coverage must not promote runtime verification"
    );
}

/// With the child deterministically refusing every `BlockIn` doorbell
/// (`--hang-blocks-after=0` — control commands stay answered, teardown
/// included), every post-warmup call observes a pending completion
/// horizon over a fully missing source span, and the submit slot gate
/// drops later blocks. No wall-clock window stands between the fixture
/// and the oracle: completions can never arrive, so host stalls cannot
/// flip the expected record sequence without a product defect. The
/// drained records must agree with the independent span algebra and the
/// cumulative submit-drop counter.
#[test]
fn frame_ring_diagnostics_live_drain_reports_missing_completion_coverage() {
    let mut rig = live_rig(&["--hang-blocks-after=0"]);
    rig.control.set_frame_ring_diagnostics_enabled(true);
    for _ in 0..5 {
        feed_and_process(&mut rig);
    }

    let batch = rig.control.drain_frame_ring_diagnostics_with_loss();
    assert_eq!(batch.len, 5, "one record per physical frame-indexed call");
    assert!(!batch.had_loss());
    let records = batch.as_slice();
    for record in &records[..2] {
        let obs = record.observation;
        assert!(matches!(
            obs.output,
            ruviform_plugin_core::FrameRingOutputObservation::Warmup
        ));
        assert_eq!(obs.coverage.warmup_frames, FRAMES);
        assert_eq!(obs.coverage.classified_frames(), FRAMES);
        assert_eq!(
            obs.completion,
            ruviform_plugin_core::FrameRingCompletionObservation::NotApplicable
        );
        assert_eq!(obs.expected_sequence, 0);
        assert_eq!(
            obs.stream_cursor_after,
            obs.stream_cursor_before + u64::from(FRAMES)
        );
    }
    for (index, record) in records[2..].iter().enumerate() {
        let obs = record.observation;
        assert_eq!(
            obs.completion,
            ruviform_plugin_core::FrameRingCompletionObservation::Pending
        );
        assert_eq!(obs.coverage.missing_frames, FRAMES);
        assert_eq!(obs.coverage.validated_frames, 0);
        assert_eq!(obs.coverage.provisional_frames, 0);
        assert_eq!(obs.coverage.invalidated_frames, 0);
        assert_eq!(obs.coverage.stale_frames, 0);
        assert_eq!(obs.coverage.mismatched_frames, 0);
        assert_eq!(obs.coverage.classified_frames(), FRAMES);
        assert!(matches!(
            obs.output,
            ruviform_plugin_core::FrameRingOutputObservation::Missing
        ));
        assert_eq!(
            obs.transpose,
            ruviform_plugin_core::FrameRingTransposeObservation::NotApplicable
        );
        assert_eq!(obs.drained_completion_sequence, 0);
        assert_eq!(obs.submit_drops_total, index as u64);
        assert_ne!(obs.expected_sequence, 0);
        assert_eq!(
            obs.output_source_start,
            u64::try_from(index).expect("record index fits u64") * u64::from(FRAMES)
        );
        assert_eq!(obs.output_source_frames, FRAMES);
        assert_eq!(
            obs.stream_cursor_after,
            obs.stream_cursor_before + u64::from(FRAMES)
        );
    }
}
