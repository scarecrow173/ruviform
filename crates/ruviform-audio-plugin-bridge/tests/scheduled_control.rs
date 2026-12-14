//! rf#1200 evidence — absolute-due atomic scheduled control groups,
//! fail-closed late rejection, caller correlation tokens, and the RT
//! no-allocation contract through the real bridge graph path.

use std::sync::{Arc, Mutex};

#[cfg(debug_assertions)]
#[global_allocator]
static ALLOC: assert_no_alloc::AllocDisabler = assert_no_alloc::AllocDisabler;

use ruviform_audio::typed::{Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphRuntime};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, NodeReport, ParamTargetTable, PluginNodeFactory, ScheduledControlError,
    ScheduledControlGroup, ScheduledControlRejectionKind, TargetId, attach,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeKind, PortDef, PortFormat, PortId, PortRef, Validator,
};
use ruviform_media_core::{
    ApplyStatus, ClockEpochId, DeliveryPolicy, EngineFrame, MediaTime, PlanGeneration,
    ScheduleBudget, ScheduleCorrelationToken, TimeBase, TransportCommand, TransportPlanBuilder,
    TransportStatus,
};
use ruviform_plugin_core::{
    BufferView, BufferViewMut, BusDescriptor, BusDirection, BusRole, CapabilityGeneration,
    ErasedPlugin, EventKind, EventList, ParamEvent, ParamFlags, ParamId, ParamInfo, ParamInfoOwned,
    ParamValue, ParameterGenerationTracker, ParameterInvalidationReason, Plugin, PluginDescriptor,
    PluginFactory, PluginProcessor, PrepareError, ProcessConfig, ProcessContext, ProcessResult,
    TransportInfo, erase_sendable,
};
use ruviform_plugin_host::{EndpointBounds, HostCommand, HostReply, PluginHost};
use ruviform_rt::RtContext;

const DESCRIPTOR: PluginDescriptor = PluginDescriptor {
    id: "org.ruviform.test.frame-base",
    name: "Frame Base Recorder",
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
    flags: ParamFlags::AUTOMATABLE,
}];

fn base_48k() -> TimeBase {
    TimeBase::sample_rate(48_000).unwrap()
}

/// One physical `process` call: `(offset, param, value)` triples as
/// the plugin saw them.
#[derive(Debug)]
struct CallRec {
    events: Vec<(u32, u32, f64)>,
    transport: Option<TransportInfo>,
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
        _inputs: &[I],
        _outputs: &mut [O],
        events: EventList<'_>,
        transport: Option<TransportInfo>,
        _context: &mut ProcessContext,
    ) -> ProcessResult
    where
        I: BufferView,
        O: BufferViewMut,
    {
        let mut seen = [(0u32, 0u32, 0.0f64); 16];
        let mut len = 0usize;
        for event in events.iter() {
            if let EventKind::ParamValue(pe) = event.kind()
                && len < seen.len()
            {
                seen[len] = (event.frame_offset(), pe.param_id.0, pe.value.get());
                len += 1;
            }
        }
        let events = if len == 0 {
            Vec::new()
        } else {
            seen[..len].to_vec()
        };
        self.calls
            .lock()
            .unwrap()
            .push(CallRec { events, transport });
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

fn fmt() -> AudioFormat {
    AudioFormat {
        sample_rate: SampleRate::new(48_000).unwrap(),
        layout: ChannelLayout::Stereo,
        sample_format: SampleFormat::F32,
    }
}

/// Drives a `RecPlugin` fixture to `Processing` and attaches with
/// `frame_base` — no graph wiring, for accessor-level assertions.
fn attach_only(
    frame_base: TimeBase,
    min_frames: u32,
    max_frames: u32,
) -> (
    PluginHost,
    ruviform_audio_plugin_bridge::Attached,
    Arc<Mutex<Vec<CallRec>>>,
) {
    let calls = Arc::new(Mutex::new(Vec::with_capacity(64)));
    let mut host = PluginHost::new();
    host.register_factory(Box::new(RecFactory {
        calls: Arc::clone(&calls),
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
            frame_base,
            policy: DeliveryPolicy::Exact,
            budget: ScheduleBudget::new(64, 256, 80, 4096),
            input: None,
        },
    )
    .expect("attach");
    (host, attached, calls)
}

struct Rig {
    _host: PluginHost,
    _runtime: GraphRuntime,
    rt: ruviform_audio::typed::RtRuntime,
    control: ruviform_audio_plugin_bridge::PluginNodeControl,
    node: ruviform_graph::NodeId,
    calls: Arc<Mutex<Vec<CallRec>>>,
    src_out: PortId,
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

/// Full graph rig: `Source → plugin → Sink` compiled into an
/// `RtRuntime`, for process-level delivery assertions.
fn build_rig(min_frames: u32, max_frames: u32) -> Rig {
    let (host, attached, calls) = attach_only(base_48k(), min_frames, max_frames);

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
    factory.insert(proc, attached.node);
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
    Rig {
        _host: host,
        _runtime: runtime,
        rt,
        control: attached.control,
        node: proc,
        calls,
        src_out: sp[0],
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

fn at(frame: u64) -> EngineFrame {
    EngineFrame::new(ClockEpochId::new(0), frame)
}

fn tok(value: u64) -> ScheduleCorrelationToken {
    ScheduleCorrelationToken::new(value)
}

fn empty_plan(generation: u64) -> Arc<ruviform_media_core::TransportPlan<EventKind>> {
    Arc::new(
        TransportPlanBuilder::<EventKind>::new(base_48k(), PlanGeneration::new(generation)).build(),
    )
}

fn pe(id: u32, value: f64) -> EventKind {
    EventKind::ParamValue(ParamEvent {
        param_id: ParamId(id),
        value: ParamValue::new(value).unwrap(),
    })
}

fn plan_with_events(
    generation: u64,
    events: &[(i64, u32, f64)],
) -> Arc<ruviform_media_core::TransportPlan<EventKind>> {
    let mut builder =
        TransportPlanBuilder::<EventKind>::new(base_48k(), PlanGeneration::new(generation));
    for (sequence, (position, param, value)) in events.iter().enumerate() {
        builder
            .event(
                MediaTime::new(*position, base_48k()),
                u64::try_from(sequence).unwrap(),
                pe(*param, *value),
            )
            .unwrap();
    }
    Arc::new(builder.build())
}

fn process(rig: &mut Rig, frames: usize) {
    feed(&mut rig.rt, rig.src_out, frames);
    rig.rt.process(frames, &RtContext::mint()).expect("process");
}

fn capability_token_with_advances(
    rig: &Rig,
    advances: u32,
) -> ruviform_audio_plugin_bridge::ParamWriteToken {
    let rows = || {
        vec![ParamInfoOwned {
            id: ParamId(1),
            name: "Gain".to_owned(),
            unit: String::new(),
            min_value: 0.0,
            max_value: 1.0,
            default_value: 0.0,
            flags: ParamFlags::AUTOMATABLE,
            quantization: None,
        }]
    };
    let mut tracker = ParameterGenerationTracker::new();
    tracker.publish(rows()).unwrap();
    for _ in 0..advances {
        tracker.invalidate_structural(ParameterInvalidationReason::StructuralChange);
        tracker.publish(rows()).unwrap();
    }
    let mut table = ParamTargetTable::new();
    table
        .sync_parameter_status(rig.node, tracker.status().clone(), &rig.control)
        .unwrap();
    table
        .bind_with_capability(TargetId(1), rig.node, ParamId(1))
        .unwrap()
}

fn capability_token(rig: &Rig) -> ruviform_audio_plugin_bridge::ParamWriteToken {
    capability_token_with_advances(rig, 0)
}

fn applied_tokens(reports: &[NodeReport]) -> Vec<u64> {
    reports
        .iter()
        .filter_map(|report| match report {
            NodeReport::Receipt(receipt) if receipt.status == ApplyStatus::Applied => {
                receipt.correlation.map(ScheduleCorrelationToken::get)
            }
            _ => None,
        })
        .collect()
}

fn assert_terminal_group_rejections(
    reports: &[NodeReport],
    len: usize,
    failed_item: usize,
    cause: ScheduledControlRejectionKind,
    token_base: u64,
    context: &str,
) {
    let rejections: Vec<_> = reports
        .iter()
        .filter_map(|r| match r {
            NodeReport::ScheduledControlRejected {
                item,
                kind,
                correlation,
                apply_at,
                ..
            } => Some((*item, *kind, *correlation, *apply_at)),
            _ => None,
        })
        .collect();
    assert_eq!(
        rejections.len(),
        len,
        "{context}: every group item must receive one terminal typed report: {reports:?}"
    );
    for (item_index, &(item, kind, correlation, _)) in rejections.iter().enumerate() {
        assert_eq!(item, item_index, "{context}: reports keep enqueue order");
        let expected = if item_index == failed_item {
            cause
        } else {
            ScheduledControlRejectionKind::GroupAborted { failed_item }
        };
        assert_eq!(kind, expected, "{context}: typed rejection mismatch");
        assert_eq!(
            correlation,
            tok(token_base + u64::try_from(item_index).unwrap()),
            "{context}: every terminal report must echo its caller token"
        );
    }
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, NodeReport::ScheduledControlAccepted { .. })),
        "{context}: rejected group must not produce acceptance evidence"
    );
    assert!(
        !reports.iter().any(|r| matches!(r, NodeReport::Receipt(_))),
        "{context}: rejected group must not produce partial scheduler receipts: {reports:?}"
    );
}

fn assert_stamped_probe_commits(
    rig: &mut Rig,
    plan: Arc<ruviform_media_core::TransportPlan<EventKind>>,
    capability_generation: CapabilityGeneration,
    context: &str,
) {
    let generation = plan.generation;
    rig.control
        .install_plan_stamped(plan, 0, capability_generation)
        .expect("probe install must enqueue");
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, NodeReport::ParamStampConflict)),
        "{context}: valid prefix stamp must not remain committed: {reports:?}"
    );
    assert!(
        reports.iter().any(|r| matches!(
            r,
            NodeReport::Receipt(receipt)
                if receipt.status == ApplyStatus::Applied
                    && receipt.plan_generation == generation
        )),
        "{context}: probe install must apply when the prefix stamp was rolled back: {reports:?}"
    );
}

fn assert_vault_accepts_additional(
    rig: &mut Rig,
    additional_installs: usize,
    generation_start: u64,
    context: &str,
) {
    for index in 0..additional_installs {
        let generation = generation_start + u64::try_from(index).unwrap();
        rig.control
            .install_plan(empty_plan(generation), 20_000)
            .expect("vault probe install must enqueue");
    }
    process(rig, 128);
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert!(
        !reports
            .iter()
            .any(|r| matches!(r, NodeReport::VaultExceeded)),
        "{context}: valid prefix vault slots must not remain committed: {reports:?}"
    );
    let pending = reports
        .iter()
        .filter(
            |r| matches!(r, NodeReport::Receipt(receipt) if receipt.status == ApplyStatus::Pending),
        )
        .count();
    assert_eq!(
        pending, additional_installs,
        "{context}: every vault-capacity probe must reach scheduler pending"
    );
}

fn fill_vault_with_applied_plans(rig: &mut Rig, total: usize, generation_start: u64) {
    let mut installed = 0usize;
    while installed < total {
        let batch = (total - installed).min(32);
        for index in 0..batch {
            let generation = generation_start + u64::try_from(installed + index).unwrap();
            rig.control
                .install_plan(empty_plan(generation), 0)
                .expect("vault fill install must enqueue");
        }
        process(rig, 128);
        let reports = rig.control.drain_reports();
        let applied = reports
            .iter()
            .filter(|r| matches!(r, NodeReport::Receipt(receipt) if receipt.status == ApplyStatus::Applied))
            .count();
        assert_eq!(
            applied, batch,
            "vault setup installs must apply and leave scheduler pending empty: {reports:?}"
        );
        installed += batch;
    }
}

fn fill_scheduler_pending(rig: &mut Rig, total: usize) {
    let mut remaining = total;
    while remaining > 0 {
        let batch = remaining.min(32);
        for _ in 0..batch {
            rig.control
                .request(TransportCommand::Play, 20_000)
                .expect("pending fill control must enqueue");
        }
        process(rig, 128);
        remaining -= batch;
    }
    let reports = rig.control.drain_reports();
    let pending = reports
        .iter()
        .filter(
            |r| matches!(r, NodeReport::Receipt(receipt) if receipt.status == ApplyStatus::Pending),
        )
        .count();
    assert_eq!(
        pending, total,
        "test setup must fill scheduler pending budget exactly: {reports:?}"
    );
}

#[test]
fn scheduled_mixed_group_drains_fifo_in_one_callback() {
    let mut rig = build_rig(64, 128);
    let write = capability_token(&rig);
    let plan = empty_plan(11);
    let stamped = empty_plan(12);
    let mut group = ScheduledControlGroup::new();
    group
        .push_transport(TransportCommand::Play, at(0), tok(101))
        .unwrap();
    group.push_install_plan(plan, at(0), tok(102)).unwrap();
    group
        .push_install_plan_stamped(stamped, at(0), write.capability_generation(), tok(103))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();

    process(&mut rig, 128);
    let reports = rig.control.drain_reports();
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, NodeReport::ScheduledControlAccepted { group: 1 })),
        "mixed group must be accepted as one control message: {reports:?}"
    );
    assert_eq!(
        applied_tokens(&reports),
        vec![101, 102, 103],
        "same-frame mixed items must apply in caller enqueue FIFO order"
    );
}

#[test]
fn scheduled_group_larger_than_ctrl_drain_max_commits_in_one_callback() {
    let mut rig = build_rig(64, 128);
    let mut group = ScheduledControlGroup::new();
    let mut plans = Vec::new();
    for index in 0..33u64 {
        let plan = empty_plan(200 + index);
        group
            .push_install_plan(Arc::clone(&plan), at(0), tok(200 + index))
            .unwrap();
        plans.push(plan);
    }
    rig.control.schedule_control_group(group).unwrap();

    process(&mut rig, 128);
    let reports = rig.control.drain_reports();
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, NodeReport::ScheduledControlAccepted { .. })),
        "33 items in one group must not be split by the 32-message control drain cap"
    );
    let tokens = applied_tokens(&reports);
    assert_eq!(
        tokens.len(),
        33,
        "every group item must be staged in one callback"
    );
    assert_eq!(tokens, (200..233).collect::<Vec<_>>());
}

#[test]
fn scheduled_group_apply_in_past_rejects_whole_group() {
    let mut rig = build_rig(64, 128);
    let baseline_plan = plan_with_events(300, &[(64, 1, 0.5), (140, 1, 0.9)]);
    rig.control.install_plan(baseline_plan, 0).unwrap();
    rig.control.request(TransportCommand::Play, 0).unwrap();
    process(&mut rig, 128);
    let _ = rig.control.drain_reports();
    let (baseline_status, baseline_position, baseline_events) = {
        let calls = rig.calls.lock().unwrap();
        let first = calls
            .first()
            .expect("baseline callback must reach the plugin");
        let transport = first.transport.expect("baseline transport snapshot");
        (
            transport.status(),
            transport.position(),
            first.events.clone(),
        )
    };
    assert_eq!(baseline_status, TransportStatus::Playing);
    assert_eq!(baseline_position, MediaTime::new(0, base_48k()));
    assert_eq!(
        baseline_events,
        vec![(64, 1, 0.5)],
        "baseline live plan must deliver before the late group"
    );
    rig.calls.lock().unwrap().clear();

    let mut group = ScheduledControlGroup::new();
    group
        .push_transport(TransportCommand::Pause, at(0), tok(301))
        .unwrap();
    group
        .push_install_plan(empty_plan(301), at(0), tok(302))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(&mut rig, 128);

    let reports = rig.control.drain_reports();
    let rejections: Vec<_> = reports
        .iter()
        .filter_map(|r| match r {
            NodeReport::ScheduledControlRejected {
                item,
                kind,
                correlation,
                apply_at,
                ..
            } => Some((*item, *kind, *correlation, *apply_at)),
            _ => None,
        })
        .collect();
    assert_eq!(rejections.len(), 2, "every item needs terminal correlation");
    assert!(matches!(
        rejections[0].1,
        ScheduledControlRejectionKind::ApplyInPast { .. }
    ));
    assert_eq!(
        rejections[1].1,
        ScheduledControlRejectionKind::GroupAborted { failed_item: 0 }
    );
    assert_eq!(rejections[0].2, tok(301));
    assert_eq!(rejections[1].2, tok(302));
    assert!(rejections.iter().all(|r| r.3 == at(0)));
    assert!(
        !reports.iter().any(|r| matches!(r, NodeReport::Receipt(_))),
        "rejected group must not produce scheduler apply success or partial receipts: {reports:?}"
    );
    let calls = rig.calls.lock().unwrap();
    assert_eq!(calls.len(), 1, "one legal physical callback must still run");
    let after_transport = calls[0].transport.expect("post-rejection transport");
    assert_eq!(
        after_transport.status(),
        baseline_status,
        "late rejection must not apply the queued Pause command"
    );
    assert_eq!(
        after_transport.position(),
        MediaTime::new(128, base_48k()),
        "transport position may advance only by the unaffected live transport"
    );
    assert_eq!(
        calls[0].events,
        vec![(12, 1, 0.9)],
        "the pre-existing live plan must keep delivering; the rejected replacement plan must not"
    );
}

#[test]
#[expect(clippy::too_many_lines)]
fn scheduled_group_failures_have_no_partial_effects() {
    #[derive(Copy, Clone)]
    enum FailureCase {
        Full,
        TooLarge,
        FrameBaseMismatch,
        VaultExceeded,
        CapabilityStale,
    }

    let rows = [
        ("control queue full", FailureCase::Full),
        ("group too large", FailureCase::TooLarge),
        ("foreign frame base", FailureCase::FrameBaseMismatch),
        ("vault capacity", FailureCase::VaultExceeded),
        ("stale capability", FailureCase::CapabilityStale),
    ];

    for (name, case) in rows {
        let mut rig = build_rig(64, 128);
        match case {
            FailureCase::TooLarge => {
                let mut group = ScheduledControlGroup::new();
                for index in 0..64u64 {
                    group
                        .push_transport(TransportCommand::Play, at(0), tok(400 + index))
                        .unwrap();
                }
                assert!(
                    matches!(
                        group.push_transport(TransportCommand::Play, at(0), tok(499)),
                        Err(ScheduledControlError::TooLarge { len: 65, max: 64 })
                    ),
                    "{name}: oversized item must fail before insertion"
                );
                assert_eq!(
                    group.len(),
                    64,
                    "{name}: failed push must not mutate the group"
                );
            }
            FailureCase::FrameBaseMismatch => {
                let foreign = TimeBase::new(1, 96_000).unwrap();
                let foreign_plan = Arc::new(
                    TransportPlanBuilder::<EventKind>::new(foreign, PlanGeneration::new(401))
                        .build(),
                );
                let mut group = ScheduledControlGroup::new();
                group
                    .push_install_plan(foreign_plan, at(0), tok(401))
                    .unwrap();
                assert!(
                    matches!(
                        rig.control.schedule_control_group(group),
                        Err(ScheduledControlError::FrameBaseMismatch { item: 0, .. })
                    ),
                    "{name}: foreign-base plan must fail before enqueue"
                );
                process(&mut rig, 128);
                assert!(
                    rig.control.drain_reports().is_empty(),
                    "{name}: enqueue-side rejection must leave no queued or reported effect"
                );
            }
            FailureCase::Full => {
                while rig.control.request(TransportCommand::Play, 0).is_ok() {}
                let mut group = ScheduledControlGroup::new();
                group
                    .push_transport(TransportCommand::Play, at(0), tok(402))
                    .unwrap();
                assert_eq!(
                    rig.control.schedule_control_group(group),
                    Err(ScheduledControlError::Full),
                    "{name}: a full control queue must reject the whole group before enqueue"
                );
            }
            FailureCase::VaultExceeded => {
                rig.control.install_plan(empty_plan(500), 0).unwrap();
                process(&mut rig, 128);
                let _ = rig.control.drain_reports();
                let mut group = ScheduledControlGroup::new();
                let mut plans = Vec::new();
                for index in 0..64u64 {
                    let plan = empty_plan(510 + index);
                    group
                        .push_install_plan(Arc::clone(&plan), at(128), tok(510 + index))
                        .unwrap();
                    plans.push(plan);
                }
                rig.control.schedule_control_group(group).unwrap();
                process(&mut rig, 128);
                let reports = rig.control.drain_reports();
                assert!(
                    reports.iter().any(|r| matches!(
                        r,
                        NodeReport::ScheduledControlRejected {
                            kind: ScheduledControlRejectionKind::VaultExceeded,
                            ..
                        }
                    )),
                    "{name}: vault failure must be typed: {reports:?}"
                );
                assert_eq!(
                    applied_tokens(&reports),
                    Vec::<u64>::new(),
                    "{name}: no valid prefix may be partially applied"
                );
            }
            FailureCase::CapabilityStale => {
                let write = capability_token(&rig);
                rig.control
                    .invalidate_parameter_capability(write.capability_generation());
                let mut group = ScheduledControlGroup::new();
                group
                    .push_install_plan_stamped(
                        empty_plan(601),
                        at(0),
                        write.capability_generation(),
                        tok(601),
                    )
                    .unwrap();
                rig.control.schedule_control_group(group).unwrap();
                process(&mut rig, 128);
                let reports = rig.control.drain_reports();
                assert!(
                    reports.iter().any(|r| matches!(
                        r,
                        NodeReport::ScheduledControlRejected {
                            kind: ScheduledControlRejectionKind::CapabilityStale,
                            ..
                        }
                    )),
                    "{name}: capability failure must be typed: {reports:?}"
                );
                assert_eq!(
                    applied_tokens(&reports),
                    Vec::<u64>::new(),
                    "{name}: no valid prefix may be partially applied"
                );
            }
        }
    }
}

fn scheduler_pending_full_row(rig: &mut Rig) {
    fill_scheduler_pending(rig, 80);
    let write = capability_token(rig);
    let probe = empty_plan(811);
    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan_stamped(
            Arc::clone(&probe),
            at(20_000),
            write.capability_generation(),
            tok(810),
        )
        .unwrap();
    group
        .push_transport(TransportCommand::Play, at(20_000), tok(811))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert_terminal_group_rejections(
        &reports,
        2,
        0,
        ScheduledControlRejectionKind::Full,
        810,
        "scheduler pending full",
    );

    rig.control.device_restart(0).unwrap();
    process(rig, 128);
    let _ = rig.control.drain_reports();
    assert_stamped_probe_commits(
        rig,
        probe,
        write.capability_generation(),
        "scheduler pending full",
    );
    assert_vault_accepts_additional(rig, 63, 900, "scheduler pending full");
}

fn vault_exceeded_row(rig: &mut Rig) {
    fill_vault_with_applied_plans(rig, 63, 700);
    let write = capability_token(rig);
    let probe = empty_plan(800);
    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan_stamped(
            Arc::clone(&probe),
            at(20_000),
            write.capability_generation(),
            tok(800),
        )
        .unwrap();
    group
        .push_install_plan(empty_plan(801), at(20_000), tok(801))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert_terminal_group_rejections(
        &reports,
        2,
        1,
        ScheduledControlRejectionKind::VaultExceeded,
        800,
        "vault exceeded",
    );
    assert_stamped_probe_commits(rig, probe, write.capability_generation(), "vault exceeded");
}

fn capability_stale_row(rig: &mut Rig) {
    let stale_write = capability_token(rig);
    rig.control
        .invalidate_parameter_capability(stale_write.capability_generation());
    let valid_write = capability_token_with_advances(rig, 1);
    let probe = empty_plan(830);
    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan_stamped(
            Arc::clone(&probe),
            at(20_000),
            valid_write.capability_generation(),
            tok(830),
        )
        .unwrap();
    group
        .push_install_plan_stamped(
            empty_plan(831),
            at(20_000),
            stale_write.capability_generation(),
            tok(831),
        )
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert_terminal_group_rejections(
        &reports,
        2,
        1,
        ScheduledControlRejectionKind::CapabilityStale,
        830,
        "capability stale",
    );
    assert_stamped_probe_commits(
        rig,
        probe,
        valid_write.capability_generation(),
        "capability stale",
    );
    assert_vault_accepts_additional(rig, 63, 900, "capability stale");
}

fn param_stamp_conflict_row(rig: &mut Rig) {
    let write = capability_token(rig);
    rig.control
        .install_plan_stamped(empty_plan(850), 0, write.capability_generation())
        .unwrap();
    process(rig, 128);
    let _ = rig.control.drain_reports();
    let probe = empty_plan(851);
    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan_stamped(
            Arc::clone(&probe),
            at(20_000),
            write.capability_generation(),
            tok(851),
        )
        .unwrap();
    group
        .push_install_plan_stamped(
            empty_plan(850),
            at(20_000),
            write.capability_generation(),
            tok(852),
        )
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(rig, 128);
    let reports = rig.control.drain_reports();
    assert_terminal_group_rejections(
        &reports,
        2,
        1,
        ScheduledControlRejectionKind::ParamStampConflict,
        851,
        "param stamp conflict",
    );
    assert_stamped_probe_commits(
        rig,
        probe,
        write.capability_generation(),
        "param stamp conflict",
    );
    assert_vault_accepts_additional(rig, 62, 900, "param stamp conflict");
}

#[test]
fn scheduled_group_rt_failure_rows_have_no_partial_commit() {
    type RtFailureRow = (&'static str, fn(&mut Rig));
    let rows: [RtFailureRow; 4] = [
        ("scheduler pending full", scheduler_pending_full_row),
        ("vault exceeded", vault_exceeded_row),
        ("capability stale", capability_stale_row),
        ("param stamp conflict", param_stamp_conflict_row),
    ];
    for (_name, row) in rows {
        let mut rig = build_rig(64, 128);
        row(&mut rig);
    }
}

#[test]
fn scheduled_group_vault_exceeded_rejects_without_partial_install() {
    let mut rig = build_rig(64, 128);
    rig.control.install_plan(empty_plan(500), 0).unwrap();
    process(&mut rig, 128);
    let _ = rig.control.drain_reports();

    let mut group = ScheduledControlGroup::new();
    let mut plans = Vec::new();
    for index in 0..64u64 {
        let plan = empty_plan(510 + index);
        group
            .push_install_plan(Arc::clone(&plan), at(128), tok(510 + index))
            .unwrap();
        plans.push(plan);
    }
    rig.control.schedule_control_group(group).unwrap();
    process(&mut rig, 128);

    let reports = rig.control.drain_reports();
    let root = reports.iter().any(|r| {
        matches!(
            r,
            NodeReport::ScheduledControlRejected {
                item: 63,
                kind: ScheduledControlRejectionKind::VaultExceeded,
                ..
            }
        )
    });
    assert!(
        root,
        "the item crossing vault capacity must carry VaultExceeded: {reports:?}"
    );
    assert_eq!(
        reports
            .iter()
            .filter(|r| matches!(r, NodeReport::ScheduledControlRejected { .. }))
            .count(),
        64,
        "every group item must receive a terminal report"
    );
    assert!(
        applied_tokens(&reports).is_empty(),
        "no valid prefix may be partially applied"
    );
}

#[test]
fn scheduled_group_capability_stale_rejects_without_partial_install() {
    let mut rig = build_rig(64, 128);
    let write = capability_token(&rig);
    rig.control
        .invalidate_parameter_capability(write.capability_generation());
    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan_stamped(
            empty_plan(601),
            at(0),
            write.capability_generation(),
            tok(601),
        )
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(&mut rig, 128);

    let reports = rig.control.drain_reports();
    assert!(
        reports.iter().any(|r| matches!(
            r,
            NodeReport::ScheduledControlRejected {
                kind: ScheduledControlRejectionKind::CapabilityStale,
                correlation,
                ..
            } if *correlation == tok(601)
        )),
        "stale capability must be typed and correlated: {reports:?}"
    );
    assert_eq!(applied_tokens(&reports), Vec::<u64>::new());
}

#[test]
fn scheduled_mixed_sequence_correlates_by_caller_token() {
    let mut rig = build_rig(64, 128);
    let mut accepted = ScheduledControlGroup::new();
    accepted
        .push_transport(TransportCommand::Play, at(0), tok(701))
        .unwrap();
    let mut rejected = ScheduledControlGroup::new();
    rejected
        .push_transport(
            TransportCommand::Play,
            EngineFrame::new(ClockEpochId::new(1), 0),
            tok(702),
        )
        .unwrap();
    rig.control.schedule_control_group(accepted).unwrap();
    rig.control.schedule_control_group(rejected).unwrap();
    process(&mut rig, 128);

    let reports = rig.control.drain_reports();
    let accepted_pos = reports
        .iter()
        .position(|r| matches!(r, NodeReport::ScheduledControlAccepted { group: 1 }))
        .expect("first group acceptance");
    let rejected_pos = reports
        .iter()
        .position(|r| {
            matches!(
                r,
                NodeReport::ScheduledControlRejected { group: 2, correlation, .. }
                    if *correlation == tok(702)
            )
        })
        .expect("second group correlated rejection");
    assert!(
        accepted_pos < rejected_pos,
        "control groups drain in enqueue order"
    );
    assert!(
        reports.iter().any(|r| matches!(
            r,
            NodeReport::Receipt(receipt)
                if receipt.correlation == Some(tok(701))
                    && receipt.status == ApplyStatus::Applied
        )),
        "accepted token resolves without predicting a scheduler CommandId"
    );
}

#[test]
fn full_vault_preserves_identity_rejection_priority() {
    let mut rig = build_rig(64, 128);
    let stamp = capability_token(&rig).capability_generation();
    rig.control
        .install_plan_stamped(empty_plan(750), 0, stamp)
        .unwrap();
    process(&mut rig, 128);
    let _ = rig.control.drain_reports();
    fill_vault_with_applied_plans(&mut rig, 63, 800);
    for (stamped, expected) in [
        (false, ScheduledControlRejectionKind::PlanGenerationConflict),
        (true, ScheduledControlRejectionKind::ParamStampConflict),
    ] {
        let mut group = ScheduledControlGroup::new();
        let token = if stamped { 751 } else { 750 };
        if stamped {
            group
                .push_install_plan_stamped(empty_plan(750), at(20_000), stamp, tok(token))
                .unwrap();
        } else {
            group
                .push_install_plan(empty_plan(750), at(20_000), tok(token))
                .unwrap();
        }
        rig.control.schedule_control_group(group).unwrap();
        process(&mut rig, 128);
        assert_terminal_group_rejections(
            &rig.control.drain_reports(),
            1,
            0,
            expected,
            token,
            "full vault",
        );
    }
}

/// Scheduled groups use the same global generation-identity contract as
/// legacy installs: a different `Arc` may not reuse a generation retained
/// in the hold-forever vault, even after that generation retired.
#[test]
fn scheduled_group_rejects_retained_generation_reuse() {
    let mut rig = build_rig(64, 128);
    rig.control.install_plan(empty_plan(710), 0).unwrap();
    process(&mut rig, 128);
    rig.control.install_plan(empty_plan(711), 0).unwrap();
    process(&mut rig, 128);
    let _ = rig.control.drain_reports();

    let mut group = ScheduledControlGroup::new();
    group
        .push_install_plan(empty_plan(710), at(384), tok(710))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    process(&mut rig, 128);

    let reports = rig.control.drain_reports();
    assert_terminal_group_rejections(
        &reports,
        1,
        0,
        ScheduledControlRejectionKind::PlanGenerationConflict,
        710,
        "retained generation reuse",
    );
}

#[test]
#[cfg(debug_assertions)]
fn rt_scheduled_group_drain_stage_apply_report_no_alloc() {
    let mut rig = build_rig(64, 128);
    process(&mut rig, 128);
    let _ = rig.control.drain_reports();
    rig.calls.lock().unwrap().clear();

    let mut group = ScheduledControlGroup::new();
    group
        .push_transport(TransportCommand::Play, at(128), tok(801))
        .unwrap();
    group
        .push_install_plan(empty_plan(801), at(128), tok(802))
        .unwrap();
    rig.control.schedule_control_group(group).unwrap();
    feed(&mut rig.rt, rig.src_out, 256);
    let ctx = RtContext::mint();
    assert_no_alloc::assert_no_alloc(|| {
        rig.rt.process(256, &ctx).expect("process");
    });

    let reports = rig.control.drain_reports();
    assert!(
        reports
            .iter()
            .any(|r| matches!(r, NodeReport::ScheduledControlAccepted { .. })),
        "group validation/commit/report push must happen inside the measured callback"
    );
    assert_eq!(applied_tokens(&reports), vec![801, 802]);
}
