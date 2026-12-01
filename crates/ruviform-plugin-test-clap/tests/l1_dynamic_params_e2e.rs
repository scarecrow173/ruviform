//! RFDP layout publications and post-attach PCM through the production CLAP ABI.

#![cfg(feature = "l1-runner")]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ruviform_audio::typed::{Compiler, CompilerConfig, DEFAULT_ALIGNMENT, GraphRuntime, RtRuntime};
use ruviform_audio_core::{AudioFormat, ChannelLayout, SampleFormat, SampleRate};
use ruviform_audio_plugin_bridge::{
    AttachConfig, InstallValidatedPlanError, ParamPlanValidationError, ParamRouteRejection,
    ParamTargetTable, ParamWriteToken, ParamWriteValidationError, PluginNodeControl,
    PluginNodeFactory, TargetId, attach,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, Multiplicity, NodeDef,
    NodeId, NodeKind, PortDef, PortFormat, PortId, PortRef, PortRole, Validator,
};
use ruviform_media_core::{
    DeliveryPolicy, MediaTime, PlanGeneration, ScheduleBudget, TimeBase, TransportCommand,
};
use ruviform_plugin_core::{
    BusDescriptor, BusDirection, BusRole, CapabilityGeneration, ClearAspects, EventKind, HostError,
    LifecycleState, ParamEvent, ParamFlags, ParamId, ParamNotice, ParamValue, ParamWriteRejection,
    ParameterEnumerationStatus, ParameterInvalidationReason, ParameterSnapshot, PluginDescriptor,
    ProcessConfig, RescanAspects,
};
use ruviform_plugin_host::{
    EndpointBounds, HostCommand, HostReply, OutOfProcessSpec, PluginHandle, PluginHost, ReportDrain,
};
use ruviform_rt::RtContext;

fn snapshot(reply: HostReply) -> ParameterSnapshot {
    match reply {
        HostReply::ParameterSnapshot {
            status: ParameterEnumerationStatus::Current(snapshot),
        } => snapshot,
        other => panic!("expected current snapshot, got {other:?}"),
    }
}

fn assert_rows(snapshot: &ParameterSnapshot, ids: &[u32]) {
    assert_eq!(snapshot.params().len(), ids.len());
    for (row, &id) in snapshot.params().iter().zip(ids) {
        assert_eq!(row.id, ParamId(id));
        assert_eq!(row.name, if id == 0 { "Gain" } else { "Removable" });
        assert_eq!(row.unit, "");
        assert_eq!(row.min_value.to_bits(), 0_f64.to_bits());
        assert_eq!(row.max_value.to_bits(), 1_f64.to_bits());
        assert_eq!(
            row.default_value.to_bits(),
            f64::from(u8::from(id == 0)).to_bits()
        );
        assert_eq!(row.flags, ParamFlags::AUTOMATABLE);
    }
}

fn initialize_fixture() -> (PluginHost, PluginHandle) {
    let runner = Path::new(env!("CARGO_BIN_EXE_ruviform-plugin-test-clap-l1-runner"));
    assert!(runner.is_file(), "missing runner: {}", runner.display());
    let fixture = runner.parent().unwrap().join(format!(
        "{}ruviform_plugin_test_clap{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    assert!(fixture.is_file(), "missing fixture: {}", fixture.display());

    let descriptor = PluginDescriptor {
        id: "org.ruviform-test.clap-test-dynamic-params",
        name: "test_dynamic_params",
        vendor: "Ruviform Test",
        version: "0.0.0",
        features: &["audio-effect", "stereo"],
    };
    let mut host = PluginHost::new();
    host.register_out_of_process(OutOfProcessSpec::new(
        descriptor,
        runner.as_os_str().to_owned(),
    ))
    .unwrap();
    let HostReply::Instantiated { handle } = host
        .execute(HostCommand::Instantiate {
            plugin_id: descriptor.id.to_owned(),
        })
        .unwrap()
    else {
        panic!("expected an L1 instance");
    };
    assert_eq!(
        host.execute(HostCommand::Initialize { handle }),
        Ok(HostReply::Ok)
    );
    (host, handle)
}

#[test]
#[ignore = "requires the real CLAP fixture and runner built by `mise run test-l1-real-plugin`"]
fn initialized_restore_publishes_removal_and_readd() {
    let (mut host, handle) = initialize_fixture();
    let query = HostCommand::GetParameterSnapshot { handle };
    let mut current = snapshot(host.execute(query.clone()).unwrap());
    assert_eq!(current.generation().get(), 1);
    assert_eq!(current.enumeration_revision(), 1);
    assert_rows(&current, &[0, 1]);

    let initial_state = host.execute(HostCommand::SaveState { handle }).unwrap();
    let mut notices = Vec::new();
    assert_eq!(
        host.execute(HostCommand::RestoreState {
            handle,
            bytes: b"RFDP\x01\x02\x01".to_vec(),
        }),
        Err(HostError::PluginFailed)
    );
    assert_eq!(
        host.drain_param_notices(handle, &mut notices),
        Ok(ReportDrain::Drained)
    );
    assert_eq!(notices, []);
    assert_eq!(
        host.execute(HostCommand::SaveState { handle }),
        Ok(initial_state)
    );
    assert_eq!(snapshot(host.execute(query.clone()).unwrap()), current);

    for (blob, expected_ids) in [
        (b"RFDP\x01\x02\x00", &[0, 2][..]),
        (b"RFDP\x01\x03\x00", &[0, 1, 2][..]),
    ] {
        assert_eq!(
            host.execute(HostCommand::RestoreState {
                handle,
                bytes: blob.to_vec(),
            }),
            Ok(HostReply::Ok)
        );
        assert_eq!(snapshot(host.execute(query.clone()).unwrap()), current);

        notices.clear();
        assert_eq!(
            host.drain_param_notices(handle, &mut notices),
            Ok(ReportDrain::Drained)
        );
        assert_eq!(
            notices,
            [
                ParamNotice::ClearReferences {
                    param_id: ParamId(1),
                    aspects: ClearAspects::from_bits_retain(
                        ClearAspects::AUTOMATION.bits() | ClearAspects::MODULATION.bits(),
                    ),
                },
                ParamNotice::RescanRequested {
                    aspects: RescanAspects::ALL
                },
            ]
        );
        assert_eq!(
            host.execute(query.clone()),
            Ok(HostReply::ParameterSnapshot {
                status: ParameterEnumerationStatus::Invalidated {
                    last_generation: current.generation(),
                    reason: ParameterInvalidationReason::StructuralChange,
                },
            })
        );

        let next = snapshot(
            host.execute(HostCommand::ReenumerateParameters { handle })
                .unwrap(),
        );
        assert_eq!(next.generation().get(), current.generation().get() + 1);
        assert_eq!(
            next.enumeration_revision(),
            current.enumeration_revision() + 1
        );
        assert_rows(&next, expected_ids);
        assert_eq!(snapshot(host.execute(query.clone()).unwrap()), next);
        current = next;
    }

    let unchanged = snapshot(
        host.execute(HostCommand::ReenumerateParameters { handle })
            .unwrap(),
    );
    assert_eq!(unchanged.generation(), current.generation());
    assert_eq!(
        unchanged.enumeration_revision(),
        current.enumeration_revision() + 1
    );
    assert_eq!(unchanged.params(), current.params());
    assert_eq!(
        host.execute(HostCommand::Destroy { handle }),
        Ok(HostReply::Ok)
    );
}

const FRAMES: u32 = 64;
const WRITE_BLOCKS: i64 = 8;
const PCM_BLOCKS: i64 = WRITE_BLOCKS + 4;

struct PcmRig {
    host: PluginHost,
    handle: PluginHandle,
    config: ProcessConfig,
    _runtime: GraphRuntime,
    rt: RtRuntime,
    node: NodeId,
    input: PortId,
    output: PortId,
    control: PluginNodeControl,
    table: ParamTargetTable,
    frame: i64,
}

impl PcmRig {
    fn attach(mut host: PluginHost, handle: PluginHandle) -> Self {
        let sample_rate = SampleRate::new(48_000).unwrap();
        let config = ProcessConfig::new(sample_rate, FRAMES, FRAMES).unwrap();
        start(&mut host, handle, config);
        let format = AudioFormat {
            sample_rate,
            layout: ChannelLayout::Stereo,
            sample_format: SampleFormat::F32,
        };
        let attached = attach(
            &mut host,
            handle,
            &AttachConfig {
                buses: [BusDirection::Input, BusDirection::Output]
                    .map(|direction| BusDescriptor {
                        direction,
                        name: "",
                        role: BusRole::Main,
                        layout: ChannelLayout::Stereo,
                        enabled: true,
                    })
                    .to_vec(),
                port_format: format,
                bounds: EndpointBounds {
                    max_frames: FRAMES,
                    channels: 2,
                },
                process_config: config,
                frame_base: TimeBase::sample_rate(48_000).unwrap(),
                policy: DeliveryPolicy::Exact,
                budget: ScheduleBudget::default(),
                input: None,
            },
        )
        .unwrap();

        let (graph, node, input, output) = pcm_graph(format, attached.ports);
        let compiler_config = CompilerConfig {
            max_frames: FRAMES as usize,
            alignment: DEFAULT_ALIGNMENT,
            max_slots: 8,
            max_channels: 2,
            max_delay_lines: 4,
            max_delay_frames: 512,
            max_processors: 1,
        };
        let mut factory = PluginNodeFactory::new();
        factory.insert(node, attached.node);
        let (mut runtime, rt) = GraphRuntime::new(&compiler_config, 8, 8);
        let plan = Compiler::new(compiler_config)
            .compile(
                &graph,
                &mut factory,
                runtime.registry(),
                runtime.allocator(),
                1,
            )
            .unwrap();
        runtime.publish(plan).unwrap();
        let mut rig = Self {
            host,
            handle,
            config,
            _runtime: runtime,
            rt,
            node,
            input,
            output,
            control: attached.control,
            table: ParamTargetTable::new(),
            frame: 0,
        };
        rig.observe();
        rig.control.request(TransportCommand::Play, 0).unwrap();
        rig
    }

    fn observe(&mut self) -> ParameterEnumerationStatus {
        let HostReply::ParameterSnapshot { status } = self
            .host
            .execute(HostCommand::GetParameterSnapshot {
                handle: self.handle,
            })
            .unwrap()
        else {
            panic!("expected parameter status");
        };
        self.table
            .sync_parameter_status(self.node, status.clone(), &self.control)
            .unwrap();
        status
    }

    fn switch_layout(&mut self, layout: u8, prior: CapabilityGeneration) -> ParameterSnapshot {
        let handle = self.handle;
        stop(&mut self.host, handle);
        assert_eq!(
            self.host.execute(HostCommand::RestoreState {
                handle,
                bytes: vec![b'R', b'F', b'D', b'P', 1, layout, 0],
            }),
            Ok(HostReply::Ok)
        );
        let mut notices = Vec::new();
        assert_eq!(
            self.host.drain_param_notices(handle, &mut notices),
            Ok(ReportDrain::Drained)
        );
        assert!(notices.iter().any(|notice| matches!(notice,
            ParamNotice::RescanRequested { aspects } if aspects.contains(RescanAspects::ALL))));
        assert_eq!(
            self.observe(),
            ParameterEnumerationStatus::Invalidated {
                last_generation: prior,
                reason: ParameterInvalidationReason::StructuralChange,
            }
        );
        let next = snapshot(
            self.host
                .execute(HostCommand::ReenumerateParameters { handle })
                .unwrap(),
        );
        assert_eq!(
            self.observe(),
            ParameterEnumerationStatus::Current(next.clone())
        );
        start(&mut self.host, handle, self.config);
        next
    }

    fn write(
        &mut self,
        id: u32,
        value: f64,
        tokens: &[ParamWriteToken],
    ) -> Result<CapabilityGeneration, InstallValidatedPlanError> {
        let base = self.control.frame_base();
        let generation = PlanGeneration::new(u64::try_from(self.frame + 1).unwrap());
        let mut plan = self.control.plan_builder(generation);
        for block in 0..WRITE_BLOCKS {
            plan.event(
                MediaTime::new(self.frame + block * i64::from(FRAMES), base),
                u64::try_from(block).unwrap(),
                EventKind::ParamValue(ParamEvent {
                    param_id: ParamId(id),
                    value: ParamValue::new(value).unwrap(),
                }),
            )
            .unwrap();
        }
        self.table.install_validated_plan(
            &mut self.control,
            self.node,
            Arc::new(plan.build()),
            0,
            tokens,
        )
    }

    fn assert_pcm(&mut self, gain: f32, changed: bool) {
        let frames = FRAMES as usize;
        let input = [0.25_f32, -0.125];
        let mut matched = 0;
        for block in 0..PCM_BLOCKS {
            let before = self.host.audio_counters(self.handle).unwrap();
            {
                let mut slot = self.rt.input_writer(self.input, frames).unwrap();
                for (channel, sample) in input.into_iter().enumerate() {
                    slot.data.channel_mut(channel).unwrap()[..frames].fill(sample);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
            self.rt.process(frames, &RtContext::mint()).unwrap();
            self.frame += i64::from(FRAMES);
            let after = self.host.audio_counters(self.handle).unwrap();
            assert_eq!(
                after.results_failed_observed,
                before.results_failed_observed,
                "failed child result at frame {}, expected gain {gain}",
                self.frame
            );
            if after.passthrough_submits != before.passthrough_submits {
                continue;
            }
            // A positive write can still have pre-write PCM in the L1 pipeline.
            if changed && block < WRITE_BLOCKS {
                continue;
            }
            matched += 1;
            let output = self.rt.output_reader(self.output).unwrap();
            assert_eq!(output.frames_valid, FRAMES);
            for (channel, sample) in input.into_iter().enumerate() {
                let expected = (sample * gain).to_bits();
                assert!(
                    output.data.channel(channel).unwrap()[..frames]
                        .iter()
                        .all(|sample| sample.to_bits() == expected),
                    "wrong PCM for gain {gain}, channel {channel}"
                );
            }
        }
        assert_eq!(
            self.host.lifecycle_state(self.handle),
            Some(LifecycleState::Processing)
        );
        assert!(matched >= 2, "need matched child PCM, not fallback");
    }

    fn bind(&mut self, target: u64, id: u32) -> Result<ParamWriteToken, ParamWriteRejection> {
        self.table
            .bind_with_capability(TargetId(target), self.node, ParamId(id))
    }
}

fn start(host: &mut PluginHost, handle: PluginHandle, config: ProcessConfig) {
    assert_eq!(
        host.execute(HostCommand::Activate { handle, config }),
        Ok(HostReply::Ok)
    );
    assert_eq!(
        host.execute(HostCommand::StartProcessing { handle }),
        Ok(HostReply::Ok)
    );
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Processing)
    );
}

fn stop(host: &mut PluginHost, handle: PluginHandle) {
    // Let the last submitted block reach the child before stopping it.
    std::thread::sleep(Duration::from_millis(25));
    assert_eq!(
        host.execute(HostCommand::StopProcessing { handle }),
        Ok(HostReply::Ok)
    );
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Activated)
    );
    assert_eq!(
        host.execute(HostCommand::Deactivate { handle }),
        Ok(HostReply::Ok)
    );
    assert_eq!(
        host.lifecycle_state(handle),
        Some(LifecycleState::Initialized)
    );
    assert_eq!(host.latency_frames(handle), None);
}

fn rejected(id: u32, error: ParamWriteValidationError) -> InstallValidatedPlanError {
    InstallValidatedPlanError::Validation(ParamPlanValidationError::Event {
        event_index: 0,
        param: ParamId(id),
        error,
    })
}

#[test]
#[ignore = "requires the real CLAP fixture and runner built by `mise run test-l1-real-plugin`"]
fn post_attach_stale_writes_do_not_change_pcm() {
    let (host, handle) = initialize_fixture();
    let mut rig = PcmRig::attach(host, handle);
    let a = snapshot(
        rig.host
            .execute(HostCommand::GetParameterSnapshot { handle })
            .unwrap(),
    );
    assert_rows(&a, &[0, 1]);
    let old = rig.bind(1, 1).unwrap();
    assert_eq!(old.capability_generation(), a.generation());
    assert_eq!(rig.write(1, 0.25, &[old]), Ok(a.generation()));
    rig.assert_pcm(1.5, true);

    let b = rig.switch_layout(2, a.generation());
    assert_rows(&b, &[0, 2]);
    let different_id = rig.bind(2, 2).unwrap();
    assert_eq!(rig.write(2, 0.25, &[different_id]), Ok(b.generation()));
    rig.assert_pcm(2.0, true);
    assert_eq!(
        rig.write(1, 0.5, &[old]),
        Err(rejected(
            1,
            ParamWriteValidationError::Write(ParamWriteRejection::ParamRemoved)
        ))
    );
    rig.assert_pcm(2.0, false);

    let c = rig.switch_layout(3, b.generation());
    assert_rows(&c, &[0, 1, 2]);
    for (index, state) in [a, b, c.clone()].iter().enumerate() {
        let expected = u64::try_from(index + 1).unwrap();
        assert_eq!(
            (state.generation().get(), state.enumeration_revision()),
            (expected, expected)
        );
    }
    assert_eq!(
        rig.write(1, 0.5, &[old]),
        Err(rejected(
            1,
            ParamWriteValidationError::Write(ParamWriteRejection::CapabilityGenerationMismatch)
        ))
    );
    rig.assert_pcm(2.0, false);
    let current = rig.bind(3, 1).unwrap();
    assert_eq!(current.capability_generation(), c.generation());
    assert_eq!(rig.write(1, 0.25, &[current]), Ok(c.generation()));
    rig.assert_pcm(2.5, true);
    assert_eq!(rig.bind(99, 99), Err(ParamWriteRejection::UnknownParam));
    assert_eq!(
        rig.write(99, 0.5, &[]),
        Err(rejected(
            99,
            ParamWriteValidationError::Routing(ParamRouteRejection::NoTokenForParam)
        ))
    );
    rig.assert_pcm(2.5, false);

    stop(&mut rig.host, handle);
    assert_eq!(
        rig.host.execute(HostCommand::Destroy { handle }),
        Ok(HostReply::Ok)
    );
}

fn pcm_graph(
    format: AudioFormat,
    plugin_ports: Vec<PortDef>,
) -> (ruviform_graph::ValidatedGraph, NodeId, PortId, PortId) {
    let port = |direction| PortDef {
        direction,
        role: PortRole::Main,
        format: PortFormat::Audio(format),
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    };
    let mut graph = GraphBuilder::new();
    let (source, inputs) = graph.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output)],
    });
    let (node, ports) = graph.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: plugin_ports,
    });
    let (sink, outputs) = graph.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input)],
    });
    let (input, output) = (inputs[0], outputs[0]);
    for (from_node, from_port, to_node, to_port) in [
        (source, input, node, ports[0]),
        (node, ports[1], sink, output),
    ] {
        graph.connect(&ConnDef {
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
    let graph = Validator::validate(&graph.build()).unwrap();
    (graph, node, input, output)
}
