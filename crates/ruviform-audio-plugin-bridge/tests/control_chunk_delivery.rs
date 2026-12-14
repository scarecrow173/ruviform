//! Issue #318 slice — Event Chunks delivery through the real bridge:
//! `install_chunk_plan` → `NodeControl::InstallChunkPlan` → vault →
//! per-`Playing`-call `materialize_control_chunk_call` →
//! `merge_call_events` → plugin `EventList`, plus the defined install
//! rejections, the Playing gate, stale-generation counting, seek
//! priming and vault-overflow reporting.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use ruviform_audio::typed::{Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphRuntime};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, CHUNK_MAX_EVENTS_PER_CALL, CHUNK_PLAN_MAX_SEGMENTS, CHUNK_PLAN_VAULT_CAPACITY,
    ChunkPlanVault, InstallChunkPlanError, NodeReport, NodeStatus, PLAN_VAULT_CAPACITY,
    PluginNodeControl, PluginNodeFactory, attach,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeKind, PortDef, PortFormat, PortId, PortRef, Validator,
};
use ruviform_media_core::{
    DeliveryPolicy, MediaTime, PlanGeneration, ScheduleBudget, TimeBase, TransportCommand,
    TransportPlan, TransportPlanBuilder,
};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, BusDescriptor, BusDirection, BusRole, ControlChunkGrid,
    ControlChunkPlan, ControlInterpolation, ControlRateDomain, ControlShape, ControlStreamSegment,
    ErasedPlugin, EventKind, EventList, ParamEvent, ParamId, ParamInfo, ParamValue, Plugin,
    PluginDescriptor, PluginFactory, PluginProcessor, PrepareError, ProcessConfig, ProcessContext,
    ProcessResult, TransportInfo, erase_sendable,
};
use ruviform_plugin_host::{EndpointBounds, HostCommand, HostReply, PluginHost};
use ruviform_rt::{RtContext, channel};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.chunk-rec",
    name: "Chunk Recorder",
    vendor: "Ruviform",
    version: "0.1.0",
    features: &[],
};

const BUSES: [BusDescriptor; 2] = [
    BusDescriptor {
        direction: BusDirection::Input,
        layout: ChannelLayout::Stereo,
        name: "In",
        role: BusRole::Main,
        enabled: true,
    },
    BusDescriptor {
        direction: BusDirection::Output,
        layout: ChannelLayout::Stereo,
        name: "Out",
        role: BusRole::Main,
        enabled: true,
    },
];

const PARAMS: [ParamInfo; 1] = [ParamInfo {
    id: ParamId(1),
    name: "Gain",
    unit: "",
    min_value: 0.0,
    max_value: 1.0,
    default_value: 0.0,
    flags: ruviform_plugin_core::ParamFlags::AUTOMATABLE,
}];

/// One physical `process` call: `(offset, param, value)` triples as
/// the plugin saw them — chunk events arrive as ordinary
/// `EventKind::ParamValue`, indistinguishable from plan events except
/// by order.
#[derive(Debug)]
struct CallRec {
    tick: i64,
    frames: usize,
    events: Vec<(u32, u32, f64)>,
}

struct RecPlugin {
    calls: Arc<Mutex<Vec<CallRec>>>,
}

impl PluginProcessor for RecPlugin {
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
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        let mut seen = Vec::with_capacity(16);
        for event in events.iter() {
            if let EventKind::ParamValue(pe) = event.kind() {
                seen.push((event.frame_offset(), pe.param_id.0, pe.value.get()));
            }
        }
        self.calls.lock().unwrap().push(CallRec {
            tick: transport
                .expect("playing or stopped clock")
                .position()
                .value(),
            frames: outputs.first().map_or(0, BufferView::frames),
            events: seen,
        });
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

impl Plugin for RecPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn params(&self) -> &[ParamInfo] {
        &PARAMS
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        Some(&BUSES)
    }
}

struct RecFactory {
    calls: Arc<Mutex<Vec<CallRec>>>,
}

impl PluginFactory for RecFactory {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn create(&self) -> Box<dyn ErasedPlugin> {
        ruviform_plugin_core::erase(RecPlugin {
            calls: Arc::clone(&self.calls),
        })
    }
    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(RecPlugin {
            calls: Arc::clone(&self.calls),
        }))
    }
}

struct Rig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: PluginNodeControl,
    calls: Arc<Mutex<Vec<CallRec>>>,
    src_out: PortId,
}

/// Allocation-free recorder for the RT no-alloc window: atomics only,
/// no per-call `Vec` — the merge path's allocation-freedom is what the
/// `assert_no_alloc` window measures, not fixture bookkeeping.
struct RtPlugin {
    calls: Arc<AtomicU64>,
    param_events: Arc<AtomicU64>,
}

impl PluginProcessor for RtPlugin {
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
        events: EventList<'_>,
        _transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        self.calls.fetch_add(1, Ordering::Relaxed);
        for event in events.iter() {
            if let EventKind::ParamValue(_) = event.kind() {
                self.param_events.fetch_add(1, Ordering::Relaxed);
            }
        }
        for (input, output) in inputs.iter().zip(outputs.iter_mut()) {
            for ch in 0..output.channels().min(input.channels()) {
                if let (Some(src), Some(dst)) = (input.channel(ch), output.channel_mut(ch)) {
                    dst.copy_from_slice(src);
                }
            }
        }
        ProcessResult::CONTINUE
    }
}

impl Plugin for RtPlugin {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn params(&self) -> &[ParamInfo] {
        &PARAMS
    }
    fn buses(&self) -> Option<&[BusDescriptor]> {
        Some(&BUSES)
    }
}

struct RtFactory {
    calls: Arc<AtomicU64>,
    param_events: Arc<AtomicU64>,
}

impl PluginFactory for RtFactory {
    fn descriptor(&self) -> PluginDescriptor {
        DESCRIPTOR
    }
    fn create(&self) -> Box<dyn ErasedPlugin> {
        ruviform_plugin_core::erase(RtPlugin {
            calls: Arc::clone(&self.calls),
            param_events: Arc::clone(&self.param_events),
        })
    }
    fn create_sendable(&self) -> Option<Box<dyn ErasedPlugin + Send>> {
        Some(erase_sendable(RtPlugin {
            calls: Arc::clone(&self.calls),
            param_events: Arc::clone(&self.param_events),
        }))
    }
}

struct RtRig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: PluginNodeControl,
    calls: Arc<AtomicU64>,
    param_events: Arc<AtomicU64>,
    src_out: PortId,
}

fn frame_base() -> TimeBase {
    TimeBase::sample_rate(48_000).unwrap()
}

fn fmt() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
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

fn graph_fixture(
    attached: &ruviform_audio_plugin_bridge::Attached,
) -> (
    ruviform_graph::ValidatedGraph,
    PortId,
    ruviform_graph::NodeId,
) {
    let mut b = GraphBuilder::new();
    let (src, sp) = b.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output, PortFormat::Audio(fmt()))],
    });
    let (proc, pp) = b.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: attached.ports.clone(),
    });
    let (sink, kp) = b.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input, PortFormat::Audio(fmt()))],
    });
    for (from_node, from_port, to_node, to_port) in
        [(src, sp[0], proc, pp[0]), (proc, pp[1], sink, kp[0])]
    {
        b.connect(&ConnDef {
            from: PortRef {
                node: from_node,
                port: from_port,
            },
            to: PortRef {
                node: to_node,
                port: to_port,
            },
            delay: EdgeDelay::Zero,
            channel_map: None,
        });
    }
    let g = Validator::validate(&b.build()).expect("graph validates");
    (g, sp[0], proc)
}

fn compile_rig(
    factory: Box<dyn PluginFactory>,
    min_frames: u32,
    max_frames: u32,
) -> (
    PluginHost,
    GraphRuntime,
    ruviform_audio::typed::RtRuntime,
    PluginNodeControl,
    PortId,
) {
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
    let process_config =
        ProcessConfig::new(SampleRate::new(48_000).unwrap(), min_frames, max_frames).unwrap();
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
                max_frames,
                channels: 2,
            },
            process_config,
            frame_base: frame_base(),
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::default(),
            input: None,
        },
    )
    .expect("attach");

    let (g, src_out, node) = graph_fixture(&attached);

    let config = CompilerConfig {
        max_frames: 512,
        alignment: DEFAULT_ALIGNMENT,
        max_slots: 64,
        max_channels: 8,
        max_delay_lines: 16,
        max_delay_frames: 4096,
        max_processors: 16,
    };
    let mut factory = PluginNodeFactory::new();
    factory.insert(node, attached.node);
    let (mut runtime, rt) = GraphRuntime::new(&config, 8, 8);
    let compiled = Compiler::new(config)
        .compile(
            &g,
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("compiles");
    runtime.publish(compiled).expect("publish");
    (host, runtime, rt, attached.control, src_out)
}

fn build_rig(min_frames: u32, max_frames: u32) -> Rig {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (host, runtime, rt, control, src_out) = compile_rig(
        Box::new(RecFactory {
            calls: Arc::clone(&calls),
        }),
        min_frames,
        max_frames,
    );
    Rig {
        _host: host,
        _runtime: runtime,
        rt,
        control,
        calls,
        src_out,
    }
}

fn build_rt_rig(min_frames: u32, max_frames: u32) -> RtRig {
    let calls = Arc::new(AtomicU64::new(0));
    let param_events = Arc::new(AtomicU64::new(0));
    let (host, runtime, rt, control, src_out) = compile_rig(
        Box::new(RtFactory {
            calls: Arc::clone(&calls),
            param_events: Arc::clone(&param_events),
        }),
        min_frames,
        max_frames,
    );
    RtRig {
        _host: host,
        _runtime: runtime,
        rt,
        control,
        calls,
        param_events,
        src_out,
    }
}

fn feed(rt: &mut ruviform_audio::typed::RtRuntime, port: PortId, frames: usize) {
    let zeros = vec![0.0f32; frames];
    let mut slot = rt.input_writer(port, frames).expect("input bound");
    for ch in 0..2 {
        let plane = slot.data.channel_mut(ch).expect("channel");
        plane[..frames].copy_from_slice(&zeros);
    }
}

fn process(rig: &mut Rig, frames: usize) {
    feed(&mut rig.rt, rig.src_out, frames);
    rig.rt.process(frames, &RtContext::mint()).expect("process");
}

fn pe(id: u32, value: f64) -> EventKind {
    EventKind::ParamValue(ParamEvent {
        param_id: ParamId(id),
        value: ParamValue::new(value).unwrap(),
    })
}

fn shape(start: f64, end: f64, law: ControlInterpolation) -> ControlShape {
    ControlShape {
        start_value: ParamValue::new(start).unwrap(),
        end_value: ParamValue::new(end).unwrap(),
        interpolation: law,
        quantization: None,
    }
}

fn segment(
    param: u32,
    start_tick: i64,
    end_tick: i64,
    generation: u64,
    shape: ControlShape,
) -> ControlStreamSegment {
    segment_on_base(param, start_tick, end_tick, generation, shape, frame_base())
}

fn segment_on_base(
    param: u32,
    start_tick: i64,
    end_tick: i64,
    generation: u64,
    shape: ControlShape,
    base: TimeBase,
) -> ControlStreamSegment {
    ControlStreamSegment {
        target: ParamId(param),
        start: MediaTime::new(start_tick, base),
        end: MediaTime::new(end_tick, base),
        domain: ControlRateDomain::TransportFrame,
        shape,
        plan_generation: PlanGeneration::new(generation),
    }
}

fn chunk_plan(segments: Vec<ControlStreamSegment>, stride: u32) -> Arc<ControlChunkPlan> {
    Arc::new(
        ControlChunkPlan::new(
            frame_base(),
            ControlChunkGrid::new(stride).unwrap(),
            segments,
        )
        .expect("chunk plan builds"),
    )
}

/// Installs an empty generation-1 transport plan and starts `Play` —
/// the live generation chunk segments bind to.
fn play_gen1(rig: &mut Rig) {
    let base = frame_base();
    let plan = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1)).build();
    rig.control.install_plan(Arc::new(plan), 0).unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
}

/// Installs the generation-1 transport plan without `Play` — the
/// node's default `Stopped` status with the plan generation already
/// live.
fn install_gen1_stopped(rig: &mut Rig) {
    let base = frame_base();
    let plan = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1)).build();
    rig.control.install_plan(Arc::new(plan), 0).unwrap();
}

/// AC — a `Step` chunk segment delivers one `ParamValue` per grid
/// point per call at `tick - call_start` offsets; calls after the
/// first also carry the offset-0 held-value priming event, and a
/// same-offset authored plan event precedes the chunk value in merge
/// order (later source applied last wins).
#[test]
fn chunk_stream_delivers_grid_events_and_priming_across_calls() {
    let mut rig = build_rig(64, 512);
    let base = frame_base();
    // One authored plan event at tick 0 proves merge order: plan
    // source precedes the chunk sources, so the plugin observes the
    // plan value then the chunk value at the same offset.
    let mut builder = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1));
    builder
        .event(MediaTime::new(0, base), 0, pe(1, 0.1))
        .unwrap();
    rig.control
        .install_plan(Arc::new(builder.build()), 0)
        .unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();

    // Four 512-frame calls cover ticks [0,2048): grid stride 64.
    for _ in 0..4 {
        process(&mut rig, 512);
    }

    let calls = rig.calls.lock().unwrap();
    assert_eq!(calls.len(), 4, "one physical call per 512-frame process");
    assert!(calls.iter().all(|c| c.frames == 512));
    let grid: Vec<(u32, u32, f64)> = (0..8).map(|i| (i * 64, 1, 0.5)).collect();
    assert_eq!(
        calls[0].events,
        {
            let mut v = vec![(0, 1, 0.1)];
            v.extend(grid.iter().copied());
            v
        },
        "call [0,512): plan event then 8 chunk events; no priming — no covered grid below tick 0"
    );
    for (i, call) in calls.iter().enumerate().skip(1) {
        let mut expected = vec![(0, 1, 0.5)];
        expected.extend(grid.iter().copied());
        assert_eq!(
            call.events, expected,
            "call {i}: offset-0 priming (held 0.5) then the same 8 chunk events — \
             tick 512 lands on offset 0 so priming and first chunk share it"
        );
    }
    let snap = rig.control.snapshot();
    assert_eq!(snap.chunk_calls, 4, "one materialization per Playing call");
    assert_eq!(snap.chunk_calls_rejected, 0);
    assert_eq!(snap.chunk_stale_segments, 0);
}

/// AC — the Playing gate: with transport `Stopped` the chunk block
/// emits nothing (a frozen position must not re-emit held chunks
/// every call); `Play` starts delivery on the next call.
#[test]
fn chunk_delivery_gated_on_playing_transport() {
    let mut rig = build_rig(64, 512);
    install_gen1_stopped(&mut rig);
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();

    process(&mut rig, 512);
    {
        let calls = rig.calls.lock().unwrap();
        assert!(
            calls.iter().all(|c| c.events.is_empty()),
            "stopped transport must deliver no chunk events"
        );
    }
    assert_eq!(rig.control.snapshot().chunk_calls, 0);

    rig.control.request(TransportCommand::Play, 0).unwrap();
    process(&mut rig, 512);
    let calls = rig.calls.lock().unwrap();
    let last = calls.last().expect("a call ran");
    assert!(
        last.events.iter().any(|&(_, p, _)| p == 1),
        "Playing transport delivers chunk ParamValue events"
    );
    assert!(rig.control.snapshot().chunk_calls >= 1);
}

/// AC — segments bound to a non-live `plan_generation` are counted
/// stale per call and never delivered (the existing stale-generation
/// vocabulary applies unchanged).
#[test]
fn stale_generation_segments_counted_not_delivered() {
    let mut rig = build_rig(64, 512);
    play_gen1(&mut rig);
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                2, // live plan generation is 1
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();

    process(&mut rig, 512);
    process(&mut rig, 512);

    let calls = rig.calls.lock().unwrap();
    assert!(
        calls.iter().all(|c| c.events.is_empty()),
        "stale-generation segments emit no events"
    );
    let snap = rig.control.snapshot();
    assert_eq!(snap.chunk_calls, 2, "materialization still ran per call");
    assert_eq!(snap.chunk_stale_segments, 2, "one stale segment per call");
}

/// AC — `Seek` emits the offset-0 priming event carrying the value the
/// chunk stream held at the new call start: the `Linear` law evaluated
/// at the last covered grid point below the seek position, distinct
/// from the first in-window chunk value.
#[test]
fn seek_restores_held_value_via_offset_zero_priming() {
    let mut rig = build_rig(64, 512);
    play_gen1(&mut rig);
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.0, 1.0, ControlInterpolation::Linear),
            )],
            64,
        ))
        .unwrap();

    process(&mut rig, 512); // position 0 → 512
    rig.control
        .request(
            TransportCommand::Seek(MediaTime::new(1000, frame_base())),
            0,
        )
        .unwrap();
    process(&mut rig, 512); // call window ticks [1000, 1512)

    let calls = rig.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    let post_seek = &calls[1].events;
    // Priming: last covered grid below 1000 is 960 → 960/4096.
    assert_eq!(post_seek[0], (0, 1, 0.234_375), "offset-0 held value");
    // First in-window grid point ≥ 1000 is 1024 → offset 24, value
    // 1024/4096 = 0.25; grid continues every 64 ticks.
    let expected_chunks: Vec<(u32, u32, f64)> = (0..8)
        .map(|i| {
            let tick = 1024 + i * 64;
            (tick - 1000, 1, f64::from(tick) / 4096.0)
        })
        .collect();
    assert_eq!(
        &post_seek[1..],
        expected_chunks.as_slice(),
        "in-window chunks at offsets 24, 88, …, 472"
    );
}

/// AC — `install_chunk_plan` rejections are typed and happen before
/// any queue interaction: foreign `frame_base`, segment count over
/// [`CHUNK_PLAN_MAX_SEGMENTS`] and a per-call chunk bound over
/// [`CHUNK_MAX_EVENTS_PER_CALL`].
#[test]
fn install_chunk_plan_defined_rejections() {
    let mut rig = build_rig(64, 512);

    // Foreign frame base → FrameBaseMismatch. The plan must build:
    // its segment endpoints live in the foreign base too.
    let foreign_base = TimeBase::sample_rate(44_100).unwrap();
    let foreign = Arc::new(
        ControlChunkPlan::new(
            foreign_base,
            ControlChunkGrid::new(64).unwrap(),
            vec![segment_on_base(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
                foreign_base,
            )],
        )
        .unwrap(),
    );
    assert!(matches!(
        rig.control.install_chunk_plan(foreign),
        Err(InstallChunkPlanError::FrameBaseMismatch(_))
    ));

    // 33 segments > CHUNK_PLAN_MAX_SEGMENTS.
    let too_many = chunk_plan(
        (0..=CHUNK_PLAN_MAX_SEGMENTS)
            .map(|i| {
                segment(
                    u32::try_from(i + 1).unwrap(),
                    0,
                    4096,
                    1,
                    shape(0.5, 0.5, ControlInterpolation::Step),
                )
            })
            .collect(),
        64,
    );
    assert!(matches!(
        rig.control.install_chunk_plan(too_many),
        Err(InstallChunkPlanError::TooManySegments { segments, max })
            if segments == CHUNK_PLAN_MAX_SEGMENTS + 1 && max == CHUNK_PLAN_MAX_SEGMENTS
    ));

    // stride 1 × 512-frame calls × 16 segments = 8192 > the bound.
    let over_budget = chunk_plan(
        (0..16)
            .map(|i| {
                segment(
                    u32::try_from(i + 1).unwrap(),
                    0,
                    4096,
                    1,
                    shape(0.5, 0.5, ControlInterpolation::Step),
                )
            })
            .collect(),
        1,
    );
    assert!(matches!(
        rig.control.install_chunk_plan(over_budget),
        Err(InstallChunkPlanError::ChunkBudgetExceeded {
            required: 8192,
            max: CHUNK_MAX_EVENTS_PER_CALL
        })
    ));

    // A legal plan still installs — rejections did not poison state.
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();
}

/// AC — the vault is a bounded keep-alive at
/// [`CHUNK_PLAN_VAULT_CAPACITY`] with oldest-first eviction: the
/// install past the bound evicts the oldest plan through the non-RT
/// retirement channel (freed by `drain_reports`, no overflow counter),
/// and the newest plan stays the active slot.
#[test]
fn chunk_vault_evicts_oldest_at_capacity_boundary() {
    let mut rig = build_rig(64, 512);
    play_gen1(&mut rig);
    process(&mut rig, 512); // drain plan+Play controls

    let plan = || {
        chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        )
    };
    // Exactly CHUNK_PLAN_VAULT_CAPACITY installs fill the vault;
    // two callbacks drain them into it.
    let mut weaks = Vec::with_capacity(CHUNK_PLAN_VAULT_CAPACITY + 1);
    for _ in 0..CHUNK_PLAN_VAULT_CAPACITY {
        let candidate = plan();
        weaks.push(Arc::downgrade(&candidate));
        rig.control.install_chunk_plan(candidate).unwrap();
    }
    process(&mut rig, 512);
    process(&mut rig, 512);
    assert_eq!(rig.control.snapshot().chunk_vault_overflows, 0);

    // The next install evicts the oldest vaulted plan — accepted, not
    // rejected: eviction is the defined retention policy past the bound.
    let candidate = plan();
    let newest = Arc::downgrade(&candidate);
    rig.control.install_chunk_plan(candidate).unwrap();
    process(&mut rig, 512);
    let _ = rig.control.drain_reports();

    let snap = rig.control.snapshot();
    assert_eq!(snap.chunk_vault_overflows, 0);
    assert!(
        weaks[0].upgrade().is_none(),
        "the oldest plan was evicted and freed off-RT"
    );
    assert!(
        newest.upgrade().is_some(),
        "the newest plan is vaulted and active"
    );
    // The active slot delivers the newest plan's values.
    let calls = rig.calls.lock().unwrap();
    let last = calls.last().expect("a call ran");
    assert!(
        last.events
            .iter()
            .any(|&(_, p, v)| p == 1 && v.to_bits() == 0.5f64.to_bits()),
        "active chunk plan survives the evicting install"
    );
}

/// AC — a second `InstallChunkPlan` replaces the single active slot:
/// the newest plan's values are what subsequent calls deliver.
#[test]
fn installed_chunk_plan_replaces_active() {
    let mut rig = build_rig(64, 512);
    play_gen1(&mut rig);
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.25, 0.25, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();
    process(&mut rig, 512);
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.75, 0.75, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();
    process(&mut rig, 512);

    let calls = rig.calls.lock().unwrap();
    assert_eq!(calls.len(), 2);
    assert!(
        calls[0]
            .events
            .iter()
            .all(|&(_, _, v)| v.to_bits() == 0.25f64.to_bits()),
        "first plan delivered before replacement"
    );
    assert!(
        calls[1]
            .events
            .iter()
            .all(|&(_, _, v)| v.to_bits() == 0.75f64.to_bits()),
        "replaced plan delivers its own values"
    );
}

/// AC — a `Playing` call with an installed chunk plan runs the full
/// seven-source merge (evict, release, chase, gated plan, priming,
/// chunks, live) without allocating: the plan snapshot,
/// materialization scratch and merge are all preallocated at
/// attach/compile time.
#[test]
fn rt_chunk_plan_merge_process_does_not_alloc() {
    let mut rig = build_rt_rig(64, 512);
    // Same setup as the delivery AC: one authored plan event + one
    // chunk segment + Play — every merge source populated.
    let base = frame_base();
    let mut builder = TransportPlanBuilder::<EventKind>::new(base, PlanGeneration::new(1));
    builder
        .event(MediaTime::new(0, base), 0, pe(1, 0.1))
        .unwrap();
    rig.control
        .install_plan(Arc::new(builder.build()), 0)
        .unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    rig.control
        .install_chunk_plan(chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        ))
        .unwrap();

    // Warm-up callback applies the controls and primes the chunk
    // path; the measured call below is steady-state.
    feed(&mut rig.rt, rig.src_out, 512);
    rig.rt.process(512, &RtContext::mint()).expect("warm-up");

    let zeros = [0.0f32; 512];
    assert_no_alloc::assert_no_alloc(|| {
        {
            let mut slot = rig.rt.input_writer(rig.src_out, 512).expect("input bound");
            for ch in 0..2 {
                slot.data.channel_mut(ch).expect("channel")[..512].copy_from_slice(&zeros);
            }
        }
        rig.rt.process(512, &RtContext::mint()).expect("process");
    });
    assert!(rig.calls.load(Ordering::Relaxed) >= 2);
    assert!(
        rig.param_events.load(Ordering::Relaxed) > 0,
        "chunk events reached the plugin inside the no-alloc window"
    );
    assert_eq!(rig.control.snapshot().chunk_calls, 2);
}

fn process_rt(rig: &mut RtRig, frames: usize) {
    feed(&mut rig.rt, rig.src_out, frames);
    rig.rt.process(frames, &RtContext::mint()).expect("process");
}

fn transport_plan(generation: u64) -> Arc<TransportPlan<EventKind>> {
    Arc::new(
        TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(generation))
            .build(),
    )
}

fn play_gen1_rt(rig: &mut RtRig) {
    rig.control.install_plan(transport_plan(1), 0).unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
}

/// AC — a `PlanVault`-full `install_plan` reject must never run the
/// rejected plan's destructor on the RT thread: the message `Arc` is
/// handed to the bounded non-RT retirement channel, stays alive until
/// `drain_reports`, and is freed there. The no-alloc window proves no
/// heap traffic ran inside the callback.
#[test]
fn plan_vault_full_reject_retires_plan_off_rt() {
    let mut rig = build_rt_rig(64, 512);
    let mut installed = 0usize;
    while installed < PLAN_VAULT_CAPACITY {
        let batch = (PLAN_VAULT_CAPACITY - installed).min(32);
        for index in 0..batch {
            let generation = 100 + u64::try_from(installed + index).unwrap();
            rig.control
                .install_plan(transport_plan(generation), 0)
                .unwrap();
        }
        process_rt(&mut rig, 512);
        installed += batch;
    }
    let _ = rig.control.drain_reports();

    let rejected = transport_plan(10_000);
    let weak = Arc::downgrade(&rejected);
    rig.control.install_plan(rejected, 0).unwrap();

    let zeros = [0.0f32; 512];
    assert_no_alloc::assert_no_alloc(|| {
        {
            let mut slot = rig.rt.input_writer(rig.src_out, 512).expect("input bound");
            for ch in 0..2 {
                slot.data.channel_mut(ch).expect("channel")[..512].copy_from_slice(&zeros);
            }
        }
        rig.rt.process(512, &RtContext::mint()).expect("process");
    });

    let snap = rig.control.snapshot();
    assert_eq!(snap.vault_overflows, 1);
    assert!(
        weak.upgrade().is_some(),
        "the rejected plan must still be alive — its last ref moved off-RT"
    );
    let reports = rig.control.drain_reports();
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, NodeReport::VaultExceeded)),
        "vault-full install stays a defined rejection: {reports:?}"
    );
    assert!(
        weak.upgrade().is_none(),
        "drain_reports frees the retired plan on the non-RT side"
    );
}

/// AC — `ChunkPlanVault` evicts the oldest vaulted plan through the
/// non-RT retirement channel once the bound is reached: per-section
/// reinstalls cannot permanently exhaust install capacity, evicted
/// plans are freed by `drain_reports`, and the newest plan stays
/// active.
#[test]
fn chunk_vault_evicts_oldest_without_exhaustion() {
    let mut rig = build_rt_rig(64, 512);
    play_gen1_rt(&mut rig);
    process_rt(&mut rig, 512);

    let plan = || {
        chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        )
    };
    // More than two vault-capacities of distinct installs, draining
    // reports each batch so the retirement channel never saturates.
    let total = 2 * CHUNK_PLAN_VAULT_CAPACITY + 8;
    let mut weaks = Vec::with_capacity(total);
    let mut installed = 0usize;
    while installed < total {
        let batch = (total - installed).min(32);
        for _ in 0..batch {
            let candidate = plan();
            weaks.push(Arc::downgrade(&candidate));
            rig.control.install_chunk_plan(candidate).unwrap();
        }
        process_rt(&mut rig, 512);
        let _ = rig.control.drain_reports();
        installed += batch;
    }

    let snap = rig.control.snapshot();
    assert_eq!(
        snap.chunk_vault_overflows, 0,
        "eviction must absorb installs beyond the vault bound"
    );
    // Install #k evicts plan #k-64 once the vault is full: after
    // `total` installs, plans 1..=total-64 are retired and freed.
    let evicted = total - CHUNK_PLAN_VAULT_CAPACITY;
    assert!(
        weaks[0].upgrade().is_none(),
        "the oldest plan was evicted and freed off-RT"
    );
    assert!(
        weaks[evicted - 1].upgrade().is_none(),
        "every plan past the eviction watermark is gone"
    );
    assert!(
        weaks[evicted].upgrade().is_some(),
        "the first still-vaulted plan survives"
    );
    assert!(
        weaks[total - 1].upgrade().is_some(),
        "the newest plan is vaulted and active"
    );
    assert!(
        rig.param_events.load(Ordering::Relaxed) > 0,
        "the active chunk plan still delivers"
    );
}

/// AC — `ChunkPlanVaultExceeded` remains the defined rejection once
/// the retirement channel is saturated too: the vault bound and the
/// handoff bound are both finite, the active plan keeps delivering,
/// and the rejected plan is counted as a retire overflow instead of
/// being dropped on the RT thread.
#[test]
fn chunk_vault_rejects_when_retirement_channel_saturated() {
    let mut rig = build_rt_rig(64, 512);
    play_gen1_rt(&mut rig);
    process_rt(&mut rig, 512);

    let plan = || {
        chunk_plan(
            vec![segment(
                1,
                0,
                4096,
                1,
                shape(0.5, 0.5, ControlInterpolation::Step),
            )],
            64,
        )
    };
    // CHUNK_PLAN_VAULT_CAPACITY installs fill the vault; as many
    // again each evict one plan into the retirement channel. Reports
    // are never drained, so the channel stays saturated.
    let fill = 2 * CHUNK_PLAN_VAULT_CAPACITY;
    let mut installed = 0usize;
    while installed < fill {
        let batch = (fill - installed).min(32);
        for _ in 0..batch {
            rig.control.install_chunk_plan(plan()).unwrap();
        }
        process_rt(&mut rig, 512);
        installed += batch;
    }

    let rejected = plan();
    rig.control.install_chunk_plan(rejected).unwrap();
    let zeros = [0.0f32; 512];
    assert_no_alloc::assert_no_alloc(|| {
        {
            let mut slot = rig.rt.input_writer(rig.src_out, 512).expect("input bound");
            for ch in 0..2 {
                slot.data.channel_mut(ch).expect("channel")[..512].copy_from_slice(&zeros);
            }
        }
        rig.rt.process(512, &RtContext::mint()).expect("process");
    });

    let snap = rig.control.snapshot();
    assert_eq!(snap.chunk_vault_overflows, 1);
    assert!(
        rig.control
            .drain_reports()
            .iter()
            .any(|r| matches!(r, NodeReport::ChunkPlanVaultExceeded)),
        "saturated vault stays a defined rejection"
    );
    // The newest accepted plan (install #128) is still active.
    let before = rig.param_events.load(Ordering::Relaxed);
    process_rt(&mut rig, 512);
    assert!(
        rig.param_events.load(Ordering::Relaxed) > before,
        "the active chunk plan survives the rejected install"
    );
}

fn any_chunk_plan() -> Arc<ControlChunkPlan> {
    chunk_plan(
        vec![segment(
            1,
            0,
            4096,
            1,
            shape(0.5, 0.5, ControlInterpolation::Step),
        )],
        64,
    )
}

/// AC — regression for the capacity-1 eviction hazard: a vault holding
/// a single plan must never evict it. That entry is the active plan's
/// only keep-alive besides the node's `chunk_plan` slot — pre-fix,
/// `install` evicted it into the retirement channel, and once the
/// non-RT drain freed that copy the RT-side slot swap dropped the
/// plan's last ref, running its destructor on the RT thread.
#[test]
fn chunk_vault_capacity_one_never_evicts_the_active_plan() {
    let (retire_tx, mut retire_rx) = channel::<Arc<ControlChunkPlan>>(4);
    let status = Arc::new(NodeStatus::default());
    let mut vault = ChunkPlanVault::new(1, retire_tx, status);

    // `plan_a` plays the node's active-slot reference; the vault holds
    // its clone.
    let plan_a = any_chunk_plan();
    let weak_a = Arc::downgrade(&plan_a);
    assert!(vault.install(Arc::clone(&plan_a)));

    let plan_b = any_chunk_plan();
    let accepted = vault.install(Arc::clone(&plan_b));

    // The non-RT drain can win the race the moment `install` returns —
    // it frees whatever the vault retired before the node's slot swap.
    while let Ok(evicted) = retire_rx.try_pop() {
        assert!(
            !Arc::ptr_eq(&evicted, &plan_a),
            "the still-active plan must never be the eviction victim"
        );
        drop(evicted);
    }
    // The RT side finishes the apply: swapping the active slot drops
    // the outgoing plan's last ref — a real destructor inside this
    // no-alloc window aborts the test.
    assert_no_alloc::assert_no_alloc(|| drop(plan_a));
    assert!(
        !accepted,
        "a lone vault entry is the active plan's keep-alive — reject, don't evict"
    );
    assert!(
        weak_a.upgrade().is_some(),
        "the rejected install left the active plan vaulted"
    );
}

/// AC — at capacity ≥ 2 the FIFO eviction still works and still never
/// touches the newest entry: each install evicts exactly the oldest
/// vaulted plan while the just-installed plan stays retained.
#[test]
fn chunk_vault_capacity_two_evicts_oldest_keeps_newest() {
    let (retire_tx, mut retire_rx) = channel::<Arc<ControlChunkPlan>>(4);
    let status = Arc::new(NodeStatus::default());
    let mut vault = ChunkPlanVault::new(2, retire_tx, status);

    let plan_a = any_chunk_plan();
    let plan_b = any_chunk_plan();
    let plan_c = any_chunk_plan();
    let plan_d = any_chunk_plan();
    let weak_d = Arc::downgrade(&plan_d);

    assert!(vault.install(Arc::clone(&plan_a)));
    assert!(vault.install(Arc::clone(&plan_b)));
    assert!(vault.install(Arc::clone(&plan_c)), "evicts plan_a");
    assert!(vault.install(Arc::clone(&plan_d)), "evicts plan_b");

    for expected in [&plan_a, &plan_b] {
        let evicted = retire_rx.try_pop().expect("an eviction was retired");
        assert!(
            Arc::ptr_eq(&evicted, expected),
            "eviction is strictly oldest-first"
        );
        drop(evicted);
    }
    assert!(
        retire_rx.try_pop().is_err(),
        "exactly one eviction per install past the bound"
    );
    assert_eq!(vault.len(), 2);
    drop(plan_d);
    assert!(
        weak_d.upgrade().is_some(),
        "the newest install stays vaulted — it is the active plan's keep-alive"
    );
}

/// Observe the applied value at every physical sample. Each new process
/// call starts with no held value here, requiring the bridge to re-prime.
fn trace(calls: &[CallRec]) -> Vec<(usize, i64, f64)> {
    let mut out = Vec::new();
    for call in calls {
        let mut iter = call.events.iter().peekable();
        let mut held = None;
        for frame in 0..call.frames {
            while let Some(&(_, id, value)) =
                iter.next_if(|&&(offset, _, _)| usize::try_from(offset).unwrap() == frame)
            {
                assert_eq!(id, 1);
                held = Some(value);
            }
            out.push((
                out.len(),
                call.tick + i64::try_from(frame).unwrap(),
                held.expect("priming or aligned update"),
            ));
        }
        assert!(iter.next().is_none());
    }
    out
}

#[test]
fn held_samples_match_floor_grid_across_legal_calls_and_tempo_maps() {
    use ruviform_media_core::{
        BeatPosition, ClockEpochId, TempoEvent, TempoMapBuilder, TempoMapRevision,
    };
    use ruviform_plugin_core::ParamQuantization;
    for (min, max, t, bpm) in [
        (1, 12, 13, 120_000),
        (2, 4, 13, 153_000),
        (3, 6, 16, 88_000),
    ] {
        for stride in [1, 8] {
            for law in [ControlInterpolation::Linear, ControlInterpolation::Step] {
                let mut rig = build_rig(min, max);
                let mut tempo = TempoMapBuilder::new();
                tempo.add_tempo_event(TempoEvent::at(BeatPosition::from_int(0), bpm));
                let plan =
                    TransportPlanBuilder::<EventKind>::new(frame_base(), PlanGeneration::new(1))
                        .with_tempo_map(
                            Arc::new(tempo.build().unwrap()),
                            TempoMapRevision::new(u64::from(bpm)),
                        )
                        .build();
                rig.control.install_plan(Arc::new(plan), 0).unwrap();
                rig.control.request(TransportCommand::Play, 0).unwrap();
                rig.control
                    .request(TransportCommand::Seek(MediaTime::new(t, frame_base())), 0)
                    .unwrap();
                rig.control.set_clock(ClockEpochId::new(7), 1234).unwrap();
                let current = segment(1, 0, 64, 1, shape(0.0, 1.0, law));
                let audio = ControlStreamSegment {
                    domain: ControlRateDomain::AudioSample,
                    ..current
                };
                let stale = ControlStreamSegment {
                    plan_generation: PlanGeneration::new(2),
                    ..audio
                };
                let other = ControlStreamSegment {
                    domain: ControlRateDomain::DeclaredControlTick,
                    ..current
                };
                let enumerated = ControlStreamSegment {
                    shape: ControlShape {
                        quantization: Some(ParamQuantization::Enumerated),
                        ..current.shape
                    },
                    ..current
                };
                rig.control
                    .install_chunk_plan(chunk_plan(
                        vec![current, stale, audio, other, enumerated],
                        stride,
                    ))
                    .unwrap();
                process(&mut rig, 12);
                let calls = rig.calls.lock().unwrap();
                let n = u64::try_from(calls.len()).unwrap();
                assert_eq!(n, 12 / u64::from(max));
                let mut expected = vec![];
                for physical in 0..12 {
                    let tick = t + i64::try_from(physical).unwrap();
                    let step = i64::from(stride);
                    let grid = tick.div_euclid(step) * step;
                    let value = if law == ControlInterpolation::Step {
                        0.0
                    } else {
                        f64::from(i32::try_from(grid).unwrap()) / 64.0
                    };
                    expected.push((physical, tick, value));
                }
                assert_eq!(trace(&calls), expected);
                if max == 12 && stride == 8 && law == ControlInterpolation::Linear {
                    assert_eq!(
                        calls[0].events,
                        [(0, 1, 0.125), (3, 1, 0.25), (11, 1, 0.375)]
                    );
                }
                let snap = rig.control.snapshot();
                assert_eq!(snap.chunk_calls, n);
                assert_eq!(snap.chunk_stale_segments, n);
                assert_eq!(snap.chunk_unsupported_domain_segments, 2 * n);
                assert_eq!(snap.chunk_unmaterializable_segments, n);
                assert_eq!(snap.chunk_calls_rejected, 0);
                assert_eq!(snap.stale_epoch_controls, 1);
            }
        }
    }
}

#[test]
fn looping_reuses_transport_ticks_not_callback_indices() {
    use ruviform_media_core::{MediaDuration, MediaRange};
    for min in [1, 7] {
        let mut rig = build_rig(min, 12);
        play_gen1(&mut rig);
        rig.control
            .request(
                TransportCommand::SetLoop(MediaRange::new(
                    MediaTime::new(0, frame_base()),
                    MediaDuration::new(6, frame_base()),
                )),
                0,
            )
            .unwrap();
        rig.control
            .install_chunk_plan(chunk_plan(
                vec![segment(
                    1,
                    0,
                    64,
                    1,
                    shape(0.0, 1.0, ControlInterpolation::Linear),
                )],
                1,
            ))
            .unwrap();
        process(&mut rig, 12);
        let calls = rig.calls.lock().unwrap();
        if min == 1 {
            let expected: Vec<_> = (0..12)
                .map(|index| {
                    let tick = i32::try_from(index % 6).unwrap();
                    (index, i64::from(tick), f64::from(tick) / 64.0)
                })
                .collect();
            assert_eq!(trace(&calls), expected);
            assert_eq!(rig.control.snapshot().chunk_calls, 2);
        } else {
            assert!(calls.is_empty());
            assert!(
                rig.control
                    .drain_reports()
                    .iter()
                    .any(|r| matches!(r, NodeReport::UndeliverableSpan { .. }))
            );
        }
    }
}

mod strict_audio_rate {
    use super::*;
    use ruviform_audio_plugin_bridge::{
        AudioRateAdmission, AudioRateError, CapabilityLevel, ControlDeliveryCapability,
        ControlDeliveryRejection, ControlResourceBudget, DomainSupport, RateBudget,
        replay_control_chunks_offline,
    };
    use ruviform_media_core::ScheduleCorrelationToken;
    use ruviform_plugin_core::{ControlDeliveryClass, ParamFlags, ParamWriteRejection};

    fn capable() -> ControlDeliveryCapability {
        let domain = ControlRateDomain::TransportFrame;
        ControlDeliveryCapability {
            audio_rate_delivery: CapabilityLevel::Verified,
            frame_accurate_events: CapabilityLevel::Verified,
            frame_base: Some(frame_base()),
            supported_domains: DomainSupport::single(domain),
            max_rate: Some(RateBudget {
                domain,
                updates_per_second: 48_000,
            }),
            latency_frames: Some(128),
            precision: ControlDeliveryClass::AudioRateStream,
            resource_budget: ControlResourceBudget {
                max_streams_per_block: 1,
                max_values_per_block: 66,
            },
        }
    }

    fn admission(capability: &ControlDeliveryCapability) -> AudioRateAdmission<'_> {
        AudioRateAdmission {
            mode: ruviform_audio_plugin_bridge::AudioRateMode::WireOnly,
            capability,
            params: &PARAMS,
            generation: PlanGeneration::new(1),
            max_latency_frames: 128,
            other_events: 1,
            correlation: ScheduleCorrelationToken::new(2),
        }
    }

    fn ramp() -> ControlStreamSegment {
        segment(
            1,
            0,
            4096,
            1,
            shape(0.25, 0.75, ControlInterpolation::Linear),
        )
    }

    #[test]
    fn queue_acceptance_is_not_activation_or_pcm() {
        let cap = capable();
        let mut rig = build_rt_rig(1, 64);
        play_gen1_rt(&mut rig);
        let plan = chunk_plan(vec![ramp()], 1);
        assert_eq!(
            rig.control.install_audio_rate_plan(plan, admission(&cap)),
            Ok(cap.resource_budget)
        );
        assert!(rig.control.drain_reports().is_empty());
        feed(&mut rig.rt, rig.src_out, 64);
        assert_no_alloc::assert_no_alloc(|| rig.rt.process(64, &RtContext::mint())).unwrap();
        let batch = rig.control.drain_reports_with_loss();
        assert_eq!(batch.report_overflows_after, 0);
        assert!(
            batch
                .reports
                .iter()
                .any(|r| matches!(r, NodeReport::AudioRateActivation {
            correlation, generation, at, installed:true,
        } if correlation.get()==2 && *generation==PlanGeneration::new(1) && at.frame()==0))
        );
        assert_eq!(rig.param_events.load(Ordering::Relaxed), 64);
        assert_eq!(rig.control.snapshot().chunk_calls, 1);
    }

    #[test]
    fn rejects_incomplete_or_over_budget_requests_without_touching_queue() {
        let mut rig = build_rt_rig(1, 64);
        let cap = capable();
        let plan = chunk_plan(vec![ramp()], 1);
        let mut submit = |req| rig.control.install_audio_rate_plan(Arc::clone(&plan), req);
        let mut one_more = admission(&cap);
        one_more.other_events += 1;
        assert_eq!(
            submit(one_more),
            Err(AudioRateError::Capability(
                ControlDeliveryRejection::BudgetExceeded
            ))
        );
        one_more.other_events = u32::MAX;
        assert_eq!(submit(one_more), Err(AudioRateError::WireCapacity));
        let mut req = admission(&cap);
        req.generation = PlanGeneration::new(2);
        assert!(matches!(submit(req),Err(AudioRateError::Unresolved(s)) if s.stale_segments==1));
        let mut req = admission(&cap);
        req.params = &[];
        assert_eq!(submit(req), Err(AudioRateError::Target(ParamId(1))));
        let mut req = admission(&cap);
        let mut read_only = PARAMS;
        read_only[0].flags = ParamFlags::READONLY;
        req.params = &read_only;
        assert_eq!(
            submit(req),
            Err(AudioRateError::Write(
                ParamId(1),
                ParamWriteRejection::ReadOnly
            ))
        );
        let mut slow = cap;
        slow.max_rate.as_mut().unwrap().updates_per_second -= 1;
        assert_eq!(
            submit(admission(&slow)),
            Err(AudioRateError::Capability(
                ControlDeliveryRejection::RateUnsupported
            ))
        );
        let mut late = cap;
        late.latency_frames = None;
        assert_eq!(
            submit(admission(&late)),
            Err(AudioRateError::Capability(
                ControlDeliveryRejection::LatencyUnsupported
            ))
        );
        let mut unknown = cap;
        unknown.frame_base = None;
        assert_eq!(
            submit(admission(&unknown)),
            Err(AudioRateError::InvalidWindow)
        );
        let mut declared = cap;
        declared.audio_rate_delivery = CapabilityLevel::Declared;
        assert_eq!(
            submit(admission(&declared)),
            Err(AudioRateError::Write(
                ParamId(1),
                ParamWriteRejection::UnsupportedPrecision
            ))
        );
        assert!(matches!(
            rig.control
                .install_audio_rate_plan(chunk_plan(vec![ramp()], 8), admission(&cap)),
            Err(AudioRateError::Capability(
                ControlDeliveryRejection::PrecisionUnsupported { .. }
            ))
        ));
        process_rt(&mut rig, 64);
        assert_eq!(rig.control.snapshot().chunk_calls, 0);
        assert!(rig.control.drain_reports().is_empty());
    }

    #[test]
    fn realtime_profile_is_admitted_only_at_the_observed_geometry_and_limits() {
        use ruviform_audio_plugin_bridge::{AudioRateMode, AudioRateObservation};
        let cap = capable();
        let mut rig = build_rt_rig(1, 64);
        let valid = AudioRateObservation {
            sample_rate: 48_000,
            frames: 64,
            latency_frames: 128,
            verified_calls: 64,
            workload: cap.resource_budget,
            had_failures: false,
            peak_callback_ns: 1_333_333,
            peak_resident_bytes: 8_000_000,
        };
        let mut submit = |observation| {
            let mut req = admission(&cap);
            req.mode = AudioRateMode::Measured {
                observation,
                max_resident_bytes: 8_000_000,
            };
            rig.control
                .install_audio_rate_plan(chunk_plan(vec![ramp()], 1), req)
        };
        for invalid in [
            AudioRateObservation {
                frames: 65,
                ..valid
            },
            AudioRateObservation {
                sample_rate: 44_100,
                ..valid
            },
            AudioRateObservation {
                latency_frames: 512,
                ..valid
            },
            AudioRateObservation {
                verified_calls: 0,
                ..valid
            },
            AudioRateObservation {
                had_failures: true,
                ..valid
            },
            AudioRateObservation {
                workload: ControlResourceBudget::default(),
                ..valid
            },
            AudioRateObservation {
                peak_callback_ns: 0,
                ..valid
            },
            AudioRateObservation {
                peak_callback_ns: 1_333_334,
                ..valid
            },
            AudioRateObservation {
                peak_callback_ns: u64::MAX,
                ..valid
            },
            AudioRateObservation {
                peak_resident_bytes: 0,
                ..valid
            },
            AudioRateObservation {
                peak_resident_bytes: 8_000_001,
                ..valid
            },
        ] {
            assert_eq!(submit(invalid), Err(AudioRateError::UnverifiedProfile));
        }
        assert_eq!(submit(valid), Ok(cap.resource_budget));
    }

    #[test]
    fn offline_rejection_is_atomic() {
        let good = ramp();
        let bad = ControlStreamSegment {
            plan_generation: PlanGeneration::new(2),
            ..good
        };
        let plan = chunk_plan(vec![good, bad], 1);
        let replay = |start, frames| {
            replay_control_chunks_offline(&plan, start, frames, PlanGeneration::new(1))
        };
        let start = MediaTime::new(4, frame_base());
        assert!(
            matches!(replay(start,511), Err(AudioRateError::Unresolved(s)) if s.resolved==1 && s.stale_segments==1)
        );
        assert_eq!(
            replay(start, 512).unwrap_err(),
            AudioRateError::WireCapacity
        );
        assert_eq!(replay(start, 0).unwrap_err(), AudioRateError::InvalidWindow);
        assert_eq!(
            replay(MediaTime::new(i64::MAX, frame_base()), 1).unwrap_err(),
            AudioRateError::InvalidWindow
        );
        assert_eq!(
            replay(MediaTime::new(4, TimeBase::sample_rate(44_100).unwrap()), 1).unwrap_err(),
            AudioRateError::InvalidWindow
        );
    }
}
