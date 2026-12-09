//! Headless production-bridge observability for `ProcessResult`.
//!
//! The graph path is the production attach/runtime path; the plugin is an
//! in-process L0 fixture whose outcome is controlled with atomics so the
//! observation itself — not fixture bookkeeping — is what the assertions
//! measure.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use ruviform_audio::typed::{Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphRuntime};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, PluginNodeFactory, REPORT_CHANNEL_CAPACITY, attach,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeKind, PortDef, PortFormat, PortRef, Validator,
};
use ruviform_media_core::{
    BeatPosition, DeliveryPolicy, MediaTime, PlanGeneration, Ppqn, ScheduleBudget, TempoEvent,
    TempoMapBuilder, TempoMapRevision, TimeBase, TransportCommand, TransportPlanBuilder,
};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, BusDescriptor, BusDirection, BusRole, ErasedPlugin, EventList,
    ParamInfo, Plugin, PluginDescriptor, PluginFactory, PluginProcessor, PrepareError,
    ProcessConfig, ProcessContext, ProcessResult, ProcessStatus, TransportInfo, erase_sendable,
};
use ruviform_plugin_host::{
    EndpointBounds, HostCommand, HostReply, PluginHost, ProcessOutcomeProvenance,
};
use ruviform_rt::RtContext;

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.process-outcome",
    name: "Process Outcome Fixture",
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

const CONTINUE: u8 = 0;
const SLEEP: u8 = 1;
const ERROR: u8 = 2;

struct OutcomePlugin {
    status: Arc<AtomicU8>,
    tail: Arc<AtomicU32>,
}

impl PluginProcessor for OutcomePlugin {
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
            for ch in 0..output.channels().min(input.channels()) {
                if let (Some(src), Some(dst)) = (input.channel(ch), output.channel_mut(ch)) {
                    dst.copy_from_slice(src);
                }
            }
        }
        let status = match self.status.load(Ordering::Relaxed) {
            SLEEP => ProcessStatus::Sleep,
            ERROR => ProcessStatus::Error,
            _ => ProcessStatus::Continue,
        };
        ProcessResult::new(status, self.tail.load(Ordering::Relaxed))
    }
}

impl Plugin for OutcomePlugin {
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

struct OutcomeFactory {
    status: Arc<AtomicU8>,
    tail: Arc<AtomicU32>,
}

impl PluginFactory for OutcomeFactory {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn create(&self) -> Box<dyn ErasedPlugin> {
        ruviform_plugin_core::erase(OutcomePlugin {
            status: Arc::clone(&self.status),
            tail: Arc::clone(&self.tail),
        })
    }
    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(OutcomePlugin {
            status: Arc::clone(&self.status),
            tail: Arc::clone(&self.tail),
        }))
    }
}

struct Rig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: ruviform_audio_plugin_bridge::PluginNodeControl,
    status: Arc<AtomicU8>,
    tail: Arc<AtomicU32>,
    src_out: ruviform_graph::PortId,
}

fn fmt() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

#[expect(clippy::too_many_lines)]
fn build_rig() -> Rig {
    let status = Arc::new(AtomicU8::new(CONTINUE));
    let tail = Arc::new(AtomicU32::new(0));
    let mut host = PluginHost::new();
    host.register_factory(Box::new(OutcomeFactory {
        status: Arc::clone(&status),
        tail: Arc::clone(&tail),
    }));
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: DESCRIPTOR.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("Instantiate")
    };
    host.execute(HostCommand::Initialize { handle }).unwrap();
    let process_config = ProcessConfig::new(SampleRate::new(48_000).unwrap(), 128, 128).unwrap();
    host.execute(HostCommand::Activate {
        handle,
        config: process_config,
    })
    .unwrap();
    host.execute(HostCommand::StartProcessing { handle })
        .unwrap();
    let attached = attach(
        &mut host,
        handle,
        &AttachConfig {
            buses: BUSES.to_vec(),
            port_format: fmt(),
            bounds: EndpointBounds {
                max_frames: 128,
                channels: 2,
            },
            process_config,
            frame_base: TimeBase::sample_rate(48_000).unwrap(),
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::default(),
            input: None,
        },
    )
    .expect("attach");

    let mut builder = GraphBuilder::new();
    let audio_port = |direction| PortDef {
        direction,
        role: ruviform_graph::PortRole::Main,
        format: PortFormat::Audio(fmt()),
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    };
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![audio_port(Direction::Output)],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![audio_port(Direction::Input)],
    });
    let conn = |from, to| ConnDef {
        from,
        to,
        delay: EdgeDelay::Zero,
        channel_map: None,
    };
    let port_ref = |node, port| PortRef { node, port };
    builder.connect(&conn(
        port_ref(source, source_ports[0]),
        port_ref(processor, processor_ports[0]),
    ));
    builder.connect(&conn(
        port_ref(processor, processor_ports[1]),
        port_ref(sink, sink_ports[0]),
    ));
    let graph = Validator::validate(&builder.build()).expect("graph validates");
    let config = CompilerConfig {
        max_frames: 128,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 8,
        max_channels: 4,
        max_delay_lines: 4,
        max_delay_frames: 1024,
        max_processors: 4,
    };
    let mut factory = PluginNodeFactory::new();
    factory.insert(processor, attached.node);
    let (mut runtime, rt) = GraphRuntime::new(&config, 4, 4);
    let compiled = Compiler::new(config)
        .compile(
            &graph,
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("compiles");
    runtime.publish(compiled).expect("publish");
    Rig {
        _host: host,
        _runtime: runtime,
        rt,
        control: attached.control,
        status,
        tail,
        src_out: source_ports[0],
    }
}

fn feed_and_process(rig: &mut Rig) {
    let left = [0.25f32; 128];
    let right = [0.5f32; 128];
    {
        let mut slot = rig.rt.input_writer(rig.src_out, 128).expect("input");
        slot.data.channel_mut(0).expect("ch0")[..128].copy_from_slice(&left);
        slot.data.channel_mut(1).expect("ch1")[..128].copy_from_slice(&right);
    }
    rig.rt.process(128, &RtContext::mint()).expect("process");
}

#[test]
fn production_bridge_observes_status_tail_and_provenance() {
    let mut rig = build_rig();
    for (raw, status, tail) in [
        (CONTINUE, ProcessStatus::Continue, 17),
        (SLEEP, ProcessStatus::Sleep, 9),
        (ERROR, ProcessStatus::Error, 0),
        (CONTINUE, ProcessStatus::Continue, u32::MAX),
    ] {
        rig.status.store(raw, Ordering::Relaxed);
        rig.tail.store(tail, Ordering::Relaxed);
        feed_and_process(&mut rig);
        let batch = rig.control.drain_process_outcomes_with_loss();
        assert_eq!(batch.outcome_overflows_after, 0);
        let outcome = batch
            .outcomes
            .iter()
            .last()
            .copied()
            .expect("one outcome per physical call");
        assert_eq!(outcome.frames, 128);
        assert_eq!(outcome.result.status, status);
        assert_eq!(outcome.result.tail_frames, tail);
        assert!(matches!(
            outcome.provenance,
            ProcessOutcomeProvenance::Observed
        ));
    }
}

#[test]
fn process_outcome_loss_is_explicit_not_success() {
    let mut rig = build_rig();
    for _ in 0..REPORT_CHANNEL_CAPACITY + 8 {
        feed_and_process(&mut rig);
    }
    let batch = rig.control.drain_process_outcomes_with_loss();
    assert_eq!(batch.outcomes.len(), REPORT_CHANNEL_CAPACITY);
    assert!(batch.outcome_overflows_after >= 8);
    assert_eq!(
        rig.control.snapshot().outcome_overflows,
        batch.outcome_overflows_after
    );
}

fn install_ppqn480_transport(rig: &mut Rig) {
    let mut tempo = TempoMapBuilder::new();
    tempo.add_tempo_event(TempoEvent::at(BeatPosition::from_int(0), 3_000_000));
    let plan = TransportPlanBuilder::new(rig.control.frame_base(), PlanGeneration::new(1))
        .with_musical_transport(
            Arc::new(tempo.build().unwrap()),
            TempoMapRevision::new(1),
            Ppqn::new(480).unwrap(),
        )
        .build();
    rig.control
        .install_plan(Arc::new(plan), 0)
        .expect("install musical plan");
    rig.control
        .request(
            TransportCommand::Seek(MediaTime::new(7_603, rig.control.frame_base())),
            0,
        )
        .expect("seek half-phase position");
    rig.control
        .request(TransportCommand::Play, 0)
        .expect("play");
}

#[test]
fn transport_diagnostics_exposes_exact_and_legacy_conversion() {
    let mut rig = build_rig();
    install_ppqn480_transport(&mut rig);

    feed_and_process(&mut rig);
    assert_eq!(rig.control.drain_transport_diagnostics(), []);

    rig.control.set_transport_diagnostics_enabled(true);
    feed_and_process(&mut rig);
    let batch = rig.control.drain_transport_diagnostics_with_loss();
    assert_eq!(batch.transport_diagnostics_overflows_after, 0);
    let record = batch
        .records
        .iter()
        .last()
        .copied()
        .expect("one diagnostics record per physical call");
    assert_eq!(record.frames, 128);
    assert_eq!(record.media_position.value(), 7_731);
    assert_eq!(
        record.exact_position,
        Some(BeatPosition::new(7_731, 960).unwrap())
    );
    let musical = record.musical.expect("musical snapshot");
    assert_eq!(musical.position_ticks, 3_866);
    assert_eq!(musical.ppqn, 480);
    assert_eq!(record.plan_generation, 1);
    assert_eq!(record.tempo_revision, 1);
}

#[test]
fn rt_transport_diagnostics_disabled_process_does_not_alloc() {
    let mut rig = build_rig();
    install_ppqn480_transport(&mut rig);
    rig.control.set_transport_diagnostics_enabled(false);
    feed_and_process(&mut rig);
    assert_no_alloc::assert_no_alloc(|| feed_and_process(&mut rig));
}

#[test]
fn rt_transport_diagnostics_enabled_process_does_not_alloc() {
    let mut rig = build_rig();
    install_ppqn480_transport(&mut rig);
    rig.control.set_transport_diagnostics_enabled(true);
    feed_and_process(&mut rig);
    assert_no_alloc::assert_no_alloc(|| feed_and_process(&mut rig));
}

#[test]
fn transport_diagnostics_loss_is_explicit() {
    let mut rig = build_rig();
    rig.control.set_transport_diagnostics_enabled(true);
    for _ in 0..REPORT_CHANNEL_CAPACITY + 8 {
        feed_and_process(&mut rig);
    }
    let batch = rig.control.drain_transport_diagnostics_with_loss();
    assert_eq!(batch.records.len(), REPORT_CHANNEL_CAPACITY);
    assert!(batch.transport_diagnostics_overflows_after >= 8);
    assert_eq!(
        rig.control.snapshot().transport_diagnostics_overflows,
        batch.transport_diagnostics_overflows_after
    );
}
