//! Pipeline input-leg tests (Issue #628, 3rd slice): scripted input
//! stream → bounded capture → production typed runtime
//! (`input_writer` → `process` → `output_reader`) → observed PCM vs
//! independent expected.
//!
//! OS-L1 deterministic evidence only — not real-device, duplex, or
//! OS-latency evidence.

mod backend_support;

use std::sync::Mutex;

use backend_support::*;
use ruviform_audio::typed::{
    Compiler, FactoryError, GraphProcessor, GraphRuntime, InstalledInfo, NodeFactory, NodeIo,
    PrepareOutcome, RtRuntime,
};
use ruviform_audio_core::device::{
    BufferSize, DEVICE_CLOCK_TIMEBASE, Device, DeviceError, DeviceId, DeviceResult,
    InputCallbackInfo, InputDataCallback, InputErrorCallback, InputStream, InputStreamConfig,
    InputTimestamp, OutputDataCallback, OutputErrorCallback, OutputStream, OutputStreamConfig,
    StreamLatency, SupportedBufferSize, SupportedInputFormat, SupportedOutputFormat,
};
use ruviform_audio_core::{AudioBufferView, AudioFormat, SampleRate};
use ruviform_audio_test::backend::{ScriptedBackend, ScriptedDeviceHandle, StreamFault};
use ruviform_audio_test::oracle::PcmCompare;
use ruviform_audio_test::pcm::{PcmFixture, PcmPattern, PcmScenario, PcmSegment};
use ruviform_audio_test::pipeline::{
    CaptureBlock, InputCapture, InputPipeline, PipelineError, compare_planar, expected_block,
    expected_fixture_block, pipeline_compiler_config, scale_expected,
};
use ruviform_graph::{
    Activation, Availability, ConnDef, Direction, EdgeDelay, GraphBuilder, GraphSpec, Multiplicity,
    NodeDef, NodeId, NodeKind, NodeSpec, PortDef, PortFormat, PortId, PortRef, PortRole,
    ValidatedGraph, Validator,
};
use ruviform_media_core::{ClockDomainId, MediaTime};
use ruviform_rt::RtContext;

/// Sine is transcendental — the established epsilon for this oracle.
const SINE_EPS: f32 = 1e-5;
const GAIN: f32 = 0.5;

/// Backend + input-only device replaying `pcm` at 256 frames/callback.
fn input_fixture(pcm: PcmScenario) -> (ScriptedBackend, ScriptedDeviceHandle) {
    let clock = test_clock();
    let mut backend = ScriptedBackend::new(clock);
    let mut spec = input_only_spec("pipe-in");
    if let Some(input) = spec.input.as_mut() {
        input.pcm = pcm;
    }
    let handle = backend.add_device(spec).unwrap();
    (backend, handle)
}

fn open_pipeline(handle: &ScriptedDeviceHandle) -> InputPipeline {
    InputPipeline::open(handle, in_config(), GAIN, pipeline_compiler_config(1024), 4)
        .expect("input pipeline open")
}

/// Expected *output* for one observed block: scenario PCM at the
/// reported absolute position, scaled by gain — all through the
/// independent oracle, never the node under test.
fn expected_output(
    scenario: &PcmScenario,
    start_frame: u64,
    frames: u32,
    channels: u16,
) -> Vec<Vec<f32>> {
    scale_expected(
        &expected_block(scenario, start_frame, frames, channels),
        GAIN,
    )
}

#[derive(Copy, Clone)]
struct NoPositionInputBlock {
    frames: usize,
    callback_nanos: i64,
}

/// Input-only fake whose backend contract honestly cannot report either
/// capture instants or frame positions. PCM still has a deterministic
/// logical position inside the fixture; it is just never reported in
/// `InputCallbackInfo`.
struct NoPositionInputDevice {
    format: AudioFormat,
    fixture: PcmFixture,
    script: Vec<NoPositionInputBlock>,
}

impl NoPositionInputDevice {
    fn new(fixture: PcmFixture, script: Vec<NoPositionInputBlock>) -> Self {
        Self {
            format: stereo_format(),
            fixture,
            script,
        }
    }
}

impl Device for NoPositionInputDevice {
    fn name(&self) -> DeviceResult<String> {
        Ok("no-position-input".to_owned())
    }

    fn id(&self) -> DeviceResult<Option<DeviceId>> {
        Ok(None)
    }

    fn default_output_format(&self) -> DeviceResult<AudioFormat> {
        Err(DeviceError::Unsupported)
    }

    fn supported_output_formats(&self) -> DeviceResult<Vec<SupportedOutputFormat>> {
        Ok(Vec::new())
    }

    fn open_output_stream(
        &self,
        _config: &OutputStreamConfig,
        _data_callback: OutputDataCallback,
        _error_callback: OutputErrorCallback,
    ) -> DeviceResult<Box<dyn OutputStream>> {
        Err(DeviceError::Unsupported)
    }

    fn default_input_format(&self) -> DeviceResult<AudioFormat> {
        Ok(self.format)
    }

    fn supported_input_formats(&self) -> DeviceResult<Vec<SupportedInputFormat>> {
        Ok(vec![SupportedInputFormat {
            channels: 2,
            min_sample_rate: 48_000,
            max_sample_rate: 48_000,
            buffer_size: SupportedBufferSize::Unknown,
            sample_format: ruviform_audio_core::SampleFormat::F32,
        }])
    }

    fn open_input_stream(
        &self,
        config: &InputStreamConfig,
        data_callback: InputDataCallback,
        _error_callback: InputErrorCallback,
    ) -> DeviceResult<Box<dyn InputStream>> {
        if config.format != self.format {
            return Err(DeviceError::UnsupportedConfig);
        }
        Ok(Box::new(NoPositionInputStream {
            format: self.format,
            fixture: self.fixture,
            script: self.script.clone(),
            data_callback: Mutex::new(data_callback),
            started: Mutex::new(false),
        }))
    }
}

struct NoPositionInputStream {
    format: AudioFormat,
    fixture: PcmFixture,
    script: Vec<NoPositionInputBlock>,
    data_callback: Mutex<InputDataCallback>,
    started: Mutex<bool>,
}

impl InputStream for NoPositionInputStream {
    fn start(&self) -> DeviceResult<()> {
        {
            let mut started = self.started.lock().unwrap();
            if *started {
                return Ok(());
            }
            *started = true;
        }

        let channels = self.format.layout.channels() as usize;
        let mut position = 0_u64;
        let mut callback = self.data_callback.lock().unwrap();
        for block in &self.script {
            let mut scratch = vec![0.0_f32; channels * block.frames];
            for ch in 0..channels {
                let start = ch * block.frames;
                self.fixture.fill_channel(
                    u16::try_from(ch).unwrap_or(u16::MAX),
                    position,
                    &mut scratch[start..start + block.frames],
                );
            }
            let info = InputCallbackInfo {
                timestamp: InputTimestamp {
                    callback: MediaTime::new(block.callback_nanos, DEVICE_CLOCK_TIMEBASE),
                    capture: None,
                },
                clock_domain: ClockDomainId::MONOTONIC,
                frame_position: None,
            };
            callback(
                AudioBufferView::try_new(&scratch, channels, block.frames)
                    .map_err(|_| DeviceError::UnsupportedConfig)?,
                info,
            );
            position = position.saturating_add(block.frames as u64);
        }
        Ok(())
    }

    fn stop(&self) -> DeviceResult<()> {
        *self.started.lock().unwrap() = false;
        Ok(())
    }

    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_size(&self) -> DeviceResult<BufferSize> {
        Ok(BufferSize::Default)
    }

    fn now(&self) -> DeviceResult<MediaTime> {
        Ok(MediaTime::new(0, DEVICE_CLOCK_TIMEBASE))
    }

    fn clock_domain(&self) -> ClockDomainId {
        ClockDomainId::MONOTONIC
    }

    fn input_latency(&self) -> DeviceResult<Option<StreamLatency>> {
        Ok(None)
    }
}

struct HalfGainNode;

impl GraphProcessor for HalfGainNode {
    fn process(&mut self, io: &mut NodeIo<'_>, _ctx: &RtContext) {
        let input = io.input(0);
        for o in 0..io.outputs() {
            let Some(mut out) = io.output(o) else {
                continue;
            };
            for ch in 0..out.channels() {
                let Some(plane) = out.channel_mut(ch) else {
                    continue;
                };
                match input.as_ref().and_then(|view| view.channel(ch)) {
                    Some(src) => {
                        for (dst, src) in plane.iter_mut().zip(src.iter()) {
                            *dst = src * GAIN;
                        }
                    }
                    None => plane.fill(0.0),
                }
            }
        }
    }
}

struct HalfGainFactory {
    node: NodeId,
}

impl NodeFactory for HalfGainFactory {
    fn prepare(
        &mut self,
        node: &NodeSpec,
        _existing: Option<&InstalledInfo>,
    ) -> Result<PrepareOutcome, FactoryError> {
        if node.id() == self.node && node.kind() == NodeKind::Processor {
            Ok(PrepareOutcome::New(Box::new(HalfGainNode)))
        } else {
            Ok(PrepareOutcome::Boundary)
        }
    }
}

fn port(direction: Direction, format: PortFormat) -> PortDef {
    PortDef {
        direction,
        role: PortRole::Main,
        format,
        multiplicity: Multiplicity::unbounded(0),
        capabilities: Vec::new(),
        availability: Availability::Always,
        activation: Activation::Enabled,
    }
}

fn conn(from: PortRef, to: PortRef) -> ConnDef {
    ConnDef {
        from,
        to,
        delay: EdgeDelay::Zero,
        channel_map: None,
    }
}

fn gain_chain_spec(format: AudioFormat) -> (GraphSpec, NodeId, PortId, PortId) {
    let port_format = PortFormat::Audio(format);
    let mut builder = GraphBuilder::new();
    let (source, source_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Source,
        ports: vec![port(Direction::Output, port_format)],
    });
    let (processor, processor_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Processor,
        ports: vec![
            port(Direction::Input, port_format),
            port(Direction::Output, port_format),
        ],
    });
    let (sink, sink_ports) = builder.add_node(&NodeDef {
        kind: NodeKind::Sink,
        ports: vec![port(Direction::Input, port_format)],
    });
    builder.connect(&conn(
        PortRef {
            node: source,
            port: source_ports[0],
        },
        PortRef {
            node: processor,
            port: processor_ports[0],
        },
    ));
    builder.connect(&conn(
        PortRef {
            node: processor,
            port: processor_ports[1],
        },
        PortRef {
            node: sink,
            port: sink_ports[0],
        },
    ));
    (builder.build(), processor, source_ports[0], sink_ports[0])
}

fn gain_runtime(format: AudioFormat) -> (GraphRuntime, RtRuntime, PortId, PortId) {
    let (spec, processor, input_port, output_port) = gain_chain_spec(format);
    let graph: ValidatedGraph = Validator::validate(&spec).expect("valid gain graph");
    let compiler = pipeline_compiler_config(1024);
    let (mut runtime, rt) = GraphRuntime::new(&compiler, 16, 16);
    let mut factory = HalfGainFactory { node: processor };
    let plan = Compiler::new(compiler)
        .compile(
            &graph,
            &mut factory,
            runtime.registry(),
            runtime.allocator(),
            runtime.generation() + 1,
        )
        .expect("compile gain graph");
    runtime.publish(plan).expect("publish gain graph");
    (runtime, rt, input_port, output_port)
}

fn drive_gain_block(
    rt: &mut RtRuntime,
    input_port: PortId,
    output_port: PortId,
    block: &CaptureBlock,
) -> Vec<f32> {
    let frames = block.frames as usize;
    {
        let mut slot = rt
            .input_writer(input_port, frames)
            .expect("graph input port");
        for ch in 0..usize::from(block.channels) {
            let src = block.channel(ch).expect("capture channel");
            let plane = slot.data.channel_mut(ch).expect("runtime input channel");
            plane[..frames].copy_from_slice(src);
        }
    }
    let ctx = RtContext::mint();
    rt.process(frames, &ctx).expect("typed runtime process");
    let view = rt.output_reader(output_port).expect("graph output port");
    let valid = usize::try_from(view.frames_valid).unwrap_or(0);
    assert_eq!(valid, frames, "typed runtime output frame count");
    let channels = usize::from(view.channels);
    let mut observed = Vec::with_capacity(channels * valid);
    for ch in 0..channels {
        observed
            .extend_from_slice(&view.data.channel(ch).expect("runtime output channel")[..valid]);
    }
    observed
}

#[test]
fn captured_input_flows_through_typed_runtime_with_gain() {
    let scenario = pcm_scenario(0, 65_536);
    let (_backend, handle) = input_fixture(scenario.clone());
    let mut pipeline = open_pipeline(&handle);

    let reports = pipeline.pump_blocks(4).expect("pumps");
    assert_eq!(reports.len(), 4);
    for (i, report) in reports.iter().enumerate() {
        assert_eq!(
            report.direction,
            ruviform_audio_test::backend::StreamDirection::Input
        );
        assert_eq!(report.callback_index, i as u64);
        assert_eq!(report.frames, 256);
        assert_eq!(report.gap_frames, 0);
        assert_eq!(report.errors_fired, 0);
    }

    let blocks = pipeline.observed_blocks();
    assert_eq!(blocks.len(), 4);
    for (i, block) in blocks.iter().enumerate() {
        let start = block
            .start_frame
            .expect("scripted backend reports frame_position");
        assert_eq!(start, i as u64 * 256, "block {i} position");
        assert_eq!(block.frames, 256);
        assert_eq!(block.channels, 2);
        assert!(block.capture.is_some(), "capture timestamp observed");
        assert_eq!(block.clock_domain, test_domain());
        if i > 0 {
            assert!(
                blocks[i].callback_nanos >= blocks[i - 1].callback_nanos,
                "callback timestamps are monotonic"
            );
        }

        let data = pipeline.observed_block_data(i).expect("observed pcm slice");
        let expected = expected_output(&scenario, start, block.frames, block.channels);
        compare_planar(
            data,
            block.frames,
            block.channels,
            &expected,
            PcmCompare::AbsEpsilon(SINE_EPS),
        )
        .unwrap_or_else(|e| panic!("block {i} (frame {start}) mismatch: {e}"));
    }

    let counters = pipeline.capture_counters();
    assert_eq!(counters.delivered, 4);
    assert_eq!(counters.starved, 0);
    assert_eq!(counters.rejected_shape, 0);
    assert_eq!(counters.overflow, 0);
    assert_eq!(pipeline.errors().len(), 0);
    pipeline.stop().expect("stop");
}

#[test]
fn scenario_gap_delivers_silence_and_reports_xrun() {
    // Coverage [0,256) ∪ [512,768): block 1 ([256,512)) is entirely
    // a gap — the backend must deliver silence AND fire Xrun, and the
    // observed output must equal gain * silence = silence.
    let fixture = stereo_fixture();
    let scenario = PcmScenario::new(vec![
        PcmSegment {
            frame_start: 0,
            frame_len: 256,
            fixture,
        },
        PcmSegment {
            frame_start: 512,
            frame_len: 256,
            fixture,
        },
    ])
    .unwrap();
    let (_backend, handle) = input_fixture(scenario.clone());
    let mut pipeline = open_pipeline(&handle);

    let reports = pipeline.pump_blocks(3).expect("pumps");
    assert_eq!(reports[1].gap_frames, 256);
    assert_eq!(reports[1].errors_fired, 1); // Xrun on the error callback
    assert!(
        pipeline
            .errors()
            .iter()
            .any(|e| matches!(e, DeviceError::Xrun))
    );

    // All three blocks still processed: gap block output is exact 0.
    let blocks = pipeline.observed_blocks();
    assert_eq!(blocks.len(), 3);
    for (i, block) in blocks.iter().enumerate() {
        let start = block.start_frame.unwrap();
        let data = pipeline.observed_block_data(i).unwrap();
        let expected = expected_output(&scenario, start, block.frames, block.channels);
        compare_planar(
            data,
            block.frames,
            block.channels,
            &expected,
            PcmCompare::AbsEpsilon(SINE_EPS),
        )
        .unwrap_or_else(|e| panic!("gap-scenario block {i} mismatch: {e}"));
    }
}

#[test]
fn open_fault_surfaces_device_error() {
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    handle.fail_next_open_input(DeviceError::Backend("permission_denied"));
    let err = InputPipeline::open(
        &handle,
        in_config(),
        GAIN,
        pipeline_compiler_config(1024),
        4,
    )
    .expect_err("open must fail");
    assert!(
        matches!(
            err,
            PipelineError::Device(DeviceError::Backend("permission_denied"))
        ),
        "expected device error, got {err:?}"
    );
}

#[test]
fn persistent_open_error_blocks_every_open() {
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    handle.set_open_input_error(Some(DeviceError::RealtimeDenied));
    let err = InputPipeline::open(
        &handle,
        in_config(),
        GAIN,
        pipeline_compiler_config(1024),
        4,
    )
    .expect_err("open must fail");
    assert!(matches!(
        err,
        PipelineError::Device(DeviceError::RealtimeDenied)
    ));
}

#[test]
fn scripted_error_fault_is_drained_into_errors() {
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    let mut pipeline = open_pipeline(&handle);
    handle.inject_input_fault(StreamFault::Error {
        at_callback: 0,
        error: DeviceError::ClockDiscontinuity,
    });
    pipeline.pump_block().expect("pump");
    assert!(
        pipeline
            .errors()
            .iter()
            .any(|e| matches!(e, DeviceError::ClockDiscontinuity))
    );
}

#[test]
fn frames_fault_changes_block_size_and_output_still_matches() {
    let scenario = pcm_scenario(0, 65_536);
    let (_backend, handle) = input_fixture(scenario.clone());
    let mut pipeline = open_pipeline(&handle);
    pipeline.pump_block().expect("first");
    handle.inject_input_fault(StreamFault::Frames {
        at_callback: 1,
        frames: 128,
    });
    pipeline.pump_block().expect("second");

    let blocks = pipeline.observed_blocks();
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0].frames, 256);
    assert_eq!(blocks[1].frames, 128);
    for (i, block) in blocks.iter().enumerate() {
        let start = block.start_frame.unwrap();
        let data = pipeline.observed_block_data(i).unwrap();
        let expected = expected_output(&scenario, start, block.frames, block.channels);
        compare_planar(
            data,
            block.frames,
            block.channels,
            &expected,
            PcmCompare::AbsEpsilon(SINE_EPS),
        )
        .unwrap_or_else(|e| panic!("frames-fault block {i} mismatch: {e}"));
    }
}

#[test]
fn invalidate_fault_kills_stream_and_next_pump_fails() {
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    let mut pipeline = open_pipeline(&handle);
    handle.inject_input_fault(StreamFault::Invalidate { at_callback: 1 });
    pipeline.pump_block().expect("first");
    let report = pipeline.pump_block().expect("invalidating pump reports");
    assert!(report.invalidated);
    let err = pipeline.pump_block().expect_err("dead stream must fail");
    assert!(
        matches!(err, PipelineError::Device(DeviceError::StreamInvalidated)),
        "expected StreamInvalidated, got {err:?}"
    );
    // The invalidation error itself reached the error callback.
    assert!(
        pipeline
            .errors()
            .iter()
            .any(|e| matches!(e, DeviceError::StreamInvalidated))
    );
}

#[test]
fn frame_position_fault_is_observed_verbatim() {
    let scenario = pcm_scenario(0, 65_536);
    let (_backend, handle) = input_fixture(scenario.clone());
    let mut pipeline = open_pipeline(&handle);
    pipeline.pump_block().expect("first"); // position 0
    handle.inject_input_fault(StreamFault::FramePosition {
        at_callback: 1,
        position: 4096,
    });
    pipeline.pump_block().expect("second");
    let blocks = pipeline.observed_blocks();
    assert_eq!(blocks[0].start_frame, Some(0));
    // The discontinuity is *reported*, not smoothed — the observed
    // start_frame jumps to the scripted position.
    assert_eq!(blocks[1].start_frame, Some(4096));
    // PCM follows the jumped window: expected is computed at the
    // *reported* position, matching what the backend actually played.
    let data = pipeline.observed_block_data(1).unwrap();
    let expected = expected_output(&scenario, 4096, blocks[1].frames, blocks[1].channels);
    compare_planar(
        data,
        blocks[1].frames,
        blocks[1].channels,
        &expected,
        PcmCompare::AbsEpsilon(SINE_EPS),
    )
    .expect("post-jump block matches scenario at jumped position");
}

#[test]
fn capture_none_fault_still_processes_pcm() {
    let scenario = pcm_scenario(0, 65_536);
    let (_backend, handle) = input_fixture(scenario);
    let mut pipeline = open_pipeline(&handle);
    handle.inject_input_fault(StreamFault::CaptureNone { at_callback: 0 });
    pipeline.pump_block().expect("pump");
    let blocks = pipeline.observed_blocks();
    assert_eq!(blocks.len(), 1);
    // capture: None is preserved as None — never synthesized, and
    // the block still processed (PCM flowed through the runtime).
    assert!(blocks[0].capture.is_none());
    assert_eq!(blocks[0].frames, 256);
}

#[test]
fn no_position_split_chunks_keep_none_boundaries_through_typed_runtime() {
    let invocation_ns = 1_000_000_000;
    let next_invocation_ns = 1_010_219_800;
    let script = vec![
        NoPositionInputBlock {
            frames: 480,
            callback_nanos: invocation_ns,
        },
        NoPositionInputBlock {
            frames: 480,
            callback_nanos: invocation_ns,
        },
        NoPositionInputBlock {
            frames: 96,
            callback_nanos: invocation_ns,
        },
        NoPositionInputBlock {
            frames: 480,
            callback_nanos: next_invocation_ns,
        },
    ];
    let fixture = stereo_fixture();
    let device = NoPositionInputDevice::new(fixture, script);
    let (mut capture, data_callback) = InputCapture::pair(2, 480, 4);
    let stream = device
        .open_input_stream(&in_config(), data_callback, Box::new(|_| {}))
        .expect("open no-position input");
    let (_runtime, mut rt, input_port, output_port) = gain_runtime(in_config().format);

    stream.start().expect("start no-position input");
    stream.stop().expect("stop no-position input");

    let mut blocks = Vec::with_capacity(4);
    capture.drain_into(&mut blocks);
    assert_eq!(blocks.len(), 4);
    assert_eq!(
        blocks.iter().map(|block| block.frames).collect::<Vec<_>>(),
        vec![480, 480, 96, 480]
    );
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.info.timestamp.callback.value())
            .collect::<Vec<_>>(),
        vec![
            invocation_ns,
            invocation_ns,
            invocation_ns,
            next_invocation_ns
        ]
    );
    assert!(
        blocks
            .iter()
            .all(|block| block.info.timestamp.capture.is_none()),
        "capture=None must propagate without substitution"
    );
    assert!(
        blocks
            .iter()
            .all(|block| block.info.frame_position.is_none()),
        "frame_position=None must propagate without synthesis"
    );

    let mut logical_position = 0_u64;
    for (index, block) in blocks.iter().enumerate() {
        let observed = drive_gain_block(&mut rt, input_port, output_port, block);
        let expected = scale_expected(
            &expected_fixture_block(&fixture, logical_position, block.frames, block.channels),
            GAIN,
        );
        compare_planar(
            &observed,
            block.frames,
            block.channels,
            &expected,
            PcmCompare::AbsEpsilon(SINE_EPS),
        )
        .unwrap_or_else(|error| panic!("no-position block {index} mismatch: {error}"));
        logical_position = logical_position.saturating_add(u64::from(block.frames));
    }
    assert_eq!(logical_position, 1_536);

    let counters = capture.counters();
    assert_eq!(counters.delivered, 4);
    assert_eq!(counters.starved, 0);
    assert_eq!(counters.rejected_shape, 0);
    assert_eq!(counters.overflow, 0);
    assert_eq!(counters.recycle_dropped, 0);
}

#[test]
fn capture_pool_exhaustion_counts_starved_loss() {
    // Queue-full at the capture handoff: firing callbacks through the
    // exposed handle without draining fills the preallocated pool —
    // further callbacks starve and are counted, never silently
    // dropped. The next `pump_block` still drains and processes what
    // was captured.
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    let mut pipeline = open_pipeline(&handle);
    for _ in 0..5 {
        pipeline.handle().pump_input_next().expect("direct pump");
    }
    let counters = pipeline.capture_counters();
    assert_eq!(counters.delivered, 4);
    assert_eq!(counters.starved, 1);

    pipeline.pump_block().expect("drain pump");
    let counters = pipeline.capture_counters();
    // The in-pump callback also found the pool full — drain happens
    // after the callback — so starvation is counted once more; the
    // four captured blocks still processed normally.
    assert_eq!(counters.starved, 2);
    assert_eq!(counters.delivered, 4);
    assert_eq!(pipeline.observed_blocks().len(), 4);
    assert_eq!(pipeline.errors().len(), 0);
}

#[test]
fn unsupported_config_rejected_before_stream_opens() {
    // Channel count the device cannot serve → production
    // `UnsupportedConfig` at `open_input_stream`, wrapped as
    // PipelineError::Device — no stream, no capture.
    let (_backend, handle) = input_fixture(pcm_scenario(0, 65_536));
    let mut config = in_config();
    config.format.layout = ruviform_audio_core::ChannelLayout::Mono;
    let err = InputPipeline::open(&handle, config, GAIN, pipeline_compiler_config(1024), 4)
        .expect_err("mono config must fail");
    assert!(matches!(err, PipelineError::Device(_)), "got {err:?}");
    assert!(!handle.is_input_open());
}

#[test]
fn gain_zero_outputs_digital_silence() {
    let scenario = pcm_scenario(0, 4_096);
    let (_backend, handle) = input_fixture(scenario);
    let mut pipeline =
        InputPipeline::open(&handle, in_config(), 0.0, pipeline_compiler_config(1024), 4)
            .expect("open");
    pipeline.pump_blocks(2).expect("pumps");
    for i in 0..2 {
        let data = pipeline.observed_block_data(i).unwrap();
        assert!(data.iter().all(|s| *s == 0.0), "gain=0 must be silence");
    }
}

#[test]
fn non_f32_fixture_rate_mismatch_is_device_error() {
    // Scenario fixtures at a different sample rate than the opened
    // stream → scripted backend rejects at open (UnsupportedConfig) —
    // the pipeline surfaces it as Device, not a silent resample.
    let wrong_rate = PcmFixture::new(
        SampleRate::new(44_100).unwrap(),
        2,
        PcmPattern::Constant { value: 0.1 },
    )
    .unwrap();
    let scenario = PcmScenario::new(vec![PcmSegment {
        frame_start: 0,
        frame_len: 1_024,
        fixture: wrong_rate,
    }])
    .unwrap();
    let (_backend, handle) = input_fixture(scenario);
    let err = InputPipeline::open(
        &handle,
        in_config(),
        GAIN,
        pipeline_compiler_config(1024),
        4,
    )
    .expect_err("rate mismatch must fail");
    assert!(matches!(err, PipelineError::Device(_)), "got {err:?}");
}
