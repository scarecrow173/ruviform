//! Production-bridge evidence for the impl-s4 frame-indexed PCM opt-in.
//!
//! The child is launched through `cargo run` for the same package-boundary
//! reason as `detach_receipt.rs`. These tests validate implementation and
//! runtime-scope projection only; they are not real ABI evidence.

use std::ffi::OsString;
use std::time::Duration;

use ruviform_audio::render::PreparedRender;
use ruviform_audio::typed::{
    Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphProcessor, GraphRuntime,
};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, AttachOptions, Attached, Backend, CapabilityLevel, FrameIndexedPcmAttestation,
    FrameIndexedPcmAttestationStatus, PluginNodeFactory,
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
    PluginDescriptor, ProcessConfig,
};
use ruviform_plugin_host::{
    EndpointBounds, HostCommand, HostReply, OutOfProcessSpec, PluginHandle, PluginHost,
    ProcessOutcomeProvenance, ProcessOutcomeSubstitution, ProcessOutcomeUnobservability,
};
use ruviform_rt::RtContext;

const WORKER_DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.l1-test-worker",
    name: "L1 Test Worker",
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

const FRAMES: u32 = 128;
const LOOKAHEAD_BLOCKS: u32 = 2;

fn cargo_worker_spec(extra_args: &[&str]) -> OutOfProcessSpec {
    let mut spec = OutOfProcessSpec::new(WORKER_DESCRIPTOR, OsString::from("cargo"));
    spec.args = [
        "run",
        "--quiet",
        "--locked",
        "-p",
        "ruviform-plugin-host",
        "--bin",
        "l1-test-worker",
        "--",
    ]
    .iter()
    .map(OsString::from)
    .chain(extra_args.iter().map(OsString::from))
    .collect();
    spec.spawn_timeout = Duration::from_secs(120);
    spec
}

fn audio_format() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

fn process_config() -> ProcessConfig {
    ProcessConfig::new(SampleRate::new(48_000).unwrap(), FRAMES, FRAMES).unwrap()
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

fn processing_host(extra_args: &[&str]) -> (PluginHost, PluginHandle) {
    let mut host = PluginHost::new();
    host.register_out_of_process(cargo_worker_spec(extra_args))
        .unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: WORKER_DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("unexpected instantiate reply")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: process_config(),
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    (host, handle)
}

fn expected_budget() -> FrameIndexedPcmBudget {
    FrameIndexedPcmBudget::new(process_config(), LOOKAHEAD_BLOCKS, 2).unwrap()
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
fn positive_attach_exposes_budget_and_exact_runtime_attestation_scope() {
    let (mut host, handle) = processing_host(&[]);
    let cfg = attach_config();
    let budget = expected_budget();
    let attestation =
        FrameIndexedPcmAttestation::runtime_verified(budget.fixed_latency_frames(), budget)
            .unwrap();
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
    assert_eq!(observed_budget.min_frames(), FRAMES);
    assert_eq!(observed_budget.max_frames(), FRAMES);
    assert_eq!(observed_budget.max_inflight_blocks(), LOOKAHEAD_BLOCKS + 1);
    assert_eq!(
        observed_budget.ring_frame_capacity(),
        (LOOKAHEAD_BLOCKS + 1) * FRAMES
    );
    assert!(surface.runtime_verified());
    assert!(attached.control.frame_indexed_pcm().runtime_verified());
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
    let wrong_budget = FrameIndexedPcmBudget::new(process_config(), LOOKAHEAD_BLOCKS, 1).unwrap();
    for attestation in [
        FrameIndexedPcmAttestation::runtime_verified(budget.fixed_latency_frames() + 1, budget)
            .unwrap(),
        FrameIndexedPcmAttestation::runtime_verified(budget.fixed_latency_frames(), wrong_budget)
            .unwrap(),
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

struct LiveRig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: ruviform_audio_plugin_bridge::PluginNodeControl,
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
        src_out,
    }
}

fn feed_and_process(rig: &mut LiveRig) {
    {
        let mut slot = rig.rt.input_writer(rig.src_out, FRAMES as usize).unwrap();
        slot.data.channel_mut(0).unwrap()[..FRAMES as usize].fill(0.25);
        slot.data.channel_mut(1).unwrap()[..FRAMES as usize].fill(0.5);
    }
    rig.rt.process(FRAMES as usize, &RtContext::mint()).unwrap();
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
